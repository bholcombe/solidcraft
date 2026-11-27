//! Rib, Web, Emboss, Dome, Replace Face, Move Vertex, Snap Vertex, Rotate Face, Align and Remove.

use serde_json::Value;
use solidcore_record::Vec3;
use solidcraft_doc::expr::Kind;
use solidcraft_doc::{AlignFrame, FeatureKind};
use solidcraft_doc::{BodyName, Expr, SketchId};
use solidcraft_doc::{Dir, DomeShape, FacePick, Position};
use solidcraft_geom::prelude::*;

use super::CommandSpec;
use super::features::{
    add_face_feature, add_feature, axis_expr_param, check_expr, feature_sketch, length_operands, plane_param, point_param, profiles,
    typed_length_unit,
};
use crate::params::{bad, bool_, expr, expr_problem, req_expr, str_, string_list, vec3};
use crate::schema::align::AlignParams;
use crate::schema::features::FeatureResult;
use crate::schema::features_more::{
    AppliedDistance, BevelPlanarParams, BevelPlanarResult, BoundaryFillParams, ClearanceCutParams, CoilParams, DomeParams, EmbossParams,
    MoveVertexParams, MoveVerticesParams, RemoveParams, ReplaceFaceParams, RibParams, RotateFaceParams, SnapVertexParams, SplitFaceLineParams,
};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// Rib and Web take the same keys.
const RIB_CONTRACT: TypedContract<RibParams> = TypedContract::new();
const ALIGN_CONTRACT: TypedContract<AlignParams> = TypedContract::new();
const REMOVE_CONTRACT: TypedContract<RemoveParams> = TypedContract::new();
const BOUNDARY_FILL_CONTRACT: TypedContract<BoundaryFillParams> = TypedContract::new();
const COIL_CONTRACT: TypedContract<CoilParams> = TypedContract::new();
const EMBOSS_CONTRACT: TypedContract<EmbossParams> = TypedContract::new();
const DOME_CONTRACT: TypedContract<DomeParams> = TypedContract::new();
const REPLACE_FACE_CONTRACT: TypedContract<ReplaceFaceParams> = TypedContract::new();
const MOVE_VERTEX_CONTRACT: TypedContract<MoveVertexParams> = TypedContract::new();
const SNAP_VERTEX_CONTRACT: TypedContract<SnapVertexParams> = TypedContract::new();
const ROTATE_FACE_CONTRACT: TypedContract<RotateFaceParams> = TypedContract::new();
const BEVEL_PLANAR_CONTRACT: TypedContract<BevelPlanarParams> = TypedContract::new();
const MOVE_VERTICES_CONTRACT: TypedContract<MoveVerticesParams> = TypedContract::new();
const SPLIT_FACE_LINE_CONTRACT: TypedContract<SplitFaceLineParams> = TypedContract::new();
const CLEARANCE_CUT_CONTRACT: TypedContract<ClearanceCutParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("solid.boundary_fill", "Boundary Fill", crate::checked!("solid.boundary_fill", boundary_fill)).begins_edit()
        .at("SOLID", "CREATE")
        .icon("boundary_fill")
        .contract(&BOUNDARY_FILL_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .params(
            "tools: [bodies]; cells: [[x,y,z] a point inside each cell to fill (a cell: inside some tools, outside the rest)]; operation?: new|join|cut|intersect; remove_tools?: bool",
        ),
    CommandSpec::new("solid.coil", "Coil", crate::checked!("solid.coil", coil)).begins_edit().at("SOLID", "CREATE").icon("coil").contract(&COIL_CONTRACT).output(output_schema_for::<FeatureResult>).params(
        "diameter; two of revolutions (or turns), height, pitch; height_measure?: center_line|overall (what height measures: the helix's centre line, the default, or end to end; overall with square ends needs pitch); section_size; section?: circular|square; section_position?: inside|center|outside; \
         base?: [x,y,z] (numbers in mm or length expressions; default: the origin); axis?: X|Y|Z|[x,y,z]|revolve axis reference (default Z; use {type: sketch_axis, axis: x|y} for the profile sketch's axis; picked references supply their base and stay linked); start_angle?; clockwise?: bool; reversed?: bool (grow against the axis; the hand set by clockwise is kept); \
         end_cut?: axial|square (the wire's ends in a plane through the axis, the default, or square to the wire); \
         sketch? (a sketch; its plane is the section plane, so its placement sets the radius and start phase), profiles? (default: all; one closed profile without holes); \
         operation?, targets?, name?, body_name?",
    ),
    CommandSpec::new("solid.rib", "Rib", crate::checked!("solid.rib", rib)).begins_edit()
        .at("SOLID", "CREATE")
        .icon("rib")
        .contract(&RIB_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .params("sketch, curves: [open curve ids, in order]; thickness (across the sketch plane, or across the curves when normal); depth? (default: to the next face); flip?: bool (fill to the other side); direction?: in_plane|normal (grow across the sketch plane, the default, or along its normal); extend?: bool (run the curves' open ends on to the body; default false)"),
    CommandSpec::new("solid.web", "Web", crate::checked!("solid.web", web)).begins_edit()
        .at("SOLID", "CREATE")
        .icon("web")
        .contract(&RIB_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .params("sketch, curves: [open curve ids] (one wall each); thickness; depth? (default: to the next face); flip?: bool; direction?: in_plane|normal; extend?: bool (default false)"),
    CommandSpec::new("solid.emboss", "Emboss", crate::checked!("solid.emboss", emboss)).begins_edit()
        .at("SOLID", "CREATE")
        .icon("emboss")
        .contract(&EMBOSS_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .params("sketch, profiles?; depth; mode?: emboss|deboss; targets?; face?: world point [x,y,z] on the face to emboss: planar, a cylinder wall (on a partial outside wall, a profile running past the wall's edge carries on onto the face there when that face is a rectangle tangent to the wall; the profile must lie within the wall and those faces) or another curved face (inferred when exactly one supported tangent cylinder matches the selected profiles); offset_x?, offset_y?: length expr (a shift of the profiles along the sketch's x and y before they are laid on the face; the sketch is not changed); angle?: angle expr (a turn of the profiles, counter-clockwise in the sketch, about the middle of their bounds; the offsets are not turned with them)"),
    CommandSpec::new("solid.dome", "Dome", crate::checked!("solid.dome", dome)).begins_edit()
        .at("SOLID", "CREATE")
        .icon("dome")
        .contract(&DOME_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .from_selection(super::model_selection::body_faces)
        .params(
            "face: [x,y,z] on a planar face, or a face name from model.faces; height: expr (along the face's outward normal); shape?: elliptical|spherical (default elliptical: a quarter ellipse, on a circle a half ellipsoid; spherical: the sphere through the rim and the apex, on a circle); reverse?: bool (cut into the body: not supported yet, refused); body? (the face's body when the name alone does not say)",
        ),
    CommandSpec::new("solid.replace_face", "Replace Face", crate::checked!("solid.replace_face", replace_face)).begins_edit()
        .contract(&REPLACE_FACE_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("replace_face")
        .params("faces: [[x,y,z] points on planar faces, or face names from model.faces]; target: plane (XY|XZ|YZ|construction plane|{origin, normal}) | target_face: [x,y,z] on a parallel planar face; body?"),
    CommandSpec::new("solid.move_vertex", "Move Vertex", crate::checked!("solid.move_vertex", move_vertex)).begins_edit()
        .contract(&MOVE_VERTEX_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("move")
        .params("vertex: [x,y,z] at or near the corner (the nearest corner is taken); to: [x,y,z] | offset: [dx,dy,dz]; body? (a body whose faces are all flat; default: the one with the nearest corner). Faces around the corner that stay flat keep their outline; a face that would bend splits in two through the moved corner"),
    CommandSpec::new("solid.snap_vertex", "Snap Vertex", crate::checked!("solid.snap_vertex", snap_vertex)).begins_edit()
        .contract(&SNAP_VERTEX_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("align")
        .params("vertex: [x,y,z] at or near the corner to move; target: [x,y,z] at or near the corner to move onto (of any body); body?; target_body?. Move Vertex onto the target corner"),
    CommandSpec::new("solid.rotate_face", "Rotate Face", crate::checked!("solid.rotate_face", rotate_face)).begins_edit()
        .contract(&ROTATE_FACE_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("replace_face")
        .params("face: [x,y,z] on a flat face, or a face name from model.faces; angle: expr; axis_edge: [x,y,z] on a straight edge (a positive angle turns the face outward about it; the edge is looked for on the face's body first and followed after earlier edits) | axis: {origin: [x,y,z], dir: [x,y,z]} (right-handed about dir); body? (a body whose faces are all flat). The faces beside it extend or trim to meet its new plane"),
    CommandSpec::new("solid.bevel_planar", "Bevel Planar", crate::checked!("solid.bevel_planar", bevel_planar)).begins_edit()
        .contract(&BEVEL_PLANAR_CONTRACT)
        .output(output_schema_for::<BevelPlanarResult>)
        .at("SOLID", "MODIFY")
        .icon("chamfer")
        .params("distance: expr (along both faces of each edge); edges?: [[x,y,z] | {body, index}] (default: every edge of the body); body? (a body whose faces are all flat; needed with no edges when there are several bodies). Works where convex and concave edges meet and where any number of edges meet. Where the distance does not fit at an edge it shrinks there to the largest that fits, no less than half; an edge where even half does not fit stays sharp. Returns `distances_applied: [{edge, distance}]` for each edge that did not get the full distance"),
    CommandSpec::new("solid.move_vertices", "Move Vertices", crate::checked!("solid.move_vertices", move_vertices)).begins_edit()
        .contract(&MOVE_VERTICES_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("move")
        .params("the corners: moves: [{vertex: [x,y,z], to: [x,y,z]}] | vertices: [[x,y,z]] | edge: [x,y,z] (its two ends) | face: [x,y,z] or a face name (its corners); with vertices, edge or face, where they go: offset: [dx,dy,dz] | matrix: 3 or 4 rows of 4 numbers (affine, applied to each corner) | target: [x,y,z] (a corner of any body: the picked corner nearest it lands on it, the others move with it); body? (a body whose faces are all flat). Faces that stay flat keep their outline; a face that would bend keeps the part its still corners span and the rest becomes flat pieces"),
    CommandSpec::new("solid.split_face_line", "Split Face by Line", crate::checked!("solid.split_face_line", split_face_line)).begins_edit()
        .contract(&SPLIT_FACE_LINE_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("split_face")
        .params("face: [x,y,z] on a flat face, or a face name; from: [x,y,z]; to: [x,y,z] (each snapped to the nearest point of the face's outer boundary, onto a corner when near one); body? (a body whose faces are all flat). The two pieces keep the face's plane; Move Vertices can then fold the crease"),
    CommandSpec::new("solid.clearance_cut", "Clearance Cut", crate::checked!("solid.clearance_cut", clearance_cut)).begins_edit()
        .contract(&CLEARANCE_CUT_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .at("SOLID", "MODIFY")
        .icon("combine")
        .params("body: the body to cut; by: [body] (kept as they are); gap: expr (each `by` body grown this far along its faces' outward normals before it cuts, so a seam that wide is left). Refused, naming the body, when a `by` body cannot be grown by the gap. Recorded as a Combine cut with an offset"),
    CommandSpec::new("solid.align", "Align", crate::checked!("solid.align", align)).begins_edit()
        .at("SOLID", "MODIFY")
        .icon("align")
        .contract(&ALIGN_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .params("bodies: [names]; from: [x,y,z] | \"origin\" | {snap: vertex|edge_mid|face_center|circle_center, at: [x,y,z]} | from_face: [x,y,z] | from_plane: XY|XZ|YZ|construction or offset plane name or id|{origin, normal}; to: (the same) | to_face: [x,y,z] | to_plane: (a plane as from_plane; the point or face goes onto it along its normal, and the plane may move later: the bodies follow); from_frame / to_frame: a frame found again whenever the design changes, so the bodies follow it, in place of that side's point, face or plane: a joint origin as joint.create takes one ({face|circle|edge|point: [x,y,z]}, a face's name, a named joint origin) or {sketch, point|curve} (a sketch point, or a circle's, arc's or ellipse's centre, z along the sketch's normal), on the bodies' own component; faces, planes and frames also turn to meet; flip?: bool; axes?: [x, y, z] (point-to-point only: which world axes the offset moves along; default all three, at least one true); angle?: expr (a turn about the target's direction after the move)"),
    CommandSpec::new("solid.remove", "Remove", crate::checked!("solid.remove", remove)).begins_edit()
        .at("SOLID", "MODIFY")
        .icon("delete")
        .contract(&REMOVE_CONTRACT)
        .output(output_schema_for::<FeatureResult>)
        .params("bodies: [names] (removed from here on in the timeline)"),
];

fn coil(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.coil";
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    let profile_mode = given("sketch");
    if profile_mode {
        if let Some(k) = ["diameter", "section_size", "section", "section_position", "start_angle", "end_cut"].into_iter().find(|k| given(k)) {
            return Err(bad(cmd, format!("`{k}` does not apply with `sketch`: the section comes from the sketch")));
        }
    } else if given("profiles") {
        return Err(bad(cmd, "`profiles` needs `sketch`"));
    }
    let sketch = if profile_mode { Some(solidcraft_doc::SketchId(super::features::sketch_id(s, p.get("sketch"), cmd, "sketch")?)) } else { None };
    let profiles = if profile_mode { super::features::profiles(p, cmd)? } else { solidcraft_doc::ProfileSel::All };
    let base = point_param(s, p, "base", cmd)?.unwrap_or_else(|| solidcraft_doc::point_expr(Vec3::ZERO));
    let reference = p.get("axis").is_some_and(|v| {
        super::features::axis_dir_form(v).is_err()
            && (v.as_str().is_some_and(|name| !name.trim().is_empty())
                || v.is_object() && ["origin", "dir", "curve", "edge", "face", "type"].iter().any(|key| v.get(*key).is_some()))
    });
    let (axis, axis_ref) = if let Some(geo) = coil_placed_edge(s, p.get("axis"), cmd)? {
        (solidcraft_doc::dir_expr(Vec3::Z), Some(solidcraft_doc::AxisRef::Model { geo }))
    } else if reference {
        (solidcraft_doc::dir_expr(Vec3::Z), Some(super::features::axis_param(s, sketch.map_or(0, |id| id.0), p, cmd)?))
    } else {
        (axis_expr_param(s, p, cmd)?.0, None)
    };
    let diameter = if profile_mode {
        None
    } else {
        let d = req_expr(cmd, p, "diameter")?;
        check_expr(s, &d, Kind::Length, cmd, "diameter")?;
        Some(d)
    };
    let turns = expr(p, "revolutions").or_else(|| expr(p, "turns"));
    let (height, pitch) = (expr(p, "height"), expr(p, "pitch"));
    let height = overall_height(s, p, cmd, profile_mode, height.clone(), pitch.as_ref())?.or(height);
    // The pitch or the revolutions from the height keep the units the lengths were given in.
    let unit = typed_length_unit(s);
    let (turns, pitch) = match (turns, height, pitch) {
        (Some(n), _, Some(pt)) => (n, pt),
        (Some(n), Some(h), None) => {
            let [h] = length_operands(s, [(&h, &unit)]);
            (n.clone(), format!("({h}) / ({n})").into())
        }
        (None, Some(h), Some(pt)) => {
            let [h, by] = length_operands(s, [(&h, &unit), (&pt, &unit)]);
            (format!("({h}) / ({by})").into(), pt)
        }
        _ => return Err(bad(cmd, "give two of `revolutions`, `height` and `pitch`")),
    };
    check_expr(s, &turns, Kind::Unitless, cmd, "revolutions")?;
    check_expr(s, &pitch, Kind::Length, cmd, "pitch")?;
    let section_size = if profile_mode {
        None
    } else {
        let size = req_expr(cmd, p, "section_size")?;
        check_expr(s, &size, Kind::Length, cmd, "section_size")?;
        Some(size)
    };
    let section = match str_(p, "section").map(str::to_ascii_lowercase).as_deref() {
        None | Some("circular" | "circle") => solidcraft_doc::CoilSection::Circular,
        Some("square") => solidcraft_doc::CoilSection::Square,
        Some(o) => return Err(bad(cmd, format!("unknown section `{o}` (circular or square)"))),
    };
    let position = match str_(p, "section_position").map(str::to_ascii_lowercase).as_deref() {
        None | Some("center" | "on" | "on_center") => 0,
        Some("inside") => -1,
        Some("outside") => 1,
        Some(o) => return Err(bad(cmd, format!("unknown section position `{o}` (inside, center or outside)"))),
    };
    let start_angle = expr(p, "start_angle");
    if let Some(a) = &start_angle {
        check_expr(s, a, Kind::Angle, cmd, "start_angle")?;
    }
    let clockwise = bool_(p, "clockwise").unwrap_or(false);
    let end_cut = match str_(p, "end_cut").map(str::to_ascii_lowercase).as_deref() {
        None | Some("axial") => solidcraft_doc::CoilEndCut::Axial,
        Some("square") => solidcraft_doc::CoilEndCut::Square,
        Some(o) => return Err(bad(cmd, format!("unknown end cut `{o}` (axial or square)"))),
    };
    let operation = super::features::operation(p, cmd)?;
    add_feature(
        s,
        p,
        FeatureKind::Coil {
            base,
            axis,
            axis_ref,
            reversed: super::reversed_param(p, "reversed", cmd)?,
            sketch,
            profiles,
            diameter,
            pitch,
            turns,
            section_size,
            section,
            position,
            start_angle,
            clockwise,
            end_cut,
            operation,
            targets: string_list(cmd, p, "targets")?.into_iter().map(BodyName).collect(),
        },
    )
}

fn curves_param(p: &Value, cmd: &str) -> Result<Vec<String>> {
    let c = string_list(cmd, p, "curves")?;
    if c.is_empty() || c.len() > 1000 {
        return Err(bad(cmd, "`curves` must list 1…1000 sketch curve ids"));
    }
    Ok(c)
}

fn rib_like(s: &mut Session, p: &Value, cmd: &str, web: bool) -> Result<Value> {
    let sketch = feature_sketch(s, p, cmd)?;
    let curves = curves_param(p, cmd)?;
    {
        let st = s.model.state();
        let ss = st.sketch(sketch).ok_or_else(|| bad(cmd, "the sketch is not evaluated"))?;
        if let Some(c) = curves.iter().find(|c| ss.sketch.curve_index(c).is_none()) {
            return Err(bad(cmd, format!("no curve `{c}` in the sketch")));
        }
    }
    let thickness = req_expr(cmd, p, "thickness")?;
    check_expr(s, &thickness, Kind::Length, cmd, "thickness")?;
    let depth = expr(p, "depth");
    if let Some(d) = &depth {
        check_expr(s, d, Kind::Length, cmd, "depth")?;
    }
    let flip = bool_(p, "flip").unwrap_or(false);
    let normal = match str_(p, "direction").map(str::to_ascii_lowercase).as_deref() {
        None | Some("in_plane" | "plane") => false,
        Some("normal") => true,
        Some(o) => return Err(bad(cmd, format!("unknown direction `{o}` (in_plane or normal)"))),
    };
    // Opt-in (#13019): without `extend` a rib ends where its curves end, as before.
    let extend = bool_(p, "extend").unwrap_or(false);
    add_feature(s, p, FeatureKind::Rib { sketch: SketchId(sketch), curves, thickness, depth, flip, web, normal, extend })
}

fn rib(s: &mut Session, p: &Value) -> Result<Value> {
    rib_like(s, p, "solid.rib", false)
}

fn web(s: &mut Session, p: &Value) -> Result<Value> {
    rib_like(s, p, "solid.web", true)
}

/// `solid.dome`: a dome on one planar face of a body (#19532). The face is a point on it or a
/// name, found on the body as `solid.shell`'s faces are.
fn dome(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.dome";
    let raw = p.get("face").ok_or_else(|| bad(cmd, "`face` must be a point [x, y, z] on the face or a face name"))?;
    let face = super::face::face_ref(s, raw, str_(p, "body"), cmd)?;
    let picked = super::face::faces_body(s, p, std::slice::from_ref(raw), &[face]);
    let height = req_expr(cmd, p, "height")?;
    check_expr(s, &height, Kind::Length, cmd, "height")?;
    let shape = match str_(p, "shape").map(str::to_ascii_lowercase).as_deref() {
        None | Some("elliptical") => DomeShape::Elliptical,
        Some("spherical") => DomeShape::Spherical,
        Some(m) => return Err(bad(cmd, format!("unknown shape `{m}` (elliptical or spherical)"))),
    };
    let reverse = bool_(p, "reverse").unwrap_or(false);
    add_face_feature(&picked, s, p, FeatureKind::Dome { face: FacePick(face), height, shape, reverse, body: picked.body.clone().map(BodyName) })
}

fn emboss(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.emboss";
    let sketch = feature_sketch(s, p, cmd)?;
    let profiles = profiles(p, cmd)?;
    let depth = req_expr(cmd, p, "depth")?;
    check_expr(s, &depth, Kind::Length, cmd, "depth")?;
    // #20386: where the profiles go, apart from where the sketch has them.
    let placement = EmbossPlacement {
        offset_x: placement_expr(s, p, "offset_x", Kind::Length)?,
        offset_y: placement_expr(s, p, "offset_y", Kind::Length)?,
        angle: placement_expr(s, p, "angle", Kind::Angle)?,
    };
    let deboss = match str_(p, "mode").map(str::to_ascii_lowercase).as_deref() {
        None | Some("emboss") => false,
        Some("deboss") => true,
        Some(m) => return Err(bad(cmd, format!("unknown mode `{m}` (emboss or deboss)"))),
    };
    let mut targets = string_list(cmd, p, "targets")?;
    let face = if let Some(value) = p.get("face") {
        let local = vec3(value).ok_or_else(|| bad(cmd, "`face` must be a finite point [x,y,z]"))?;
        let at = solidcraft_doc::apply_point(&s.active_component_frame(), local);
        let state = s.world_state()?;
        let mut candidates = Vec::new();
        // The nearest face off the point: (distance, body), for the error when none holds it.
        let mut nearest: Option<(f64, &str)> = None;
        for body in &state.bodies {
            let definition = body.definition_name();
            if !targets.is_empty() && !targets.iter().any(|n| n == definition || n == &body.name) {
                continue;
            }
            let mesh = body.mesh();
            let closest = mesh
                .triangles
                .iter()
                .zip(&mesh.tri_face)
                .filter_map(|(tri, face)| {
                    let [a, b, c] = mesh.tri(tri)?;
                    let n = (b - a).cross(c - a).normalized()?;
                    let q = at - n * (at - a).dot(n);
                    let inside = [(a, b), (b, c), (c, a)].iter().all(|(u, v)| (*v - *u).cross(q - *u).dot(n) >= -1e-9);
                    inside.then_some(((at - a).dot(n).abs(), *face as usize))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            match closest {
                Some((distance, index)) if distance < (body.body.size() * 1e-3).max(1e-3) => candidates.push((body, index)),
                Some((distance, _)) if nearest.is_none_or(|(d, _)| distance < d) => nearest = Some((distance, body.name.as_str())),
                _ => {}
            }
        }
        // #392: say what is wrong with the point, not only that it picks no single face.
        let point = format!("[{}, {}, {}]", local.x, local.y, local.z);
        match (candidates.as_slice(), nearest) {
            ([], Some((d, body))) => {
                return Err(bad(
                    cmd,
                    format!("`face` {point} lies on no face: the nearest, on `{body}`, is {d:.3} mm away; give a point on the face"),
                ));
            }
            ([], None) => return Err(bad(cmd, format!("`face` {point} lies on no face of the target bodies"))),
            ([_], _) => {}
            (more, _) => {
                let names: Vec<&str> = more.iter().map(|(b, _)| b.name.as_str()).collect();
                return Err(bad(
                    cmd,
                    format!("`face` {point} lies on faces of {} bodies ({}): name one in `targets`", names.len(), names.join(", ")),
                ));
            }
        }
        let (selected, index) = candidates.first().copied().ok_or_else(|| bad(cmd, "no target face"))?;
        let name = selected.definition_name();
        let body = &selected.body;
        if targets.len() > 1 {
            return Err(bad(cmd, "an emboss on a selected face needs one target body"));
        }
        // Viewport picks lie on tessellated chords: certify their distance and store the point
        // on the exact surface for later replay.
        let at = solidcraft_kernel::emboss_anchor(body, index, at).map_err(|e| bad(cmd, e.to_string()))?;
        let face = emboss_selection(s, selected, at)?;
        check_emboss_positions(s, sketch, selected, &face)?;
        targets = vec![name.to_owned()];
        Some(face)
    } else {
        let inferred = infer_emboss_selection(s, sketch, &profiles, &placement, &depth, deboss, &targets)?;
        if let Some(face) = &inferred {
            targets = vec![face.body.0.clone()];
        }
        inferred
    };
    let EmbossPlacement { offset_x, offset_y, angle } = placement;
    add_feature(
        s,
        p,
        FeatureKind::Emboss {
            sketch: SketchId(sketch),
            profiles,
            depth,
            deboss,
            targets: targets.into_iter().map(BodyName).collect(),
            face,
            offset_x,
            offset_y,
            angle,
        },
    )
}

/// Where an Emboss puts its profiles, apart from where their sketch has them (#20386): a shift
/// along the sketch's x and y and a turn about the middle of their bounds, each left out or an
/// expression.
struct EmbossPlacement {
    offset_x: Option<Expr>,
    offset_y: Option<Expr>,
    angle: Option<Expr>,
}

/// An Emboss placement input: an expression of `kind`, or `None` when the call leaves it out or
/// gives `null`. A value given that isn't a number or an expression is refused rather than read
/// as left out.
fn placement_expr(s: &Session, p: &Value, key: &str, kind: Kind) -> Result<Option<Expr>> {
    let Some(given) = p.get(key).filter(|v| !v.is_null()) else { return Ok(None) };
    let e = expr(p, key).ok_or_else(|| bad("solid.emboss", format!("`{key}` {}", expr_problem(Some(given)))))?;
    check_expr(s, &e, kind, "solid.emboss", key)?;
    Ok(Some(e))
}

impl EmbossPlacement {
    /// `regions` as the feature will lay them on its face (`solidcraft_doc::emboss_placement`),
    /// with the values the inputs give now. A bare length reads in the design's unit, as it is
    /// saved.
    fn place(&self, s: &Session, regions: Vec<solidcore_record::Region2>) -> Result<Vec<solidcore_record::Region2>> {
        let cmd = "solid.emboss";
        let now = |e: &Option<Expr>, kind: Kind| match e {
            Some(e) => s.doc.eval(&s.doc.with_design_unit(e, kind), kind).map_err(|err| bad(cmd, err.to_string())),
            None => Ok(0.0),
        };
        let shift = solidcore_record::Vec2::new(now(&self.offset_x, Kind::Length)?, now(&self.offset_y, Kind::Length)?);
        solidcraft_doc::emboss_placement(regions, shift, now(&self.angle, Kind::Angle)?).map_err(|e| bad(cmd, e.to_string()))
    }
}

fn emboss_selection(s: &Session, selected: &solidcraft_doc::ModelBody, at: Vec3) -> Result<solidcraft_doc::EmbossFace> {
    let cmd = "solid.emboss";
    let name = selected.definition_name();
    let original = s.model.state();
    let owner = s.doc.model_body_component(selected);
    let paths: Vec<_> = s
        .doc
        .placements()
        .into_iter()
        .filter(|(comp, path, _)| *comp == owner && s.doc.world_body_name(&original, name, owner, path) == selected.name)
        .map(|(_, path, _)| path)
        .collect();
    if paths.len() != 1 {
        return Err(bad(cmd, "the selected body's placement is ambiguous"));
    }
    let path = paths.into_iter().next().ok_or_else(|| bad(cmd, "selected placement"))?;
    let author_path = s.active_occurrence_path.clone().unwrap_or_else(|| s.doc.first_path(s.active_component));
    if path.len() > 64 || author_path.len() > 64 {
        return Err(bad(cmd, "the selected placement is too deep"));
    }
    let inverse = solidcraft_doc::mat_inverse(&s.active_component_frame()).ok_or_else(|| bad(cmd, "invalid active frame"))?;
    Ok(solidcraft_doc::EmbossFace { body: name.into(), at: FacePick(solidcraft_doc::apply_point(&inverse, at)), path, author_path })
}

fn check_emboss_positions(s: &Session, sketch: u64, body: &solidcraft_doc::ModelBody, face: &solidcraft_doc::EmbossFace) -> Result<()> {
    let cmd = "solid.emboss";
    let owner = s.doc.model_body_component(body);
    let sketch_owner = s.doc.feature(sketch).map(|f| f.component).ok_or_else(|| bad(cmd, "profile sketch no longer exists"))?;
    let sketch_path = if sketch_owner == owner {
        face.path.clone()
    } else if sketch_owner == s.active_component {
        face.author_path.clone()
    } else {
        s.doc.first_path(sketch_owner)
    };
    if face.path.iter().chain(&face.author_path).chain(&sketch_path).any(|id| s.pending_moves.contains_key(id)) {
        return Err(bad(cmd, "capture pending source, author and profile positions with Capture Position before an emboss on a face"));
    }
    Ok(())
}

fn infer_emboss_selection(
    s: &Session,
    sketch: u64,
    profiles: &solidcraft_doc::ProfileSel,
    placement: &EmbossPlacement,
    depth: &str,
    deboss: bool,
    targets: &[String],
) -> Result<Option<solidcraft_doc::EmbossFace>> {
    let cmd = "solid.emboss";
    let original = s.model.state();
    let ss = original.sketch(sketch).ok_or_else(|| bad(cmd, "the sketch is not evaluated"))?;
    // The wall is the one the profiles lie on once the Emboss has placed them (#20386).
    let regions = placement.place(s, solidcraft_doc::select_profiles(ss, profiles).map_err(|e| bad(cmd, e.to_string()))?)?;
    let sketch_owner = s.doc.feature(sketch).map(|f| f.component).ok_or_else(|| bad(cmd, "profile sketch no longer exists"))?;
    let d = s.doc.eval(&s.doc.with_design_unit(depth, Kind::Length), Kind::Length).map_err(|e| bad(cmd, e.to_string()))?;
    let world = s.world_state()?;
    let placed = s.placed_document();
    let mut chosen = None;
    let mut faces = 0usize;
    for selected in &world.bodies {
        let name = selected.definition_name();
        if !targets.is_empty() && !targets.iter().any(|n| n == name || n == &selected.name) {
            continue;
        }
        let raw = original.body(name).ok_or_else(|| bad(cmd, "target definition no longer exists"))?;
        faces = faces.saturating_add(raw.body.face_count());
        if faces > 50_000 {
            return Err(bad(cmd, "cylinder target search exceeds face work limit"));
        }
        if !solidcraft_kernel::has_cylinder_emboss_wall(&raw.body).map_err(|e| bad(cmd, e.to_string()))? {
            continue;
        }
        let mut face = emboss_selection(s, selected, Vec3::ZERO)?;
        let body_frame = face.body_frame(&placed, raw).map_err(|e| bad(cmd, e.to_string()))?;
        let inverse = solidcraft_doc::mat_inverse(&body_frame).ok_or_else(|| bad(cmd, "invalid cylinder body frame"))?;
        let displayed = world.sketch(sketch).ok_or_else(|| bad(cmd, "the profile sketch is not displayed"))?;
        let plane = solidcore_record::Plane::new(
            solidcraft_doc::apply_point(&inverse, displayed.plane.origin),
            solidcraft_doc::apply_vector(&inverse, displayed.plane.x),
            solidcraft_doc::apply_vector(&inverse, displayed.plane.y),
        )
        .ok_or_else(|| bad(cmd, "invalid cylinder sketch frame"))?;
        // Profiles drawn on one flat face of this body are raised from it like any emboss with
        // no face, not taken as a wrap onto a round beside it (#21195).
        if profiles_lie_on_one_flat_face(&raw.body, &plane, &regions) {
            continue;
        }
        if let Some((_, at)) =
            solidcraft_kernel::infer_cylinder_emboss(&raw.body, &plane, &regions, if deboss { -d } else { d }).map_err(|e| bad(cmd, e.to_string()))?
        {
            face.sketch_frame(&placed, s.active_component, sketch_owner, raw).map_err(|e| bad(cmd, e.to_string()))?;
            check_emboss_positions(s, sketch, selected, &face)?;
            let author_inverse = solidcraft_doc::mat_inverse(&s.active_component_frame()).ok_or_else(|| bad(cmd, "invalid author frame"))?;
            face.at = FacePick(solidcraft_doc::apply_point(&solidcraft_doc::mat_mul(&author_inverse, &body_frame), at));
            if chosen.is_some() {
                return Err(bad(cmd, "multiple tangent cylinders match the selected profiles; select a target face or body"));
            }
            chosen = Some(face);
        }
    }
    Ok(chosen)
}
/// Points along the profiles' outlines and holes checked by [`profiles_lie_on_one_flat_face`],
/// at most: past this the profiles are left to the wall search, as before #21195.
const FLAT_FACE_POINTS_MAX: usize = 20_000;

/// Whether one flat face of `body` holds every profile: a face in the sketch's `plane` (the
/// kernel's [`solidcraft_kernel::Body::face_square_level`], at the face's own tolerance) that
/// every sampled point of every profile's outline and holes lies on (one call of
/// [`solidcraft_kernel::Body::classify_points_with_normals`] naming that face). The kernel
/// decides both; this only chooses which face to ask about. A stopgap until Emboss chooses its
/// target in one place (#21423).
///
/// Only the outlines and holes are sampled, not the area inside them: a profile whose outline
/// lies on the face while its inside crosses a hole in the face is still taken.
fn profiles_lie_on_one_flat_face(body: &solidcraft_kernel::Body, plane: &solidcore_record::Plane, regions: &[solidcore_record::Region2]) -> bool {
    use solidcraft_kernel::points::{ClassifiedPoint, PointNormalFace};
    if body.is_mesh() {
        return false;
    }
    let mut points = Vec::new();
    for region in regions {
        for ring in std::iter::once(&region.outer).chain(&region.holes) {
            for p in ring.polyline(1e-4) {
                if points.len() >= FLAT_FACE_POINTS_MAX {
                    return false;
                }
                points.push(plane.to_world(p));
            }
        }
    }
    if points.is_empty() {
        return false;
    }
    (0..body.face_count()).any(|face| {
        // In the sketch's plane: square to its normal, at no distance from its origin.
        let Ok(Some(level)) = body.face_square_level(face, plane.normal(), plane.origin) else { return false };
        if level.level.abs() > level.tolerance {
            return false;
        }
        // A point off the face is refused as an argument; any refusal leaves the face out, so
        // the profiles go on to the wall search as before rather than failing here.
        body.classify_points_with_normals(&points, Some(PointNormalFace::Index(face)))
            .is_ok_and(|classes| classes.iter().all(|c| matches!(c, ClassifiedPoint::On { face: f, .. } if *f == face)))
    })
}

fn face_points(s: &Session, p: &Value, k: &str, cmd: &str) -> Result<Vec<Vec3>> {
    let a = p.get(k).and_then(Value::as_array).ok_or_else(|| bad(cmd, format!("`{k}` must list points [x, y, z] or face names")))?;
    if a.is_empty() || a.len() > 1000 {
        return Err(bad(cmd, format!("`{k}` must list 1…1000 points")));
    }
    a.iter().map(|v| super::face::face_ref(s, v, str_(p, "body"), cmd)).collect()
}

fn replace_face(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.replace_face";
    let faces = face_points(s, p, "faces", cmd)?;
    let refs = p.get("faces").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    // The body first: a face flush with another body's is looked up on that body alone.
    let picked = super::face::faces_body(s, p, refs, &faces);
    for f in &faces {
        if super::face::face_normal_in(s, *f, picked.lookup()).is_none() {
            return Err(bad(cmd, "not supported yet: replacing a face that is not planar"));
        }
    }
    let target = match p.get("target_face").and_then(vec3) {
        Some(tp) => {
            let n = super::face::face_normal(s, tp).ok_or_else(|| bad(cmd, "the target face must be planar"))?;
            let plane = solidcore_record::Plane::from_normal(tp, n).ok_or_else(|| bad(cmd, "the target face's plane"))?;
            solidcraft_doc::PlaneRef::Custom { plane }
        }
        None => plane_param(s, p.get("target"), cmd)?,
    };
    let body = picked.body.clone().map(BodyName);
    super::features::add_face_feature(&picked, s, p, FeatureKind::ReplaceFace { faces: faces.into_iter().map(FacePick).collect(), target, body })
}

/// The corner nearest `at`, exact, on body `body` or on any body: the body's name and the corner.
fn corner_near(s: &Session, at: Vec3, body: Option<&str>, cmd: &str, key: &str) -> Result<(String, Vec3)> {
    let st = s.model.state();
    if let Some(n) = body
        && st.body(n).is_none()
    {
        return Err(bad(cmd, format!("no body `{n}`")));
    }
    let mut best: Option<(String, Vec3, f64)> = None;
    for b in st.bodies.iter().filter(|b| body.is_none_or(|n| b.name == n)) {
        if let Some((corner, d)) = solidcraft_doc::kernel::nearest_corner(&b.body, at)
            && best.as_ref().is_none_or(|(.., bd)| d < *bd)
        {
            best = Some((b.name.clone(), corner, d));
        }
    }
    best.map(|(n, c, _)| (n, c)).ok_or_else(|| bad(cmd, format!("there is no corner of a solid body near `{key}`")))
}

/// Where a Move Vertex feature sends its corner.
enum Dest {
    /// A fixed point.
    To(Vec3),
    /// The corner moved this far: it follows the corner.
    Offset(Vec3),
    /// The corner of `body` nearest this point: it follows that corner's faces.
    Corner(String, Vec3),
}

/// Add the Move Vertex feature that takes the corner `corner` of `body` to `dest`. The corner,
/// and a target corner, are stored by the faces around them, so they are found again after
/// earlier edits.
fn vertex_feature(s: &mut Session, p: &Value, cmd: &str, body: String, corner: Vec3, dest: Dest) -> Result<Value> {
    let st = s.model.state();
    let faces_of = |name: &str, at: Vec3| -> Result<Vec<FacePick>> {
        let b = st.body(name).ok_or_else(|| bad(cmd, format!("no body `{name}`")))?;
        let faces = solidcraft_doc::kernel::corner_faces(&b.body, at).map_err(|e| bad(cmd, e.to_string()))?;
        Ok(faces.into_iter().map(FacePick).collect())
    };
    let corner_faces = faces_of(&body, corner)?;
    let (to, offset, target, target_body) = match dest {
        Dest::To(to) => (to, None, Vec::new(), None),
        Dest::Offset(d) => (corner + d, Some(Dir(d)), Vec::new(), None),
        Dest::Corner(name, at) => {
            let target = faces_of(&name, at)?;
            (at, None, target, (name != body).then_some(BodyName(name)))
        }
    };
    if corner == to {
        return Err(bad(cmd, "the corner is already at the target"));
    }
    add_feature(
        s,
        p,
        FeatureKind::MoveVertex {
            at: Position(corner),
            to: Position(to),
            corner: corner_faces,
            offset,
            target,
            target_body,
            body: Some(BodyName(body)),
        },
    )
}

fn move_vertex(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.move_vertex";
    let at = p.get("vertex").and_then(vec3).ok_or_else(|| bad(cmd, "`vertex` must be a point [x, y, z] at or near the corner to move"))?;
    let (body, corner) = corner_near(s, at, str_(p, "body"), cmd, "vertex")?;
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    let dest = match (given("to"), given("offset")) {
        (true, true) => return Err(bad(cmd, "give `to` or `offset`, not both")),
        (false, false) => return Err(bad(cmd, "give `to` (a point) or `offset` ([dx, dy, dz])")),
        (true, false) => Dest::To(p.get("to").and_then(vec3).ok_or_else(|| bad(cmd, "`to` must be a point [x, y, z]"))?),
        (false, true) => Dest::Offset(p.get("offset").and_then(vec3).ok_or_else(|| bad(cmd, "`offset` must be [dx, dy, dz]"))?),
    };
    vertex_feature(s, p, cmd, body, corner, dest)
}

fn snap_vertex(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.snap_vertex";
    let at = p.get("vertex").and_then(vec3).ok_or_else(|| bad(cmd, "`vertex` must be a point [x, y, z] at or near the corner to move"))?;
    let target = p.get("target").and_then(vec3).ok_or_else(|| bad(cmd, "`target` must be a point [x, y, z] at or near the corner to move onto"))?;
    let (body, corner) = corner_near(s, at, str_(p, "body"), cmd, "vertex")?;
    let (target_body, to) = corner_near(s, target, str_(p, "target_body"), cmd, "target")?;
    vertex_feature(s, p, cmd, body, corner, Dest::Corner(target_body, to))
}

fn rotate_face(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.rotate_face";
    let raw = p.get("face").ok_or_else(|| bad(cmd, "`face` must be a point [x, y, z] on the face or a face name"))?;
    let face = super::face::face_ref(s, raw, str_(p, "body"), cmd)?;
    let picked = super::face::faces_body(s, p, std::slice::from_ref(raw), &[face]);
    let angle = req_expr(cmd, p, "angle")?;
    check_expr(s, &angle, Kind::Angle, cmd, "angle")?;
    let (origin, axis, axis_faces) = match (p.get("axis_edge").filter(|v| !v.is_null()), p.get("axis").filter(|v| !v.is_null())) {
        (Some(_), Some(_)) => return Err(bad(cmd, "give `axis_edge` or `axis`, not both")),
        (None, None) => return Err(bad(cmd, "give `axis_edge` (a point on a straight edge) or `axis` ({origin, dir})")),
        (Some(v), None) => {
            let at = vec3(v).ok_or_else(|| bad(cmd, "`axis_edge` must be a point [x, y, z] on a straight edge"))?;
            let st = s.model.state();
            // The edge on the face's own body when there is one there, else on any body.
            let mut best: Option<(String, Vec3, Vec3, f64)> = None;
            let own = picked.body.clone().or_else(|| super::face::bodies_on_boundary(&st, face).into_iter().next());
            let own = own.as_deref();
            for pass in [true, false] {
                for b in st.bodies.iter().filter(|b| !pass || own.is_none_or(|n| b.name == n)) {
                    if let Some(e) = solidcraft_doc::kernel::nearest_straight_edge(&b.body, at)
                        && best.as_ref().is_none_or(|(.., bd)| e.2 < *bd)
                    {
                        best = Some((b.name.clone(), e.0, e.1, e.2));
                    }
                }
                if best.as_ref().is_some_and(|(.., d)| *d <= 1e-6 + 1e-3) {
                    break;
                }
            }
            let (edge_body, start, end, _) = best.ok_or_else(|| bad(cmd, "there is no straight edge near `axis_edge`"))?;
            let eb = st.body(&edge_body).ok_or_else(|| bad(cmd, format!("no body `{edge_body}`")))?;
            let fb = own.and_then(|n| st.body(n)).unwrap_or(eb);
            // A positive angle turns the face outward about its edge: the direction is chosen
            // once, here, and saved.
            let along = end - start;
            let axis = solidcraft_doc::kernel::outward_axis(&fb.body, face, start, along).unwrap_or(along);
            // On the face's own body the axis follows the edge's faces after earlier edits.
            let faces = match solidcraft_doc::kernel::edge_faces(&eb.body, at) {
                Some((.., faces)) if Some(edge_body.as_str()) == own => faces.into_iter().map(FacePick).collect(),
                _ => Vec::new(),
            };
            (start, axis, faces)
        }
        (None, Some(v)) => {
            let origin = v.get("origin").and_then(vec3).ok_or_else(|| bad(cmd, "`axis.origin` must be a point [x, y, z]"))?;
            let dir = v.get("dir").and_then(vec3).ok_or_else(|| bad(cmd, "`axis.dir` must be a direction [x, y, z]"))?;
            (origin, dir, Vec::new())
        }
    };
    if axis == Vec3::ZERO {
        return Err(bad(cmd, "the axis needs a direction"));
    }
    let body = picked.body.clone().map(BodyName);
    add_face_feature(
        &picked,
        s,
        p,
        FeatureKind::RotateFace { face: FacePick(face), origin: Position(origin), axis: Dir(axis), angle, axis_faces, body },
    )
}

fn bevel_planar(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.bevel_planar";
    let distance = req_expr(cmd, p, "distance")?;
    check_expr(s, &distance, Kind::Length, cmd, "distance")?;
    let value = s.doc.eval(&distance, Kind::Length).map_err(|e| bad(cmd, format!("distance: {e}")))?;
    if !(value > 0.0) {
        return Err(bad(cmd, "`distance` must be a positive length"));
    }
    let picked = p.get("edges").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    let (edges, body) = if picked {
        let picks = super::features::edge_points(s, p, cmd)?;
        (picks.points, picks.body.or_else(|| str_(p, "body").map(str::to_string)))
    } else {
        let st = s.model.state();
        let body = match str_(p, "body") {
            Some(n) if st.body(n).is_some() => n.to_string(),
            Some(n) => return Err(bad(cmd, format!("no body `{n}`"))),
            None if st.bodies.len() == 1 => st.bodies.first().map(|b| b.name.clone()).unwrap_or_default(),
            None => return Err(bad(cmd, "give `body` to bevel every edge of it, or pick `edges`")),
        };
        (Vec::new(), Some(body))
    };
    // What each edge gets, worked out on the body as it is now, for the reply.
    let st = s.model.state();
    let target = match &body {
        Some(n) => st.body(n),
        None => edges
            .first()
            .and_then(|e| st.bodies.iter().find(|b| solidcraft_doc::kernel::nearest_straight_edge(&b.body, *e).is_some_and(|x| x.2 < 1e-6))),
    };
    let applied = match target {
        Some(b) => {
            let picks = (!edges.is_empty()).then_some(edges.as_slice());
            solidcraft_doc::kernel::bevel_planar(&b.body, picks, value).map(|(_, a)| a).map_err(|e| bad(cmd, e.to_string()))?
        }
        None => Vec::new(),
    };
    let mut out =
        add_feature(s, p, FeatureKind::BevelPlanar { edges: edges.into_iter().map(Position).collect(), distance, body: body.map(BodyName) })?;
    let short: Vec<AppliedDistance> =
        applied.into_iter().filter(|(_, d)| *d < value).map(|(e, distance)| AppliedDistance { edge: [e.x, e.y, e.z], distance }).collect();
    if !short.is_empty() {
        out["distances_applied"] = serde_json::to_value(short).map_err(|e| crate::EngineError::Internal(cmd.into(), e.to_string()))?;
    }
    Ok(out)
}

/// The corners of body `body` near each of `at`, exact: `(body, corners)`. With no body named,
/// the body with the corner nearest the first point.
fn corners_near(s: &Session, at: &[Vec3], body: Option<&str>, cmd: &str) -> Result<(String, Vec<Vec3>)> {
    let first = at.first().copied().ok_or_else(|| bad(cmd, "give at least one corner"))?;
    let (name, _) = corner_near(s, first, body, cmd, "vertices")?;
    let mut out = Vec::with_capacity(at.len());
    for p in at {
        let (_, c) = corner_near(s, *p, Some(&name), cmd, "vertices")?;
        if !out.contains(&c) {
            out.push(c);
        }
    }
    Ok((name, out))
}

/// A 3 x 4 affine map from 3 or 4 rows of 4 numbers (a 4th row must be 0, 0, 0, 1).
fn matrix_rows(v: &Value, cmd: &str) -> Result<Vec<f64>> {
    let shape = || bad(cmd, "`matrix` must be 3 or 4 rows of 4 numbers (a 4th row 0, 0, 0, 1)");
    let rows = v.as_array().filter(|r| r.len() == 3 || r.len() == 4).ok_or_else(shape)?;
    let mut out = Vec::with_capacity(16);
    for row in rows {
        let r = row.as_array().filter(|r| r.len() == 4).ok_or_else(shape)?;
        for x in r {
            out.push(x.as_f64().filter(|x| x.is_finite()).ok_or_else(shape)?);
        }
    }
    if out.len() == 16 {
        if out.get(12..) != Some(&[0.0, 0.0, 0.0, 1.0][..]) {
            return Err(shape());
        }
        out.truncate(12);
    }
    Ok(out)
}

fn move_vertices(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.move_vertices";
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    let forms = ["moves", "vertices", "edge", "face"].iter().filter(|k| given(k)).count();
    if forms != 1 {
        return Err(bad(cmd, "give exactly one of `moves`, `vertices`, `edge` and `face`"));
    }
    let body_arg = str_(p, "body");
    let (body, corners, to) = if given("moves") {
        let list = p
            .get("moves")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty() && a.len() <= 10_000)
            .ok_or_else(|| bad(cmd, "`moves` must list 1 to 10000 {vertex, to}"))?;
        let mut at = Vec::with_capacity(list.len());
        let mut to = Vec::with_capacity(list.len());
        for m in list {
            at.push(m.get("vertex").and_then(vec3).ok_or_else(|| bad(cmd, "each move needs `vertex`: [x, y, z]"))?);
            to.push(m.get("to").and_then(vec3).ok_or_else(|| bad(cmd, "each move needs `to`: [x, y, z]"))?);
        }
        if ["offset", "matrix", "target"].iter().any(|k| given(k)) {
            return Err(bad(cmd, "`moves` gives each target; leave out `offset`, `matrix` and `target`"));
        }
        let (body, corners) = corners_near(s, &at, body_arg, cmd)?;
        if corners.len() != at.len() {
            return Err(bad(cmd, "two moves pick the same corner"));
        }
        (body, corners, to)
    } else {
        let (body, corners) = if given("vertices") {
            let list = p
                .get("vertices")
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty() && a.len() <= 10_000)
                .ok_or_else(|| bad(cmd, "`vertices` must list 1 to 10000 points"))?;
            let at: Vec<Vec3> =
                list.iter().map(|v| vec3(v).ok_or_else(|| bad(cmd, "each of `vertices` must be [x, y, z]"))).collect::<Result<_>>()?;
            corners_near(s, &at, body_arg, cmd)?
        } else if given("edge") {
            let at = p.get("edge").and_then(vec3).ok_or_else(|| bad(cmd, "`edge` must be a point [x, y, z] on a straight edge"))?;
            let st = s.model.state();
            let mut best: Option<(String, Vec3, Vec3, f64)> = None;
            for b in st.bodies.iter().filter(|b| body_arg.is_none_or(|n| b.name == n)) {
                if let Some(e) = solidcraft_doc::kernel::nearest_straight_edge(&b.body, at)
                    && best.as_ref().is_none_or(|(.., d)| e.2 < *d)
                {
                    best = Some((b.name.clone(), e.0, e.1, e.2));
                }
            }
            let (name, a, b, _) = best.ok_or_else(|| bad(cmd, "there is no straight edge near `edge`"))?;
            (name, vec![a, b])
        } else {
            let raw = p.get("face").ok_or_else(|| bad(cmd, "`face` must be a point [x, y, z] on a flat face or a face name"))?;
            let face = super::face::face_ref(s, raw, body_arg, cmd)?;
            let picked = super::face::faces_body(s, p, std::slice::from_ref(raw), &[face]);
            let st = s.model.state();
            let name = picked
                .body
                .or_else(|| super::face::bodies_on_boundary(&st, face).into_iter().next())
                .ok_or_else(|| bad(cmd, "there is no body at `face`"))?;
            let b = st.body(&name).ok_or_else(|| bad(cmd, format!("no body `{name}`")))?;
            let corners = solidcraft_doc::kernel::face_corners(&b.body, face).map_err(|e| bad(cmd, e.to_string()))?;
            (name, corners)
        };
        let ways = ["offset", "matrix", "target"].iter().filter(|k| given(k)).count();
        if ways != 1 {
            return Err(bad(cmd, "give exactly one of `offset`, `matrix` and `target` with `vertices`, `edge` or `face`"));
        }
        if given("target") {
            // The picked corner nearest the target lands on it; the others move with it.
            let target = p.get("target").and_then(vec3).ok_or_else(|| bad(cmd, "`target` must be a point [x, y, z] at or near a corner"))?;
            let (_, onto) = corner_near(s, target, str_(p, "target_body"), cmd, "target")?;
            let nearest = corners.iter().copied().min_by(|a, b| a.dist(onto).total_cmp(&b.dist(onto))).unwrap_or(onto);
            let d = onto - nearest;
            return vertices_feature(s, p, cmd, body, corners, Vec::new(), Some(Dir(d)), Vec::new());
        }
        if given("offset") {
            let d = p.get("offset").and_then(vec3).ok_or_else(|| bad(cmd, "`offset` must be [dx, dy, dz]"))?;
            return vertices_feature(s, p, cmd, body, corners, Vec::new(), Some(Dir(d)), Vec::new());
        }
        let m = matrix_rows(p.get("matrix").unwrap_or(&Value::Null), cmd)?;
        return vertices_feature(s, p, cmd, body, corners, Vec::new(), None, m);
    };
    vertices_feature(s, p, cmd, body, corners, to, None, Vec::new())
}

/// Add the Move Vertices feature: each corner stored by the faces around it.
#[allow(clippy::too_many_arguments)]
fn vertices_feature(
    s: &mut Session,
    p: &Value,
    cmd: &str,
    body: String,
    corners: Vec<Vec3>,
    to: Vec<Vec3>,
    offset: Option<Dir>,
    matrix: Vec<f64>,
) -> Result<Value> {
    if offset.is_some_and(|d| d.0 == Vec3::ZERO) {
        return Err(bad(cmd, "the offset is zero: the corners are already there"));
    }
    let st = s.model.state();
    let b = st.body(&body).ok_or_else(|| bad(cmd, format!("no body `{body}`")))?;
    let mut corner_faces = Vec::new();
    let mut face_counts = Vec::with_capacity(corners.len());
    for c in &corners {
        let faces = solidcraft_doc::kernel::corner_faces(&b.body, *c).map_err(|e| bad(cmd, e.to_string()))?;
        face_counts.push(u32::try_from(faces.len()).unwrap_or(0));
        corner_faces.extend(faces.into_iter().map(FacePick));
    }
    add_feature(
        s,
        p,
        FeatureKind::MoveVertices {
            corners: corners.into_iter().map(Position).collect(),
            corner_faces,
            face_counts,
            to: to.into_iter().map(Position).collect(),
            offset,
            matrix,
            body: Some(BodyName(body)),
        },
    )
}

fn split_face_line(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.split_face_line";
    let raw = p.get("face").ok_or_else(|| bad(cmd, "`face` must be a point [x, y, z] on a flat face or a face name"))?;
    let face = super::face::face_ref(s, raw, str_(p, "body"), cmd)?;
    let picked = super::face::faces_body(s, p, std::slice::from_ref(raw), &[face]);
    let from = p.get("from").and_then(vec3).ok_or_else(|| bad(cmd, "`from` must be a point [x, y, z] on the face's boundary"))?;
    let to = p.get("to").and_then(vec3).ok_or_else(|| bad(cmd, "`to` must be a point [x, y, z] on the face's boundary"))?;
    if from == to {
        return Err(bad(cmd, "`from` and `to` are the same point"));
    }
    let body = picked.body.clone().map(BodyName);
    add_face_feature(&picked, s, p, FeatureKind::SplitFaceLine { face: FacePick(face), from: Position(from), to: Position(to), body })
}

fn clearance_cut(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.clearance_cut";
    let body = str_(p, "body").ok_or_else(|| bad(cmd, "`body` must name the body to cut"))?.to_string();
    let by = string_list(cmd, p, "by")?;
    if by.is_empty() || by.len() > 1000 {
        return Err(bad(cmd, "`by` must list 1 to 1000 bodies"));
    }
    if by.contains(&body) {
        return Err(bad(cmd, "`by` must not list the body being cut"));
    }
    let gap = req_expr(cmd, p, "gap")?;
    check_expr(s, &gap, Kind::Length, cmd, "gap")?;
    let value = s.doc.eval(&gap, Kind::Length).map_err(|e| bad(cmd, format!("gap: {e}")))?;
    if !(value > 0.0) {
        return Err(bad(cmd, "`gap` must be a positive length"));
    }
    // Each body is grown here first, so a gap it cannot take is refused naming it.
    let st = s.model.state();
    if st.body(&body).is_none() {
        return Err(bad(cmd, format!("no body `{body}`")));
    }
    for name in &by {
        let b = st.body(name).ok_or_else(|| bad(cmd, format!("no body `{name}`")))?;
        if let Err(e) = solidcraft_doc::kernel::offset_tool(&b.body, None, value, None) {
            return Err(bad(cmd, format!("`{name}` cannot be grown by the {value} mm gap, so it cannot cut a seam: {e}")));
        }
    }
    add_feature(
        s,
        p,
        FeatureKind::Combine {
            target: body.into(),
            tools: by.into_iter().map(BodyName).collect(),
            operation: solidcraft_doc::Operation::Cut,
            keep_tools: true,
            offset: Some(gap),
            offset_edges: solidcraft_doc::OffsetEdges::Sharp,
            offset_faces: Vec::new(),
            offset_radius: None,
        },
    )
}

/// What `solid.align` says when `axes` is not three booleans, or when none is true.
pub(crate) const AXES_SHAPE: &str = "`axes` must be [x, y, z] booleans";
pub(crate) const AXES_NONE: &str = "`axes` must enable at least one of X, Y and Z";

/// `axes` as `solid.align` reads it: three booleans, one per world axis, at least one of them
/// true; the message is the handler's.
pub(crate) fn axes_mask(v: &Value) -> std::result::Result<[bool; 3], &'static str> {
    let a = v.as_array().filter(|a| a.len() == 3).ok_or(AXES_SHAPE)?;
    let mut mask = [false; 3];
    for (slot, v) in mask.iter_mut().zip(a) {
        *slot = v.as_bool().ok_or(AXES_SHAPE)?;
    }
    if !mask.iter().any(|on| *on) {
        return Err(AXES_NONE);
    }
    Ok(mask)
}

/// `axes`: three booleans, one per world axis, for a point-to-point Align.
/// `None` when the call does not restrict the move.
fn axes_param(p: &Value, cmd: &str) -> Result<Option<[bool; 3]>> {
    let Some(v) = p.get("axes").filter(|v| !v.is_null()) else { return Ok(None) };
    let mask = axes_mask(v).map_err(|why| bad(cmd, why))?;
    Ok((mask != [true; 3]).then_some(mask))
}

/// An Align side given as a point (`from` or `to`), as the handler reads it.
pub(crate) enum SidePoint {
    /// The text `origin` (any case): the world origin.
    Origin,
    /// `{snap?, at}`: the nearest `snap` (vertex unless the object says another) to `at`.
    Snap { at: Vec3, kind: String },
    /// `[x, y, z]`.
    Point(Vec3),
}

/// The side `pk` (`from` or `to`) as a point, with the handler's message when it is none of the
/// forms; `fk` is the face key beside it (`from_face`).
pub(crate) fn side_point(v: Option<&Value>, pk: &str, fk: &str) -> std::result::Result<SidePoint, String> {
    // The origin point.
    if v.and_then(Value::as_str).is_some_and(|o| o.eq_ignore_ascii_case("origin")) {
        return Ok(SidePoint::Origin);
    }
    // A snap point: {snap: vertex|edge_mid|face_center|circle_center, at: [x,y,z]}.
    if let Some(o) = v.filter(|v| v.is_object()) {
        let at = o.get("at").and_then(vec3).ok_or_else(|| format!("`{pk}.at` must be [x, y, z]"))?;
        let kind = o.get("snap").and_then(Value::as_str).unwrap_or("vertex").to_string();
        return Ok(SidePoint::Snap { at, kind });
    }
    v.and_then(vec3).map(SidePoint::Point).ok_or_else(|| format!("give `{pk}`, `{fk}` or `{pk}_plane` ([x, y, z], \"origin\", or a plane)"))
}

fn align(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.align";
    let bodies = string_list(cmd, p, "bodies")?;
    if bodies.is_empty() {
        return Err(bad(cmd, "`bodies` must list the bodies to move"));
    }
    {
        let st = s.model.state();
        if let Some(b) = bodies.iter().find(|b| st.body(b).is_none()) {
            return Err(bad(cmd, format!("no body `{b}`")));
        }
    }
    // Picks and snaps are where the view shows them (the world); the feature moves the bodies
    // in their component's frame, so both ends go into the first moved body's frame. A body
    // picked in another placed component (aligning two imported parts) is found where it
    // is shown, not where its own frame has it.
    let frame = s
        .placed_document()
        .body_frames_with_source(&s.model.state())
        .into_iter()
        .find(|(world, own, ..)| *world == bodies[0] || *own == bodies[0])
        .map(|(.., m)| m);
    let inverse = frame.and_then(|m| solidcraft_doc::mat_inverse(&m)).unwrap_or(solidcraft_doc::IDENTITY);
    // A side is a plane (`from_plane`/`to_plane`: XY|XZ|YZ, a construction or offset plane, or
    // {origin, normal}), kept as a plane so the bodies follow it when it moves; or a point and, for
    // a face, its normal.
    let plane = |s: &Session, key: &str| -> Result<Option<solidcraft_doc::PlaneRef>> {
        p.get(key).map(|_| super::features::plane_param(s, p.get(key), cmd)).transpose()
    };
    let (from_plane, to_plane) = (plane(s, "from_plane")?, plane(s, "to_plane")?);
    // Or a frame (#6257), found again when the feature is evaluated.
    let (from_frame, to_frame) = (align_frame(s, p, "from", &bodies)?, align_frame(s, p, "to", &bodies)?);
    // A target on the bodies that move would move away with them: it must be found the same
    // without them.
    if let Some(fr @ AlignFrame::Origin { .. }) = &to_frame {
        let st = s.model.state();
        let mut rest = (*st).clone();
        rest.bodies.retain(|b| !bodies.contains(&b.name));
        let same = |(a, n): (Vec3, Vec3), (b, m): (Vec3, Vec3)| a.dist(b) <= 1e-9 * (1.0 + a.len()) && n.dot(m) > 1.0 - 1e-12;
        if !matches!((fr.resolve(&s.doc, &st), fr.resolve(&s.doc, &rest)), (Ok(a), Ok(b)) if same(a, b)) {
            return Err(bad(cmd, "`to_frame` is on a body that moves: pick the target on another body or on a sketch"));
        }
    }
    // Worked out from the plane or the frame when the feature is evaluated.
    let held = |plane: &Option<solidcraft_doc::PlaneRef>, frame: &Option<AlignFrame>| plane.is_some() || frame.is_some();
    let world_pick = |s: &Session, pk: &str, fk: &str, held: bool| -> Result<(Vec3, Option<Vec3>)> {
        if held {
            if p.get(pk).is_some() || p.get(fk).is_some() {
                return Err(bad(cmd, format!("give `{pk}_plane` or `{pk}`/`{fk}`, not both")));
            }
            return Ok((Vec3::ZERO, None));
        }
        if let Some(fp) = p.get(fk).and_then(vec3) {
            let n = super::face::face_normal_world(s, fp).ok_or_else(|| bad(cmd, format!("`{fk}` must be on a planar face")))?;
            return Ok((fp, Some(n)));
        }
        match side_point(p.get(pk), pk, fk).map_err(|why| bad(cmd, why))? {
            SidePoint::Origin => Ok((Vec3::ZERO, None)),
            SidePoint::Snap { at, kind } => {
                snap_point(&*s.world_state()?, &kind, at).map(|q| (q, None)).ok_or_else(|| bad(cmd, format!("no {kind} to snap to near `{pk}`")))
            }
            SidePoint::Point(v) => Ok((v, None)),
        }
    };
    let pick = |s: &Session, pk: &str, fk: &str, held: bool| -> Result<(Vec3, Option<Vec3>)> {
        let (at, n) = world_pick(s, pk, fk, held)?;
        if held {
            return Ok((at, n));
        }
        Ok((solidcraft_doc::apply_point(&inverse, at), n.and_then(|n| solidcraft_doc::apply_vector(&inverse, n).normalized())))
    };
    let (from, from_normal) = pick(s, "from", "from_face", held(&from_plane, &from_frame))?;
    let (to, to_normal) = pick(s, "to", "to_face", held(&to_plane, &to_frame))?;
    // A turn about the target's direction after the move.
    let angle = expr(p, "angle");
    if let Some(a) = &angle {
        check_expr(s, a, Kind::Angle, cmd, "angle")?;
        if to_normal.is_none() && !held(&to_plane, &to_frame) {
            return Err(bad(cmd, "`angle` turns about the target's direction: give `to_frame`, `to_face` or `to_plane`"));
        }
    }
    // Faces turn only to meet another face, a plane or a frame; a plane's normal and a frame's z
    // are read when evaluated. A target face's normal is also the axis of an `angle`.
    let (from_normal, to_normal) = match (from_normal, to_normal) {
        (Some(a), Some(b)) => (Some(a), Some(b)),
        (a, b) if held(&from_plane, &from_frame) || held(&to_plane, &to_frame) || angle.is_some() => (a, b),
        _ => (None, None),
    };
    let axes = axes_param(p, cmd)?;
    if axes.is_some() && (held(&from_plane, &from_frame) || held(&to_plane, &to_frame) || from_normal.is_some() || to_normal.is_some()) {
        return Err(bad(
            cmd,
            "`axes` applies to point-to-point alignment: leave out `from_face`, `to_face`, `from_plane`, `to_plane`, `from_frame` and `to_frame`",
        ));
    }
    // The directions are stored in the same frame as `from`/`to` (the first moved body's frame).
    let axes = axes.map(|mask| {
        mask.into_iter()
            .zip([Vec3::X, Vec3::Y, Vec3::Z])
            .filter(|&(on, _)| on)
            .map(|(_, world)| Dir(solidcraft_doc::apply_vector(&inverse, world).normalized().unwrap_or(world)))
            .collect::<Vec<_>>()
    });
    let flip = bool_(p, "flip").unwrap_or(false);
    add_feature(
        s,
        p,
        FeatureKind::Align {
            bodies: bodies.into_iter().map(BodyName).collect(),
            from: Position(from),
            to: Position(to),
            from_normal: from_normal.map(Dir),
            to_normal: to_normal.map(Dir),
            flip,
            from_plane,
            to_plane,
            axes,
            from_frame,
            to_frame,
            angle,
        },
    )
}

/// The longest sketch point or curve id an Align frame takes.
pub(crate) const MAX_SKETCH_ID: usize = 256;

/// The point or curve of an Align `{sketch, point|curve}` frame: an id of 1 to
/// [`MAX_SKETCH_ID`] characters. `None` when the frame gives both, neither or an id that is not
/// one.
pub(crate) enum SketchFrameId {
    Point(String),
    Curve(String),
}

pub(crate) fn sketch_frame_id(v: &Value) -> Option<SketchFrameId> {
    let id = |k: &str| str_(v, k).filter(|n| !n.is_empty() && n.chars().count() <= MAX_SKETCH_ID).map(str::to_string);
    match (id("point"), id("curve")) {
        (Some(point), None) => Some(SketchFrameId::Point(point)),
        (None, Some(curve)) => Some(SketchFrameId::Curve(curve)),
        _ => None,
    }
}

/// An Align side's frame (#6257), `<key>_frame`: a joint origin as `joint.create` takes one, or a
/// sketch point or the centre of a sketch circle, arc or ellipse (`{sketch, point|curve}`), on the
/// moved bodies' component (all of them on one, placed once). It takes the place of `<key>`,
/// `<key>_face` and `<key>_plane`, and is checked to resolve now.
fn align_frame(s: &Session, p: &Value, key: &str, bodies: &[String]) -> Result<Option<AlignFrame>> {
    let cmd = "solid.align";
    let fk = format!("{key}_frame");
    let Some(v) = p.get(&fk).filter(|v| !v.is_null()) else { return Ok(None) };
    if let Some(other) = [key.to_string(), format!("{key}_face"), format!("{key}_plane")].into_iter().find(|k| p.get(k).is_some()) {
        return Err(bad(cmd, format!("give `{fk}` or `{other}`, not both")));
    }
    let st = s.model.state();
    let (frame, on) = match v.get("sketch") {
        Some(sk) => {
            let sketch = super::features::sketch_id(s, Some(sk), cmd, &fk)?;
            let frame = match sketch_frame_id(v) {
                Some(SketchFrameId::Point(point)) => AlignFrame::SketchPoint { sketch: SketchId(sketch), point },
                Some(SketchFrameId::Curve(curve)) => AlignFrame::SketchCurve { sketch: SketchId(sketch), curve },
                None => return Err(bad(cmd, format!("`{fk}`: a sketch frame takes `point` or `curve` (an id of 1 to {MAX_SKETCH_ID} characters)"))),
            };
            (frame, s.doc.feature(sketch).map_or(0, |f| f.component))
        }
        None => {
            // On its part, in the part's own coordinates: the same in every copy of a
            // sub-assembly the part is in, wherever it was picked.
            let picked = super::joints::origin_param(s, Some(v), cmd)?;
            let origin = solidcraft_doc::joints::JointOrigin::new(picked.part(), picked.snap);
            let on = super::joints::component_of(s, origin.occurrence);
            (AlignFrame::Origin { origin: Box::new(origin) }, on)
        }
    };
    // The move is worked out in that component's coordinates: every body must be in it, and a
    // component placed twice would not say which placement the picks were made in.
    if bodies.iter().any(|b| st.body(b).map_or(0, |b| s.doc.model_body_component(b)) != on) {
        return Err(bad(cmd, format!("not supported yet: `{fk}` on another component than the bodies")));
    }
    if on != 0 && s.doc.occurrences.iter().filter(|o| o.component == on).count() != 1 {
        return Err(bad(cmd, format!("not supported yet: `{fk}` on a component placed more than once")));
    }
    frame.resolve(&s.doc, &st).map_err(|e| bad(cmd, format!("`{fk}`: {e}")))?;
    Ok(Some(frame))
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.remove";
    let bodies = string_list(cmd, p, "bodies")?;
    if bodies.is_empty() {
        return Err(bad(cmd, "`bodies` must list bodies"));
    }
    let st = s.model.state();
    if let Some(b) = bodies.iter().find(|b| st.body(b).is_none()) {
        return Err(bad(cmd, format!("no body `{b}`")));
    }
    add_feature(s, p, FeatureKind::Remove { bodies: bodies.into_iter().map(BodyName).collect() })
}

#[cfg(test)]
#[path = "features_more_tests.rs"]
mod tests;

/// A snap point near `at` on the model: the nearest vertex, edge midpoint, planar face's centre
/// or circular edge's centre (the end of a cylindrical face) of the placed model `st`.
pub(crate) fn snap_point(st: &solidcraft_doc::ModelState, kind: &str, at: Vec3) -> Option<Vec3> {
    let near = |pts: Vec<Vec3>| pts.into_iter().min_by(|a, b| a.dist(at).total_cmp(&b.dist(at)));
    match kind {
        "vertex" => near(
            st.bodies
                .iter()
                .flat_map(|b| b.mesh().edges.iter().flat_map(|e| [e.first().copied(), e.last().copied()]).flatten().collect::<Vec<_>>())
                .collect(),
        ),
        "edge_mid" => {
            let d = |e: &solidcraft_doc::kernel::EdgeInfo| e.points.windows(2).map(|w| at.dist_to_segment(w[0], w[1])).fold(f64::MAX, f64::min);
            st.bodies
                .iter()
                .filter_map(|b| b.body.edges((b.body.size() * 2e-3).max(1e-3)).ok())
                .flatten()
                .min_by(|a, b| d(a).total_cmp(&d(b)))
                .map(|e| e.mid)
        }
        "face_center" => st.bodies.iter().find_map(|b| {
            let i = solidcraft_doc::appearance::face_index_at(b, at)?;
            b.body.faces((b.body.size() * 2e-3).max(1e-3)).ok()?.into_iter().find(|f| f.index == i).map(|f| f.centroid)
        }),
        "circle_center" => st.bodies.iter().find_map(|b| {
            let c = solidcraft_doc::kernel::cylinder_face_at(&b.body, at)?;
            let along = (at - c.axis_point).dot(c.axis);
            let end = if (along - c.start).abs() <= (c.end - along).abs() { c.start } else { c.end };
            Some(c.axis_point + c.axis * end)
        }),
        _ => None,
    }
}

fn boundary_fill(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "solid.boundary_fill";
    let tools = string_list(cmd, p, "tools")?;
    let st = s.model.state();
    if tools.is_empty() || tools.len() > 64 || tools.iter().any(|t| st.body(t).is_none()) {
        return Err(bad(cmd, "`tools` must list 1…64 bodies"));
    }
    let cells: Vec<Vec3> = p.get("cells").and_then(Value::as_array).map(|a| a.iter().filter_map(vec3).collect()).unwrap_or_default();
    if cells.is_empty() || cells.len() > 1000 {
        return Err(bad(cmd, "`cells` must list 1…1000 points [x, y, z], one inside each cell"));
    }
    // Planes that also bound the cells: origin planes or construction planes, by name.
    let mut planes = Vec::new();
    for name in string_list(cmd, p, "planes")? {
        planes.push(super::features::plane_param(s, Some(&Value::String(name)), cmd)?);
    }
    if tools.len() + planes.len() > 64 {
        return Err(bad(cmd, "`tools` and `planes` together must list at most 64"));
    }
    let operation = super::features::operation(p, cmd)?;
    add_feature(
        s,
        p,
        FeatureKind::BoundaryFill {
            tools: tools.into_iter().map(BodyName).collect(),
            planes,
            cells: cells.into_iter().map(Position).collect(),
            operation,
            remove_tools: bool_(p, "remove_tools").unwrap_or(false),
        },
    )
}

/// A Coil axis saved as the edge of a picked placement (`{type: placed_edge, …}`), checked to
/// resolve as the Coil reads it; `None` for any other form of `axis`.
/// With `height_measure: overall`, the centre-line height that gives the coil that height end
/// to end (#20736). The section reaches past the helix's centre line at both ends by as much as it
/// reaches along the axis: in a plane through the axis (axial ends) that is the section's size; across
/// the wire (square ends) it is the size times the cosine of the pitch angle, the wire's slope at the
/// section's centre. `None` for the centre-line height, as `height` gives it.
fn overall_height(s: &Session, p: &Value, cmd: &str, profile_mode: bool, height: Option<Expr>, pitch: Option<&Expr>) -> Result<Option<Expr>> {
    match str_(p, "height_measure").map(str::to_ascii_lowercase).as_deref() {
        None | Some("center_line" | "centre_line") => return Ok(None),
        Some("overall") => {}
        Some(o) => return Err(bad(cmd, format!("unknown height measure `{o}` (center_line or overall)"))),
    }
    if profile_mode {
        return Err(bad(cmd, "`height_measure: overall` does not apply with `sketch`: give the sketch's coil its centre-line height"));
    }
    let Some(h) = height else { return Err(bad(cmd, "`height_measure: overall` needs `height`")) };
    let unit = typed_length_unit(s);
    let size = req_expr(cmd, p, "section_size")?;
    let square = str_(p, "end_cut").is_some_and(|c| c.eq_ignore_ascii_case("square"));
    if !square {
        let [h, size] = length_operands(s, [(&h, &unit), (&size, &unit)]);
        return Ok(Some(format!("({h}) - ({size})").into()));
    }
    // Square ends: the pitch angle needs the pitch, which with `revolutions` would itself come from
    // the height this works out.
    let Some(pitch) = pitch else {
        return Err(bad(cmd, "`height_measure: overall` with square ends needs `pitch` beside `height`"));
    };
    let diameter = req_expr(cmd, p, "diameter")?;
    let position = match str_(p, "section_position").map(str::to_ascii_lowercase).as_deref() {
        Some("inside") => "-1",
        Some("outside") => "1",
        _ => "0",
    };
    let [h, size, pitch, diameter] = length_operands(s, [(&h, &unit), (&size, &unit), (pitch, &unit), (&diameter, &unit)]);
    // The section's centre runs round a circle of diameter `diameter + position * size`.
    Ok(Some(format!("({h}) - ({size}) / sqrt(1 + (({pitch}) / (pi * (({diameter}) + {position} * ({size}))))^2)").into()))
}

pub(crate) fn coil_placed_edge(s: &Session, v: Option<&Value>, cmd: &str) -> Result<Option<solidcraft_doc::construct::GeoRef>> {
    let Some(value) = v.filter(|axis| str_(axis, "type") == Some("placed_edge")) else { return Ok(None) };
    let geo = super::construct::geo(s, Some(value), cmd, "axis")?;
    solidcraft_doc::construct::model_axis_in(Some(&s.placed_document()), &s.model.state(), &geo, s.active_component)
        .map_err(|error| bad(cmd, format!("`axis`: {error}")))?;
    Ok(Some(geo))
}
