//! Solid from Views: a solid from orthographic reference pictures (front, back, sides, top),
//! the silhouette intersection a reference sheet gives.
//!
//! Each view's part is traced with the tracer `canvas.to_sketch` uses into an ordinary sketch on
//! the view's plane at the view's scale and registration, extruded through the whole part both
//! ways, and the extrudes are intersected into one body. Everything lands in the timeline as
//! sketches and extrudes, grouped, so the traced outlines can be edited afterwards.

use serde_json::{Value, json};
use solidcore_record::{Plane, Vec2, Vec3};
use solidcraft_doc::PlaneRef;
use solidcraft_geom::prelude::*;
use solidcraft_io::Geom2;

use super::CommandSpec;
use super::canvas_sketch::{TracedPiece, trace_outlines};
use super::ref_views::{self, RefView};
use crate::params::{bad, finite};
use crate::schema::views::{FromViewsBody, FromViewsParams, FromViewsResult, FromViewsSketch};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "solid.from_views";
const CONTRACT: TypedContract<FromViewsParams> = TypedContract::new();
/// The tracing grid's longer side when the call gives none, and its range.
const DEFAULT_RESOLUTION: usize = 1024;
const MIN_RESOLUTION: usize = 64;
const MAX_RESOLUTION: usize = 2048;
/// Samples per tracing pixel along each axis: the ink a pixel holds is the share of them on the part.
const SUBSAMPLES: usize = 3;
/// A piece under this share of the largest piece's volume is a speck, removed with a note.
const SPECK: f64 = 0.005;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Solid from Views", crate::checked!("solid.from_views", run))
    .begins_edit()
    .at("SOLID", "CREATE")
    .icon("canvas")
    .contract(&CONTRACT)
    .output(output_schema_for::<FromViewsResult>)
    .params(concat!(
        "views: [{view: front|back|left|right|top|bottom|side (side = right: the part's front on the picture's left), ",
        "image: PNG or JPEG path (or canvas: id|name), mm_per_px | height_mm | width_mm (the part's size in that view), ",
        "origin_px?: [x, y] picture pixel at origin_world (default: the part's box centred across and standing on it; top and bottom centred), ",
        "origin_world?: [x, y, z] (default origin), mirror?: bool (the picture is turned over left to right), crop_px?: [x, y, w, h], ",
        "mask?: auto (brightness split, the default) | flood (backdrop grown from the border) | {at_px: [x, y], tolerance?} | {color: [r, g, b], tolerance?} (tolerance 0-100, default 20), pieces?: main|largest|all (default main: the largest piece and any at least 2% of it), keep_holes?: bool}]; ",
        "body_name: the new body; depth_mm?: total extrude depth (default: through the whole part); ",
        "symmetric_x?: bool (each front, back, top or bottom view keeps what either half shows; its +X half is traced and mirrored about x = 0 in the sketch); ",
        "tolerance_px?: tracing simplification in tracing pixels (default 1); resolution?: tracing grid's longer side in pixels (64-2048, default 1024); ",
        "curves?: smooth|lines (lines only: plainer faces where smooth outlines are hard to intersect) ",
        "→ body, one sketch and extrude per view (grouped in the timeline), its box in mm"
    ))];

/// One view's traced outline on its plane, ready to become a sketch.
struct Traced {
    geom: Vec<Geom2>,
    outlines: usize,
    holes: usize,
    /// The largest coordinate on the plane, in mm: how far the part reaches from the origin.
    reach: f64,
    /// The tracing grid's pixel, in mm.
    step: f64,
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    if s.active_sketch.is_some() {
        return Err(bad(CMD, "finish the sketch being edited first"));
    }
    let body = p
        .get("body_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 256)
        .ok_or_else(|| bad(CMD, "`body_name` is required: the name of the new body"))?
        .to_string();
    if s.world_state()?.bodies.iter().any(|b| b.name == body) {
        return Err(bad(CMD, format!("a body named `{body}` already exists: pick another `body_name`")));
    }
    let symmetric = flag(p, "symmetric_x")?;
    let tolerance = match p.get("tolerance_px") {
        None | Some(Value::Null) => 1.0,
        Some(t) => t.as_f64().and_then(finite).filter(|t| (0.05..=50.0).contains(t)).ok_or_else(|| bad(CMD, "`tolerance_px` must be a number from 0.05 to 50"))?,
    };
    let resolution = match p.get("resolution") {
        None | Some(Value::Null) => DEFAULT_RESOLUTION,
        Some(r) => r
            .as_u64()
            .filter(|r| (MIN_RESOLUTION as u64..=MAX_RESOLUTION as u64).contains(r))
            .ok_or_else(|| bad(CMD, format!("`resolution` must be a whole number from {MIN_RESOLUTION} to {MAX_RESOLUTION}")))? as usize,
    };
    let lines_only = match p.get("curves") {
        None | Some(Value::Null) => false,
        Some(Value::String(c)) if c == "smooth" => false,
        Some(Value::String(c)) if c == "lines" => true,
        Some(_) => return Err(bad(CMD, "`curves` must be \"smooth\" or \"lines\"")),
    };
    let depth = match p.get("depth_mm") {
        None | Some(Value::Null) => None,
        Some(d) => Some(d.as_f64().and_then(finite).filter(|d| *d > 0.0).ok_or_else(|| bad(CMD, "`depth_mm` must be a positive number"))?),
    };
    let views = ref_views::read_views(CMD, s, p)?;
    if symmetric && !views.iter().any(|v| ref_views::spans_x(v.view)) {
        return Err(bad(CMD, "`symmetric_x` needs a front, back, top or bottom view: a side view alone has no halves to mirror"));
    }

    // `symmetric_x` mirrors about the views' registered centre line, x = origin_world's x, which
    // every view that runs along X must share.
    let axis_x = if symmetric {
        let xs: Vec<f64> = views.iter().filter(|v| ref_views::spans_x(v.view)).map(|v| v.origin_world.x).collect();
        let first = xs.first().copied().unwrap_or(0.0);
        if xs.iter().any(|x| (x - first).abs() > 1e-6) {
            return Err(bad(CMD, "with `symmetric_x`, the front, back, top and bottom views must share origin_world's x: the centre line they are mirrored about"));
        }
        first
    } else {
        0.0
    };
    // Every view is traced before anything is added, so a view that fails changes nothing.
    let traced: Vec<Traced> = views
        .iter()
        .enumerate()
        .map(|(i, v)| {
            trace_view(v, symmetric.then_some(axis_x), resolution, tolerance, lines_only).map_err(|e| match e {
                crate::EngineError::BadParams { msg, .. } => bad(CMD, format!("view {} ({}): {msg}", i + 1, v.label)),
                other => other,
            })
        })
        .collect::<Result<_>>()?;
    // Each sketch plane runs through its view's origin_world. Through the whole part: every
    // view's reach bounds every other view's depth, measured from the plane.
    let planes: Vec<f64> = views.iter().map(|v| v.camera.frame_coords(v.origin_world).z).collect();
    let reach = traced.iter().map(|t| t.reach).fold(0.0, f64::max);
    let offset = planes.iter().fold(0.0f64, |m, w| m.max(w.abs()));
    let depth = depth.unwrap_or(2.2 * (reach + offset) + 2.0);
    let before: std::collections::HashSet<String> = s.world_state()?.bodies.iter().map(|b| b.name.clone()).collect();
    let pieces_now = |s: &Session| -> Result<Vec<String>> { Ok(s.world_state()?.bodies.iter().filter(|b| !before.contains(&b.name)).map(|b| b.name.clone()).collect()) };

    let mut features: Vec<Value> = Vec::new();
    let mut sketches = Vec::new();
    for (i, (v, t)) in views.iter().zip(&traced).enumerate() {
        let name = s.doc.free_sketch_name(&format!("{body} {} view", v.label));
        let back = v.camera.basis().2;
        let plane = Plane::new(back * planes.get(i).copied().unwrap_or(0.0), v.right, v.up).ok_or_else(|| bad(CMD, "the view's plane is degenerate"))?;
        let made = super::sketch::create_sketch_with_plane(s, &json!({ "name": name }), PlaneRef::Custom { plane }, None)?;
        let id = made.get("sketch").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "could not start a sketch on the view's plane"))?;
        let tol = (t.step * 0.01).max(1e-6);
        let geom = t.geom.clone();
        let added = super::sketch::edit_solve(s, &json!({}), CMD, false, |sk, _| {
            let (cs, _) = super::sketch_import::add_geometry(sk, &geom, &|q| q, 1.0, tol)?;
            Ok(cs.len())
        });
        let finish = super::find_command("sketch.finish").ok_or_else(|| bad(CMD, "sketch.finish is missing"))?.run;
        let curves = match added {
            Ok((n, _)) => n,
            Err(e) => {
                let _ = finish(s, &json!({}));
                return Err(e);
            }
        };
        finish(s, &json!({}))?;
        features.push(json!(name));
        let extrude_name = free_name(s, &format!("{body} {} extrude", v.label));
        let mut params = json!({"sketch": id, "distance": depth, "direction": "symmetric", "name": extrude_name});
        if i == 0 {
            params["operation"] = json!("new_body");
            params["body_name"] = json!(body);
        } else {
            // Every piece the views have made so far is cut down by this view.
            let pieces = pieces_now(s)?;
            if pieces.is_empty() {
                return Err(bad(CMD, "the views share no volume: their silhouettes do not overlap where they are placed"));
            }
            params["operation"] = json!("intersect");
            params["targets"] = json!(pieces);
        }
        let extrude = super::find_command("solid.extrude").ok_or_else(|| bad(CMD, "solid.extrude is missing"))?.run;
        extrude(s, &params).map_err(|e| bad(CMD, format!("the {} view's extrude failed: {e}", v.label)))?;
        features.push(json!(extrude_name));
        let [[u0, v0], [u1, v1]] = ref_views::part_box(v);
        sketches.push(FromViewsSketch {
            view: v.label.clone(),
            sketch: id,
            name,
            source: v.source.clone(),
            curves,
            outlines: t.outlines,
            holes: t.holes,
            mm_per_px: round4(v.map.mm_per_px),
            origin_px: [round4(v.map.ox), round4(v.map.oy)],
            box_mm: [[round4(u0), round4(v0)], [round4(u1), round4(v1)]],
            mask: v.mask.polarity.to_string(),
        });
    }
    // Every piece the views leave is listed; specks (under 0.5% of the largest piece's volume)
    // are removed in the timeline and named in the note.
    let mut made: Vec<(String, f64)> = Vec::new();
    for name in pieces_now(s)? {
        let volume = volume_of(s, &name)?;
        made.push((name, volume));
    }
    let largest = made.iter().map(|m| m.1).fold(0.0, f64::max);
    if made.is_empty() || largest <= 0.0 {
        return Err(bad(CMD, "the views share no volume: their silhouettes do not overlap where they are placed"));
    }
    let (kept, specks): (Vec<_>, Vec<_>) = made.into_iter().partition(|m| m.1 >= largest * SPECK);
    let mut note = None;
    if !specks.is_empty() {
        let remove_name = free_name(s, &format!("{body} specks"));
        let remove = super::find_command("solid.remove").ok_or_else(|| bad(CMD, "solid.remove is missing"))?.run;
        let names: Vec<&str> = specks.iter().map(|m| m.0.as_str()).collect();
        remove(s, &json!({"bodies": names, "name": remove_name}))?;
        features.push(json!(remove_name));
        note = Some(format!(
            "removed {} speck{} under 0.5% of the largest piece's volume: {}",
            specks.len(),
            if specks.len() == 1 { "" } else { "s" },
            specks.iter().map(|m| format!("{} ({:.3} mm³)", m.0, m.1)).collect::<Vec<_>>().join(", ")
        ));
    }
    if kept.len() > 1 {
        let more = format!("the views leave {} separate bodies, all listed in `bodies`", kept.len());
        note = Some(note.map_or(more.clone(), |n| format!("{n}; {more}")));
    }
    let group_name = free_group_name(s, &format!("{body} from views"));
    let group = super::find_command("timeline.group").ok_or_else(|| bad(CMD, "timeline.group is missing"))?.run;
    let grouped = group(s, &json!({"name": group_name, "features": features}))?;

    let state = s.world_state()?;
    let mut bodies = Vec::new();
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let mut sorted = kept;
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (name, volume) in &sorted {
        let Some(made) = state.bodies.iter().find(|b| b.name == *name) else { continue };
        let b = made.body.exact_bounds().map_err(|e| crate::EngineError::Other(format!("the body's bounds: {e}")))?;
        let (bl, bh) = ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]);
        for k in 0..3 {
            lo[k] = lo[k].min(bl[k]);
            hi[k] = hi[k].max(bh[k]);
        }
        bodies.push(FromViewsBody { name: name.clone(), volume_mm3: round4(*volume), box_mm: [bl.map(round4), bh.map(round4)] });
    }
    let main = sorted.first().map_or_else(|| body.clone(), |m| m.0.clone());
    let reply = FromViewsResult {
        body: main,
        bodies,
        note,
        group: grouped.get("group").and_then(Value::as_u64),
        sketches,
        depth_mm: round4(depth),
        symmetric_x: symmetric,
        box_mm: [lo.map(round4), hi.map(round4)],
        param_warnings: Vec::new(),
    };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

/// A piece's volume in mm³, as `inspect.center_of_mass` measures it.
fn volume_of(s: &mut Session, name: &str) -> Result<f64> {
    let measure = super::find_command("inspect.center_of_mass").ok_or_else(|| bad(CMD, "inspect.center_of_mass is missing"))?.run;
    let r = measure(s, &json!({"bodies": [name]}))?;
    Ok(r.get("volume").and_then(Value::as_f64).unwrap_or(0.0))
}

fn flag(p: &Value, key: &str) -> Result<bool> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(bad(CMD, format!("`{key}` must be true or false"))),
    }
}

/// `base`, or `base 2`, `base 3`, ...: the first feature name not taken.
fn free_name(s: &Session, base: &str) -> String {
    if s.doc.find_feature(base).is_none() {
        return base.to_string();
    }
    (2..10_000).map(|n| format!("{base} {n}")).find(|n| s.doc.find_feature(n).is_none()).unwrap_or_else(|| base.to_string())
}

/// `base`, or the first `base n` no timeline group has.
fn free_group_name(s: &Session, base: &str) -> String {
    let taken = |n: &str| s.doc.timeline_groups.iter().any(|g| g.name == n);
    if !taken(base) {
        return base.to_string();
    }
    (2..10_000).map(|n| format!("{base} {n}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

/// Trace one view's part into outlines on its plane (u along the view's right, v along its up,
/// in mm). The part is sampled onto a grid aligned to the plane's origin, at most `resolution`
/// pixels on its longer side and never finer than the picture's own pixels. With `axis_x` (the
/// centre line's world x), a view that runs along X keeps what either half shows, only its +X
/// half is traced, its points on the centre line are put exactly on it, and the sketch gets the
/// half's mirror image too.
fn trace_view(v: &RefView, axis_x: Option<f64>, resolution: usize, tolerance: f64, lines_only: bool) -> Result<Traced> {
    let [[mut u_lo, v_lo], [mut u_hi, v_hi]] = ref_views::part_box(v);
    let halve = axis_x.is_some() && ref_views::spans_x(v.view);
    // The centre line on the plane (world x = axis_x); u is measured from it below.
    let ua = match axis_x {
        Some(x) if halve => v.camera.frame_coords(Vec3::new(x, 0.0, 0.0)).x,
        _ => 0.0,
    };
    u_lo -= ua;
    u_hi -= ua;
    if halve {
        let (centre, width) = ((u_lo + u_hi) / 2.0, u_hi - u_lo);
        if centre.abs() > 0.1 * width {
            return Err(bad(
                CMD,
                format!(
                    "with `symmetric_x` the part must be centred on its centre line (x = {:.3} mm), but its middle is {:.3} mm off it: set `origin_px` on the part's centre line, or leave `symmetric_x` off",
                    axis_x.unwrap_or(0.0),
                    centre.abs()
                ),
            ));
        }
        u_hi = u_lo.abs().max(u_hi.abs());
        u_lo = -u_hi;
    }
    let span = (u_hi - u_lo).max(v_hi - v_lo);
    let step = (span / resolution as f64).max(v.map.mm_per_px);
    if !(step.is_finite() && step > 0.0) {
        return Err(bad(CMD, "the part's size on the plane is not finite"));
    }
    // Grid columns gx0..gx0 + w and rows from the top at gy_top, in steps from the plane's origin,
    // with two empty pixels round the part.
    let gx0 = (u_lo / step).floor() as i64 - 2;
    let gx1 = (u_hi / step).ceil() as i64 + 2;
    let gy_top = (v_hi / step).ceil() as i64 + 2;
    let gy_bottom = (v_lo / step).floor() as i64 - 2;
    let (w, h) = ((gx1 - gx0).max(1) as usize, (gy_top - gy_bottom).max(1) as usize);
    if w.checked_mul(h).is_none_or(|n| n > (MAX_RESOLUTION + 8) * (MAX_RESOLUTION + 8)) {
        return Err(bad(CMD, "the tracing grid is too large"));
    }
    let k = SUBSAMPLES as f64;
    let mut ink = vec![0.0f64; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut hits = 0usize;
            for j in 0..SUBSAMPLES {
                for i in 0..SUBSAMPLES {
                    let u = ua + (gx0 as f64 + x as f64 + (i as f64 + 0.5) / k) * step;
                    let vv = (gy_top as f64 - y as f64 - (j as f64 + 0.5) / k) * step;
                    let [px, py] = v.map.px(u, vv);
                    if px.is_finite() && py.is_finite() && v.mask.at(px.floor() as i64, py.floor() as i64) {
                        hits += 1;
                    }
                }
            }
            if let Some(cell) = ink.get_mut(y * w + x) {
                *cell = hits as f64 / (k * k);
            }
        }
    }
    if halve {
        // The grid is symmetric about u = 0 (gx0 = -gx1): column x mirrors to w - 1 - x.
        for y in 0..h {
            for x in 0..w / 2 {
                let (a, b) = (y * w + x, y * w + (w - 1 - x));
                let both = ink.get(a).copied().unwrap_or(0.0).max(ink.get(b).copied().unwrap_or(0.0));
                // Only the +X half is traced: the columns left of the centre line are empty.
                if let Some(c) = ink.get_mut(a) {
                    *c = 0.0;
                }
                if let Some(c) = ink.get_mut(b) {
                    *c = both;
                }
            }
        }
    }
    let loops = trace_outlines(&ink, w, h, 0.5, tolerance, lines_only);
    if loops.is_empty() {
        return Err(bad(CMD, "no outline found: the part is too small at this scale (raise `resolution` or check the mask)"));
    }
    // Grid pixel coordinates to the plane; on the centre line when within a pixel and a half.
    let snap = 1.5 * step;
    let to_plane = |q: Vec2| -> Vec2 {
        let u = gx0 as f64 * step + q.x * step;
        let u = if halve && u.abs() < snap { 0.0 } else { u };
        Vec2::new(ua + u, gy_top as f64 * step - q.y * step)
    };
    let on_axis = |q: Vec2| halve && q.x == ua;
    let mut geom = Vec::new();
    let mut reach = 0.0f64;
    let (mut outlines, mut holes) = (0usize, 0usize);
    for l in &loops {
        let mut cur = to_plane(l.start);
        let mut pieces = Vec::new();
        for piece in &l.pieces {
            match *piece {
                TracedPiece::Line(b) => {
                    let b = to_plane(b);
                    if b != cur {
                        pieces.push(Geom2::Line(cur, b));
                    }
                    cur = b;
                }
                TracedPiece::Cubic(c1, c2, b) => {
                    let b = to_plane(b);
                    let (mut c1, mut c2) = (to_plane(c1), to_plane(c2));
                    // A piece running along the centre line stays on it.
                    if on_axis(cur) && on_axis(b) {
                        c1.x = ua;
                        c2.x = ua;
                    }
                    if b != cur {
                        pieces.push(Geom2::Spline { pts: vec![cur, c1, c2, b], control: true, degree: 3 });
                    }
                    cur = b;
                }
            }
            reach = reach.max(cur.x.abs()).max(cur.y.abs());
        }
        // Each outline counts once, or twice when it is mirrored without meeting the centre line.
        let mut copies = 1;
        if halve {
            // The half's outline, less its pieces along the centre line, and its mirror image:
            // the two meet on the centre line, so the sketch is exactly symmetric and the solid
            // needs no mirror boolean.
            let along = |g: &Geom2| match g {
                Geom2::Line(a, b) => a.x == ua && b.x == ua,
                Geom2::Spline { pts, .. } => pts.iter().all(|q| q.x == ua),
                _ => false,
            };
            let touches = pieces.iter().any(|g| match g {
                Geom2::Line(a, b) => a.x == ua || b.x == ua,
                Geom2::Spline { pts, .. } => pts.first().is_some_and(|q| q.x == ua) || pts.last().is_some_and(|q| q.x == ua),
                _ => false,
            });
            let kept: Vec<Geom2> = pieces.into_iter().filter(|g| !along(g)).collect();
            let flip = |q: &Vec2| Vec2::new(2.0 * ua - q.x, q.y);
            let mirrored: Vec<Geom2> = kept
                .iter()
                .filter_map(|g| match g {
                    Geom2::Line(a, b) => Some(Geom2::Line(flip(a), flip(b))),
                    Geom2::Spline { pts, control, degree } => Some(Geom2::Spline { pts: pts.iter().map(flip).collect(), control: *control, degree: *degree }),
                    _ => None,
                })
                .collect();
            if !touches {
                copies = 2;
            }
            pieces = kept;
            pieces.extend(mirrored);
        }
        geom.extend(pieces);
        if l.depth % 2 == 1 {
            holes += copies;
        } else {
            outlines += copies;
        }
    }
    if geom.is_empty() {
        return Err(bad(CMD, "no outline found in the view"));
    }
    Ok(Traced { geom, outlines, holes, reach, step })
}

fn round4(v: f64) -> f64 {
    if v.abs() < 1e12 { (v * 10_000.0).round() / 10_000.0 } else { v }
}
