//! Planar bevel of a faceted solid record (every face flat, every edge straight): an
//! equal-distance chamfer of picked edges, or of all of them, that works at any corner and
//! shrinks the distance, edge by edge, where it does not fit ([`bevel_planar`]). The kernel's
//! [`solidcore::polyhedral_bevel`] computes the faces; this module reads the record's faces as
//! loops of corners, finds the picked edges, calls it, and writes the result as a record with its
//! history over the input (operand 0).

use std::collections::HashMap;

use solidcore::math::Point3;
use solidcore::polyhedral_bevel::{self as kernel, BevelOrigin, PlanarBevel};
use solidcore::polyhedral_edit as edit;
use solidcore_convert::{record_vec3, vec3};
use solidcore_record::brep::history::{
    Change, EdgeOrigin, EdgeProv, FaceOrigin, FaceProv, History,
};
use solidcore_record::brep::{
    Brep, Curve, Curve2, Edge, EdgeUseRef, Face, Loop, OrientedEdge, OrientedFace, Shell, Surface,
    Vertex,
};
use solidcore_record::Vec3;

use crate::polyhedral_edit::{faceted_loops, points, refused, tolerance};
use crate::Result;

/// The distance one edge got.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppliedDistance {
    /// The edge's middle, on the input record.
    pub edge: Vec3,
    /// The distance it was chamfered at: the full one, a smaller one where that does not fit
    /// (never below half), or 0 where the edge stayed sharp.
    pub distance: f64,
}

/// A planar bevel's result.
#[derive(Clone, Debug)]
pub struct PlanarBevelResult {
    /// The bevelled solid.
    pub body: Brep,
    /// Each face and edge of `body`, from the input's (operand 0).
    pub history: History,
    /// Each edge asked for, with the distance it got.
    pub edges: Vec<AppliedDistance>,
}

/// Bevel the edges of `b` at `edges` (a point on or within `reach` of each; every edge when
/// `None`) by `distance` along both faces of each. Where the distance does not fit at an edge it
/// shrinks there, to no less than half; an edge where even half does not fit stays sharp. The
/// result says what each edge got.
///
/// # Errors
/// [`crate::Error::Refused`] for a record with a curved face or edge, a pick with no edge within
/// `reach`, or a bevel the kernel refuses (with its reason); a record the check refuses.
pub fn bevel_planar(
    b: &Brep,
    edges: Option<&[Vec3]>,
    distance: f64,
    reach: f64,
) -> Result<PlanarBevelResult> {
    let (loops, shell_of) = faceted_loops(b)?;
    let pts = points(b);
    let tol = tolerance(b);
    let picked: Option<Vec<(usize, usize)>> = match edges {
        None => None,
        Some(at) => {
            let segments: Vec<(Point3, Point3)> = b
                .edges
                .iter()
                .map(|e| {
                    let [s, t] = e.vertices;
                    (
                        pts.get(s as usize).copied().unwrap_or(Point3::ZERO),
                        pts.get(t as usize).copied().unwrap_or(Point3::ZERO),
                    )
                })
                .collect();
            let mut out = Vec::with_capacity(at.len());
            for p in at {
                let (i, d) = edit::nearest_segment(&segments, vec3(*p))
                    .ok_or_else(|| refused("the solid has no edges"))?;
                if d.is_nan() || d > reach {
                    return Err(refused("there is no edge of the solid at a picked point"));
                }
                let e = b
                    .edges
                    .get(i)
                    .ok_or_else(|| refused("the solid has no edges"))?;
                let [s, t] = e.vertices;
                out.push((s as usize, t as usize));
            }
            Some(out)
        }
    };
    let bevel = kernel::bevel(&pts, &loops, picked.as_deref(), distance, tol)
        .map_err(crate::error::status)?;
    let applied = bevel
        .edges
        .iter()
        .filter_map(|e| {
            let (p, q) = (pts.get(e.a)?, pts.get(e.b)?);
            Some(AppliedDistance {
                edge: record_vec3((*p + *q) * 0.5),
                distance: e.distance,
            })
        })
        .collect();
    let (body, history) = write(b, &bevel, &loops, &shell_of)?;
    Ok(PlanarBevelResult {
        body,
        history,
        edges: applied,
    })
}

/// The record of a bevel, its faces in the shells of the faces they came from, and its history.
fn write(
    input: &Brep,
    bevel: &PlanarBevel,
    loops_in: &[Vec<Vec<usize>>],
    shell_of: &[usize],
) -> Result<(Brep, History)> {
    let bad = || refused("the bevelled faces do not close a solid");
    let at = |i: usize| {
        bevel
            .points
            .get(i)
            .copied()
            .map(|p| record_vec3(p).into())
            .ok_or_else(bad)
    };
    // The input's edges by their two corners, and the edge between each pair of input faces.
    let mut input_edge: HashMap<(usize, usize), usize> = HashMap::new();
    for (ei, e) in input.edges.iter().enumerate() {
        let [s, t] = e.vertices;
        let (s, t) = (s as usize, t as usize);
        input_edge.insert((s.min(t), s.max(t)), ei);
    }
    let mut face_pair: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    {
        let mut side_face: HashMap<(usize, usize), usize> = HashMap::new();
        for (fi, face) in loops_in.iter().enumerate() {
            for lp in face {
                for (k, &a) in lp.iter().enumerate() {
                    if let Some(&c) = lp.get((k + 1) % lp.len()) {
                        side_face.insert((a, c), fi);
                    }
                }
            }
        }
        for (&(a, c), &f) in &side_face {
            if let (Some(&g), Some(&e)) = (
                side_face.get(&(c, a)),
                input_edge.get(&(a.min(c), a.max(c))),
            ) {
                if f < g {
                    face_pair.entry((f, g)).or_default().push(e);
                }
            }
        }
    }
    let mut edge_of: HashMap<(usize, usize), u32> = HashMap::new();
    let mut ends: Vec<(usize, usize)> = Vec::new();
    let mut uses: Vec<Vec<EdgeUseRef>> = Vec::new();
    let mut faces = Vec::with_capacity(bevel.faces.len());
    let mut face_prov = Vec::with_capacity(bevel.faces.len());
    let mut shells: Vec<Vec<OrientedFace>> = vec![Vec::new(); input.shells.len()];
    for (fi, bf) in bevel.faces.iter().enumerate() {
        let f = &bf.face;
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
                        if let (Some(l), Some(h), Some(&x)) =
                            (lo.get_mut(i), hi.get_mut(i), q.get(i))
                        {
                            *l = l.min(x);
                            *h = h.max(x);
                        }
                    }
                }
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
        face_prov.push(match bf.origin {
            BevelOrigin::Face(src) => FaceProv {
                origins: vec![FaceOrigin::Face {
                    operand: 0,
                    face: src,
                }],
                change: Change::Modified,
            },
            BevelOrigin::Edge(a, c) => FaceProv {
                origins: input_edge
                    .get(&(a.min(c), a.max(c)))
                    .map(|&edge| FaceOrigin::Edge { operand: 0, edge })
                    .into_iter()
                    .collect(),
                change: Change::Generated,
            },
            BevelOrigin::Corner(_) => FaceProv {
                origins: Vec::new(),
                change: Change::Generated,
            },
        });
    }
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
            vertices.push(Vertex {
                point: at(c)?,
                tolerance,
            });
            vertex_of.insert(c, i);
            Ok(i)
        };
        let vs = [number(s)?, number(t)?];
        let mut sides: Vec<usize> = uses.iter().map(|u| u.face as usize).collect();
        sides.dedup();
        // Between what is left of two input faces: (part of) the input edge between them.
        let source = |i: usize| match bevel.faces.get(i).map(|f| f.origin) {
            Some(BevelOrigin::Face(f)) => Some(f),
            _ => None,
        };
        let origins = match (
            sides.first().and_then(|&i| source(i)),
            sides.get(1).and_then(|&i| source(i)),
        ) {
            (Some(f), Some(g)) => match face_pair.get(&(f.min(g), f.max(g))).map(Vec::as_slice) {
                Some(&[edge]) => vec![EdgeOrigin::Edge { operand: 0, edge }],
                _ => Vec::new(),
            },
            _ => Vec::new(),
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
        .map_err(|_| refused("the bevelled faces do not make a valid solid"))?;
    match crate::faceted::faceted_volume(&body)? {
        Some(v) if v > 0.0 => {}
        _ => return Err(refused("the bevel would turn the solid inside out")),
    }
    Ok((
        body,
        History {
            operands: 1,
            faces: face_prov,
            edges: edge_prov,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Brep {
        crate::make_box([0.0, 0.0, 0.0], [10.0, 10.0, 10.0])
            .unwrap()
            .to_record()
            .unwrap()
            .0
    }

    #[test]
    fn every_edge_of_a_box_is_bevelled_and_the_record_closes() {
        let b = cube();
        let r = bevel_planar(&b, None, 1.0, 1e-6).unwrap();
        assert_eq!(r.body.faces.len(), 26);
        assert_eq!(r.history.faces.len(), 26);
        assert_eq!(r.edges.len(), 12);
        assert!(r.edges.iter().all(|e| e.distance == 1.0));
        // 1000 less 12 strips' prisms and 8 corners: 928 + 52 / 3 (see the kernel's test).
        let v = crate::faceted::faceted_volume(&r.body).unwrap().unwrap();
        assert!((v - (928.0 + 52.0 / 3.0)).abs() < 1e-9, "{v}");
        let strips = r
            .history
            .faces
            .iter()
            .filter(|f| matches!(f.origins.as_slice(), [FaceOrigin::Edge { .. }]))
            .count();
        assert_eq!(strips, 12);
    }

    #[test]
    fn a_picked_edge_is_bevelled_and_a_pick_off_the_solid_is_refused() {
        let b = cube();
        let r = bevel_planar(&b, Some(&[Vec3::new(5.0, 0.0, 10.0)]), 2.0, 1e-6).unwrap();
        let v = crate::faceted::faceted_volume(&r.body).unwrap().unwrap();
        assert!((v - 980.0).abs() < 1e-9, "{v}");
        assert_eq!(r.body.faces.len(), 7);
        assert_eq!(
            r.edges.first().map(|e| e.edge),
            Some(Vec3::new(5.0, 0.0, 10.0))
        );
        let e = bevel_planar(&b, Some(&[Vec3::new(5.0, 5.0, 5.0)]), 1.0, 1e-6);
        assert!(e.unwrap_err().to_string().contains("no edge"));
    }
}
