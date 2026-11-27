//! Contracts for five commands in `cmd/features_more.rs` (#12655, #2829): Rib, Web, Remove,
//! Boundary Fill and Replace Face. Each adds a feature and returns `add_feature`'s reply, a
//! [`super::features::FeatureResult`].
//!
//! The handlers read their parameters from the raw JSON, so each key here reads as its handler
//! reads it and fails with the handler's message. Whether a sketch, a curve or a body exists, and
//! whether a value evaluates and fits the part, stay the handlers' to check. Where a handler
//! ignores a key of the wrong type (a `flip` that isn't true or false, an item of `cells` that
//! isn't a point, which Boundary Fill skips), the contract refuses it.

use std::borrow::Cow;

use super::features::FeatureResult;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::check::whole;
use super::config::NameList;
use super::motion::require;
use super::types::{
    AngleExpr, CoilAxis, CoilEndCutParam, CoilHeightMeasureParam, CoilSectionParam, CoilSectionPositionParam, DomeShapeParam, EmbossFacePoint,
    EmbossModeParam, FaceRef, FeatureCommon, IdOrName, LengthExpr, NumberExpr, OperationParam, PlaneParam, Point3, PointExpr3, ProfilesParam,
    RibDirectionParam, SketchRef, StringList, TouchingParam, feature_common, present,
};
use crate::params::{self, MAX_STRING_LIST};

/// The most curves a rib or web follows, and the most cells Boundary Fill fills, as
/// `cmd/features_more.rs` reads them.
const MAX_CURVES: usize = 1000;
const MAX_CELLS: usize = 1000;
/// The most tool bodies Boundary Fill takes.
const MAX_TOOLS: usize = 64;
/// The most faces Replace Face moves.
const MAX_FACES: usize = 1000;

/// A list of names read as `params::string_list` reads it (through [`NameList`], with its
/// messages), then held to `range` items with the handler's whole `message` for any other count.
/// `string_list` reads `null` as no names, so `null` gets that message too.
pub(super) fn names_in<'de, D: Deserializer<'de>>(d: D, range: std::ops::RangeInclusive<usize>, message: &str) -> Result<Option<NameList>, D::Error> {
    let v = Value::deserialize(d)?;
    let names = if v.is_null() { NameList::default() } else { NameList::deserialize(v).map_err(D::Error::custom)? };
    if range.contains(&names.0.len()) { Ok(Some(names)) } else { Err(D::Error::custom(whole(message))) }
}

/// A list of 1 to `max` names: one name as text, or a list.
pub(super) fn names_schema(description: &str, max: usize) -> Schema {
    json_schema!({
        "description": description,
        "anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": max}]
    })
}

/// Rib's and Web's `curves`: 1 to 1000 sketch curve ids.
fn rib_curves<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NameList>, D::Error> {
    names_in(d, 1..=MAX_CURVES, "`curves` must list 1…1000 sketch curve ids")
}

fn rib_curves_schema(_: &mut SchemaGenerator) -> Schema {
    names_schema("The sketch's open curves, by id: 1 to 1000.", MAX_CURVES)
}

fn curves_required(schema: &mut Schema) {
    require(schema, "curves");
}

/// Add a rib or a web, thin walls from open sketch curves grown until they meet the part. A rib
/// (`solid.rib`) is one wall along a chain of curves, in order; a web (`solid.web`) is one wall
/// along each curve. It joins the part. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = curves_required)]
pub struct RibParams {
    /// The sketch, by id or name. Default: the active sketch, else the last one.
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "IdOrName")]
    pub sketch: Option<IdOrName>,
    // Optional in the type, required in the schema: left out, `null` or empty, the handler
    // refuses the call with its own message.
    #[serde(default, deserialize_with = "rib_curves")]
    #[schemars(schema_with = "rib_curves_schema")]
    pub curves: Option<NameList>,
    /// The wall's thickness: across the sketch plane, or across the curves with `direction:
    /// normal`.
    pub thickness: LengthExpr,
    /// How far the wall grows. Default: until it meets the part.
    #[serde(default)]
    pub depth: Option<LengthExpr>,
    /// True: the wall grows to the other side of the curves. Default: false.
    #[serde(default)]
    pub flip: Option<bool>,
    #[serde(default)]
    pub direction: Option<RibDirectionParam>,
    /// True: the curves' open ends run on in their own direction until they meet the part, so
    /// the wall reaches the face beyond them. Default: false.
    #[serde(default)]
    pub extend: Option<bool>,
    /// What the join makes of pieces that share no face. Default: separate.
    #[serde(default)]
    pub touching: Option<TouchingParam>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// Replace Face's `faces`, read as the handler reads them, with its messages.
#[derive(Debug)]
pub struct ReplaceFaces(pub Vec<Value>);

impl<'de> Deserialize<'de> for ReplaceFaces {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let items = v.as_array().ok_or_else(|| D::Error::custom(whole("`faces` must list points [x, y, z] or face names")))?;
        if items.is_empty() || items.len() > MAX_FACES {
            return Err(D::Error::custom(whole("`faces` must list 1…1000 points")));
        }
        for item in items {
            crate::cmd::face_ref_form(item).map_err(|why| D::Error::custom(whole(why)))?;
        }
        Ok(ReplaceFaces(items.clone()))
    }
}

impl JsonSchema for ReplaceFaces {
    fn schema_name() -> Cow<'static, str> {
        "ReplaceFaces".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let face = generator.subschema_for::<FaceRef>();
        json_schema!({
            "description": "The planar faces to move: 1 to 1000.",
            "type": "array",
            "items": face,
            "minItems": 1,
            "maxItems": MAX_FACES
        })
    }
}

fn faces_and_target(schema: &mut Schema) {
    require(schema, "faces");
    schema.insert("anyOf".into(), json!([{"required": ["target"]}, {"required": ["target_face"]}]));
}

/// Move planar faces onto a plane, or onto the plane of a parallel planar face. `target_face` is
/// read before `target`. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = faces_and_target)]
pub struct ReplaceFaceParams {
    // Optional in the type, required in the schema: left out, the handler refuses the call with
    // its own message.
    #[serde(default)]
    pub faces: Option<ReplaceFaces>,
    /// The plane to move the faces onto.
    #[serde(default)]
    pub target: Option<PlaneParam>,
    /// A point on a planar face, whose plane the faces move onto.
    #[serde(default)]
    pub target_face: Option<Point3>,
    /// The body the faces are on. Default: found from the faces.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// Remove's `bodies`: 1 to 10 000 names.
fn remove_bodies<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NameList>, D::Error> {
    names_in(d, 1..=MAX_STRING_LIST, "`bodies` must list bodies")
}

fn remove_bodies_schema(_: &mut SchemaGenerator) -> Schema {
    names_schema("The bodies, by name: one, or a list of 1 to 10 000.", MAX_STRING_LIST)
}

fn bodies_required(schema: &mut Schema) {
    require(schema, "bodies");
}

/// Remove bodies from the design, from this point in the timeline on. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = bodies_required)]
pub struct RemoveParams {
    // Required in the schema (`bodies_required`), optional in the type, as Rib's `curves`.
    #[serde(default, deserialize_with = "remove_bodies")]
    #[schemars(schema_with = "remove_bodies_schema")]
    pub bodies: Option<NameList>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// The handler's messages for Boundary Fill's `tools` and `cells`.
const TOOLS_MESSAGE: &str = "`tools` must list 1…64 bodies";
const CELLS_MESSAGE: &str = "`cells` must list 1…1000 points [x, y, z], one inside each cell";

/// Boundary Fill's `tools`: 1 to 64 body names.
fn fill_tools<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NameList>, D::Error> {
    names_in(d, 1..=MAX_TOOLS, TOOLS_MESSAGE)
}

/// Boundary Fill's `planes`: up to 64 plane names (the handler checks that each is one).
fn fill_planes<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NameList>, D::Error> {
    names_in(d, 0..=MAX_TOOLS, "`planes` must list at most 64 plane names")
}

fn fill_planes_schema(_: &mut SchemaGenerator) -> Schema {
    // Unlike the tools, no planes at all is allowed: the handler reads `[]` as none.
    json_schema!({
        "description": "Planes that also bound the cells, by name: an origin plane (XY, XZ, YZ) or a construction plane. A plane cuts space like an infinite plane, so it can close an open end of a tool body; a cell lies on the side of each plane its point is on. Up to 64 with the tools.",
        "anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}, "minItems": 0, "maxItems": MAX_TOOLS}]
    })
}

fn fill_tools_schema(_: &mut SchemaGenerator) -> Schema {
    names_schema("The tool bodies whose surfaces bound the cells, by name: 1 to 64.", MAX_TOOLS)
}

/// Boundary Fill's `cells`: 1 to 1000 points, each inside one cell to fill. The handler skips an
/// item that isn't a point and refuses the call only when none is left; the contract refuses
/// any such item.
#[derive(Clone, Debug, PartialEq)]
pub struct FillCells(pub Vec<Value>);

impl<'de> Deserialize<'de> for FillCells {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::Array(points) if (1..=MAX_CELLS).contains(&points.len()) && points.iter().all(|p| params::vec3(p).is_some()) => {
                Ok(FillCells(points))
            }
            _ => Err(D::Error::custom(whole(CELLS_MESSAGE))),
        }
    }
}

impl JsonSchema for FillCells {
    fn schema_name() -> Cow<'static, str> {
        "FillCells".into()
    }
    fn inline_schema() -> bool {
        true
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A point inside each cell to fill, 1 to 1000. A cell is a region inside some of the tools and outside the rest.",
            "type": "array",
            "items": generator.subschema_for::<Point3>(),
            "minItems": 1,
            "maxItems": MAX_CELLS
        })
    }
}

fn tools_and_cells_required(schema: &mut Schema) {
    require(schema, "tools");
    require(schema, "cells");
}

/// Add a solid made of the cells that tool bodies enclose, each picked by a point inside it, and
/// combine it with the design's bodies. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = tools_and_cells_required)]
pub struct BoundaryFillParams {
    // Required in the schema (`tools_and_cells_required`), optional in the type: left out, the
    // handler refuses the call with its own message, which the contract gives `null` and an
    // empty list (`present`: a `null` goes to `FillCells`, which refuses it).
    #[serde(default, deserialize_with = "fill_tools")]
    #[schemars(schema_with = "fill_tools_schema")]
    pub tools: Option<NameList>,
    #[serde(default, deserialize_with = "fill_planes")]
    #[schemars(schema_with = "fill_planes_schema")]
    pub planes: Option<NameList>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "FillCells")]
    pub cells: Option<FillCells>,
    /// How the filled solid combines with the design's bodies. Default: new.
    #[serde(default)]
    pub operation: Option<OperationParam>,
    /// True: the tool bodies are removed once the cells are filled. Default: false.
    #[serde(default)]
    pub remove_tools: Option<bool>,
    /// What a join makes of pieces that share no face. Default: separate.
    #[serde(default)]
    pub touching: Option<TouchingParam>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// Add a coil: a section swept along a helix. Give two of `revolutions` (or `turns`), `height` and
/// `pitch`. The section is either made from `diameter` and `section_size`, or taken from `sketch`.
/// One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CoilParams {
    /// The helix's diameter, greater than zero. Required without `sketch`; refused with it.
    #[serde(default)]
    pub diameter: Option<LengthExpr>,
    /// The number of turns, greater than zero; it may be fractional.
    #[serde(default)]
    pub revolutions: Option<NumberExpr>,
    /// The number of turns, when `revolutions` is not given.
    #[serde(default)]
    pub turns: Option<NumberExpr>,
    /// The height of the helix along `axis`. Not used when `revolutions` (or `turns`) and `pitch`
    /// are both given.
    #[serde(default)]
    pub height: Option<LengthExpr>,
    /// What `height` measures: the helix's centre line (the default) or the coil overall, end to
    /// end, where the section reaches past the centre line at both ends. With `overall`, the
    /// command works out the centre-line height that gives it. Needs `height`, refused with
    /// `sketch`; with square ends it needs `pitch` too.
    #[serde(default)]
    pub height_measure: Option<CoilHeightMeasureParam>,
    /// The distance along `axis` between one turn and the next.
    #[serde(default)]
    pub pitch: Option<LengthExpr>,
    /// The section's diameter when circular, or its side when square, greater than zero. The
    /// section must stay clear of the coil's axis. Required without `sketch`; refused with it.
    #[serde(default)]
    pub section_size: Option<LengthExpr>,
    /// Refused with `sketch`.
    #[serde(default)]
    pub section: Option<CoilSectionParam>,
    /// Refused with `sketch`.
    #[serde(default)]
    pub section_position: Option<CoilSectionPositionParam>,
    /// A point on the helix's axis, where it starts. Default: the origin.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "PointExpr3")]
    pub base: Option<PointExpr3>,
    /// The direction the helix climbs: X, Y, Z or `[x, y, z]`, each a number or an expression
    /// with no unit (`["0", "-sin(t)", "-cos(t)"]`), which the coil follows as the parameters
    /// change (a parameter added as a plain number is a length: divide it by its unit,
    /// `"n / 1 mm"`); or an axis reference in the same forms as Revolve. Default: Z.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "CoilAxis")]
    pub axis: Option<CoilAxis>,
    /// Climb in the opposite direction along the axis, independently of `clockwise`. Default: false.
    #[serde(default, deserialize_with = "super::features::reversed_flag", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub reversed: Option<bool>,
    /// Where around the axis the section starts. Default: 0. Refused with `sketch`.
    #[serde(default)]
    pub start_angle: Option<AngleExpr>,
    /// Turn clockwise about the selected axis without changing axial propagation. Default: false.
    #[serde(default)]
    pub clockwise: Option<bool>,
    /// Where the wire ends: in a plane through the axis (axial, the default) or square to the
    /// wire. Refused with `sketch`.
    #[serde(default)]
    pub end_cut: Option<CoilEndCutParam>,
    /// A sketch whose profile is the section. Its plane is the section plane, so its placement
    /// sets the radius and the start phase.
    #[serde(default)]
    pub sketch: Option<SketchRef>,
    /// Which profile of `sketch` to sweep: exactly one closed profile without holes must result.
    /// Default: all of them. Needs `sketch`.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "ProfilesParam")]
    pub profiles: Option<ProfilesParam>,
    /// How the coil combines with existing bodies. Default: new.
    #[serde(default)]
    pub operation: Option<OperationParam>,
    /// The bodies a join, cut or intersect works on. Default: every body in the active component.
    /// Ignored when `participants` lists bodies.
    #[serde(default)]
    pub targets: Option<StringList>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// Raise a sketch's profiles from a face of the part, or sink them into it. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct EmbossParams {
    /// The sketch, by id or name. Default: the active sketch, else the last one.
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "IdOrName")]
    pub sketch: Option<IdOrName>,
    /// Which profiles of the sketch to use. Default: all of them.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "ProfilesParam")]
    pub profiles: Option<ProfilesParam>,
    /// How far the profiles are raised or sunk.
    pub depth: LengthExpr,
    #[serde(default)]
    pub mode: Option<EmbossModeParam>,
    /// The bodies to emboss, by name. With `face`, only these are searched for it.
    #[serde(default)]
    pub targets: Option<NameList>,
    /// A world point on the face to emboss: planar, a cylinder wall (either side) or another curved face. Default:
    /// inferred when exactly one supported tangent cylinder matches the selected profiles.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "EmbossFacePoint")]
    pub face: Option<EmbossFacePoint>,
    /// A shift of the profiles along the sketch's x before they are laid on the face. The sketch
    /// is not changed. Default: none.
    #[serde(default)]
    pub offset_x: Option<LengthExpr>,
    /// A shift of the profiles along the sketch's y. Default: none.
    #[serde(default)]
    pub offset_y: Option<LengthExpr>,
    /// A turn of the profiles, counter-clockwise in the sketch, about the middle of their bounds.
    /// The offsets are not turned with them. Default: none.
    #[serde(default)]
    pub angle: Option<AngleExpr>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// Raise a planar face of a body into a dome along its outward normal. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct DomeParams {
    /// The face: a point [x, y, z] on it, or a face name from `model.faces`.
    pub face: FaceRef,
    /// How far the dome rises from the face, along its outward normal.
    pub height: LengthExpr,
    /// The dome's meridian. Default: elliptical.
    #[serde(default)]
    pub shape: Option<DomeShapeParam>,
    /// Cut the dome into the body instead. Not supported yet: refused. Default: false.
    #[serde(default)]
    pub reverse: Option<bool>,
    /// The body the face is on. Default: found from the face.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

fn vertex_and_target(schema: &mut Schema) {
    require(schema, "vertex");
    schema.insert("oneOf".into(), json!([{"required": ["to"]}, {"required": ["offset"]}]));
}

/// Move one corner of a body whose faces are all flat to a point, or by an offset. The faces
/// around the corner that stay flat keep their outline; a face that would bend splits in two
/// through the moved corner. The other corners stay where they are. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = vertex_and_target)]
pub struct MoveVertexParams {
    /// A point at or near the corner to move: the body's nearest corner is taken.
    #[serde(default)]
    pub vertex: Option<Point3>,
    /// Where the corner goes.
    #[serde(default)]
    pub to: Option<Point3>,
    /// How far the corner moves along X, Y and Z, in place of `to`.
    #[serde(default)]
    pub offset: Option<Point3>,
    /// The body the corner is on. Default: the body with the nearest corner.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

fn vertex_and_snap_target(schema: &mut Schema) {
    require(schema, "vertex");
    require(schema, "target");
}

/// Move one corner of a body whose faces are all flat exactly onto another corner, of the same
/// body or of another one. Move Vertex with its target taken from the second pick. One undo
/// step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = vertex_and_snap_target)]
pub struct SnapVertexParams {
    /// A point at or near the corner to move: the body's nearest corner is taken.
    #[serde(default)]
    pub vertex: Option<Point3>,
    /// A point at or near the corner to move onto: the nearest corner of `target_body`, or of
    /// any body, is taken.
    #[serde(default)]
    pub target: Option<Point3>,
    /// The body the corner to move is on. Default: the body with the nearest corner.
    #[serde(default)]
    pub body: Option<String>,
    /// The body the target corner is on. Default: the body with the nearest corner.
    #[serde(default)]
    pub target_body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// Rotate Face's `axis`: a line through `origin` along `dir`.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(deny_unknown_fields)]
pub struct RotateFaceAxis {
    /// A point on the axis.
    pub origin: Point3,
    /// The axis's direction; the face turns right-handed about it.
    pub dir: Point3,
}

fn face_angle_axis(schema: &mut Schema) {
    require(schema, "face");
    require(schema, "angle");
    schema.insert("oneOf".into(), json!([{"required": ["axis_edge"]}, {"required": ["axis"]}]));
}

/// Turn a flat face of a body whose faces are all flat about an axis. The faces beside it extend
/// or trim to meet its new plane and keep their own planes; a turn that would change which faces
/// meet is refused. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = face_angle_axis)]
pub struct RotateFaceParams {
    /// The face: a point [x, y, z] on it, or a face name from `model.faces`.
    #[serde(default)]
    pub face: Option<FaceRef>,
    /// How far the face turns, right-handed about the axis.
    #[serde(default)]
    pub angle: Option<AngleExpr>,
    /// A point on a straight edge (of the face or of any body), the axis the face turns about.
    /// Its direction runs from the edge's start to its end.
    #[serde(default)]
    pub axis_edge: Option<Point3>,
    /// The axis as a line, in place of `axis_edge`.
    #[serde(default)]
    pub axis: Option<RotateFaceAxis>,
    /// The body the face is on. Default: found from the face.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

fn distance_required(schema: &mut Schema) {
    require(schema, "distance");
}

/// Chamfer edges of a body whose faces are all flat by one distance along both faces of each:
/// the picked edges, or every edge of the body. It works where convex and concave edges meet and
/// where any number of chamfered edges meet. Where the distance does not fit at an edge it
/// shrinks there to the largest that fits, no less than half; an edge where even half does not
/// fit stays sharp. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = distance_required)]
pub struct BevelPlanarParams {
    /// How far the chamfer reaches along each face from the edge.
    #[serde(default)]
    pub distance: Option<LengthExpr>,
    /// The edges: a point [x, y, z] on each, or {body, index}. Default: every edge of the body.
    #[serde(default)]
    pub edges: Option<Vec<Value>>,
    /// The body. Needed with no edges when there are several bodies.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

/// The distance Bevel Planar gave one edge where the full distance did not fit.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AppliedDistance {
    /// The edge's middle.
    pub edge: [f64; 3],
    /// The distance it got: at least half the one asked for, or 0 where the edge stayed sharp.
    pub distance: f64,
}

/// What `solid.bevel_planar` returns: a feature command's reply, with the edges that did not get
/// the full distance.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BevelPlanarResult {
    #[serde(flatten)]
    pub feature: FeatureResult,
    /// Each edge that got less than the full distance, with what it got. Left out when every
    /// edge got the full distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distances_applied: Option<Vec<AppliedDistance>>,
}

/// One corner and where it goes, for Move Vertices' `moves`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VertexMove {
    /// A point at or near the corner.
    pub vertex: Point3,
    /// Where it goes.
    pub to: Point3,
}

/// Move several corners of a body whose faces are all flat at once: an edge, a face or any
/// group. Faces that stay flat keep their outline; a face that would bend keeps the part its
/// still corners span and the rest becomes flat pieces. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MoveVerticesParams {
    /// Each corner and its own target.
    #[serde(default)]
    pub moves: Option<Vec<VertexMove>>,
    /// Points at or near the corners to move, in place of `moves`.
    #[serde(default)]
    pub vertices: Option<Vec<Point3>>,
    /// A point on a straight edge: its two ends move.
    #[serde(default)]
    pub edge: Option<Point3>,
    /// A flat face (a point on it, or a face name): its corners move.
    #[serde(default)]
    pub face: Option<FaceRef>,
    /// With `vertices`, `edge` or `face`: every corner moves by this.
    #[serde(default)]
    pub offset: Option<Point3>,
    /// With `vertices`, `edge` or `face`: every corner moves through this affine map, 3 or 4 rows
    /// of 4 numbers.
    #[serde(default)]
    pub matrix: Option<Vec<Vec<f64>>>,
    /// With `vertices`, `edge` or `face`: a point at or near a corner of any body. The picked
    /// corner nearest it lands on it; the others move with it.
    #[serde(default)]
    pub target: Option<Point3>,
    /// The body the target corner is on. Default: the body with the nearest corner.
    #[serde(default)]
    pub target_body: Option<String>,
    /// The body the corners are on. Default: the body with the nearest corner.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

fn face_from_to(schema: &mut Schema) {
    require(schema, "face");
    require(schema, "from");
    require(schema, "to");
}

/// Split a flat face of a body whose faces are all flat along the straight line between two
/// points on its outer boundary, each snapped to the nearest boundary point (onto a corner when
/// near one). The two pieces keep the face's plane, so Move Vertices can then fold the crease.
/// One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = face_from_to)]
pub struct SplitFaceLineParams {
    /// The face: a point [x, y, z] on it, or a face name from `model.faces`.
    #[serde(default)]
    pub face: Option<FaceRef>,
    /// Where the line starts, on or near the face's boundary.
    #[serde(default)]
    pub from: Option<Point3>,
    /// Where the line ends, on or near the face's boundary.
    #[serde(default)]
    pub to: Option<Point3>,
    /// The body the face is on. Default: found from the face.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

fn body_by_gap(schema: &mut Schema) {
    require(schema, "body");
    require(schema, "by");
    require(schema, "gap");
}

/// Cut a body by other bodies grown outward by a gap, so the cut leaves a seam that wide: how an
/// inner part gives way to the outer parts over it. The other bodies stay as they are. Refused,
/// naming the body, when one cannot be grown by the gap. Recorded as a Combine cut with an
/// offset. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = body_by_gap)]
pub struct ClearanceCutParams {
    /// The body to cut.
    #[serde(default)]
    pub body: Option<String>,
    /// The bodies that cut it, grown by `gap` first. They are kept.
    #[serde(default)]
    pub by: Option<Vec<String>>,
    /// How far each body in `by` grows along its faces' outward normals before it cuts.
    #[serde(default)]
    pub gap: Option<LengthExpr>,
    #[serde(flatten, deserialize_with = "feature_common")]
    pub common: FeatureCommon,
}

#[cfg(test)]
#[path = "features_more_tests.rs"]
mod tests;
