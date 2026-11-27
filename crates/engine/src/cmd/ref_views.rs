//! Reference views: orthographic pictures of one part (front, back, sides, top, bottom) at a
//! known scale, as `solid.from_views`, `inspect.compare_views` and `canvas.register` read them.
//!
//! Each picture's part is taken off its backdrop (or picked by colour), and each pixel maps to a
//! point on the view plane in model millimetres. The views follow the standard views: `front`
//! looks along +Y at a part facing -Y with Z up, so the picture's right is +X; `right` (and
//! `side`) looks along -X, the picture's right is +Y and the part's front is on the left; `top`
//! looks down -Z with +X right and +Y up. Picture coordinates are pixels from the top-left corner
//! of the picture, a pixel's centre at +0.5.

use std::collections::VecDeque;
use std::io::Cursor;

use serde_json::Value;
use solidcore_record::Vec3;
use solidcraft_viewport::{Camera, StandardView};

use super::compare_picture;
use crate::params::{bad, finite};
use crate::{Result, Session};

/// The most views one call reads.
pub(crate) const MAX_VIEWS: usize = 12;
/// A reference picture is read through the vfs with a byte cap, as `inspect.compare_picture` does.
const MAX_IMAGE_BYTES: usize = 64 << 20;
/// Decoded pixels are capped, so a small file cannot unfold into a huge raster: the 40
/// megapixels `canvas.to_sketch` reads.
const MAX_DECODED_PIXELS: u64 = 40_000_000;
/// The colour tolerance (percent) of a picked region when the call gives none, as in
/// `canvas.to_sketch`.
const DEFAULT_TOLERANCE: f64 = 20.0;
/// A part smaller than this many pixels is noise, not a part.
const MIN_PART_PIXELS: usize = 16;

/// One reference view: which way it looks, its part as a mask, and how its pixels map to the
/// view plane.
pub(crate) struct RefView {
    /// The view's name as given (`side` stays `side`).
    pub label: String,
    pub view: StandardView,
    /// A parallel camera at the origin looking the view's way.
    pub camera: Camera,
    /// The world directions of the picture's right and up.
    pub right: Vec3,
    pub up: Vec3,
    /// The picture's path, or the canvas it came from.
    pub source: String,
    pub mask: RefMask,
    pub map: PixelMap,
    /// The model point the view is registered to (`origin_world`, default the origin).
    pub origin_world: Vec3,
}

/// The part in a picture: `on` is `w` x `h` pixels, row-major, its top-left pixel at (`x0`, `y0`)
/// of the whole picture.
pub(crate) struct RefMask {
    pub x0: usize,
    pub y0: usize,
    pub w: usize,
    pub h: usize,
    pub on: Vec<bool>,
    pub image_w: usize,
    pub image_h: usize,
    /// The part's box in picture pixels: [x_min, y_min, x_end, y_end], ends exclusive.
    pub bbox: [usize; 4],
    pub area: usize,
    /// The view keeps the part's holes (`keep_holes`); otherwise they are filled.
    pub keep_holes: bool,
    /// How the part was told from the rest: `bright` or `dark` (the brightness split's part
    /// side), `flood`, `picked` (`mask.at_px`) or `color`.
    pub polarity: &'static str,
}

impl RefMask {
    /// Is picture pixel (x, y) part of the part? False off the mask.
    pub fn at(&self, x: i64, y: i64) -> bool {
        let (Some(x), Some(y)) = (x.checked_sub(self.x0 as i64), y.checked_sub(self.y0 as i64)) else { return false };
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return false;
        }
        self.on.get(y as usize * self.w + x as usize).copied().unwrap_or(false)
    }
}

/// Picture pixels to the view plane: the picture point (`ox`, `oy`) is at (`u0`, `v0`) mm along
/// the view's right and up, `mm_per_px` a pixel; `mirror` turns the picture over left to right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PixelMap {
    pub ox: f64,
    pub oy: f64,
    pub u0: f64,
    pub v0: f64,
    pub mm_per_px: f64,
    pub mirror: bool,
}

impl PixelMap {
    fn sign(&self) -> f64 {
        if self.mirror { -1.0 } else { 1.0 }
    }
    /// The view-plane point of picture point (x, y).
    pub fn uv(&self, x: f64, y: f64) -> [f64; 2] {
        [self.u0 + self.sign() * (x - self.ox) * self.mm_per_px, self.v0 - (y - self.oy) * self.mm_per_px]
    }
    /// The picture point of view-plane point (u, v).
    pub fn px(&self, u: f64, v: f64) -> [f64; 2] {
        [self.ox + self.sign() * (u - self.u0) / self.mm_per_px, self.oy - (v - self.v0) / self.mm_per_px]
    }
}

/// The camera of a reference view name: the standard views, and `side` for `right` (a side view
/// with the part's front on the picture's left).
pub(crate) fn view_camera(name: &str) -> Option<(StandardView, Camera)> {
    let view = if name.eq_ignore_ascii_case("side") { StandardView::Right } else { StandardView::parse(name)? };
    if view == StandardView::Iso {
        return None;
    }
    let (yaw, pitch) = view.angles();
    Some((view, Camera { target: Vec3::ZERO, yaw, pitch, distance: 200.0, fov: 0.0, ..Default::default() }))
}

/// Does the view's picture run along X (front, back, top, bottom)? Those are the views
/// `symmetric_x` makes symmetric.
pub(crate) fn spans_x(view: StandardView) -> bool {
    matches!(view, StandardView::Front | StandardView::Back | StandardView::Top | StandardView::Bottom)
}

/// `views`: a list of 1 to [`MAX_VIEWS`] reference views.
pub(crate) fn read_views(cmd: &str, s: &Session, p: &Value) -> Result<Vec<RefView>> {
    let list = p.get("views").and_then(Value::as_array).ok_or_else(|| bad(cmd, "`views` must be a list of reference views"))?;
    if list.is_empty() || list.len() > MAX_VIEWS {
        return Err(bad(cmd, format!("`views` takes 1 to {MAX_VIEWS} reference views")));
    }
    list.iter().enumerate().map(|(i, v)| read_view(cmd, s, v).map_err(|e| prefix(e, cmd, i))).collect()
}

fn prefix(e: crate::EngineError, cmd: &str, i: usize) -> crate::EngineError {
    match e {
        crate::EngineError::BadParams { msg, .. } => bad(cmd, format!("view {}: {msg}", i + 1)),
        other => other,
    }
}

/// One reference view, as `views` items are written.
pub(crate) fn read_view(cmd: &str, s: &Session, v: &Value) -> Result<RefView> {
    if !v.is_object() {
        return Err(bad(cmd, "a reference view is an object {view, image, mm_per_px, ...}"));
    }
    let label = v.get("view").and_then(Value::as_str).ok_or_else(|| bad(cmd, "`view` must be front, back, left, right, top, bottom or side"))?;
    let (view, camera) = view_camera(label).ok_or_else(|| bad(cmd, format!("`view` must be front, back, left, right, top, bottom or side, not `{label}`")))?;
    let (right, up, _) = camera.basis();
    let (img, source) = read_picture(cmd, s, v)?;
    let mirror = match v.get("mirror") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(cmd, "`mirror` must be true or false")),
    };
    let mask = part_mask(cmd, &img, v)?;
    let (map, origin_world) = pixel_map(cmd, &camera, view, &mask, v, mirror)?;
    Ok(RefView { label: label.to_ascii_lowercase(), view, camera, right, up, source, mask, map, origin_world })
}

/// The picture: `image` (a PNG or JPEG path) or `canvas` (a canvas of the design, by id or
/// name), decoded upright.
pub(crate) fn read_picture(cmd: &str, s: &Session, v: &Value) -> Result<(image::RgbaImage, String)> {
    match (v.get("image"), v.get("canvas")) {
        (Some(_), Some(_)) => Err(bad(cmd, "give `image` or `canvas`, not both")),
        (Some(Value::String(path)), None) if !path.trim().is_empty() && path.len() <= 4096 => {
            let bytes = solidcraft_io::vfs::read(path, MAX_IMAGE_BYTES).map_err(|e| bad(cmd, format!("{path}: {e}")))?;
            Ok((decode(cmd, &bytes)?, path.clone()))
        }
        (Some(_), None) => Err(bad(cmd, "`image` must be a path to a PNG or JPEG")),
        (None, Some(c)) => {
            let all = &s.doc.canvases;
            let found = match c {
                Value::Number(n) => all.iter().find(|x| x.id.to_string() == n.to_string()),
                Value::String(x) => all.iter().find(|k| k.id.to_string() == *x || k.name == *x),
                _ => return Err(bad(cmd, "`canvas` must be a canvas id or name")),
            };
            let canvas = found.ok_or_else(|| bad(cmd, "no such canvas"))?;
            Ok((decode(cmd, canvas.bytes())?, format!("canvas {}", canvas.name)))
        }
        (None, None) => Err(bad(cmd, "each view needs `image` (a PNG or JPEG path) or `canvas`")),
    }
}

/// Decode PNG or JPEG to RGBA8, refusing anything else and anything that unfolds too large.
pub(crate) fn decode(cmd: &str, bytes: &[u8]) -> Result<image::RgbaImage> {
    let guess = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| bad(cmd, format!("cannot read the picture: {e}")))?;
    if !matches!(guess.format(), Some(image::ImageFormat::Png) | Some(image::ImageFormat::Jpeg)) {
        return Err(bad(cmd, "a reference picture must be a PNG or a JPEG"));
    }
    let (w, h) = guess.into_dimensions().map_err(|e| bad(cmd, format!("cannot read the picture: {e}")))?;
    if u64::from(w) * u64::from(h) > MAX_DECODED_PIXELS {
        return Err(bad(cmd, format!("the picture is {w} x {h} pixels: over the 40 megapixel limit, so scale it down first")));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| bad(cmd, format!("cannot read the picture: {e}")))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED_PIXELS * 4 + (1 << 20));
    reader.limits(limits);
    let (img, _) = crate::upright_image::decode_upright(reader).map_err(|e| bad(cmd, format!("cannot decode the picture: {e}")))?;
    Ok(img.to_rgba8())
}

/// `crop_px: [x, y, w, h]` in picture pixels, clipped to the picture.
fn crop_box(cmd: &str, v: &Value, w: usize, h: usize) -> Result<[usize; 4]> {
    let Some(c) = v.get("crop_px").filter(|c| !c.is_null()) else { return Ok([0, 0, w, h]) };
    let nums: Vec<f64> = c
        .as_array()
        .filter(|a| a.len() == 4)
        .and_then(|a| a.iter().map(|n| n.as_f64().and_then(finite)).collect())
        .ok_or_else(|| bad(cmd, "`crop_px` must be [x, y, w, h] in pixels"))?;
    if nums.iter().any(|n| *n < 0.0) {
        return Err(bad(cmd, "`crop_px` values must be non-negative"));
    }
    let (x, y) = (nums[0].round() as usize, nums[1].round() as usize);
    if x >= w || y >= h {
        return Err(bad(cmd, "the crop starts outside the picture"));
    }
    let cw = (nums[2].round() as usize).max(2).min(w - x);
    let ch = (nums[3].round() as usize).max(2).min(h - y);
    Ok([x, y, cw, ch])
}

/// How the part is told from the rest of the picture.
enum MaskRule {
    /// Brightness split in two at the Otsu threshold (as `canvas.to_sketch` reads a drawing): the
    /// part is the side the picture's border is not on. Dark crevices inside a light part close
    /// up as holes, which are filled.
    Auto,
    /// The backdrop is grown in from the border through small colour steps, as
    /// `inspect.compare_picture` finds a part: for a part close in brightness to its backdrop.
    Flood,
    /// The region joined to this picture pixel whose colour is within the tolerance of it.
    At([f64; 2], f64),
    /// Every pixel within the tolerance of this colour.
    Colour([f64; 3], f64),
}

fn mask_rule(cmd: &str, v: &Value) -> Result<MaskRule> {
    let m = match v.get("mask") {
        None | Some(Value::Null) => return Ok(MaskRule::Auto),
        Some(Value::String(s)) if s == "auto" => return Ok(MaskRule::Auto),
        Some(Value::String(s)) if s == "flood" => return Ok(MaskRule::Flood),
        Some(m @ Value::Object(_)) => m,
        Some(_) => return Err(bad(cmd, "`mask` must be \"auto\", \"flood\", {at_px: [x, y], tolerance?} or {color: [r, g, b], tolerance?}")),
    };
    let tolerance = match m.get("tolerance") {
        None | Some(Value::Null) => DEFAULT_TOLERANCE,
        Some(t) => t.as_f64().filter(|t| (0.0..=100.0).contains(t)).ok_or_else(|| bad(cmd, "`mask.tolerance` must be a number from 0 to 100"))?,
    };
    match (m.get("at_px"), m.get("color")) {
        (Some(at), None) => {
            let at = crate::params::vec2(at).ok_or_else(|| bad(cmd, "`mask.at_px` must be a pixel [x, y]"))?;
            Ok(MaskRule::At([at.x, at.y], tolerance))
        }
        (None, Some(c)) => {
            let rgb: Vec<f64> = c
                .as_array()
                .filter(|a| a.len() == 3)
                .and_then(|a| a.iter().map(|n| n.as_f64().filter(|n| (0.0..=255.0).contains(n))).collect())
                .ok_or_else(|| bad(cmd, "`mask.color` must be [r, g, b], each 0 to 255"))?;
            Ok(MaskRule::Colour([rgb[0], rgb[1], rgb[2]], tolerance))
        }
        _ => Err(bad(cmd, "`mask` takes `at_px` or `color`, one of them")),
    }
}

/// The part in the picture, after `crop_px`, `mask`, `pieces` and `keep_holes`.
fn part_mask(cmd: &str, img: &image::RgbaImage, v: &Value) -> Result<RefMask> {
    let (iw, ih) = (img.width() as usize, img.height() as usize);
    if iw < 2 || ih < 2 {
        return Err(bad(cmd, "the picture is smaller than 2 x 2 pixels"));
    }
    let [cx, cy, cw, ch] = crop_box(cmd, v, iw, ih)?;
    let crop = image::imageops::crop_imm(img, cx as u32, cy as u32, cw as u32, ch as u32).to_image();
    let rule = mask_rule(cmd, v)?;
    let pieces = match v.get("pieces") {
        None | Some(Value::Null) => Pieces::Main,
        Some(Value::String(p)) if p == "main" => Pieces::Main,
        Some(Value::String(p)) if p == "largest" => Pieces::Largest,
        Some(Value::String(p)) if p == "all" => Pieces::All,
        Some(_) => return Err(bad(cmd, "`pieces` must be \"main\", \"largest\" or \"all\"")),
    };
    let keep_holes = match v.get("keep_holes") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(cmd, "`keep_holes` must be true or false")),
    };
    let rgb = |i: usize| -> [f64; 3] {
        let p = crop.get_pixel((i % cw) as u32, (i / cw) as u32).0;
        [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
    };
    // The largest colour distance is white to black: sqrt(3) * 255.
    let near = |a: [f64; 3], b: [f64; 3], tolerance: f64| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt() <= tolerance / 100.0 * 3f64.sqrt() * 255.0
    };
    let mut polarity = match rule {
        MaskRule::Auto => "bright",
        MaskRule::Flood => "flood",
        MaskRule::At(..) => "picked",
        MaskRule::Colour(..) => "color",
    };
    let fg: Vec<bool> = match rule {
        MaskRule::Flood => compare_picture::foreground(&crop).map_err(|why| bad(cmd, format!("no part found in the picture: {why}")))?.0,
        MaskRule::Auto => {
            let (mask, bright) = threshold_mask(&crop).map_err(|why| bad(cmd, why))?;
            polarity = if bright { "bright" } else { "dark" };
            mask
        }
        MaskRule::Colour(c, t) => (0..cw * ch).map(|i| near(rgb(i), c, t)).collect(),
        MaskRule::At([x, y], t) => {
            let (fx, fy) = (x.floor() - cx as f64, y.floor() - cy as f64);
            if !(fx >= 0.0 && fy >= 0.0 && fx < cw as f64 && fy < ch as f64) {
                return Err(bad(cmd, "`mask.at_px` is outside the picture (or the crop)"));
            }
            let seed = fy as usize * cw + fx as usize;
            let base = rgb(seed);
            let mut on = vec![false; cw * ch];
            let mut queue = VecDeque::from([seed]);
            if let Some(o) = on.get_mut(seed) {
                *o = true;
            }
            while let Some(i) = queue.pop_front() {
                for (nx, ny) in compare_picture::neighbours(i % cw, i / cw, cw, ch) {
                    let j = ny * cw + nx;
                    if on.get(j) == Some(&false) && near(rgb(j), base, t) {
                        on[j] = true;
                        queue.push_back(j);
                    }
                }
            }
            on
        }
    };
    // Thin dark seams (panel lines, a crack of shadow) close up, so they do not cut the part in
    // pieces: a closing of about 0.4% of the picture's size.
    let fg = if matches!(rule, MaskRule::Auto | MaskRule::Flood) { close(&fg, cw, ch, ((cw.max(ch) as f64 * 0.004).round() as usize).clamp(1, 16)) } else { fg };
    let mut on = keep_pieces(&fg, cw, ch, pieces);
    if !keep_holes {
        let mut rows: Vec<Vec<bool>> = on.chunks(cw).map(<[bool]>::to_vec).collect();
        compare_picture::fill_holes(&mut rows);
        on = rows.concat();
    }
    let area = on.iter().filter(|o| **o).count();
    if area < MIN_PART_PIXELS {
        return Err(bad(cmd, "no part found in the picture: the part is smaller than 16 pixels (check `mask` and `crop_px`)"));
    }
    if area == cw * ch {
        return Err(bad(cmd, "the whole picture (or crop) reads as the part: the part must stand out from a backdrop, or set `mask`"));
    }
    let (mut x_min, mut y_min, mut x_max, mut y_max) = (usize::MAX, usize::MAX, 0, 0);
    for (i, _) in on.iter().enumerate().filter(|(_, o)| **o) {
        let (x, y) = (i % cw, i / cw);
        x_min = x_min.min(x);
        y_min = y_min.min(y);
        x_max = x_max.max(x);
        y_max = y_max.max(y);
    }
    Ok(RefMask { x0: cx, y0: cy, w: cw, h: ch, on, image_w: iw, image_h: ih, bbox: [cx + x_min, cy + y_min, cx + x_max + 1, cy + y_max + 1], area, keep_holes, polarity })
}

/// A picture's part alone, with no view or scale: `image` or `canvas`, `crop_px`, `mask`,
/// `pieces` and `keep_holes` as a reference view reads them. `canvas.register` lines two up.
pub(crate) fn picture_part(cmd: &str, s: &Session, v: &Value) -> Result<(RefMask, String)> {
    if !v.is_object() {
        return Err(bad(cmd, "a picture is an object {image | canvas, crop_px?, mask?, pieces?, keep_holes?}"));
    }
    let (img, source) = read_picture(cmd, s, v)?;
    Ok((part_mask(cmd, &img, v)?, source))
}

/// Which pieces of the part a view keeps.
#[derive(Clone, Copy)]
enum Pieces {
    /// The largest, and every piece at least 2% of its size (labels and specks go).
    Main,
    Largest,
    All,
}

/// The 4-connected pieces of `mask` that `which` keeps.
fn keep_pieces(mask: &[bool], w: usize, h: usize, which: Pieces) -> Vec<bool> {
    if matches!(which, Pieces::All) {
        return mask.to_vec();
    }
    let mut label = vec![0u32; w * h];
    let mut sizes: Vec<usize> = vec![0];
    for start in 0..w * h {
        if !mask.get(start).copied().unwrap_or(false) || label.get(start).copied().unwrap_or(1) != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        let mut n = 0usize;
        let mut queue = VecDeque::from([start]);
        label[start] = id;
        while let Some(i) = queue.pop_front() {
            n += 1;
            for (nx, ny) in compare_picture::neighbours(i % w, i / w, w, h) {
                let j = ny * w + nx;
                if mask.get(j).copied().unwrap_or(false) && label.get(j) == Some(&0) {
                    label[j] = id;
                    queue.push_back(j);
                }
            }
        }
        sizes.push(n);
    }
    let largest = sizes.iter().copied().max().unwrap_or(0);
    let keep: Vec<bool> = sizes
        .iter()
        .enumerate()
        .map(|(id, n)| {
            id > 0
                && match which {
                    Pieces::Largest => *n == largest && sizes.iter().position(|m| *m == largest) == Some(id),
                    _ => *n * 50 >= largest,
                }
        })
        .collect();
    label.iter().map(|l| keep.get(*l as usize).copied().unwrap_or(false)).collect()
}

/// A morphological closing of `mask` by a square of radius `r`: grown, then shrunk back, so gaps
/// narrower than about `2r` fill and the outline otherwise stays where it was.
fn close(mask: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let grown = square(mask, w, h, r, true);
    square(&grown, w, h, r, false)
}

/// Dilation (`grow`) or erosion by a (2r + 1) square, rows then columns, with running counts.
/// Off the picture counts as empty when growing and as full when shrinking, so the border
/// does not eat a part that touches it.
fn square(mask: &[bool], w: usize, h: usize, r: usize, grow: bool) -> Vec<bool> {
    let pass = |src: &[bool], n: usize, stride: usize, count: usize, step: usize| -> Vec<bool> {
        let mut out = vec![false; src.len()];
        for line in 0..count {
            let at = |i: isize| -> bool {
                if i < 0 || i >= n as isize {
                    return !grow;
                }
                src.get(line * step + i as usize * stride).copied().unwrap_or(false)
            };
            let mut on: usize = (-(r as isize)..=r as isize).filter(|i| at(*i)).count();
            for i in 0..n {
                if let Some(o) = out.get_mut(line * step + i * stride) {
                    *o = if grow { on > 0 } else { on == 2 * r + 1 };
                }
                on = on + usize::from(at(i as isize + r as isize + 1)) - usize::from(at(i as isize - r as isize));
            }
        }
        out
    };
    let rows = pass(mask, w, 1, h, w);
    pass(&rows, h, w, w, 1)
}

/// Above this share of the picture's border on the part's side, the border cannot say which
/// side is the backdrop: a crop tighter than the part, or a part filling the picture.
const MAX_PART_BORDER: f64 = 0.3;

/// The part by brightness: luminance (transparent pixels read as white) split at the Otsu
/// threshold, the part being the side most of the border is not on, and whether that is the
/// bright side. Refused when the part's side holds more than [`MAX_PART_BORDER`] of the border,
/// where the guess could be inverted.
fn threshold_mask(img: &image::RgbaImage) -> std::result::Result<(Vec<bool>, bool), String> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let lum: Vec<u8> = img
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0;
            let l = (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)) * f64::from(a) / 255.0 + 255.0 * (1.0 - f64::from(a) / 255.0);
            l.round().clamp(0.0, 255.0) as u8
        })
        .collect();
    let mut hist = [0u64; 256];
    for l in &lum {
        if let Some(c) = hist.get_mut(usize::from(*l)) {
            *c += 1;
        }
    }
    let total: u64 = hist.iter().sum();
    let sum_all: f64 = hist.iter().enumerate().map(|(i, c)| i as f64 * *c as f64).sum();
    let (mut w0, mut s0, mut best, mut cut) = (0u64, 0.0f64, -1.0f64, 128u8);
    for (t, c) in hist.iter().enumerate() {
        w0 += c;
        if w0 == 0 {
            continue;
        }
        let w1 = total - w0;
        if w1 == 0 {
            break;
        }
        s0 += t as f64 * *c as f64;
        let (m0, m1) = (s0 / w0 as f64, (sum_all - s0) / w1 as f64);
        let var = w0 as f64 * w1 as f64 * (m0 - m1).powi(2);
        if var > best {
            best = var;
            cut = t as u8;
        }
    }
    let bright: Vec<bool> = lum.iter().map(|l| *l > cut).collect();
    let mut border_bright = 0usize;
    let mut border = 0usize;
    for x in 0..w {
        for y in [0, h.saturating_sub(1)] {
            border += 1;
            border_bright += usize::from(bright.get(y * w + x).copied().unwrap_or(false));
        }
    }
    for y in 0..h {
        for x in [0, w.saturating_sub(1)] {
            border += 1;
            border_bright += usize::from(bright.get(y * w + x).copied().unwrap_or(false));
        }
    }
    let part_is_bright = border_bright * 2 < border;
    let part_border = if part_is_bright { border_bright } else { border - border_bright };
    if border > 0 && part_border as f64 > MAX_PART_BORDER * border as f64 {
        return Err(format!(
            "the part's side of the brightness split covers {:.0}% of the picture's border, so the backdrop cannot be told from the part: widen `crop_px` to leave backdrop all round, or pick the part with `mask: {{at_px: [x, y]}}`",
            100.0 * part_border as f64 / border as f64
        ));
    }
    Ok((bright.into_iter().map(|b| b == part_is_bright).collect(), part_is_bright))
}

/// A positive finite number at `key`, if given.
fn positive(cmd: &str, v: &Value, key: &str) -> Result<Option<f64>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(n) => n.as_f64().and_then(finite).filter(|n| *n > 0.0).map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be a positive number"))),
    }
}

/// The scale (`mm_per_px`, `height_mm` or `width_mm`) and the registration (`origin_px`,
/// `origin_world`). Without `origin_px`, the part's box is centred on `origin_world` across the
/// view, and stands on it (a front, back or side view) or is centred on it (top and bottom), so
/// views given without registration line up on a part centred on the origin and standing on it.
fn pixel_map(cmd: &str, camera: &Camera, view: StandardView, mask: &RefMask, v: &Value, mirror: bool) -> Result<(PixelMap, Vec3)> {
    let [x_min, y_min, x_end, y_end] = mask.bbox;
    let (bw, bh) = ((x_end - x_min) as f64, (y_end - y_min) as f64);
    let scales = [positive(cmd, v, "mm_per_px")?, positive(cmd, v, "height_mm")?.map(|h| h / bh), positive(cmd, v, "width_mm")?.map(|w| w / bw)];
    let mm_per_px = match scales {
        [Some(s), None, None] | [None, Some(s), None] | [None, None, Some(s)] => s,
        [None, None, None] => return Err(bad(cmd, "give the view's scale: `mm_per_px`, or the part's `height_mm` or `width_mm` in that view")),
        _ => return Err(bad(cmd, "give one of `mm_per_px`, `height_mm` and `width_mm`")),
    };
    if !(mm_per_px.is_finite() && mm_per_px > 1e-6 && mm_per_px < 1e6) {
        return Err(bad(cmd, "the view's scale is out of range"));
    }
    let world = match v.get("origin_world") {
        None | Some(Value::Null) => Vec3::ZERO,
        Some(o) => crate::params::vec3(o).ok_or_else(|| bad(cmd, "`origin_world` must be a point [x, y, z] in mm"))?,
    };
    let at = camera.frame_coords(world);
    let (ox, oy) = match v.get("origin_px") {
        None | Some(Value::Null) => {
            let cx = (x_min as f64 + x_end as f64) / 2.0;
            let floor = matches!(view, StandardView::Front | StandardView::Back | StandardView::Left | StandardView::Right);
            (cx, if floor { y_end as f64 } else { (y_min as f64 + y_end as f64) / 2.0 })
        }
        Some(o) => {
            let q = crate::params::vec2(o).ok_or_else(|| bad(cmd, "`origin_px` must be a pixel [x, y]"))?;
            (q.x, q.y)
        }
    };
    Ok((PixelMap { ox, oy, u0: at.x, v0: at.y, mm_per_px, mirror }, world))
}

/// The view's part box on the view plane, `[[u_min, v_min], [u_max, v_max]]` in mm.
pub(crate) fn part_box(v: &RefView) -> [[f64; 2]; 2] {
    let [x0, y0, x1, y1] = v.mask.bbox.map(|n| n as f64);
    let a = v.map.uv(x0, y0);
    let b = v.map.uv(x1, y1);
    [[a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]]
}

/// A world point on the view plane through the origin: `u` along the view's right, `v` along its
/// up.
pub(crate) fn world_of(v: &RefView, u: f64, w: f64) -> Vec3 {
    v.right * u + v.up * w
}
