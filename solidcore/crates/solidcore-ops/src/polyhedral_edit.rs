//! Direct edits of a faceted solid record (every face flat, every edge straight): move one
//! corner ([`move_vertex`]) or turn one face about an axis ([`rotate_face`]). The kernel's
//! [`solidcore::polyhedral_edit`] computes the new corners and faces; this module reads the
//! record's faces as loops of corners, calls it, and writes the result as a record with its
//! history over the input (operand 0).
//!
//! Each record face comes back in order, a face split by a moved corner as two pieces in its
//! place. A corner keeps its record number where the edit does not renumber the edges around it;
//! the result is numbered in canonical order (faces as written, edges and vertices as the faces
//! first meet them), which a trusted import keeps.

use std::collections::HashMap;

use solidcore::math::Point3;
use solidcore::polyhedral_edit::{self as kernel, FaceChange, PolyhedronEdit};
use solidcore_convert::{record_vec3, vec3};
use solidcore_record::brep::history::{
    Change, EdgeOrigin, EdgeProv, FaceOrigin, FaceProv, History,
};
use solidcore_record::brep::{
    Brep, Curve, Curve2, Edge, EdgeUseRef, Face, Loop, OrientedEdge, OrientedFace, Shell, Surface,
    Vertex,
};
use solidcore_record::Vec3;

use crate::{Error, Result};

/// An edit's result: the record and its history over the input record.
#[derive(Clone, Debug)]
pub struct PolyhedralEdit {
    /// The edited solid.
    pub body: Brep,
    /// Each face and edge of `body`, from the input's (operand 0).
    pub history: History,
    /// Where the moved corner is now (a corner move), or `None`.
    pub corner: Option<Vec3>,
}

/// The faces of a faceted record as loops of vertex numbers, run as each face's shell normal
/// runs, with the shell each face is in; `None` for a record that is not a faceted solid.
pub(crate) type FacetedLoops = (Vec<Vec<Vec<usize>>>, Vec<usize>);

/// Whether an edge curve is a straight segment between its two vertices by its form alone: a
/// line, or a polyline or spline of two points (degree 1).
fn straight(c: &Curve) -> bool {
    match c {
        Curve::Line { .. } => true,
        Curve::Polyline { points } | Curve::Spline { points, .. } => points.len() == 2,
        _ => false,
    }
}

pub(crate) fn refused(reason: &'static str) -> Error {
    Error::Refused {
        operation: "polyhedral edit",
        reason,
    }
}

pub(crate) fn faceted_loops(b: &Brep) -> Result<FacetedLoops> {
    let curved = || {
        refused("this works on solids whose faces are all flat and whose edges are all straight")
    };
    if b.edges
        .iter()
        .any(|e| !straight(&e.curve) || e.uses.len() != 2)
    {
        return Err(curved());
    }
    let mut loops: Vec<Option<Vec<Vec<usize>>>> = vec![None; b.faces.len()];
    let mut shell_of = vec![0; b.faces.len()];
    for (si, shell) in b.shells.iter().enumerate() {
        let Shell::Faces { faces, .. } = shell else {
            return Err(curved());
        };
        for of in faces {
            let fi = of.face as usize;
            let face = b.faces.get(fi).ok_or_else(curved)?;
            if !matches!(
                face.surface,
                Surface::Plane { .. } | Surface::PlaneThrough { .. }
            ) {
                return Err(curved());
            }
            let mut out = Vec::with_capacity(face.loops.len());
            for lp in &face.loops {
                let Loop::Edges { edges } = lp else {
                    return Err(curved());
                };
                let mut corners = Vec::with_capacity(edges.len());
                for oe in edges {
                    let edge = b.edges.get(oe.edge as usize).ok_or_else(curved)?;
                    let [start, end] = edge.vertices;
                    corners.push(if oe.forward { start } else { end } as usize);
                }
                if !of.forward {
                    // Run the other way: each side from its other end, in reverse order.
                    let mut rev = Vec::with_capacity(edges.len());
                    for oe in edges.iter().rev() {
                        let edge = b.edges.get(oe.edge as usize).ok_or_else(curved)?;
                        let [start, end] = edge.vertices;
                        rev.push(if oe.forward { end } else { start } as usize);
                    }
                    corners = rev;
                }
                out.push(corners);
            }
            let slot = loops.get_mut(fi).ok_or_else(curved)?;
            if slot.is_some() {
                return Err(curved());
            }
            *slot = Some(out);
            if let Some(s) = shell_of.get_mut(fi) {
                *s = si;
            }
        }
    }
    let loops = loops
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(curved)?;
    Ok((loops, shell_of))
}

pub(crate) fn points(b: &Brep) -> Vec<Point3> {
    b.vertices
        .iter()
        .map(|v| vec3(Vec3::from(v.point)))
        .collect()
}

pub(crate) fn tolerance(b: &Brep) -> f64 {
    b.tolerance.max(1e-7)
}

/// The corner of `b` nearest `at`, and its distance; `None` for a record with no vertices.
pub fn nearest_corner(b: &Brep, at: Vec3) -> Option<(Vec3, f64)> {
    let pts = points(b);
    let (i, d) = kernel::nearest_vertex(&pts, vec3(at))?;
    pts.get(i).map(|p| (record_vec3(*p), d))
}

/// The straight edge of `b` nearest `at`: its two ends and its distance; `None` for a record
/// with no straight edges.
pub fn nearest_straight_edge(b: &Brep, at: Vec3) -> Option<(Vec3, Vec3, f64)> {
    let mut segments = Vec::new();
    for e in &b.edges {
        if straight(&e.curve) {
            let [s, t] = e.vertices;
            if let (Some(p), Some(q)) = (b.vertices.get(s as usize), b.vertices.get(t as usize)) {
                segments.push((vec3(Vec3::from(p.point)), vec3(Vec3::from(q.point))));
            }
        }
    }
    let (i, d) = kernel::nearest_segment(&segments, vec3(at))?;
    segments
        .get(i)
        .map(|&(p, q)| (record_vec3(p), record_vec3(q), d))
}

/// The faces of `b` around its corner nearest `corner` (within `reach`): a point inside each,
/// near the corner, so the corner can be found again by its faces after earlier edits.
///
/// # Errors
/// [`Error::Refused`] for a record with a curved face or edge, or no corner within `reach`.
pub fn corner_faces(b: &Brep, corner: Vec3, reach: f64) -> Result<Vec<Vec3>> {
    let (loops, _) = faceted_loops(b)?;
    let pts = points(b);
    let (vertex, distance) = kernel::nearest_vertex(&pts, vec3(corner))
        .ok_or_else(|| refused("the solid has no corners"))?;
    if distance.is_nan() || distance > reach {
        return Err(refused(
            "there is no corner of the solid at the picked point",
        ));
    }
    let tol = tolerance(b);
    Ok(kernel::faces_at_corner(&loops, vertex)
        .into_iter()
        .filter_map(|f| kernel::point_in_face_near_corner(&pts, &loops, f, vertex, tol))
        .map(record_vec3)
        .collect())
}

/// The face of a faceted record at each of `at` (within the record's tolerance, or a millionth).
fn faces_at(
    b: &Brep,
    loops: &[Vec<Vec<usize>>],
    pts: &[Point3],
    at: &[Vec3],
) -> Result<Vec<usize>> {
    let tol = tolerance(b).max(1e-6);
    at.iter()
        .map(|p| {
            kernel::face_at(pts, loops, vec3(*p), tol)
                .ok_or_else(|| refused("a face the pick was made by is no longer on the solid"))
        })
        .collect()
}

/// The corner of `b` that the faces at `face_points` all share, nearest `near`.
///
/// # Errors
/// [`Error::Refused`] for a record with a curved face or edge, a point on no face, or faces that
/// share no corner.
pub fn corner_at_faces(b: &Brep, face_points: &[Vec3], near: Vec3) -> Result<Vec3> {
    let (loops, _) = faceted_loops(b)?;
    let pts = points(b);
    let picked = faces_at(b, &loops, &pts, face_points)?;
    let corners = kernel::corners_of_faces(&pts, &loops, &picked, vec3(near));
    corners
        .first()
        .and_then(|&i| pts.get(i).copied())
        .map(record_vec3)
        .ok_or_else(|| refused("the faces around the picked corner no longer meet at a corner"))
}

/// The straight edge of `b` nearest `at` (within `reach`): its two ends and a point inside each
/// of the two faces along it, so the edge can be found again by its faces after earlier edits.
pub fn edge_faces(b: &Brep, at: Vec3, reach: f64) -> Option<(Vec3, Vec3, Vec<Vec3>)> {
    let (loops, _) = faceted_loops(b).ok()?;
    let pts = points(b);
    let mut segments = Vec::new();
    for e in &b.edges {
        let [s, t] = e.vertices;
        if let (Some(p), Some(q)) = (pts.get(s as usize), pts.get(t as usize)) {
            segments.push((*p, *q, s as usize, t as usize));
        }
    }
    let plain: Vec<(Point3, Point3)> = segments.iter().map(|&(p, q, ..)| (p, q)).collect();
    let (i, d) = kernel::nearest_segment(&plain, vec3(at))?;
    if d.is_nan() || d > reach {
        return None;
    }
    let &(p, q, s, t) = segments.get(i)?;
    let tol = tolerance(b);
    let faces: Vec<Vec3> = (0..loops.len())
        .filter_map(|f| kernel::point_in_face_near_side(&pts, &loops, f, s, t, tol))
        .map(record_vec3)
        .collect();
    (faces.len() == 2).then(|| (record_vec3(p), record_vec3(q), faces))
}

/// The edge of `b` between the two faces at `face_points`, nearest `near`: a point on it and its
/// direction, run the way `like` points.
///
/// # Errors
/// [`Error::Refused`] for a record with a curved face or edge, a point on no face, or faces that
/// no longer share an edge.
pub fn edge_of_faces(
    b: &Brep,
    face_points: &[Vec3],
    near: Vec3,
    like: Vec3,
) -> Result<(Vec3, Vec3)> {
    let (loops, _) = faceted_loops(b)?;
    let pts = points(b);
    let picked = faces_at(b, &loops, &pts, face_points)?;
    let gone = || refused("the faces along the picked edge no longer meet along an edge");
    let &[a, c] = picked.as_slice() else {
        return Err(gone());
    };
    let (p, d) =
        kernel::edge_between_faces(&pts, &loops, a, c, vec3(near), vec3(like)).ok_or_else(gone)?;
    Ok((record_vec3(p), record_vec3(d)))
}

/// `axis` or its reverse: the one about which a positive turn of the face of `b` at `at` moves
/// the face outward. `None` where the axis runs near the face's middle, or there is no flat face
/// at `at`.
pub fn outward_axis(b: &Brep, at: Vec3, origin: Vec3, axis: Vec3) -> Option<Vec3> {
    let (loops, _) = faceted_loops(b).ok()?;
    let pts = points(b);
    let tol = tolerance(b);
    let face = kernel::face_at(&pts, &loops, vec3(at), tol.max(1e-6))?;
    kernel::outward_axis(&pts, &loops, face, vec3(origin), vec3(axis), tol).map(record_vec3)
}

/// Move the corner of `b` at `at` (within `reach`) to `to`. Faces around it that stay flat keep
/// their loops; a face that would bend splits in two through the moved corner.
///
/// # Errors
/// [`Error::Refused`] for a record with a curved face or edge, no corner within `reach` of `at`,
/// or a move the kernel refuses (with its reason); a record the check refuses.
pub fn move_vertex(b: &Brep, at: Vec3, to: Vec3, reach: f64) -> Result<PolyhedralEdit> {
    let (loops, shell_of) = faceted_loops(b)?;
    let pts = points(b);
    let (vertex, distance) = kernel::nearest_vertex(&pts, vec3(at))
        .ok_or_else(|| refused("the solid has no corners"))?;
    if distance.is_nan() || distance > reach {
        return Err(refused(
            "there is no corner of the solid at the picked point",
        ));
    }
    let edit = kernel::move_vertex(&pts, &loops, vertex, vec3(to), tolerance(b))
        .map_err(crate::error::status)?;
    let corner = edit.points.get(vertex).copied().map(record_vec3);
    let mut out = write(b, &edit, &shell_of)?;
    out.corner = corner;
    Ok(out)
}

/// Turn the face of `b` at `at` by `angle` (radians) about the line through `origin` along
/// `axis`: a positive angle turns the face outward, whichever way `axis` points (right-handed
/// about `axis` when the axis runs through the face's middle). The faces beside it extend or
/// trim to meet it.
///
/// # Errors
/// [`Error::Refused`] for a record with a curved face or edge, no face at `at`, or a turn the
/// kernel refuses (with its reason); a record the check refuses.
pub fn rotate_face(
    b: &Brep,
    at: Vec3,
    origin: Vec3,
    axis: Vec3,
    angle: f64,
) -> Result<PolyhedralEdit> {
    let (loops, shell_of) = faceted_loops(b)?;
    let pts = points(b);
    let tol = tolerance(b);
    let face = kernel::face_at(&pts, &loops, vec3(at), tol.max(1e-6))
        .ok_or_else(|| refused("there is no flat face of the solid at the picked point"))?;
    let edit = kernel::rotate_face(&pts, &loops, face, vec3(origin), vec3(axis), angle, tol)
        .map_err(crate::error::status)?;
    write(b, &edit, &shell_of)
}

/// The record of `edit`, its faces in the shells of the faces they came from, and its history.
pub(crate) fn write(
    input: &Brep,
    edit: &PolyhedronEdit,
    shell_of: &[usize],
) -> Result<PolyhedralEdit> {
    let bad = || refused("the edited faces do not close a solid");
    let at = |i: usize| {
        edit.points
            .get(i)
            .copied()
            .map(|p| record_vec3(p).into())
            .ok_or_else(bad)
    };
    // The input's edges by their two corners, for the history.
    let mut input_edge: HashMap<(usize, usize), usize> = HashMap::new();
    for (ei, e) in input.edges.iter().enumerate() {
        let [s, t] = e.vertices;
        let (s, t) = (s as usize, t as usize);
        input_edge.insert((s.min(t), s.max(t)), ei);
    }
    let mut edge_of: HashMap<(usize, usize), u32> = HashMap::new();
    let mut ends: Vec<(usize, usize)> = Vec::new();
    let mut uses: Vec<Vec<EdgeUseRef>> = Vec::new();
    let mut faces = Vec::with_capacity(edit.faces.len());
    let mut face_prov = Vec::with_capacity(edit.faces.len());
    let mut shells: Vec<Vec<OrientedFace>> = vec![Vec::new(); input.shells.len()];
    for (fi, f) in edit.faces.iter().enumerate() {
        let face = u32::try_from(fi).map_err(|_| bad())?;
        let mut loops = Vec::with_capacity(f.loops.len());
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for (li, lp) in f.loops.iter().enumerate() {
            let r#loop = u32::try_from(li).map_err(|_| bad())?;
            let mut edges = Vec::with_capacity(lp.len());
            for (k, &(a, uv_a)) in lp.iter().enumerate() {
                let &(b, uv_b) = lp.get((k + 1) % lp.len()).ok_or_else(bad)?;
                let (e, forward) = if let Some(&e) = edge_of.get(&(b, a)) {
                    (e, false)
                } else {
                    if edge_of.contains_key(&(a, b)) {
                        return Err(bad());
                    }
                    let e = u32::try_from(ends.len()).map_err(|_| bad())?;
                    edge_of.insert((a, b), e);
                    ends.push((a, b));
                    uses.push(Vec::new());
                    (e, true)
                };
                let position = u32::try_from(k).map_err(|_| bad())?;
                uses.get_mut(e as usize).ok_or_else(bad)?.push(EdgeUseRef {
                    face,
                    r#loop,
                    position,
                    upper: !forward,
                });
                for q in [uv_a, uv_b] {
                    for i in 0..2 {
                        let (l, h, x) = (lo.get_mut(i), hi.get_mut(i), q.get(i));
                        if let (Some(l), Some(h), Some(&x)) = (l, h, x) {
                            *l = l.min(x);
                            *h = h.max(x);
                        }
                    }
                }
                // The line in the plane's parameters, on the edge's interval in its direction.
                let (ps, pt) = if forward { (uv_a, uv_b) } else { (uv_b, uv_a) };
                edges.push(OrientedEdge {
                    edge: e,
                    forward,
                    pcurve: Curve2::Spline {
                        knots: vec![0.0, 0.0, 1.0, 1.0],
                        points: vec![ps, pt],
                    },
                });
            }
            loops.push(Loop::Edges { edges });
        }
        faces.push(Face {
            nurbs: None,
            surface: Surface::Plane {
                origin: record_vec3(f.origin).into(),
                u_axis: record_vec3(f.u).into(),
                v_axis: record_vec3(f.v).into(),
            },
            domain: [[lo[0], hi[0]], [lo[1], hi[1]]],
            loops,
        });
        let shell = shell_of.get(f.source).copied().ok_or_else(bad)?;
        shells.get_mut(shell).ok_or_else(bad)?.push(OrientedFace {
            face,
            forward: true,
        });
        face_prov.push(FaceProv {
            origins: vec![FaceOrigin::Face {
                operand: 0,
                face: f.source,
            }],
            change: match f.change {
                FaceChange::Kept => Change::Kept,
                FaceChange::Reshaped => Change::Modified,
                FaceChange::Split => Change::Split,
            },
        });
    }
    // Vertices as the edges first meet them.
    let tolerance = input.tolerance;
    let mut vertex_of: HashMap<usize, u32> = HashMap::new();
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut edges = Vec::with_capacity(ends.len());
    let mut edge_prov = Vec::with_capacity(ends.len());
    for ((s, t), uses) in ends.iter().copied().zip(uses) {
        if uses.len() != 2 {
            return Err(bad());
        }
        let mut number = |c: usize| -> Result<u32> {
            if let Some(&i) = vertex_of.get(&c) {
                return Ok(i);
            }
            let i = u32::try_from(vertices.len()).map_err(|_| bad())?;
            let vt = input.vertices.get(c).map_or(tolerance, |v| v.tolerance);
            vertices.push(Vertex {
                point: at(c)?,
                tolerance: vt,
            });
            vertex_of.insert(c, i);
            Ok(i)
        };
        let vs = [number(s)?, number(t)?];
        let mut sides: Vec<usize> = uses.iter().map(|u| u.face as usize).collect();
        sides.dedup();
        let origins = match input_edge.get(&(s.min(t), s.max(t))) {
            Some(&edge) => vec![EdgeOrigin::Edge { operand: 0, edge }],
            None => Vec::new(),
        };
        edge_prov.push(EdgeProv {
            faces: sides,
            origins,
        });
        edges.push(Edge {
            nurbs: None,
            curve: Curve::Line {
                start: at(s)?,
                end: at(t)?,
            },
            interval: [0.0, 1.0],
            vertices: vs,
            tolerance,
            uses,
        });
    }
    let body = Brep {
        version: input.version,
        tolerance,
        regions: input.regions.clone(),
        shells: input
            .shells
            .iter()
            .zip(shells)
            .map(|(old, faces)| match old {
                Shell::Faces { wires, .. } => Shell::Faces {
                    faces,
                    wires: wires.clone(),
                },
                other => other.clone(),
            })
            .collect(),
        faces,
        edges,
        vertices,
    };
    crate::record_check::validate(&body)
        .map_err(|_| refused("the edited faces do not make a valid solid"))?;
    match crate::faceted::faceted_volume(&body)? {
        Some(v) if v > 0.0 => {}
        _ => return Err(refused("the edit would turn the solid inside out")),
    }
    Ok(PolyhedralEdit {
        body,
        history: History {
            operands: 1,
            faces: face_prov,
            edges: edge_prov,
        },
        corner: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Brep {
        let body = crate::make_box([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]).unwrap();
        body.to_record().unwrap().0
    }

    #[test]
    fn a_corner_of_a_box_moves_and_the_record_closes() {
        let b = cube();
        let e = move_vertex(
            &b,
            Vec3::new(10.0, 10.0, 10.0),
            Vec3::new(10.0, 10.0, 15.0),
            1e-6,
        )
        .unwrap();
        assert_eq!(e.body.faces.len(), 7);
        assert_eq!(e.history.faces.len(), 7);
        assert_eq!(e.history.edges.len(), e.body.edges.len());
        let v = crate::faceted::faceted_volume(&e.body).unwrap().unwrap();
        assert!((v - (1000.0 + 250.0 / 3.0)).abs() < 1e-9, "{v}");
        assert_eq!(e.corner, Some(Vec3::new(10.0, 10.0, 15.0)));
    }

    #[test]
    fn a_top_face_turns_about_its_edge() {
        let b = cube();
        // 30° right-handed about -x along its back edge: the front edge rises by 10 tan 30°.
        // 30° and its tangent, written out (ops computes no geometry, its tests included).
        let (a, tan) = (std::f64::consts::FRAC_PI_6, 0.577_350_269_189_625_8);
        let axis = Vec3::new(-1.0, 0.0, 0.0);
        assert_eq!(
            outward_axis(
                &b,
                Vec3::new(5.0, 5.0, 10.0),
                Vec3::new(0.0, 10.0, 10.0),
                Vec3::new(1.0, 0.0, 0.0)
            ),
            Some(axis)
        );
        let e = rotate_face(
            &b,
            Vec3::new(5.0, 5.0, 10.0),
            Vec3::new(0.0, 10.0, 10.0),
            axis,
            a,
        )
        .unwrap();
        let v = crate::faceted::faceted_volume(&e.body).unwrap().unwrap();
        assert!((v - (1000.0 + 50.0 * 10.0 * tan)).abs() < 1e-9, "{v}");
        assert_eq!(
            e.history
                .faces
                .iter()
                .filter(|f| f.change == Change::Modified)
                .count(),
            4
        );
    }

    #[test]
    fn a_corner_and_an_edge_are_found_again_by_their_faces() {
        let b = cube();
        let faces = corner_faces(&b, Vec3::new(10.0, 10.0, 10.0), 1e-6).unwrap();
        assert_eq!(faces.len(), 3);
        // Taller: the faces still meet at the corner, now at z = 12.
        let tall = crate::make_box([0.0, 0.0, 0.0], [10.0, 10.0, 12.0])
            .unwrap()
            .to_record()
            .unwrap()
            .0;
        let lifted: Vec<Vec3> = faces
            .iter()
            .map(|p| {
                if p.z > 9.0 {
                    Vec3::new(p.x, p.y, p.z + 2.0)
                } else {
                    *p
                }
            })
            .collect();
        assert_eq!(
            corner_at_faces(&tall, &lifted, Vec3::new(10.0, 10.0, 10.0)).unwrap(),
            Vec3::new(10.0, 10.0, 12.0)
        );
        let (s, t, two) = edge_faces(&b, Vec3::new(5.0, 10.0, 10.0), 1e-6).unwrap();
        assert_eq!(two.len(), 2);
        let (p, d) = edge_of_faces(
            &b,
            &two,
            Vec3::new(5.0, 10.0, 10.0),
            Vec3::new(-1.0, 0.0, 0.0),
        )
        .unwrap();
        assert!(d.x < 0.0 && d.y == 0.0 && d.z == 0.0);
        assert!(p == s || p == t);
    }

    #[test]
    fn a_pick_away_from_a_corner_is_refused() {
        let b = cube();
        let e = move_vertex(
            &b,
            Vec3::new(5.0, 5.0, 10.0),
            Vec3::new(0.0, 0.0, 0.0),
            1e-6,
        );
        assert!(e.unwrap_err().to_string().contains("no corner"));
    }
}
