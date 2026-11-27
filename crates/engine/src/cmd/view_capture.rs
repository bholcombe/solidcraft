//! Capture View: a parallel picture of the model at a known scale, written as a PNG without a
//! window, so a pixel maps exactly to model millimetres.
//!
//! The picture's top-left corner is at `origin_world`; going right one pixel moves `mm_per_px`
//! along `right`, going down one pixel moves `mm_per_px` against `up`. Its pixels line up with
//! the reference views `solid.from_views` and `inspect.compare_views` read: a captured picture
//! given back as a view with `origin_px: [0, 0]` and the same `origin_world` and `mm_per_px`
//! lands where it was taken.

use std::sync::Arc;

use serde_json::Value;
use solidcore_record::Vec3;
use solidcraft_geom::prelude::*;
use solidcraft_viewport::{Camera, Rgb, Scene, SceneLine, SceneMesh, StandardView};

use super::CommandSpec;
use super::silhouette::{self, Framing, Grid};
use crate::params::{bad, finite};
use crate::schema::views::{ViewCaptureParams, ViewCaptureResult};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "view.capture";
const CONTRACT: TypedContract<ViewCaptureParams> = TypedContract::new();
/// The picture's width when the call gives neither a scale nor a width.
const DEFAULT_WIDTH: usize = 1024;
/// The empty border round the model when the frame is fitted to it, in pixels.
const DEFAULT_MARGIN: usize = 16;
/// The largest side of a picture.
const MAX_SIDE: usize = 8192;
/// The most pixels of a shaded or edge picture (the rasterizer draws it at twice the size).
const MAX_SHADED_PIXELS: usize = 8 * 1024 * 1024;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Capture View", crate::checked!("view.capture", run))
    .noundo()
    .at("SOLID", "INSPECT")
    .icon("camera")
    .contract(&CONTRACT)
    .output(output_schema_for::<ViewCaptureResult>)
    .params(concat!(
        "path: the .png file to write; view?: front|back|left|right|top|bottom|iso or {dir: [x,y,z], up: [x,y,z]} (default front; ",
        "front looks along +Y with Z up); ortho?: true (only parallel pictures have one scale); ",
        "mm_per_px? | width_px? (default 1024 wide, fitted to the model with margin_px?, default 16); height_px?: with width_px, fit inside both; ",
        "origin_world?: [x,y,z] the picture's top-left corner (with mm_per_px, width_px and height_px: a fixed frame, wherever the model is); ",
        "bodies?: [names] (default visible bodies); style?: shaded|silhouette|edges (default shaded; silhouette is black on white with no anti-aliasing) ",
        "→ path, width, height, mm_per_px, origin_world (top-left corner), right and up (world directions of +x and of going up a row), ",
        "box_mm (the model's box on the view plane); world point of pixel (x, y) = origin_world + right * x * mm_per_px - up * y * mm_per_px"
    ))];

/// How the picture is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Shaded,
    Silhouette,
    Edges,
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let path = match p.get("path") {
        Some(Value::String(path)) if path.len() <= 4096 && std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) => path.clone(),
        _ => return Err(bad(CMD, "`path` is required: the .png file to write")),
    };
    solidcraft_io::vfs::check(&path).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
    match p.get("ortho") {
        None | Some(Value::Null) | Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) => return Err(bad(CMD, "only a parallel (ortho) picture has one scale, so `ortho` must be true")),
        Some(_) => return Err(bad(CMD, "`ortho` must be true")),
    }
    let style = match p.get("style") {
        None | Some(Value::Null) => Style::Shaded,
        Some(Value::String(v)) if v == "shaded" => Style::Shaded,
        Some(Value::String(v)) if v == "silhouette" => Style::Silhouette,
        Some(Value::String(v)) if v == "edges" => Style::Edges,
        Some(_) => return Err(bad(CMD, "`style` must be \"shaded\", \"silhouette\" or \"edges\"")),
    };
    let camera = view_param(p.get("view"))?;
    let wanted = silhouette::body_names_for(p, CMD)?;
    let grid = frame(s, p, &camera, wanted.as_deref())?;
    if style != Style::Silhouette && grid.width * grid.height > MAX_SHADED_PIXELS {
        return Err(bad(CMD, "a shaded or edge picture holds at most 8 megapixels: give a larger `mm_per_px` or use style silhouette"));
    }
    let sil = silhouette::outline(s, CMD, &camera, wanted.as_deref(), Framing::Grid(grid))?;
    let (right, up, back) = camera.basis();
    let rgba = match style {
        Style::Silhouette => {
            let mut rgba = vec![255u8; grid.width * grid.height * 4];
            for (y, row) in sil.mask.iter().enumerate() {
                for (x, &on) in row.iter().enumerate() {
                    if on && let Some(px) = rgba.get_mut((y * grid.width + x) * 4..(y * grid.width + x) * 4 + 3) {
                        px.fill(0);
                    }
                }
            }
            rgba
        }
        Style::Shaded | Style::Edges => shaded(s, &camera, &grid, wanted.as_deref(), style, &sil.mask)?,
    };
    let png = solidcraft_viewport::png(grid.width, grid.height, rgba).ok_or_else(|| bad(CMD, "the picture could not be encoded"))?;
    // Checked again just before writing, as an export does.
    solidcraft_io::vfs::check(&path).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
    solidcraft_io::write_atomic(std::path::Path::new(&path), &png, false).map_err(|e| crate::EngineError::Other(format!("{path}: {e}")))?;
    let origin = right * grid.u0 + up * grid.v0;
    let [[bu0, bv0], [bu1, bv1]] = sil.model_box;
    let reply = ViewCaptureResult {
        path,
        width: grid.width,
        height: grid.height,
        mm_per_px: grid.mm_per_px,
        origin_world: [clean(origin.x), clean(origin.y), clean(origin.z)],
        right: [clean(right.x), clean(right.y), clean(right.z)],
        up: [clean(up.x), clean(up.y), clean(up.z)],
        toward_viewer: [clean(back.x), clean(back.y), clean(back.z)],
        origin_uv: [clean(grid.u0), clean(grid.v0)],
        box_mm: [[round4(bu0), round4(bv0)], [round4(bu1), round4(bv1)]],
        bodies: sil.bodies,
        style: match style {
            Style::Shaded => "shaded",
            Style::Silhouette => "silhouette",
            Style::Edges => "edges",
        }
        .to_string(),
        param_warnings: Vec::new(),
    };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

/// `view`: a standard view's name, or `{dir, up}` (the direction the picture looks along and the
/// direction that is up in it). The camera is parallel and sits at the origin.
pub(crate) fn view_param(v: Option<&Value>) -> Result<Camera> {
    let camera = match v {
        None | Some(Value::Null) => standard(StandardView::Front),
        Some(Value::String(name)) => standard(StandardView::parse(name).ok_or_else(|| bad(CMD, format!("unknown standard view `{name}`")))?),
        Some(o @ Value::Object(_)) => {
            let dir = o.get("dir").and_then(crate::params::vec3).ok_or_else(|| bad(CMD, "`view.dir` must be a direction [x, y, z]"))?;
            let up = o.get("up").and_then(crate::params::vec3).ok_or_else(|| bad(CMD, "`view.up` must be a direction [x, y, z]"))?;
            Camera::looking_along(dir, up).ok_or_else(|| bad(CMD, "`view.dir` must be non-zero and `view.up` must not run along it"))?
        }
        Some(_) => return Err(bad(CMD, "`view` must be a standard view name or {dir, up}")),
    };
    Ok(camera)
}

fn standard(view: StandardView) -> Camera {
    let (yaw, pitch) = view.angles();
    Camera { target: Vec3::ZERO, yaw, pitch, distance: 200.0, fov: 0.0, ..Default::default() }
}

fn size(p: &Value, key: &str) -> Result<Option<usize>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(n) => n
            .as_u64()
            .filter(|n| (8..=MAX_SIDE as u64).contains(n))
            .map(|n| Some(n as usize))
            .ok_or_else(|| bad(CMD, format!("`{key}` must be a whole number from 8 to {MAX_SIDE}"))),
    }
}

/// The picture's grid: fixed when `origin_world`, `mm_per_px`, `width_px` and `height_px` are
/// all given, else fitted round the model's box on the view plane with `margin_px` to spare, at
/// `mm_per_px` or to `width_px` (and `height_px`).
fn frame(s: &Session, p: &Value, camera: &Camera, wanted: Option<&[String]>) -> Result<Grid> {
    let mm_per_px = match p.get("mm_per_px") {
        None | Some(Value::Null) => None,
        Some(n) => Some(n.as_f64().and_then(finite).filter(|n| *n > 1e-6).ok_or_else(|| bad(CMD, "`mm_per_px` must be a positive number"))?),
    };
    let (width, height) = (size(p, "width_px")?, size(p, "height_px")?);
    let margin = match p.get("margin_px") {
        None | Some(Value::Null) => DEFAULT_MARGIN,
        Some(n) => n.as_u64().filter(|n| *n <= 1024).ok_or_else(|| bad(CMD, "`margin_px` must be a whole number from 0 to 1024"))? as usize,
    };
    if let Some(o) = p.get("origin_world").filter(|o| !o.is_null()) {
        let origin = crate::params::vec3(o).ok_or_else(|| bad(CMD, "`origin_world` must be a point [x, y, z] in mm"))?;
        let (Some(mm_per_px), Some(width), Some(height)) = (mm_per_px, width, height) else {
            return Err(bad(CMD, "a fixed frame takes `origin_world` with `mm_per_px`, `width_px` and `height_px`"));
        };
        let at = camera.frame_coords(origin);
        return Ok(Grid { u0: at.x, v0: at.y, mm_per_px, width, height });
    }
    // The model's box on the view plane, from the display mesh's vertices (a quick outline).
    let fit = silhouette::outline(s, CMD, camera, wanted, Framing::Rows(16))?;
    let [[u_lo, v_lo], [u_hi, v_hi]] = fit.model_box;
    let (u_span, v_span) = ((u_hi - u_lo).max(0.0), (v_hi - v_lo).max(0.0));
    let room = |n: usize| n.saturating_sub(2 * margin).max(1) as f64;
    let mm_per_px = match (mm_per_px, width, height) {
        (Some(m), None, None) => m,
        (Some(_), _, _) => return Err(bad(CMD, "give `mm_per_px` or `width_px`, not both (or all of them with `origin_world`, for a fixed frame)")),
        (None, w, Some(h)) => (u_span / room(w.unwrap_or(MAX_SIDE))).max(v_span / room(h)),
        (None, w, None) => {
            let w = w.unwrap_or(DEFAULT_WIDTH);
            // A part seen edge-on has no width: its height sets the scale.
            if u_span > 1e-9 { u_span / room(w) } else { v_span / room(w) }
        }
    };
    if !(mm_per_px.is_finite() && mm_per_px > 1e-9) {
        return Err(bad(CMD, "nothing to frame: the model has no size in this view"));
    }
    let need = |span: f64| -> Result<usize> {
        let n = (span / mm_per_px - 1e-9).ceil().max(1.0) + 2.0 * margin as f64;
        if !n.is_finite() || n > MAX_SIDE as f64 {
            return Err(bad(CMD, format!("the picture would be over {MAX_SIDE} pixels on a side: give a larger `mm_per_px`")));
        }
        Ok(n as usize)
    };
    let w = width.map_or_else(|| need(u_span), Ok)?;
    let h = height.map_or_else(|| need(v_span), Ok)?;
    // The model centred in the picture.
    let (uc, vc) = ((u_lo + u_hi) / 2.0, (v_lo + v_hi) / 2.0);
    Ok(Grid { u0: uc - w as f64 * mm_per_px / 2.0, v0: vc + h as f64 * mm_per_px / 2.0, mm_per_px, width: w, height: h })
}

/// A shaded (or edge) picture of the grid through the rasterizer every headless picture uses: a
/// parallel camera whose view is exactly the grid, on a plain white backdrop. The edge style
/// draws the bodies white with their edges and the outline black.
fn shaded(s: &Session, camera: &Camera, grid: &Grid, wanted: Option<&[String]>, style: Style, mask: &[Vec<bool>]) -> Result<Vec<u8>> {
    let state = s.world_state()?;
    let palette = crate::view::Palette::DEFAULT;
    let white = Rgb(255, 255, 255);
    let mut scene = Scene { background: Some((white, white)), ..Default::default() };
    for body in state.bodies.iter().filter(|b| wanted.map_or_else(|| s.body_visible(&b.name), |names| names.contains(&b.name))) {
        let mesh = body.mesh();
        let to8 = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
        let color = match style {
            Style::Edges => white,
            _ => s.doc.body_color(body).map_or(palette.body, |[r, g, b]| Rgb(to8(r), to8(g), to8(b))),
        };
        let edge = if style == Style::Edges { Rgb(0, 0, 0) } else { palette.edge };
        for (i, e) in mesh.edges.iter().enumerate() {
            if mesh.shaded_edge_visible(i) {
                scene.lines.push(SceneLine { points: e.clone(), color: edge, alpha: 1.0, width: 1.2, on_top: false });
            }
        }
        scene.meshes.push(SceneMesh { closed: body.is_closed(), ..SceneMesh::solid(Arc::clone(&mesh), color) });
    }
    // The camera sees exactly the grid: half its height across, centred on its middle.
    let (uc, vc) = (grid.u0 + grid.width as f64 * grid.mm_per_px / 2.0, grid.v0 - grid.height as f64 * grid.mm_per_px / 2.0);
    let half_height = grid.height as f64 * grid.mm_per_px / 2.0;
    let mut cam = *camera;
    cam.fov = 0.0;
    // A parallel camera shows `0.4 * distance` above and below its target.
    cam.distance = half_height / 0.4;
    let (right, up, back) = camera.basis();
    let b = crate::view::bounds(s)?;
    // Across the view the target is the grid's middle; in depth, level with the model's centre.
    let depth = camera.frame_coords(b.center()).z;
    cam.target = right * uc + up * vc + back * depth;
    scene.radius = (b.diagonal() * 0.5).max(half_height).max(10.0) + b.center().dist(cam.target);
    let canvas = solidcraft_viewport::render(&scene, &cam, grid.width, grid.height);
    let mut rgba = canvas.rgba;
    // The picture's part is exactly the silhouette: edge lines and anti-aliasing that spill past
    // it are backdrop, so a capture fed back as a reference keeps the part's true size.
    for (y, row) in mask.iter().enumerate() {
        for (x, &on) in row.iter().enumerate() {
            let i = (y * grid.width + x) * 4;
            if !on && let Some(px) = rgba.get_mut(i..i + 3) {
                px.fill(255);
            }
        }
    }
    if style == Style::Edges {
        // The outline: part pixels with a backdrop pixel beside them.
        let (w, h) = (grid.width, grid.height);
        let on = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && mask.get(y as usize).and_then(|r| r.get(x as usize)).copied().unwrap_or(false);
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                if on(x, y) && (!on(x - 1, y) || !on(x + 1, y) || !on(x, y - 1) || !on(x, y + 1)) {
                    let i = (y as usize * w + x as usize) * 4;
                    if let Some(px) = rgba.get_mut(i..i + 3) {
                        px.fill(0);
                    }
                }
            }
        }
    }
    Ok(rgba)
}

fn round4(v: f64) -> f64 {
    if v.abs() < 1e12 { (v * 10_000.0).round() / 10_000.0 } else { v }
}

fn clean(v: f64) -> f64 {
    if v.abs() < 1e-12 { 0.0 } else { round9(v) }
}

fn round9(v: f64) -> f64 {
    if v.abs() < 1e6 { (v * 1e9).round() / 1e9 } else { v }
}
