//! Compare Views: how well the model matches its reference views, view by view, at the views'
//! own scale and registration (no sliding or rescaling), for a build, compare and adjust loop.
//!
//! Each reference view's part (read as `solid.from_views` reads it) is compared with the
//! model's silhouette drawn on the same pixels with `view.capture`'s grid: their overlap
//! (intersection over union), the area between them, and where the outlines are furthest apart.

use serde_json::Value;

use super::CommandSpec;
use super::ref_views::{self, RefView};
use super::silhouette::{self, Framing, Grid};
use crate::params::bad;
use crate::schema::views::{CompareViewsParams, CompareViewsResult, OutlineOffset, ViewComparison};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "inspect.compare_views";
const CONTRACT: TypedContract<CompareViewsParams> = TypedContract::new();
/// The comparison grid's most pixels: a larger picture is compared at a coarser step.
const MAX_COMPARE_PIXELS: usize = 4 * 1024 * 1024;
/// The largest outline offsets reported per view.
const OFFSETS: usize = 8;
/// Empty pixels round the region compared.
const MARGIN: i64 = 4;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Compare Views", crate::checked!("inspect.compare_views", run))
    .noundo()
    .at("SOLID", "INSPECT")
    .icon("compare")
    .contract(&CONTRACT)
    .output(output_schema_for::<CompareViewsResult>)
    .params(concat!(
        "views: reference views as solid.from_views reads them ({view, image, mm_per_px | height_mm | width_mm, origin_px?, origin_world?, mirror?, crop_px?, mask?, pieces?, keep_holes?}); ",
        "bodies?: [names] (default visible bodies); overlay_dir?: a folder to write one overlay PNG per view to (red model, blue reference, grey both) ",
        "→ per view: iou, areas and their difference in mm² and pixels, the largest outline offsets (side, offset_mm positive where the model reaches past the reference, ",
        "at_px, at_world, outward), centroid_shift_mm; score (the mean iou) and worst_view"
    ))];

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let views = ref_views::read_views(CMD, s, p)?;
    let wanted = silhouette::body_names_for(p, CMD)?;
    let overlay_dir = match p.get("overlay_dir") {
        None | Some(Value::Null) => None,
        Some(Value::String(d)) if !d.trim().is_empty() && d.len() <= 4000 => Some(d.clone()),
        Some(_) => return Err(bad(CMD, "`overlay_dir` must be a folder path")),
    };
    let mut out = Vec::with_capacity(views.len());
    for (i, v) in views.iter().enumerate() {
        let overlay = overlay_dir.as_ref().map(|d| std::path::Path::new(d).join(format!("compare-{}-{}.png", i + 1, v.label)).to_string_lossy().into_owned());
        out.push(compare_view(s, v, wanted.as_deref(), overlay)?);
    }
    let score = out.iter().map(|c| c.iou).sum::<f64>() / out.len().max(1) as f64;
    let worst = out.iter().min_by(|a, b| a.iou.total_cmp(&b.iou)).map(|c| c.view.clone());
    let reply = CompareViewsResult { score: round4(score), worst_view: worst, views: out, param_warnings: Vec::new() };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

/// The model's mask and the reference's on one grid of the reference picture's pixels (every
/// `step`-th pixel when the region is large): `(model, reference, grid)` row-major, image left to
/// right, and the picture pixel of grid cell (0, 0)'s corner.
pub(crate) struct Paired {
    pub model: Vec<bool>,
    pub reference: Vec<bool>,
    pub w: usize,
    pub h: usize,
    /// Picture pixels per grid cell.
    pub step: usize,
    /// The picture pixel at the grid's top-left corner.
    pub x0: i64,
    pub y0: i64,
    pub bodies: usize,
}

/// Draw the model's silhouette on the reference view's pixels, over the region both cover.
pub(crate) fn pair(s: &Session, v: &RefView, wanted: Option<&[String]>) -> Result<Paired> {
    let m = &v.map;
    // The model's box in picture pixels, from its box on the view plane.
    let fit = silhouette::outline(s, CMD, &v.camera, wanted, Framing::Rows(16))?;
    let [[u_lo, v_lo], [u_hi, v_hi]] = fit.model_box;
    let corners = [m.px(u_lo, v_lo), m.px(u_hi, v_hi)];
    let [bx0, by0, bx1, by1] = v.mask.bbox.map(|n| n as f64);
    let lo_x = corners[0][0].min(corners[1][0]).min(bx0);
    let hi_x = corners[0][0].max(corners[1][0]).max(bx1);
    let lo_y = corners[0][1].min(corners[1][1]).min(by0);
    let hi_y = corners[0][1].max(corners[1][1]).max(by1);
    if ![lo_x, hi_x, lo_y, hi_y].iter().all(|n| n.is_finite() && n.abs() < 1e8) {
        return Err(bad(CMD, format!("the {} view's model and picture are too far apart to compare: check its scale and registration", v.label)));
    }
    let (x0, y0) = (lo_x.floor() as i64 - MARGIN, lo_y.floor() as i64 - MARGIN);
    let (x1, y1) = (hi_x.ceil() as i64 + MARGIN, hi_y.ceil() as i64 + MARGIN);
    let (rw, rh) = ((x1 - x0).max(1) as f64, (y1 - y0).max(1) as f64);
    let step = ((rw * rh / MAX_COMPARE_PIXELS as f64).sqrt().ceil() as usize).max(1);
    let (w, h) = ((rw / step as f64).ceil() as usize, (rh / step as f64).ceil() as usize);
    if w.checked_mul(h).is_none_or(|n| n > MAX_COMPARE_PIXELS * 2) {
        return Err(bad(CMD, format!("the {} view's model and picture are too far apart to compare: check its scale and registration", v.label)));
    }
    let mmpp = m.mm_per_px * step as f64;
    // The grid's left edge on the plane: the picture's left, or its right when it is mirrored.
    let left_x = if m.mirror { x0 as f64 + (w * step) as f64 } else { x0 as f64 };
    let [u0, v0] = m.uv(left_x, y0 as f64);
    let sil = silhouette::outline(s, CMD, &v.camera, wanted, Framing::Grid(Grid { u0, v0, mm_per_px: mmpp, width: w, height: h }))?;
    let mut model = vec![false; w * h];
    for (r, row) in sil.mask.iter().enumerate() {
        for (c, &on) in row.iter().enumerate() {
            let col = if m.mirror { w - 1 - c } else { c };
            if let Some(cell) = model.get_mut(r * w + col) {
                *cell = on;
            }
        }
    }
    // The model's own holes count as outline, as the reference's are filled, unless the view
    // keeps its holes.
    if !v.mask.keep_holes {
        let mut rows: Vec<Vec<bool>> = model.chunks(w).map(<[bool]>::to_vec).collect();
        super::compare_picture::fill_holes(&mut rows);
        model = rows.concat();
    }
    // Each grid cell is the reference's when at least half its picture pixels are, so a coarse
    // grid is not half a pixel off (a single centre pixel is when the step is even).
    let reference: Vec<bool> = (0..w * h)
        .map(|i| {
            let (cx, cy) = (x0 + ((i % w) * step) as i64, y0 + ((i / w) * step) as i64);
            let mut on = 0usize;
            for dy in 0..step as i64 {
                for dx in 0..step as i64 {
                    on += usize::from(v.mask.at(cx + dx, cy + dy));
                }
            }
            2 * on >= step * step
        })
        .collect();
    Ok(Paired { model, reference, w, h, step, x0, y0, bodies: sil.bodies })
}

fn compare_view(s: &Session, v: &RefView, wanted: Option<&[String]>, overlay: Option<String>) -> Result<ViewComparison> {
    let pr = pair(s, v, wanted)?;
    let (w, h) = (pr.w, pr.h);
    let mmpp = v.map.mm_per_px * pr.step as f64;
    let (mut both, mut model_n, mut ref_n) = (0usize, 0usize, 0usize);
    let (mut mc, mut rc) = ([0.0f64; 2], [0.0f64; 2]);
    for i in 0..w * h {
        let (m, r) = (pr.model.get(i).copied().unwrap_or(false), pr.reference.get(i).copied().unwrap_or(false));
        let (x, y) = ((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
        if m {
            model_n += 1;
            mc = [mc[0] + x, mc[1] + y];
        }
        if r {
            ref_n += 1;
            rc = [rc[0] + x, rc[1] + y];
        }
        if m && r {
            both += 1;
        }
    }
    let union = model_n + ref_n - both;
    let iou = if union == 0 { 0.0 } else { both as f64 / union as f64 };
    // Grid cell to picture pixel, and on to the plane and the world.
    let px_of = |gx: f64, gy: f64| [pr.x0 as f64 + gx * pr.step as f64, pr.y0 as f64 + gy * pr.step as f64];
    let world_of_px = |p: [f64; 2]| {
        let [u, vv] = v.map.uv(p[0], p[1]);
        ref_views::world_of(v, u, vv)
    };
    let centroid_shift = if model_n > 0 && ref_n > 0 {
        let a = world_of_px(px_of(mc[0] / model_n as f64, mc[1] / model_n as f64));
        let b = world_of_px(px_of(rc[0] / ref_n as f64, rc[1] / ref_n as f64));
        let d = a - b;
        Some([round3(d.x), round3(d.y), round3(d.z)])
    } else {
        None
    };
    // Outline offsets by distance: each outline pixel of the model outside the reference is as
    // far out as the nearest pixel of the reference's outline (positive), and each outline pixel
    // of the reference outside the model as far in as the nearest of the model's (negative).
    let model_edge = outline_of(&pr.model, w, h);
    let ref_edge = outline_of(&pr.reference, w, h);
    let to_ref = nearest(&ref_edge, w, h);
    let to_model = nearest(&model_edge, w, h);
    // (offset in cells, the outer point, the inner point it is measured from)
    let mut found: Vec<(f64, [usize; 2], [usize; 2])> = Vec::new();
    for i in 0..w * h {
        let here = [i % w, i / w];
        if model_edge.get(i).copied().unwrap_or(false) && !pr.reference.get(i).copied().unwrap_or(false) {
            if let Some(&(d2, at)) = to_ref.get(i).filter(|n| n.0 < BIG) {
                found.push((d2.sqrt(), here, at));
            }
        } else if ref_edge.get(i).copied().unwrap_or(false)
            && !pr.model.get(i).copied().unwrap_or(false)
            && let Some(&(d2, at)) = to_model.get(i).filter(|n| n.0 < BIG)
        {
            found.push((-d2.sqrt(), here, at));
        }
    }
    found.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    // The largest, each away from those already taken, so one bump is one entry.
    let apart = (w.max(h) as f64 * 0.05).max(3.0);
    let mut picked: Vec<(f64, [usize; 2], [usize; 2])> = Vec::new();
    for f in &found {
        if picked.len() >= OFFSETS {
            break;
        }
        if picked.iter().any(|p| (p.1[0] as f64 - f.1[0] as f64).abs() + (p.1[1] as f64 - f.1[1] as f64).abs() < apart) {
            continue;
        }
        picked.push(*f);
    }
    // A picture direction (x right, y down) in the world: x along the view's right (against it
    // when mirrored), y against its up.
    let sx = if v.map.mirror { -1.0 } else { 1.0 };
    let offsets: Vec<OutlineOffset> = picked
        .iter()
        .map(|(cells, outer, inner)| {
            let p = px_of(outer[0] as f64 + 0.5, outer[1] as f64 + 0.5);
            let wp = world_of_px(p);
            // From the inner outline out to the outer one.
            let (dx, dy) = (outer[0] as f64 - inner[0] as f64, outer[1] as f64 - inner[1] as f64);
            let len = (dx * dx + dy * dy).sqrt().max(1e-12);
            let o = v.right * (sx * dx / len) - v.up * (dy / len);
            let side = if dx.abs() >= dy.abs() {
                if dx < 0.0 { "left" } else { "right" }
            } else if dy < 0.0 {
                "top"
            } else {
                "bottom"
            };
            OutlineOffset {
                side: side.to_string(),
                offset_mm: round3(cells * mmpp),
                at_px: [round3(p[0]), round3(p[1])],
                at_world: [round3(wp.x), round3(wp.y), round3(wp.z)],
                outward: [clean(o.x), clean(o.y), clean(o.z)],
            }
        })
        .collect();
    let written = match overlay {
        Some(path) => {
            write_overlay(&path, &pr)?;
            Some(path)
        }
        None => None,
    };
    let px_area = mmpp * mmpp;
    Ok(ViewComparison {
        view: v.label.clone(),
        source: v.source.clone(),
        iou: round4(iou),
        model_area_mm2: round3(model_n as f64 * px_area),
        reference_area_mm2: round3(ref_n as f64 * px_area),
        area_difference_mm2: round3((model_n as f64 - ref_n as f64) * px_area),
        model_only_mm2: round3((model_n - both) as f64 * px_area),
        reference_only_mm2: round3((ref_n - both) as f64 * px_area),
        area_difference_px: model_n as i64 - ref_n as i64,
        mm_per_px: round4(mmpp),
        max_offset_mm: offsets.first().map_or(0.0, |o| o.offset_mm),
        offsets,
        centroid_shift_mm: centroid_shift,
        bodies: pr.bodies,
        mask: v.mask.polarity.to_string(),
        overlay: written,
    })
}

/// "Far": the squared distance of a pixel with no outline to measure to.
const BIG: f64 = 1e30;

/// The outline of a mask: its pixels with a 4-neighbour outside it (or at the grid's edge).
fn outline_of(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let on = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && mask.get(y as usize * w + x as usize).copied().unwrap_or(false);
    (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            on(x, y) && (!on(x - 1, y) || !on(x + 1, y) || !on(x, y - 1) || !on(x, y + 1))
        })
        .collect()
}

/// For every pixel, the squared distance (in pixels, centre to centre) to the nearest pixel of
/// `sites`, and that pixel: an exact distance transform, columns then rows (Felzenszwalb and
/// Huttenlocher's lower envelope of parabolas).
fn nearest(sites: &[bool], w: usize, h: usize) -> Vec<(f64, [usize; 2])> {
    // Down each column: the nearest site in the column.
    let mut col: Vec<(f64, usize)> = vec![(BIG, 0); w * h];
    let mut f = vec![BIG; h];
    for x in 0..w {
        for (y, fy) in f.iter_mut().enumerate() {
            *fy = if sites.get(y * w + x).copied().unwrap_or(false) { 0.0 } else { BIG };
        }
        for (y, d) in envelope(&f).into_iter().enumerate() {
            if let Some(c) = col.get_mut(y * w + x) {
                *c = d;
            }
        }
    }
    // Along each row, over the columns' distances.
    let mut out = vec![(BIG, [0usize, 0usize]); w * h];
    let mut g = vec![BIG; w];
    for y in 0..h {
        for (x, gx) in g.iter_mut().enumerate() {
            *gx = col.get(y * w + x).map_or(BIG, |c| c.0);
        }
        for (x, (d2, sx)) in envelope(&g).into_iter().enumerate() {
            let sy = col.get(y * w + sx).map_or(0, |c| c.1);
            if let Some(o) = out.get_mut(y * w + x) {
                *o = (d2, [sx, sy]);
            }
        }
    }
    out
}

/// The 1D squared distance transform of `f` (BIG where there is no site): for each position the
/// least `(q - p)^2 + f[p]` and the `p` that gives it.
fn envelope(f: &[f64]) -> Vec<(f64, usize)> {
    let n = f.len();
    let sites: Vec<usize> = (0..n).filter(|&q| f.get(q).is_some_and(|v| *v < BIG)).collect();
    let Some(&first) = sites.first() else { return vec![(BIG, 0); n] };
    let at = |q: usize| f.get(q).copied().unwrap_or(BIG);
    let cross = |p: usize, q: usize| ((at(q) + (q * q) as f64) - (at(p) + (p * p) as f64)) / (2.0 * q as f64 - 2.0 * p as f64);
    let mut v: Vec<usize> = vec![first];
    let mut z: Vec<f64> = vec![f64::NEG_INFINITY, f64::INFINITY];
    for &q in sites.iter().skip(1) {
        let mut s = v.last().map_or(f64::NEG_INFINITY, |&p| cross(p, q));
        while v.len() > 1 && z.get(v.len() - 1).is_some_and(|zk| s <= *zk) {
            v.pop();
            z.pop();
            s = v.last().map_or(f64::NEG_INFINITY, |&p| cross(p, q));
        }
        v.push(q);
        if let Some(last) = z.last_mut() {
            *last = s;
        }
        z.push(f64::INFINITY);
    }
    let mut out = Vec::with_capacity(n);
    let mut k = 0usize;
    for q in 0..n {
        while z.get(k + 1).is_some_and(|zk| *zk < q as f64) {
            k += 1;
        }
        let p = v.get(k).copied().unwrap_or(first);
        let d = q as f64 - p as f64;
        out.push((d * d + at(p), p));
    }
    out
}

/// The overlay: the reference in blue, the model in red, both in grey, on white.
fn write_overlay(path: &str, pr: &Paired) -> Result<()> {
    solidcraft_io::vfs::check(path).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
    let mut rgba = vec![255u8; pr.w * pr.h * 4];
    for i in 0..pr.w * pr.h {
        let c = match (pr.model.get(i).copied().unwrap_or(false), pr.reference.get(i).copied().unwrap_or(false)) {
            (true, true) => [150, 150, 160],
            (true, false) => [235, 60, 60],
            (false, true) => [70, 110, 230],
            (false, false) => continue,
        };
        if let Some(px) = rgba.get_mut(i * 4..i * 4 + 3) {
            px.copy_from_slice(&c);
        }
    }
    let png = solidcraft_viewport::png(pr.w, pr.h, rgba).ok_or_else(|| bad(CMD, "the overlay picture could not be made"))?;
    solidcraft_io::write_atomic(std::path::Path::new(path), &png, false).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))
}

fn round4(v: f64) -> f64 {
    if v.abs() < 1e12 { (v * 10_000.0).round() / 10_000.0 } else { v }
}

fn round3(v: f64) -> f64 {
    if v.abs() < 1e12 { (v * 1_000.0).round() / 1_000.0 } else { v }
}

fn clean(v: f64) -> f64 {
    if v.abs() < 1e-9 { 0.0 } else { round4(v) }
}
