//! Register Pictures: line up two pictures of one part, most often seen from opposite sides
//! (front and back, left and right), and say how far they disagree.
//!
//! AI-made reference sheets draw opposite views that disagree (a front and back that overlap
//! 86%, a left and right 79%), so before a part is built from them the views are lined up, the
//! disagreement measured, and the two merged into one outline when wanted. The second picture
//! is turned over left to right (an opposite view is a mirror image of the first), scaled and
//! moved onto the first, by the parts' boxes or by matching landmarks.

use serde_json::{Value, json};

use super::CommandSpec;
use super::ref_views::{self, RefMask};
use crate::params::bad;
use crate::schema::views::{CanvasRegisterParams, CanvasRegisterResult};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "canvas.register";
const CONTRACT: TypedContract<CanvasRegisterParams> = TypedContract::new();
/// The comparison grid's most pixels.
const MAX_COMPARE_PIXELS: usize = 4 * 1024 * 1024;
/// The merged picture's most pixels (the first picture's own size).
const MAX_MERGED_PIXELS: usize = 16 * 1024 * 1024;
/// The most landmark pairs.
const MAX_LANDMARKS: usize = 64;
/// Stations per side for the edge offsets, as in `inspect.compare_picture`.
const STATIONS: usize = 9;

// For agents lining up reference pictures before a build; no ribbon button.
pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Register Pictures", crate::checked!("canvas.register", run))
    .noundo()
    .icon("compare")
    .contract(&CONTRACT)
    .output(output_schema_for::<CanvasRegisterResult>)
    .params(concat!(
        "images: two pictures [{image | canvas, crop_px?, mask?, pieces?, keep_holes?}] (as reference views read them); ",
        "mirror?: bool (default true: the second is turned over left to right, as an opposite view is); ",
        "fit?: height|width|stretch (by the boxes: both ways by the height, the default, by the width, or width and height each); landmarks?: [[[x1, y1], [x2, y2]], ...] matching pixels (one pair moves, two or more also scale, the same both ways); ",
        "merged_path?: a .png to write the merged part to, on the first picture's pixels; merge?: union|intersection|average (default average); ",
        "overlay_path?: a .png of the two lined up → iou, scale, offset_px, boxes, areas, edges (first-picture pixels at nine stations a side), disagreement"
    ))];

/// How the second picture lands on the first: first-picture point = `scale` * (second point,
/// turned over when `mirror`) + `offset`, x and y each by its own scale.
#[derive(Clone, Copy)]
struct Fit {
    scale: [f64; 2],
    offset: [f64; 2],
    mirror: bool,
    /// The second picture's width, for turning it over.
    width2: f64,
}

impl Fit {
    /// A second-picture point in the first picture.
    fn forward(&self, x: f64, y: f64) -> [f64; 2] {
        let x = if self.mirror { self.width2 - x } else { x };
        [self.scale[0] * x + self.offset[0], self.scale[1] * y + self.offset[1]]
    }
    /// A first-picture point in the second picture.
    fn back(&self, x: f64, y: f64) -> [f64; 2] {
        let (qx, qy) = ((x - self.offset[0]) / self.scale[0], (y - self.offset[1]) / self.scale[1]);
        [if self.mirror { self.width2 - qx } else { qx }, qy]
    }
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let images = p.get("images").and_then(Value::as_array).filter(|a| a.len() == 2).ok_or_else(|| bad(CMD, "`images` must be a list of two pictures"))?;
    let (a, _) = ref_views::picture_part(CMD, s, &images[0]).map_err(|e| which(e, 1))?;
    let (b, _) = ref_views::picture_part(CMD, s, &images[1]).map_err(|e| which(e, 2))?;
    let mirror = match p.get("mirror") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(m)) => *m,
        Some(_) => return Err(bad(CMD, "`mirror` must be true or false")),
    };
    let fit_rule = match p.get("fit") {
        None | Some(Value::Null) => FitRule::Height,
        Some(Value::String(f)) if f == "stretch" => FitRule::Stretch,
        Some(Value::String(f)) if f == "height" => FitRule::Height,
        Some(Value::String(f)) if f == "width" => FitRule::Width,
        Some(_) => return Err(bad(CMD, "`fit` must be \"stretch\", \"height\" or \"width\"")),
    };
    let merge = match p.get("merge") {
        None | Some(Value::Null) => Merge::Average,
        Some(Value::String(m)) if m == "average" => Merge::Average,
        Some(Value::String(m)) if m == "union" => Merge::Union,
        Some(Value::String(m)) if m == "intersection" => Merge::Intersection,
        Some(_) => return Err(bad(CMD, "`merge` must be \"average\", \"union\" or \"intersection\"")),
    };
    let png_path = |key: &str| -> Result<Option<String>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(path)) if path.len() <= 4096 && std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) => {
                solidcraft_io::vfs::check(path).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
                Ok(Some(path.clone()))
            }
            Some(_) => Err(bad(CMD, format!("`{key}` must be a .png file to write"))),
        }
    };
    let (merged_path, overlay_path) = (png_path("merged_path")?, png_path("overlay_path")?);

    let box_a = a.bbox.map(|n| n as f64);
    let box_b = b.bbox.map(|n| n as f64);
    let (wa, ha, wb, hb) = (box_a[2] - box_a[0], box_a[3] - box_a[1], box_b[2] - box_b[0], box_b[3] - box_b[1]);
    // By the boxes, centres on centres: `height` and `width` scale both ways by the one,
    // `stretch` matches width and height each.
    let (sx, sy) = (wa / wb.max(1.0), ha / hb.max(1.0));
    let by_box = |scale: [f64; 2]| {
        let mut fit = Fit { scale, offset: [0.0, 0.0], mirror, width2: b.image_w as f64 };
        let centre_b = fit.forward((box_b[0] + box_b[2]) / 2.0, (box_b[1] + box_b[3]) / 2.0);
        fit.offset = [(box_a[0] + box_a[2]) / 2.0 - centre_b[0], (box_a[1] + box_a[3]) / 2.0 - centre_b[1]];
        fit
    };
    let box_scale = match fit_rule {
        FitRule::Stretch => [sx, sy],
        FitRule::Height => [sy, sy],
        FitRule::Width => [sx, sx],
    };
    let uniform = by_box([sy, sy]);
    let mut fit = by_box(box_scale);
    let (method, landmark_error) = match landmarks(p)? {
        None => ("box", None),
        Some(pairs) => {
            // Each pair in the first picture and in the second turned over.
            let pts: Vec<([f64; 2], [f64; 2])> = pairs.iter().map(|[p1, p2]| (*p1, [if mirror { fit.width2 - p2[0] } else { p2[0] }, p2[1]])).collect();
            let n = pts.len() as f64;
            let mean = |f: &dyn Fn(&([f64; 2], [f64; 2])) -> f64| pts.iter().map(f).sum::<f64>() / n;
            let (p1x, p1y, p2x, p2y) = (mean(&|q| q.0[0]), mean(&|q| q.0[1]), mean(&|q| q.1[0]), mean(&|q| q.1[1]));
            let spread: f64 = pts.iter().map(|q| (q.1[0] - p2x).powi(2) + (q.1[1] - p2y).powi(2)).sum();
            let scale = if pts.len() >= 2 && spread > 1e-9 {
                pts.iter().map(|q| (q.1[0] - p2x) * (q.0[0] - p1x) + (q.1[1] - p2y) * (q.0[1] - p1y)).sum::<f64>() / spread
            } else {
                box_scale[1]
            };
            if !(scale.is_finite() && scale > 1e-3 && scale < 1e3) {
                return Err(bad(CMD, "the landmarks give no usable scale: check that each pair names the same feature in both pictures"));
            }
            // Fitted on the turned-over points: offset = mean(first) - scale * mean(second).
            fit = Fit { scale: [scale, scale], offset: [p1x - scale * p2x, p1y - scale * p2y], mirror, width2: fit.width2 };
            let err = pts
                .iter()
                .map(|(p1, q)| ((scale * q[0] + fit.offset[0] - p1[0]).powi(2) + (scale * q[1] + fit.offset[1] - p1[1]).powi(2)).sqrt())
                .fold(0.0, f64::max);
            ("landmarks", Some(round3(err)))
        }
    };
    if !(fit.scale.iter().all(|k| k.is_finite() && *k > 0.0) && fit.offset.iter().all(|o| o.is_finite())) {
        return Err(bad(CMD, "the two pictures could not be lined up"));
    }

    // Compare on the first picture's pixels, over both parts' boxes.
    let tb = [fit.forward(box_b[0], box_b[1]), fit.forward(box_b[2], box_b[3])];
    let (x0, y0) = (box_a[0].min(tb[0][0]).min(tb[1][0]).floor() - 2.0, box_a[1].min(tb[0][1]).min(tb[1][1]).floor() - 2.0);
    let (x1, y1) = (box_a[2].max(tb[0][0]).max(tb[1][0]).ceil() + 2.0, box_a[3].max(tb[0][1]).max(tb[1][1]).ceil() + 2.0);
    if ![x0, y0, x1, y1].iter().all(|n| n.abs() < 1e7) {
        return Err(bad(CMD, "the two pictures land too far apart to compare"));
    }
    let step = (((x1 - x0) * (y1 - y0) / MAX_COMPARE_PIXELS as f64).sqrt().ceil()).max(1.0);
    let (w, h) = (((x1 - x0) / step).ceil() as usize, ((y1 - y0) / step).ceil() as usize);
    let in_b = |x: f64, y: f64| {
        let q = fit.back(x, y);
        b.at(q[0].floor() as i64, q[1].floor() as i64)
    };
    let mut first = vec![false; w * h];
    let mut second = vec![false; w * h];
    let (mut both, mut na, mut nb) = (0usize, 0usize, 0usize);
    for i in 0..w * h {
        let (x, y) = (x0 + ((i % w) as f64 + 0.5) * step, y0 + ((i / w) as f64 + 0.5) * step);
        let (ia, ib) = (a.at(x.floor() as i64, y.floor() as i64), in_b(x, y));
        first[i] = ia;
        second[i] = ib;
        na += usize::from(ia);
        nb += usize::from(ib);
        both += usize::from(ia && ib);
    }
    let union = na + nb - both;
    let iou = if union == 0 { 0.0 } else { both as f64 / union as f64 };
    let iou_uniform = if method == "box" && matches!(fit_rule, FitRule::Stretch | FitRule::Width) { overlap(&a, &b, &uniform) } else { iou };
    let edges = edge_offsets(&first, &second, w, h, step);

    let merged = match merged_path {
        Some(path) => {
            let png = merged_png(&a, &|x, y| in_b(x, y), merge)?;
            solidcraft_io::write_atomic(std::path::Path::new(&path), &png, false).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
            Some(path)
        }
        None => None,
    };
    let overlay = match overlay_path {
        Some(path) => {
            let mut rgba = vec![255u8; w * h * 4];
            for i in 0..w * h {
                let c = match (first[i], second[i]) {
                    (true, true) => [150, 150, 160],
                    (true, false) => [70, 110, 230],
                    (false, true) => [235, 60, 60],
                    (false, false) => continue,
                };
                if let Some(px) = rgba.get_mut(i * 4..i * 4 + 3) {
                    px.copy_from_slice(&c);
                }
            }
            let png = solidcraft_viewport::png(w, h, rgba).ok_or_else(|| bad(CMD, "the overlay picture could not be made"))?;
            solidcraft_io::write_atomic(std::path::Path::new(&path), &png, false).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
            Some(path)
        }
        None => None,
    };
    let origin = fit.forward(0.0, 0.0);
    let reply = CanvasRegisterResult {
        iou: round4(iou),
        iou_uniform: round4(iou_uniform),
        scale_ratio: round4(if sy > 0.0 { sx / sy } else { 1.0 }),
        scale: fit.scale.map(round4),
        offset_px: [round3(origin[0]), round3(origin[1])],
        boxes: [a.bbox, b.bbox],
        areas: [a.area, b.area],
        method: method.to_string(),
        landmark_error_px: landmark_error,
        edges,
        disagreement: round4(if union == 0 { 0.0 } else { (union - both) as f64 / union as f64 }),
        merged,
        overlay,
        param_warnings: Vec::new(),
    };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

/// Intersection over union of the two parts with the second placed by `fit`, on the first
/// picture's pixels over both boxes (at most [`MAX_COMPARE_PIXELS`] samples).
fn overlap(a: &RefMask, b: &RefMask, fit: &Fit) -> f64 {
    let box_a = a.bbox.map(|n| n as f64);
    let box_b = b.bbox.map(|n| n as f64);
    let tb = [fit.forward(box_b[0], box_b[1]), fit.forward(box_b[2], box_b[3])];
    let (x0, y0) = (box_a[0].min(tb[0][0]).min(tb[1][0]).floor(), box_a[1].min(tb[0][1]).min(tb[1][1]).floor());
    let (x1, y1) = (box_a[2].max(tb[0][0]).max(tb[1][0]).ceil(), box_a[3].max(tb[0][1]).max(tb[1][1]).ceil());
    if ![x0, y0, x1, y1].iter().all(|n| n.is_finite() && n.abs() < 1e7) {
        return 0.0;
    }
    let step = (((x1 - x0) * (y1 - y0) / MAX_COMPARE_PIXELS as f64).sqrt().ceil()).max(1.0);
    let (w, h) = (((x1 - x0) / step).ceil() as usize, ((y1 - y0) / step).ceil() as usize);
    let (mut both, mut either) = (0usize, 0usize);
    for i in 0..w * h {
        let (x, y) = (x0 + ((i % w) as f64 + 0.5) * step, y0 + ((i / w) as f64 + 0.5) * step);
        let q = fit.back(x, y);
        let (ia, ib) = (a.at(x.floor() as i64, y.floor() as i64), b.at(q[0].floor() as i64, q[1].floor() as i64));
        both += usize::from(ia && ib);
        either += usize::from(ia || ib);
    }
    if either == 0 { 0.0 } else { both as f64 / either as f64 }
}

fn which(e: crate::EngineError, n: usize) -> crate::EngineError {
    match e {
        crate::EngineError::BadParams { msg, .. } => bad(CMD, format!("picture {n}: {msg}")),
        other => other,
    }
}

fn landmarks(p: &Value) -> Result<Option<Vec<[[f64; 2]; 2]>>> {
    let list = match p.get("landmarks") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(l)) if !l.is_empty() && l.len() <= MAX_LANDMARKS => l,
        Some(_) => return Err(bad(CMD, format!("`landmarks` must be a list of 1 to {MAX_LANDMARKS} pairs [[x1, y1], [x2, y2]]"))),
    };
    let pair = |v: &Value| -> Option<[[f64; 2]; 2]> {
        let a = v.as_array().filter(|a| a.len() == 2)?;
        let p1 = crate::params::vec2(a.first()?)?;
        let p2 = crate::params::vec2(a.get(1)?)?;
        Some([[p1.x, p1.y], [p2.x, p2.y]])
    };
    list.iter().map(|v| pair(v).ok_or_else(|| bad(CMD, "each landmark is a pair [[x1, y1], [x2, y2]] of pixels"))).collect::<Result<Vec<_>>>().map(Some)
}

/// The second part's edge against the first's at nine stations a side, in first-picture pixels:
/// positive where the second reaches past the first, null where a station misses one of them.
fn edge_offsets(first: &[bool], second: &[bool], w: usize, h: usize, step: f64) -> Value {
    let at = |m: &[bool], x: usize, y: usize| m.get(y * w + x).copied().unwrap_or(false);
    let row = |m: &[bool], y: usize, from_left: bool| -> Option<usize> {
        if from_left { (0..w).find(|&x| at(m, x, y)) } else { (0..w).rev().find(|&x| at(m, x, y)) }
    };
    let col = |m: &[bool], x: usize, from_top: bool| -> Option<usize> {
        if from_top { (0..h).find(|&y| at(m, x, y)) } else { (0..h).rev().find(|&y| at(m, x, y)) }
    };
    let side = |name: &str| -> Vec<Value> {
        (1..=STATIONS)
            .map(|i| {
                let off = match name {
                    "left" | "right" => {
                        let y = h * i / (STATIONS + 1);
                        let left = name == "left";
                        match (row(first, y, left), row(second, y, left)) {
                            (Some(f), Some(s)) => Some(if left { f as f64 - s as f64 } else { s as f64 - f as f64 }),
                            _ => None,
                        }
                    }
                    _ => {
                        let x = w * i / (STATIONS + 1);
                        let top = name == "top";
                        match (col(first, x, top), col(second, x, top)) {
                            (Some(f), Some(s)) => Some(if top { f as f64 - s as f64 } else { s as f64 - f as f64 }),
                            _ => None,
                        }
                    }
                };
                off.map_or(Value::Null, |o| json!(round3(o * step)))
            })
            .collect()
    };
    json!({"top": side("top"), "bottom": side("bottom"), "left": side("left"), "right": side("right")})
}

/// How the boxes line up the second picture.
#[derive(Clone, Copy)]
enum FitRule {
    Stretch,
    Height,
    Width,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Merge {
    Union,
    Intersection,
    Average,
}

/// The two parts merged on the first picture's pixels, black on white. `average` blurs each
/// part's mask by about 1% of the part's size, averages the two and keeps what reaches half: the
/// outline runs halfway between the two outlines where they disagree by less than the blur.
fn merged_png(a: &RefMask, in_b: &dyn Fn(f64, f64) -> bool, merge: Merge) -> Result<Vec<u8>> {
    let (w, h) = (a.image_w, a.image_h);
    if w.checked_mul(h).is_none_or(|n| n > MAX_MERGED_PIXELS) {
        return Err(bad(CMD, "the first picture is over 16 megapixels: too large to write merged"));
    }
    let mut field: Vec<f32> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f64, (i / w) as f64);
            let (ia, ib) = (a.at(x as i64, y as i64), in_b(x + 0.5, y + 0.5));
            match merge {
                Merge::Union => f32::from(u8::from(ia || ib)),
                Merge::Intersection => f32::from(u8::from(ia && ib)),
                Merge::Average => (f32::from(u8::from(ia)) + f32::from(u8::from(ib))) / 2.0,
            }
        })
        .collect();
    if merge == Merge::Average {
        let size = (a.bbox[2] - a.bbox[0]).max(a.bbox[3] - a.bbox[1]) as f64;
        let r = ((size * 0.01).round() as usize).clamp(2, 64);
        field = blur(&field, w, h, r);
    }
    let mut rgba = vec![255u8; w * h * 4];
    for (i, v) in field.iter().enumerate() {
        if *v > 0.5
            && let Some(px) = rgba.get_mut(i * 4..i * 4 + 3)
        {
            px.fill(0);
        }
    }
    solidcraft_viewport::png(w, h, rgba).ok_or_else(|| bad(CMD, "the merged picture could not be made"))
}

/// A box blur of radius `r`, rows then columns.
fn blur(g: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let pass = |src: &[f32], n: usize, stride: usize, count: usize, step: usize| -> Vec<f32> {
        let mut out = vec![0.0f32; src.len()];
        let k = (2 * r + 1) as f32;
        for line in 0..count {
            let at = |i: isize| -> f32 {
                if i < 0 || i >= n as isize {
                    return 0.0;
                }
                src.get(line * step + i as usize * stride).copied().unwrap_or(0.0)
            };
            let mut sum: f32 = (-(r as isize)..=r as isize).map(&at).sum();
            for i in 0..n {
                if let Some(o) = out.get_mut(line * step + i * stride) {
                    *o = sum / k;
                }
                sum += at(i as isize + r as isize + 1) - at(i as isize - r as isize);
            }
        }
        out
    };
    let rows = pass(g, w, 1, h, w);
    pass(&rows, h, w, w, 1)
}

fn round4(v: f64) -> f64 {
    if v.abs() < 1e12 { (v * 10_000.0).round() / 10_000.0 } else { v }
}

fn round3(v: f64) -> f64 {
    if v.abs() < 1e12 { (v * 1_000.0).round() / 1_000.0 } else { v }
}
