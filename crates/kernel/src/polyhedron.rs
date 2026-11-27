//! Convex polyhedra from planes, and the local operations on a body's faces: shell (hollow out
//! with open faces), draft (tilt faces about a neutral plane) and offset faces, which are SMLib's
//! ([`crate::offset_backend`]). A polyhedron is its schema 4 record built directly from its
//! planes (vertices are triple-plane intersections, edges lines, faces planes, pcurves exact),
//! taken by SMLib and checked there.

use solidcraft_geom::prelude::*;
use std::collections::HashMap;

use solidcore_record::Vec3;
use solidcore_record::brep::{self as rec, Curve2, EdgeUseRef, Loop, OrientedEdge, OrientedFace};

use crate::body::Body;
use crate::{KernelError, Result};

/// A half-space `n · x <= d` (n is the outward unit normal).
#[derive(Clone, Copy, Debug)]
pub struct HalfSpace {
    pub n: Vec3,
    pub d: f64,
}

fn det3(a: Vec3, b: Vec3, c: Vec3) -> f64 {
    a.dot(b.cross(c))
}

/// Vertices, and per half-space with a face its vertex loop (counter-clockwise about the
/// outward normal), of the convex polyhedron bounded by the half-spaces.
fn combinatorics(hs: &[HalfSpace]) -> Result<(Vec<Vec3>, Vec<(usize, Vec<usize>)>)> {
    if hs.len() < 4 || hs.len() > 200 {
        return Err(KernelError::Invalid("a polyhedron needs 4…200 planes".into()));
    }
    let scale = hs.iter().map(|h| h.d.abs()).fold(1.0, f64::max);
    let eps = scale * 1e-9;
    // Vertices: intersections of three planes inside all others.
    let mut verts: Vec<Vec3> = Vec::new();
    for i in 0..hs.len() {
        for j in (i + 1)..hs.len() {
            for k in (j + 1)..hs.len() {
                let (a, b, c) = (hs[i], hs[j], hs[k]);
                let den = det3(a.n, b.n, c.n);
                if den.abs() < 1e-12 {
                    continue;
                }
                let x = (b.n.cross(c.n) * a.d + c.n.cross(a.n) * b.d + a.n.cross(b.n) * c.d) / den;
                if !x.is_finite() || hs.iter().any(|h| h.n.dot(x) > h.d + eps * 10.0) {
                    continue;
                }
                if !verts.iter().any(|v| v.dist(x) < scale * 1e-8) {
                    verts.push(x);
                }
            }
        }
    }
    if verts.len() < 4 {
        return Err(KernelError::Invalid("the planes don't enclose a solid".into()));
    }
    // Faces: the vertices on each plane, ordered counter-clockwise about its outward normal.
    let mut faces_idx: Vec<(usize, Vec<usize>)> = Vec::new();
    for (hi, h) in hs.iter().enumerate() {
        let on: Vec<usize> = (0..verts.len()).filter(|i| verts.get(*i).is_some_and(|v| (h.n.dot(*v) - h.d).abs() < scale * 1e-7)).collect();
        if on.len() < 3 {
            continue;
        }
        let c = on.iter().filter_map(|i| verts.get(*i)).fold(Vec3::ZERO, |a, v| a + *v) / on.len() as f64;
        let u = h.n.any_perp();
        let w = h.n.cross(u);
        let mut ordered = on.clone();
        ordered.sort_by(|a, b| {
            let ang = |i: usize| verts.get(i).map(|v| (*v - c).dot(w).atan2((*v - c).dot(u))).unwrap_or(0.0);
            ang(*a).total_cmp(&ang(*b))
        });
        faces_idx.push((hi, ordered));
    }
    Ok((verts, faces_idx))
}

/// The convex polyhedron bounded by the half-spaces.
pub fn convex_polyhedron(hs: &[HalfSpace]) -> Result<Body> {
    let (verts, faces) = combinatorics(hs)?;
    crate::smlib_sweeps::body_from_record(&polyhedron_record(hs, &verts, &faces)?, "polyhedron")
}

/// The record of the closed polyhedron with corners `verts` whose faces are `faces` (the
/// half-space each lies on, and its corners counter-clockwise about that half-space's outward
/// normal): each face on its plane with the outward normal as the natural one, each edge a line
/// used by its two faces, everything numbered in canonical order (faces as given, edges and
/// vertices as the faces first meet them).
fn polyhedron_record(hs: &[HalfSpace], verts: &[Vec3], faces: &[(usize, Vec<usize>)]) -> Result<rec::Brep> {
    let bad = || KernelError::Failed("polyhedron: the planes do not close a solid".into());
    let p = |i: usize| verts.get(i).map(|v| [v.x, v.y, v.z]).ok_or_else(bad);
    let scale = verts.iter().map(|v| v.len()).fold(1.0, f64::max);
    let tolerance = (scale * 1e-9).max(1e-7);
    // Each edge by its corners as first met, with its uses in walking order.
    let mut edge_of: HashMap<(usize, usize), u32> = HashMap::new();
    let mut ends: Vec<(usize, usize)> = Vec::new();
    let mut uses: Vec<Vec<EdgeUseRef>> = Vec::new();
    let mut out = Vec::with_capacity(faces.len());
    for (fi, (hi, cycle)) in faces.iter().enumerate() {
        let n = hs.get(*hi).and_then(|h| h.n.normalized()).ok_or_else(bad)?;
        let first = cycle.first().ok_or_else(bad)?;
        let o = verts.get(*first).copied().ok_or_else(bad)?;
        let (u, v) = (n.any_perp(), n.cross(n.any_perp()));
        let uv = |q: [f64; 3]| {
            let d = Vec3::new(q[0], q[1], q[2]) - o;
            [d.dot(u), d.dot(v)]
        };
        let (mut lo, mut hi_uv) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let mut edges = Vec::with_capacity(cycle.len());
        for k in 0..cycle.len() {
            let (Some(&a), Some(&b)) = (cycle.get(k), cycle.get((k + 1) % cycle.len())) else { return Err(bad()) };
            let (e, forward) = match edge_of.get(&(b, a)) {
                Some(&e) => (e, false),
                None => {
                    if edge_of.contains_key(&(a, b)) {
                        return Err(bad());
                    }
                    let e = u32::try_from(ends.len()).map_err(|_| bad())?;
                    edge_of.insert((a, b), e);
                    ends.push((a, b));
                    uses.push(Vec::new());
                    (e, true)
                }
            };
            let face = u32::try_from(fi).map_err(|_| bad())?;
            let position = u32::try_from(k).map_err(|_| bad())?;
            uses.get_mut(e as usize).ok_or_else(bad)?.push(EdgeUseRef { face, r#loop: 0, position, upper: !forward });
            let &(s, t) = ends.get(e as usize).ok_or_else(bad)?;
            let (ps, pt) = (uv(p(s)?), uv(p(t)?));
            for q in [ps, pt] {
                for i in 0..2 {
                    lo[i] = lo[i].min(q[i]);
                    hi_uv[i] = hi_uv[i].max(q[i]);
                }
            }
            // The line in the plane's parameters, on the edge's interval in its direction.
            edges.push(OrientedEdge { edge: e, forward, pcurve: Curve2::Spline { knots: vec![0.0, 0.0, 1.0, 1.0], points: vec![ps, pt] } });
        }
        let w = |x: Vec3| [x.x, x.y, x.z];
        out.push(rec::Face {
            nurbs: None,
            surface: rec::Surface::Plane { origin: w(o), u_axis: w(u), v_axis: w(v) },
            domain: [[lo[0], hi_uv[0]], [lo[1], hi_uv[1]]],
            loops: vec![Loop::Edges { edges }],
        });
    }
    // Vertices as the edges first meet them.
    let mut vertex_of: HashMap<usize, u32> = HashMap::new();
    let mut vertices: Vec<rec::Vertex> = Vec::new();
    let mut edges = Vec::with_capacity(ends.len());
    for ((s, t), uses) in ends.iter().copied().zip(uses) {
        if uses.len() != 2 {
            return Err(bad());
        }
        let mut number = |c: usize| -> Result<u32> {
            if let Some(&i) = vertex_of.get(&c) {
                return Ok(i);
            }
            let i = u32::try_from(vertices.len()).map_err(|_| bad())?;
            vertices.push(rec::Vertex { point: p(c)?, tolerance });
            vertex_of.insert(c, i);
            Ok(i)
        };
        let vs = [number(s)?, number(t)?];
        edges.push(rec::Edge {
            nurbs: None,
            curve: rec::Curve::Line { start: p(s)?, end: p(t)? },
            interval: [0.0, 1.0],
            vertices: vs,
            tolerance,
            uses,
        });
    }
    let count = u32::try_from(out.len()).map_err(|_| bad())?;
    let brep = rec::Brep {
        version: rec::VERSION,
        tolerance,
        regions: vec![rec::Region { shells: vec![0], void: false }, rec::Region { shells: vec![0], void: false }],
        shells: vec![rec::Shell::Faces { faces: (0..count).map(|face| OrientedFace { face, forward: true }).collect(), wires: vec![] }],
        faces: out,
        edges,
        vertices,
    };
    solidcore_ops::record_check::validate(&brep).map_err(|e| KernelError::Failed(format!("polyhedron: {e}")))?;
    Ok(brep)
}

/// Hollow a body: walls of `thickness` inside, open at the faces under `open` (SMLib's shell).
/// The result's history is over `[b]`: the inner walls are offsets of the faces they line. Each
/// kept planar wall and its inner lining carry the outer and inner shell roles of the face they
/// came from (face certificates: sketches and press-pulls attach to them), and the body keeps
/// the lines its faces were split along on purpose.
pub fn shell(b: &Body, open: &[Vec3], thickness: f64) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "shell");
    crate::offset_backend::shell(b, open, thickness)?.inherit_split_lines(&[b]).with_shell_planar_sources(b, thickness, open)
}

/// Grow the closed solid `b` by `distance` along its faces' outward normals (negative: shrink it),
/// SMLib's offset of the whole body: the convex edges are extended until the moved faces meet, or
/// with `round` rounded with `distance` as the radius, so every point of the result's surface is
/// `distance` from the body's.
pub fn offset_solid(b: &Body, distance: f64, round: bool) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "offset_solid");
    b.require_brep("offset")?;
    crate::offset_backend::offset_solid(b, distance, round)
}

/// A tool grown for a cut's clearance: the faces of the closed solid `b` (every face, or the
/// faces at the points `faces`) moved `distance` along their outward normals (negative: in), the
/// faces around them extended or trimmed to meet them. With `round`, each edge between two moved
/// faces that the move opens (convex for a tool grown, concave for one shrunk) is rounded with
/// that radius; a radius equal to the distance makes every point of a moved face's surround the
/// distance from the tool, as a rolling ball. A radius too large for the faces round an edge is
/// the fillet's refusal ([`KernelError::TooLarge`]).
pub fn offset_tool(b: &Body, faces: Option<&[Vec3]>, distance: f64, round: Option<f64>) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "offset_tool");
    b.require_brep("offset")?;
    if !(distance.is_finite() && distance.abs() > 1e-9 && distance.abs() <= 1e6) {
        return Err(KernelError::Invalid("the offset distance must be non-zero and at most 1e6 mm".into()));
    }
    if let Some(r) = round
        && !(r.is_finite() && r > 1e-9 && r <= 1e6)
    {
        return Err(KernelError::Invalid("the rounding radius must be positive and at most 1e6 mm".into()));
    }
    let (grown, moved) = match faces {
        // Every face, rounded by the distance: the rolling offset itself.
        None if round.is_some_and(|r| (r - distance.abs()).abs() <= 1e-9 * r.max(1.0)) => {
            return crate::offset_backend::offset_solid(b, distance, true);
        }
        None => {
            let grown = crate::offset_backend::offset_solid(b, distance, false)?;
            let all = (0..grown.face_count()).collect::<Vec<_>>();
            (grown, all)
        }
        Some(at) => {
            let healed = crate::boolean_record::healed(b)?.with_split_lines(b.splits.clone());
            let mut chosen: Vec<usize> = Vec::new();
            for p in at {
                match healed.nearest_face(*p) {
                    Some((d, f)) if d <= healed.size() * 1e-3 + 1e-6 => {
                        if !chosen.contains(&f) {
                            chosen.push(f);
                        }
                    }
                    _ => return Err(KernelError::Invalid(format!("no face of the tool at ({:.3}, {:.3}, {:.3})", p.x, p.y, p.z))),
                }
            }
            let chosen = crate::offset::with_same_surface(&healed, &chosen);
            let step = crate::offset_backend::offset_faces(&healed, &chosen, distance)?;
            if round.is_none() {
                return Ok(crate::record::after(step, &healed, &crate::record::counts(&[b])));
            }
            // The moved faces, for the rounds: those still made from a chosen face.
            let moved = step
                .history()
                .map(|h| {
                    h.faces
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| {
                            f.origins.iter().any(|o| matches!(o, crate::history::FaceOrigin::Face { operand: 0, face } if chosen.contains(face)))
                        })
                        .map(|(i, _)| i)
                        .collect::<Vec<_>>()
                })
                .ok_or_else(|| KernelError::Failed("offset: which faces moved is not known".into()))?;
            (crate::record::after(step, &healed, &crate::record::counts(&[b])), moved)
        }
    };
    let Some(r) = round else { return Ok(grown) };
    let edges = crate::blend::offset_round_edges(&grown, &moved, distance > 0.0)?;
    if edges.is_empty() {
        return Ok(grown);
    }
    let rounded = crate::blend::fillet(&grown, &edges, r)?;
    Ok(crate::record::after(rounded, &grown, &crate::record::counts(&[b])))
}

/// Tilt the faces near `faces` by `angle` about their line on the neutral plane, so that they
/// lean in (positive angle) going along `pull` (SMLib's draft).
pub fn draft(b: &Body, faces: &[Vec3], neutral: &solidcore_record::Plane, pull: Vec3, angle: f64) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "draft");
    b.require_brep("draft")?;
    crate::offset_backend::draft(b, faces, neutral, pull, angle)
}

/// Move the faces at the given points along their outward normals by `distance` (negative: into
/// the body), SMLib's offset of faces: the faces around them are extended or trimmed to meet them.
pub fn offset_faces(b: &Body, at: &[Vec3], distance: f64) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "offset_faces");
    b.require_brep("offset faces")?;
    if !distance.is_finite() || distance.abs() > 1e6 {
        return Err(KernelError::Invalid("offset distance".into()));
    }
    let healed = crate::boolean_record::healed(b)?.with_split_lines(b.splits.clone());
    let mut chosen: Vec<usize> = Vec::new();
    // The reach of the earlier mesh pick (a point near a display triangle of a face), widened by
    // that mesh's chord deviation, since the distance is now to the exact face. The nearest
    // exact face wins, so a point near a rim still picks the face it lies on.
    let reach = 2.0 * healed.size() * 1e-3 + 2e-6;
    for p in at {
        match healed.face_within(*p, reach)? {
            Some(f) => {
                if !chosen.contains(&f) {
                    chosen.push(f);
                }
            }
            _ => return Err(KernelError::Invalid(format!("no face at {p}"))),
        }
    }
    let chosen = crate::offset::with_same_surface(&healed, &chosen);
    let moved = crate::offset_backend::offset_faces(&healed, &chosen, distance)?;
    Ok(crate::record::after(moved, &healed, &crate::record::counts(&[b])))
}

fn polyhedral_error(what: &str, e: solidcore_ops::Error) -> KernelError {
    match e {
        solidcore_ops::Error::Refused { reason, .. } => KernelError::Invalid(format!("{what}: {reason}")),
        e => KernelError::Failed(format!("{what}: {e}")),
    }
}

/// Move the corner of `b` at `at` to `to` (solidcore's polyhedral edit): each face around the
/// corner that stays flat keeps its outline; a face that would bend splits in two through the
/// moved corner, the rest of it keeping its plane. Only for bodies whose faces are all flat and
/// whose edges are all straight. Gives the body and where the corner is now. The result's history
/// is over `[b]`.
pub fn move_vertex(b: &Body, at: Vec3, to: Vec3) -> Result<(Body, Vec3)> {
    let _span = solidcraft_profile::span("kernel", "move_vertex");
    b.require_brep("move vertex")?;
    // The picked point is a corner found on the body before (snapped and saved): only rounding
    // may part it from the corner.
    let edit = solidcore_ops::polyhedral_edit::move_vertex(b.record(), at, to, 1e-6).map_err(|e| polyhedral_error("move vertex", e))?;
    let corner = edit.corner.unwrap_or(to);
    Ok((polyhedral_body(edit, b, "move vertex")?, corner))
}

/// Turn the face of `b` at `at` by `angle` (radians, right-handed about `axis`) about the line
/// through `origin` along `axis` (solidcore's polyhedral edit): the faces beside it extend or trim
/// to meet its new plane and keep their own. Only for bodies whose faces are all flat and whose
/// edges are all straight, and only where the topology survives. The result's history is over
/// `[b]`.
pub fn rotate_face(b: &Body, at: Vec3, origin: Vec3, axis: Vec3, angle: f64) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "rotate_face");
    b.require_brep("rotate face")?;
    let edit = solidcore_ops::polyhedral_edit::rotate_face(b.record(), at, origin, axis, angle).map_err(|e| polyhedral_error("rotate face", e))?;
    polyhedral_body(edit, b, "rotate face")
}

/// Whether two records number their faces and edges alike: the same counts, each edge between
/// the same two points and each face with as many sides.
fn same_order(a: &solidcore_record::brep::Brep, b: &solidcore_record::brep::Brep) -> bool {
    let at = |r: &solidcore_record::brep::Brep, i: u32| r.vertices.get(i as usize).map(|v| Vec3::from(v.point));
    let ends = |r: &solidcore_record::brep::Brep, e: &solidcore_record::brep::Edge| (at(r, e.vertices[0]), at(r, e.vertices[1]));
    let close = |p: Option<Vec3>, q: Option<Vec3>| matches!((p, q), (Some(p), Some(q)) if p.dist(q) <= 1e-9);
    let sides = |f: &solidcore_record::brep::Face| {
        f.loops
            .iter()
            .map(|l| match l {
                solidcore_record::brep::Loop::Edges { edges } => edges.len(),
                _ => 0,
            })
            .collect::<Vec<_>>()
    };
    a.faces.len() == b.faces.len()
        && a.edges.len() == b.edges.len()
        && a.faces.iter().zip(&b.faces).all(|(f, g)| sides(f) == sides(g))
        && a.edges.iter().zip(&b.edges).all(|(e, g)| {
            let ((p, q), (r, s)) = (ends(a, e), ends(b, g));
            (close(p, r) && close(q, s)) || (close(p, s) && close(q, r))
        })
}

/// The body of a polyhedral edit's record, with its history over `[b]` when the import kept the
/// record's order of faces and edges (the history is written in that order), else with none.
fn polyhedral_body(edit: solidcore_ops::polyhedral_edit::PolyhedralEdit, b: &Body, what: &str) -> Result<Body> {
    record_body_with_history(&edit.body, edit.history, b, what)
}

fn record_body_with_history(
    record: &solidcore_record::brep::Brep,
    history: solidcore_record::brep::history::History,
    b: &Body,
    what: &str,
) -> Result<Body> {
    let body = crate::smlib_sweeps::body_from_record(record, what)?;
    if same_order(body.record(), record) { body.with_history(history, &[b]) } else { Ok(body.without_history()) }
}

/// Where [`move_vertices`] sends the corners.
#[derive(Clone, Debug, PartialEq)]
pub enum VertexTargets {
    /// One point per corner, in order.
    To(Vec<Vec3>),
    /// Every corner by the same offset.
    Offset(Vec3),
    /// Every corner through an affine map: rows `[a, b, c, d]` giving `a x + b y + c z + d`.
    Matrix([[f64; 4]; 3]),
}

/// Move the corners of `b` at `corners` (each a corner found on the body before) to `targets`
/// (solidcore's polyhedral reshape): faces that stay flat keep their outline; a face that would
/// bend keeps the part its still corners span, and the rest becomes flat pieces. Only for bodies
/// whose faces are all flat and whose edges are all straight. The result's history is over
/// `[b]`.
pub fn move_vertices(b: &Body, corners: &[Vec3], targets: &VertexTargets) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "move_vertices");
    b.require_brep("move vertices")?;
    use solidcore_ops::polyhedral_reshape::Targets;
    let t = match targets {
        VertexTargets::To(v) => Targets::To(v.clone()),
        VertexTargets::Offset(d) => Targets::Offset(*d),
        VertexTargets::Matrix(m) => Targets::Matrix(*m),
    };
    let edit = solidcore_ops::polyhedral_reshape::move_vertices(b.record(), corners, &t, 1e-6).map_err(|e| polyhedral_error("move vertices", e))?;
    polyhedral_body(edit, b, "move vertices")
}

/// The corners of the flat face of `b` at `at`: its outer loop's, then its holes'.
pub fn face_corners(b: &Body, at: Vec3) -> Result<Vec<Vec3>> {
    b.require_brep("move vertices")?;
    solidcore_ops::polyhedral_reshape::face_corners(b.record(), at).map_err(|e| polyhedral_error("move vertices", e))
}

/// Split the flat face of `b` at `face` along the straight line from `from` to `to`, each snapped
/// to the nearest point of the face's outer boundary (onto a corner within a thousandth of the
/// body's size). A point on a side becomes a corner of the face and of the face across that side.
/// The result's history is over `[b]`.
pub fn split_face_line(b: &Body, face: Vec3, from: Vec3, to: Vec3) -> Result<Body> {
    let _span = solidcraft_profile::span("kernel", "split_face_line");
    b.require_brep("split face")?;
    let snap = b.size() * 1e-3 + 1e-6;
    let edit = solidcore_ops::polyhedral_reshape::split_face(b.record(), face, from, to, snap).map_err(|e| polyhedral_error("split face", e))?;
    polyhedral_body(edit, b, "split face")
}

/// Bevel the edges of `b` at `edges` (a point on each; every edge when `None`) by `distance`
/// along both faces of each (solidcore's planar bevel): any mix of convex and concave edges, any
/// number at a corner. Where the distance does not fit at an edge it shrinks there, to no less
/// than half; an edge where even half does not fit stays sharp. Only for bodies whose faces are
/// all flat and whose edges are all straight. Gives the body and each edge's middle with the
/// distance it got. The result's history is over `[b]`.
pub fn bevel_planar(b: &Body, edges: Option<&[Vec3]>, distance: f64) -> Result<(Body, Vec<(Vec3, f64)>)> {
    let _span = solidcraft_profile::span("kernel", "bevel_planar");
    b.require_brep("planar bevel")?;
    // Edge picks are points found on the body before (snapped and saved): within a thousandth of
    // its size of the edge.
    let reach = b.size() * 1e-3 + 1e-6;
    let r = solidcore_ops::polyhedral_bevel::bevel_planar(b.record(), edges, distance, reach).map_err(|e| polyhedral_error("planar bevel", e))?;
    let applied = r.edges.iter().map(|e| (e.edge, e.distance)).collect();
    Ok((record_body_with_history(&r.body, r.history, b, "planar bevel")?, applied))
}

fn record_of(b: &Body, what: &str) -> Result<()> {
    b.require_brep(what)
}

/// The faces of `b` around its corner nearest `corner` (within a millionth of its size): a point
/// inside each, near the corner, to find the corner again by its faces after earlier edits.
pub fn corner_faces(b: &Body, corner: Vec3) -> Result<Vec<Vec3>> {
    record_of(b, "move vertex")?;
    solidcore_ops::polyhedral_edit::corner_faces(b.record(), corner, b.size() * 1e-6 + 1e-6).map_err(|e| polyhedral_error("move vertex", e))
}

/// The corner of `b` the faces at `faces` all share, nearest `near`.
pub fn corner_at_faces(b: &Body, faces: &[Vec3], near: Vec3) -> Result<Vec3> {
    record_of(b, "move vertex")?;
    solidcore_ops::polyhedral_edit::corner_at_faces(b.record(), faces, near).map_err(|e| polyhedral_error("move vertex", e))
}

/// The straight edge of `b` nearest `at` (within a millionth of its size): its two ends and a
/// point inside each of the two faces along it.
pub fn edge_faces(b: &Body, at: Vec3) -> Option<(Vec3, Vec3, Vec<Vec3>)> {
    solidcore_ops::polyhedral_edit::edge_faces(b.record(), at, b.size() * 1e-6 + 1e-6)
}

/// The edge of `b` between the two faces at `faces`, nearest `near`: a point on it and its
/// direction, run the way `like` points.
pub fn edge_of_faces(b: &Body, faces: &[Vec3], near: Vec3, like: Vec3) -> Result<(Vec3, Vec3)> {
    record_of(b, "rotate face")?;
    solidcore_ops::polyhedral_edit::edge_of_faces(b.record(), faces, near, like).map_err(|e| polyhedral_error("rotate face", e))
}

/// `axis` or its reverse: the one about which a positive turn of the face of `b` at `at` moves it
/// outward. `None` where the axis runs near the face's middle.
pub fn outward_axis(b: &Body, at: Vec3, origin: Vec3, axis: Vec3) -> Option<Vec3> {
    solidcore_ops::polyhedral_edit::outward_axis(b.record(), at, origin, axis)
}

/// The corner of `b` nearest `at`, exact, and its distance.
pub fn nearest_corner(b: &Body, at: Vec3) -> Option<(Vec3, f64)> {
    solidcore_ops::polyhedral_edit::nearest_corner(b.record(), at)
}

/// The straight edge of `b` nearest `at`: its two ends, exact, and its distance.
pub fn nearest_straight_edge(b: &Body, at: Vec3) -> Option<(Vec3, Vec3, f64)> {
    solidcore_ops::polyhedral_edit::nearest_straight_edge(b.record(), at)
}
