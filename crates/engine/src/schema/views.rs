//! Contracts and result types for the reference-view commands: `view.capture`
//! (`cmd/view_capture.rs`), `solid.from_views` (`cmd/from_views.rs`), `inspect.compare_views`
//! (`cmd/compare_views.rs`) and `canvas.register` (`cmd/canvas_register.rs`).
//!
//! The handlers read their parameters from the raw JSON and give their own messages; these types
//! publish what they read. Whether a picture can be read, or a part found in it, stays the
//! handlers' to check.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::silhouette::BodyNames;

fn view_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "description": "A standard view (front, back, left, right, top, bottom or iso; front looks along +Y with Z up), or {dir: [x, y, z], up: [x, y, z]}: the direction the picture looks along and the direction that is up in it. Default: front.",
        "anyOf": [
            {"type": "string"},
            {"type": "object", "properties": {"dir": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}, "up": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}}, "required": ["dir", "up"]}
        ]
    })
}

/// Write a parallel picture of the model to a PNG at a known scale, with no window: a shaded
/// picture, a black silhouette on white, or the edges and outline. The reply says where every
/// pixel is in the model. Changes nothing in the design.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ViewCaptureParams {
    /// The .png file to write.
    pub path: String,
    /// The direction to look from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "view_schema")]
    pub view: Option<Value>,
    /// Must be true: only a parallel picture has one scale. Default: true.
    #[serde(default)]
    pub ortho: Option<bool>,
    /// The size of a pixel, in mm. Not with `width_px` (except for a fixed frame).
    #[serde(default)]
    pub mm_per_px: Option<f64>,
    /// The picture's width in pixels, 8 to 8192; the scale fits the model in it. Default: 1024
    /// when `mm_per_px` is not given.
    #[serde(default)]
    pub width_px: Option<u64>,
    /// The picture's height in pixels, 8 to 8192; with `width_px` the model fits inside both.
    #[serde(default)]
    pub height_px: Option<u64>,
    /// The empty border round the model when the frame is fitted to it, in pixels, 0 to 1024.
    /// Default: 16.
    #[serde(default)]
    pub margin_px: Option<u64>,
    /// The picture's top-left corner in the model, in mm. Given with `mm_per_px`, `width_px` and
    /// `height_px`, the frame is fixed there wherever the model is.
    #[serde(default)]
    pub origin_world: Option<[f64; 3]>,
    /// The world bodies to draw, by name; a named hidden body is included. Default: the visible
    /// bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "BodyNames")]
    pub bodies: Option<Value>,
    /// `shaded` (the bodies' colours with their edges), `silhouette` (black on white, no
    /// anti-aliasing) or `edges` (white bodies, black edges and outline). Default: shaded.
    #[serde(default)]
    pub style: Option<String>,
}

/// What `view.capture` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ViewCaptureResult {
    /// The PNG written.
    pub path: String,
    pub width: usize,
    pub height: usize,
    /// The size of a pixel, in mm.
    pub mm_per_px: f64,
    /// The world point at the picture's top-left corner, in mm. Pixel (x, y), counted from that
    /// corner with a pixel's centre at +0.5, is at `origin_world + right * x * mm_per_px - up *
    /// y * mm_per_px` (at the depth of the origin).
    pub origin_world: [f64; 3],
    /// The world direction of the picture's +x.
    pub right: [f64; 3],
    /// The world direction of the picture's up (rows going up).
    pub up: [f64; 3],
    /// The world direction from the model toward the viewer.
    pub toward_viewer: [f64; 3],
    /// The top-left corner on the view plane, in mm along `right` and `up`.
    pub origin_uv: [f64; 2],
    /// The model's box on the view plane, `[[u_min, v_min], [u_max, v_max]]` in mm, from its
    /// display mesh (within the mesh's chord tolerance of the exact shape).
    pub box_mm: [[f64; 2]; 2],
    /// How many bodies are drawn.
    pub bodies: usize,
    /// The style drawn.
    pub style: String,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

fn mask_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "description": "How the part is told from the rest of the picture: \"auto\" splits the picture by brightness at the Otsu threshold and takes the side the border is not on (the default); \"flood\" grows the backdrop in from the border through small colour steps, for a part close in brightness to its backdrop; {at_px: [x, y], tolerance?} takes the region joined to that pixel within the colour tolerance; {color: [r, g, b], tolerance?} takes every pixel within the tolerance of that colour. Tolerance: 0 to 100, default 20.",
        "anyOf": [
            {"enum": ["auto", "flood"]},
            {"type": "object", "properties": {"at_px": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}, "tolerance": {"type": "number", "minimum": 0, "maximum": 100}}, "required": ["at_px"]},
            {"type": "object", "properties": {"color": {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 255}, "minItems": 3, "maxItems": 3}, "tolerance": {"type": "number", "minimum": 0, "maximum": 100}}, "required": ["color"]}
        ]
    })
}

fn canvas_ref_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({"description": "A canvas of the design, by id or name, instead of `image`.", "anyOf": [{"type": "integer"}, {"type": "string"}]})
}

/// One reference view: an orthographic picture of the part, its scale and where it sits.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct RefViewParam {
    /// Which way the picture looks: front, back, left, right, top, bottom, or side (the same as
    /// right: the part's front on the picture's left). Front looks along +Y with Z up.
    pub view: String,
    /// The picture, a PNG or JPEG path. Not with `canvas`.
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "canvas_ref_schema")]
    pub canvas: Option<Value>,
    /// The size of a picture pixel, in mm. Give this, `height_mm` or `width_mm`.
    #[serde(default)]
    pub mm_per_px: Option<f64>,
    /// The part's height in this view, in mm: the scale follows from the part's height in pixels.
    #[serde(default)]
    pub height_mm: Option<f64>,
    /// The part's width in this view, in mm.
    #[serde(default)]
    pub width_mm: Option<f64>,
    /// The picture pixel at `origin_world`, from the picture's top-left corner. Default: the
    /// part's box centred across the view and standing on `origin_world` (top and bottom views:
    /// centred both ways).
    #[serde(default)]
    pub origin_px: Option<[f64; 2]>,
    /// The model point at `origin_px`, in mm. Default: the origin.
    #[serde(default)]
    pub origin_world: Option<[f64; 3]>,
    /// The picture is turned over left to right (a sheet that draws the view mirrored).
    /// Default: false.
    #[serde(default)]
    pub mirror: Option<bool>,
    /// Only this part of the picture, [x, y, w, h] in pixels: one view off a sheet.
    #[serde(default)]
    pub crop_px: Option<[f64; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "mask_schema")]
    pub mask: Option<Value>,
    /// `main` keeps the largest piece of the part and every piece at least 2% of its size
    /// (labels and specks go), `largest` the largest alone, `all` every piece. Thin dark seams
    /// are closed first, so they do not split the part. Default: main.
    #[serde(default)]
    pub pieces: Option<String>,
    /// Keep the part's holes; otherwise they are filled, as a silhouette has none. Default: false.
    #[serde(default)]
    pub keep_holes: Option<bool>,
}

/// Build a solid from orthographic reference pictures: each view's part is traced into a sketch
/// on its view plane at its scale, extruded through the whole part, and the extrudes are
/// intersected into one body. The sketches and extrudes stay in the timeline, grouped,
/// for editing.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FromViewsParams {
    /// The reference views, 1 to 12.
    pub views: Vec<RefViewParam>,
    /// The new body's name.
    pub body_name: String,
    /// The total depth of every extrude, centred on its view plane, in mm. Default: through the
    /// whole part as the views place it.
    #[serde(default)]
    pub depth_mm: Option<f64>,
    /// Make the part symmetric about the YZ plane: each front, back, top or bottom view keeps
    /// what either half shows, and its sketch is the +X half traced and mirrored about x = 0.
    /// Default: false.
    #[serde(default)]
    pub symmetric_x: Option<bool>,
    /// How far a traced outline may stray from the part's edge, in tracing pixels, 0.05 to 50.
    /// Default: 1.
    #[serde(default)]
    pub tolerance_px: Option<f64>,
    /// The tracing grid's longer side, in pixels, 64 to 2048 (never finer than the picture).
    /// Default: 1024.
    #[serde(default)]
    pub resolution: Option<u64>,
    /// `smooth` traces lines and Bézier splines; `lines` traces lines only, whose flat faces
    /// intersect more simply. Default: smooth.
    #[serde(default)]
    pub curves: Option<String>,
}

/// One view's sketch in `solid.from_views`'s reply.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FromViewsSketch {
    /// The view, as given.
    pub view: String,
    /// The sketch's feature id.
    pub sketch: u64,
    pub name: String,
    /// The picture's path, or the canvas.
    pub source: String,
    /// How many curves the sketch was given.
    pub curves: usize,
    /// How many outlines were traced, holes left out.
    pub outlines: usize,
    pub holes: usize,
    /// The view's scale, in mm per picture pixel.
    pub mm_per_px: f64,
    /// The picture pixel at the view's `origin_world`.
    pub origin_px: [f64; 2],
    /// The part's box on the view plane, `[[u_min, v_min], [u_max, v_max]]` in mm.
    pub box_mm: [[f64; 2]; 2],
    /// How the part was told from its backdrop: `bright` or `dark` (the side of the brightness
    /// split taken as the part), `flood`, `picked` or `color`.
    pub mask: String,
}

/// One body `solid.from_views` made.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FromViewsBody {
    pub name: String,
    pub volume_mm3: f64,
    /// Its exact box, `[[x, y, z] min, [x, y, z] max]` in mm.
    pub box_mm: [[f64; 3]; 2],
}

/// What `solid.from_views` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FromViewsResult {
    /// The new body: the largest one, when the views leave several.
    pub body: String,
    /// Every body the views leave, largest first. Pieces under 0.5% of the largest one's volume
    /// are removed in the timeline and named in `note`.
    pub bodies: Vec<FromViewsBody>,
    /// What else to know: specks removed, or the views leaving several bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The timeline group holding the sketches and features.
    pub group: Option<u64>,
    pub sketches: Vec<FromViewsSketch>,
    /// The depth each extrude was given, in mm.
    pub depth_mm: f64,
    pub symmetric_x: bool,
    /// The exact box round every body made, `[[x, y, z] min, [x, y, z] max]` in mm.
    pub box_mm: [[f64; 3]; 2],
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

/// Compare the model with its reference views at their own scale and registration: per view the
/// overlap (intersection over union), the areas, and where the outlines are furthest apart, in
/// mm, with the world point and direction. Changes nothing in the design.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CompareViewsParams {
    /// The reference views, 1 to 12, as `solid.from_views` reads them.
    pub views: Vec<RefViewParam>,
    /// The world bodies to compare, by name. Default: the visible bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "BodyNames")]
    pub bodies: Option<Value>,
    /// A folder to write one overlay PNG per view to (`compare-<n>-<view>.png`: the model red,
    /// the reference blue, both grey).
    #[serde(default)]
    pub overlay_dir: Option<String>,
}

/// One place where the model's outline and the reference's differ.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OutlineOffset {
    /// The picture direction `outward` mostly runs in: left, right, top or bottom.
    pub side: String,
    /// How far the model's outline is from the reference's, in mm, to the nearest point of the
    /// other outline: positive where the model reaches past the reference, negative where it
    /// falls short.
    pub offset_mm: f64,
    /// Where, in picture pixels: on the model's outline when positive, on the reference's when
    /// negative (the outer of the two).
    pub at_px: [f64; 2],
    /// Where, in the model, on the view plane through the origin (its depth coordinate is 0).
    pub at_world: [f64; 3],
    /// The world direction from the inner outline to the outer one there, on the view plane.
    pub outward: [f64; 3],
}

/// One view's comparison.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ViewComparison {
    pub view: String,
    /// The picture's path, or the canvas.
    pub source: String,
    /// Intersection over union of the model's silhouette and the reference's part, 0 to 1.
    pub iou: f64,
    pub model_area_mm2: f64,
    pub reference_area_mm2: f64,
    /// The model's area less the reference's, in mm².
    pub area_difference_mm2: f64,
    /// The model's area outside the reference, in mm².
    pub model_only_mm2: f64,
    /// The reference's area the model does not cover, in mm².
    pub reference_only_mm2: f64,
    /// The model's area less the reference's, in comparison pixels.
    pub area_difference_px: i64,
    /// The comparison grid's pixel, in mm (the picture's own, or coarser for a large picture).
    pub mm_per_px: f64,
    /// The largest offset by size, in mm (signed); 0 when the outlines agree.
    pub max_offset_mm: f64,
    /// The largest outline offsets, largest first, one per bump.
    pub offsets: Vec<OutlineOffset>,
    /// The model's centroid less the reference's, in world mm on the view plane; null when one
    /// is empty.
    pub centroid_shift_mm: Option<[f64; 3]>,
    /// How many bodies were compared.
    pub bodies: usize,
    /// How the reference's part was told from its backdrop: `bright`, `dark`, `flood`, `picked`
    /// or `color`.
    pub mask: String,
    /// The overlay PNG written, with `overlay_dir`.
    pub overlay: Option<String>,
}

/// What `inspect.compare_views` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CompareViewsResult {
    /// The mean `iou` over the views, 0 to 1.
    pub score: f64,
    /// The view with the lowest `iou`.
    pub worst_view: Option<String>,
    pub views: Vec<ViewComparison>,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

/// Line up two pictures of a part seen from opposite sides (front and back, left and right) or
/// twice from one side, by the part's box or by landmarks, and say how far they disagree. The
/// second picture is turned over left to right unless `mirror` is false. Can write the two parts
/// merged on the first picture's pixels, for `solid.from_views`. Changes nothing in the design.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CanvasRegisterParams {
    /// The two pictures, each `{image | canvas, crop_px?, mask?, pieces?, keep_holes?}` as a
    /// reference view reads them (no view or scale needed).
    pub images: Vec<Value>,
    /// Turn the second picture over left to right before lining it up, as an opposite view
    /// needs. Default: true.
    #[serde(default)]
    pub mirror: Option<bool>,
    /// How the parts' boxes line the second picture up: `height` or `width` scales both ways by
    /// the one, `stretch` matches width and height each (and hides how far their proportions
    /// disagree). Ignored with `landmarks`. Default: height.
    #[serde(default)]
    pub fit: Option<String>,
    /// Matching points, `[[x1, y1], [x2, y2]]` pairs in each picture's own pixels (the second's
    /// before it is turned over): one pair moves, two or more also scale, the same both ways.
    /// Default: the parts' boxes are lined up.
    #[serde(default)]
    pub landmarks: Option<Vec<[[f64; 2]; 2]>>,
    /// Write the merged part as a black-on-white PNG on the first picture's pixels.
    #[serde(default)]
    pub merged_path: Option<String>,
    /// How the merged part is made: `union` (either), `intersection` (both) or `average` (the
    /// two outlines' halfway line). Default: average.
    #[serde(default)]
    pub merge: Option<String>,
    /// Write an overlay PNG of the two lined up (the first blue, the second red, both grey).
    #[serde(default)]
    pub overlay_path: Option<String>,
}

/// What `canvas.register` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CanvasRegisterResult {
    /// Intersection over union of the two parts once lined up, 0 to 1.
    pub iou: f64,
    /// The same with one scale both ways, from the parts' heights (equal to `iou` with `fit:
    /// height` or landmarks): what `iou` is without stretching.
    pub iou_uniform: f64,
    /// The width ratio over the height ratio of the two parts' boxes: 1 when they agree on their
    /// proportions, below 1 when the second is drawn wider for its height.
    pub scale_ratio: f64,
    /// The second picture's scale onto the first's, [x, y]: first-picture pixels per
    /// second-picture pixel.
    pub scale: [f64; 2],
    /// Where the second picture's pixel (0, 0) lands in the first picture's pixels, after it is
    /// turned over (when mirrored, its top-right corner).
    pub offset_px: [f64; 2],
    /// Each part's box in its own picture, [x_min, y_min, x_end, y_end] in pixels.
    pub boxes: [[usize; 4]; 2],
    /// Each part's area in its own picture's pixels.
    pub areas: [usize; 2],
    /// How the line-up was found: `box` or `landmarks`.
    pub method: String,
    /// The landmark pairs' remaining misfit after lining up, in first-picture pixels (the largest).
    pub landmark_error_px: Option<f64>,
    /// How far the second part's outline is from the first's, in first-picture pixels, at nine
    /// stations a side (positive where the second reaches past the first; null where a station
    /// misses one of them).
    pub edges: Value,
    /// The pixels only one part covers, as a share of their union.
    pub disagreement: f64,
    /// The merged PNG written, with `merged_path`.
    pub merged: Option<String>,
    /// The overlay PNG written, with `overlay_path`.
    pub overlay: Option<String>,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
