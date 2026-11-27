//! Direct edits of a polyhedral solid: a solid whose faces are all planar polygons and whose edges
//! are all straight. Two edits are offered:
//!
//! - [`move_vertex`] moves one corner to a new point. Each face around the corner that is still
//!   flat afterwards keeps its loop with the corner moved. A face that would bend is split in two
//!   through the moved corner: the triangle the corner now spans, and the rest of the face, which
//!   keeps its plane.
//! - [`rotate_face`] turns one face about an axis. Each corner of the face moves to the point where
//!   the turned plane meets the planes of the other faces at that corner, so the faces around it
//!   extend or trim and keep their planes. The topology stays the same.
//!
//! Both refuse, with a reason, a result that would cross itself, fold a face over, collapse an
//! edge or turn a face inside out. The solid is given as points and, per face, its loops of point
//! indices, each loop run counter-clockwise about the face's outward normal for the outer
//! boundary (clockwise for a hole). The result gives each face its plane frame and the plane
//! parameters of every loop corner, so a caller can write the faces and their edges directly.
//!
//! Deviations: no upstream counterpart.

use crate::math::{Point3, Vec3};
use crate::{Result, SolidError};

/// The most faces an edit takes.
pub const MAX_FACES: usize = 20_000;

/// How a result face relates to the input face it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceChange {
    /// The same loops at the same places.
    Kept,
    /// The same loops, with some corners moved (the plane may have turned).
    Reshaped,
    /// One of the two pieces a face was split into.
    Split,
}

/// A face of an edit's result.
#[derive(Clone, Debug, PartialEq)]
pub struct EditedFace {
    /// The input face it came from.
    pub source: usize,
    /// How it relates to that face.
    pub change: FaceChange,
    /// The plane's origin (the first corner of its first loop).
    pub origin: Point3,
    /// The plane's first axis, a unit vector in the plane.
    pub u: Vec3,
    /// The plane's second axis: the outward normal crossed with `u`.
    pub v: Vec3,
    /// Each loop's corners: the point index and its plane parameters `(u, v)`.
    pub loops: Vec<Vec<(usize, [f64; 2])>>,
}

/// An edit's result: the points (index for index the input's, so unchanged points keep their
/// numbers) and the faces.
#[derive(Clone, Debug, PartialEq)]
pub struct PolyhedronEdit {
    /// The points, with the moved ones at their new places.
    pub points: Vec<Point3>,
    /// The faces, in input order, each split face's two pieces in place of it.
    pub faces: Vec<EditedFace>,
}

fn refuse(operation: &'static str, reason: &'static str) -> SolidError {
    SolidError::InvalidInput { operation, reason }
}

fn finite(p: Vec3) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

/// The index of the point nearest `at`, and its distance; `None` for no points.
pub fn nearest_vertex(points: &[Point3], at: Point3) -> Option<(usize, f64)> {
    points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, p.distance(at)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// The index of the segment nearest `at`, and its distance; `None` for no segments.
pub fn nearest_segment(segments: &[(Point3, Point3)], at: Point3) -> Option<(usize, f64)> {
    segments
        .iter()
        .enumerate()
        .map(|(i, &(a, b))| {
            let d = b - a;
            let len2 = d.length_squared();
            let t = if len2 > 0.0 {
                ((at - a).dot(d) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (i, (a + d * t).distance(at))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

pub(crate) fn point(points: &[Point3], i: usize) -> Result<Point3> {
    points.get(i).copied().ok_or_else(|| {
        refuse(
            "polyhedral edit",
            "a face uses a point that is not in the list",
        )
    })
}

/// Newell's normal of a face's loops: its direction is the outward normal of a face whose loops
/// run as the module says, its length twice the face's area.
pub(crate) fn newell(points: &[Point3], loops: &[Vec<usize>]) -> Result<Vec3> {
    let mut n = Vec3::ZERO;
    for lp in loops {
        for (k, &a) in lp.iter().enumerate() {
            let b = *lp
                .get((k + 1) % lp.len())
                .ok_or_else(|| refuse("polyhedral edit", "an empty loop"))?;
            let (p, q) = (point(points, a)?, point(points, b)?);
            n += Vec3::new(
                (p.y - q.y) * (p.z + q.z),
                (p.z - q.z) * (p.x + q.x),
                (p.x - q.x) * (p.y + q.y),
            );
        }
    }
    Ok(n)
}

/// A face's plane: unit outward normal and a point on it (the mean of its corners).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plane {
    pub(crate) n: Vec3,
    pub(crate) o: Point3,
}

impl Plane {
    pub(crate) fn height(&self, p: Point3) -> f64 {
        (p - self.o).dot(self.n)
    }
}

pub(crate) fn plane_of(points: &[Point3], loops: &[Vec<usize>], tol: f64) -> Result<Option<Plane>> {
    let n = newell(points, loops)?;
    let len = n.length();
    if len <= tol * tol {
        return Ok(None);
    }
    let mut sum = Vec3::ZERO;
    let mut count = 0.0;
    for &i in loops.iter().flatten() {
        sum += point(points, i)?;
        count += 1.0;
    }
    Ok(Some(Plane {
        n: n / len,
        o: sum / count,
    }))
}

/// Whether every corner of the loops lies within `tol` of `plane`.
pub(crate) fn flat(
    points: &[Point3],
    loops: &[Vec<usize>],
    plane: &Plane,
    tol: f64,
) -> Result<bool> {
    for &i in loops.iter().flatten() {
        if plane.height(point(points, i)?).abs() > tol {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The face's frame and the plane parameters of its corners.
pub(crate) fn frame(
    points: &[Point3],
    loops: &[Vec<usize>],
    n: Vec3,
    source: usize,
    change: FaceChange,
) -> Result<EditedFace> {
    let first = loops
        .first()
        .and_then(|l| l.first())
        .copied()
        .ok_or_else(|| refuse("polyhedral edit", "a face with no corners"))?;
    let o = point(points, first)?;
    // The first axis along the first side that is not square to the plane.
    let mut u = None;
    for &i in loops.iter().flatten() {
        let d = point(points, i)? - o;
        if let Some((_, unit)) = (d - n * d.dot(n)).length_and_unit() {
            u = Some(unit);
            break;
        }
    }
    let u = u.ok_or_else(|| refuse("polyhedral edit", "a face shrinks to nothing"))?;
    let v = n.cross(u);
    let mut out = Vec::with_capacity(loops.len());
    for lp in loops {
        let mut corners = Vec::with_capacity(lp.len());
        for &i in lp {
            let d = point(points, i)? - o;
            corners.push((i, [d.dot(u), d.dot(v)]));
        }
        out.push(corners);
    }
    Ok(EditedFace {
        source,
        change,
        origin: o,
        u,
        v,
        loops: out,
    })
}

/// Whether the plane parameters `q` lie inside the face, farther than `tol` from its boundary.
pub(crate) fn strictly_inside(face: &EditedFace, q: [f64; 2], tol: f64) -> bool {
    let mut inside = false;
    for lp in &face.loops {
        for (k, &(_, a)) in lp.iter().enumerate() {
            let Some(&(_, b)) = lp.get((k + 1) % lp.len()) else {
                return false;
            };
            // The distance to the side.
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 {
                (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (ex, ey) = (a[0] + t * dx - q[0], a[1] + t * dy - q[1]);
            if ex * ex + ey * ey <= tol * tol {
                return false;
            }
            // Even-odd crossings of the ray to +u.
            if (a[1] > q[1]) != (b[1] > q[1]) {
                let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * dx;
                if x > q[0] {
                    inside = !inside;
                }
            }
        }
    }
    inside
}

pub(crate) fn params(face: &EditedFace, p: Point3) -> [f64; 2] {
    let d = p - face.origin;
    [d.dot(face.u), d.dot(face.v)]
}

pub(crate) fn normal(face: &EditedFace) -> Vec3 {
    face.u.cross(face.v)
}

/// Whether `q` lies inside the face or within `tol` of its boundary.
pub(crate) fn inside_or_on(face: &EditedFace, q: [f64; 2], tol: f64) -> bool {
    near_boundary(face, q, tol) || strictly_inside(face, q, 0.0)
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Whether the segment `p`–`q` meets the face (its inside or its boundary, within `tol`)
/// anywhere but at the ends that are corners of the face (`p_on`, `q_on`). A segment from a
/// corner of the face meets it only where it runs into or along the face.
pub(crate) fn segment_meets_face(
    face: &EditedFace,
    p: Point3,
    q: Point3,
    p_on: bool,
    q_on: bool,
    tol: f64,
) -> bool {
    let n = normal(face);
    let (hp, hq) = ((p - face.origin).dot(n), (q - face.origin).dot(n));
    if (hp > tol && hq > tol) || (hp < -tol && hq < -tol) {
        return false;
    }
    if hp.abs() <= tol && hq.abs() <= tol {
        // In the face's plane: split the segment where it meets the face's sides and corners, and
        // try the middle of every piece, and each end that is not a corner of the face.
        let (a, b) = (params(face, p), params(face, q));
        let r = [b[0] - a[0], b[1] - a[1]];
        let len2 = r[0] * r[0] + r[1] * r[1];
        if len2 <= tol * tol {
            return (!p_on || !q_on) && inside_or_on(face, a, tol);
        }
        let mut cuts = vec![0.0, 1.0];
        for lp in &face.loops {
            for (k, &(_, c)) in lp.iter().enumerate() {
                let Some(&(_, d)) = lp.get((k + 1) % lp.len()) else {
                    continue;
                };
                let ca = [c[0] - a[0], c[1] - a[1]];
                // The corner's place along the segment, when it lies on the segment's line.
                let t = (ca[0] * r[0] + ca[1] * r[1]) / len2;
                if cross2(r, ca).abs() <= tol * len2.sqrt() {
                    cuts.push(t);
                }
                let s = [d[0] - c[0], d[1] - c[1]];
                let den = cross2(r, s);
                if den.abs() > f64::EPSILON * len2.max(1.0) {
                    let t = cross2(ca, s) / den;
                    let u = cross2(ca, r) / den;
                    if (-1e-12..=1.0 + 1e-12).contains(&u) {
                        cuts.push(t);
                    }
                }
            }
        }
        cuts.retain(|t| (0.0..=1.0).contains(t));
        cuts.sort_by(f64::total_cmp);
        let at = |t: f64| [a[0] + r[0] * t, a[1] + r[1] * t];
        if (!p_on && inside_or_on(face, a, tol)) || (!q_on && inside_or_on(face, b, tol)) {
            return true;
        }
        return cuts.windows(2).any(|w| match w {
            [t0, t1] if t1 - t0 > 1e-12 => inside_or_on(face, at((t0 + t1) * 0.5), tol),
            _ => false,
        });
    }
    let x = if hp.abs() <= tol {
        if p_on {
            return false;
        }
        p
    } else if hq.abs() <= tol {
        if q_on {
            return false;
        }
        q
    } else {
        p + (q - p) * (hp / (hp - hq))
    };
    inside_or_on(face, params(face, x), tol)
}

/// Whether the result crosses or touches itself: an edge that meets a face (its inside or its
/// boundary, within `tol`) away from the corners they share, which also finds a moved corner
/// within `tol` of a corner, edge or face it is not on. Only edges at a moved point and faces
/// that changed are tried; the rest were apart before and still are.
pub(crate) fn crosses_itself(edit: &PolyhedronEdit, moved: &[bool], tol: f64) -> bool {
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for face in &edit.faces {
        for lp in &face.loops {
            for (k, &(a, _)) in lp.iter().enumerate() {
                let Some(&(b, _)) = lp.get((k + 1) % lp.len()) else {
                    continue;
                };
                edges.push((a.min(b), a.max(b)));
            }
        }
    }
    edges.sort_unstable();
    edges.dedup();
    let is_moved = |i: usize| moved.get(i).copied().unwrap_or(false);
    if edit
        .faces
        .iter()
        .any(|f| f.change != FaceChange::Kept && loops_cross(f, moved, tol))
    {
        return true;
    }
    for face in &edit.faces {
        let changed = face.change != FaceChange::Kept;
        for &(a, b) in &edges {
            if !changed && !is_moved(a) && !is_moved(b) {
                continue;
            }
            let on_a = face.loops.iter().flatten().any(|&(i, _)| i == a);
            let on_b = face.loops.iter().flatten().any(|&(i, _)| i == b);
            if on_a && on_b {
                continue;
            }
            let (Some(&p), Some(&q)) = (edit.points.get(a), edit.points.get(b)) else {
                continue;
            };
            if segment_meets_face(face, p, q, on_a, on_b, tol) {
                return true;
            }
        }
    }
    false
}

/// The signed volume the faces enclose: positive for a solid whose loops run as the module says.
/// Newell's normal gives each flat face's area vector exactly, holes and dents included.
pub(crate) fn enclosed_volume(points: &[Point3], faces: &[Vec<Vec<usize>>]) -> Result<f64> {
    let mut v = 0.0;
    for loops in faces {
        let Some(&first) = loops.first().and_then(|l| l.first()) else {
            continue;
        };
        v += newell(points, loops)?.dot(point(points, first)?) / 6.0;
    }
    Ok(v)
}

/// The loops of an edit's faces, as point indices.
pub(crate) fn edit_loops(edit: &PolyhedronEdit) -> Vec<Vec<Vec<usize>>> {
    edit.faces
        .iter()
        .map(|f| {
            f.loops
                .iter()
                .map(|lp| lp.iter().map(|&(i, _)| i).collect())
                .collect()
        })
        .collect()
}

/// Whether every loop of a reshaped face still runs the way it did about the face's normal (an
/// outer loop counter-clockwise, a hole clockwise) with some area, and every hole's corners lie
/// inside the outer loop.
pub(crate) fn loops_keep_their_turn(
    before: &[Point3],
    after: &[Point3],
    loops: &[Vec<usize>],
    n_before: Vec3,
    n_after: Vec3,
    tol: f64,
) -> Result<bool> {
    for lp in loops {
        let lp = std::slice::from_ref(lp);
        let a0 = newell(before, lp)?.dot(n_before);
        let a1 = newell(after, lp)?.dot(n_after);
        if a1.abs() <= tol * tol || (a0 > 0.0) != (a1 > 0.0) {
            return Ok(false);
        }
    }
    if loops.len() > 1 {
        let outer = frame(
            after,
            loops.get(..1).unwrap_or_default(),
            n_after,
            0,
            FaceChange::Kept,
        )?;
        for &i in loops.iter().skip(1).flatten() {
            if !strictly_inside(&outer, params(&outer, point(after, i)?), tol) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// A loop corner: its point index and plane parameters.
type Corner = (usize, [f64; 2]);

/// Whether a changed face's own loops cross: a side at a moved corner that meets another side
/// of the face it does not share a corner with.
fn loops_cross(face: &EditedFace, moved: &[bool], tol: f64) -> bool {
    let mut sides: Vec<(Corner, Corner)> = Vec::new();
    for lp in &face.loops {
        for (k, &a) in lp.iter().enumerate() {
            if let Some(&b) = lp.get((k + 1) % lp.len()) {
                sides.push((a, b));
            }
        }
    }
    let is_moved = |i: usize| moved.get(i).copied().unwrap_or(false);
    let orient = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    for (i, &((ia, a), (ib, b))) in sides.iter().enumerate() {
        if !is_moved(ia) && !is_moved(ib) {
            continue;
        }
        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        for (j, &((ic, c), (id, d))) in sides.iter().enumerate() {
            if i == j || ic == ia || ic == ib || id == ia || id == ib {
                continue;
            }
            let other = ((d[0] - c[0]).powi(2) + (d[1] - c[1]).powi(2)).sqrt();
            // Signed distances of each side's ends from the other's line.
            let (oc, od) = (
                orient(a, b, c) / len.max(f64::MIN_POSITIVE),
                orient(a, b, d) / len.max(f64::MIN_POSITIVE),
            );
            let (oa, ob) = (
                orient(c, d, a) / other.max(f64::MIN_POSITIVE),
                orient(c, d, b) / other.max(f64::MIN_POSITIVE),
            );
            if oc.min(od) <= tol && oc.max(od) >= -tol && oa.min(ob) <= tol && oa.max(ob) >= -tol {
                return true;
            }
        }
    }
    false
}

pub(crate) fn check_input(points: &[Point3], faces: &[Vec<Vec<usize>>], tol: f64) -> Result<()> {
    if faces.len() < 4 || faces.len() > MAX_FACES {
        return Err(refuse(
            "polyhedral edit",
            "a solid needs 4 to 20000 faces for this edit",
        ));
    }
    if !(tol.is_finite() && tol > 0.0 && points.iter().all(|p| finite(*p))) {
        return Err(refuse(
            "polyhedral edit",
            "the points and the tolerance must be finite",
        ));
    }
    for lp in faces.iter().flatten() {
        if lp.len() < 3 {
            return Err(refuse(
                "polyhedral edit",
                "every loop needs at least three corners",
            ));
        }
        if lp.iter().any(|&i| i >= points.len()) {
            return Err(refuse(
                "polyhedral edit",
                "a face uses a point that is not in the list",
            ));
        }
    }
    Ok(())
}

/// The planes of the input faces, refusing a face that is not flat.
pub(crate) fn planes(points: &[Point3], faces: &[Vec<Vec<usize>>], tol: f64) -> Result<Vec<Plane>> {
    let mut out = Vec::with_capacity(faces.len());
    for loops in faces {
        let plane = plane_of(points, loops, tol)?
            .ok_or_else(|| refuse("polyhedral edit", "a face of the solid has no area"))?;
        if !flat(points, loops, &plane, tol)? {
            return Err(refuse("polyhedral edit", "a face of the solid is not flat"));
        }
        out.push(plane);
    }
    Ok(out)
}

/// The edges at point `i`: its neighbours along every loop through it.
fn neighbours(faces: &[Vec<Vec<usize>>], i: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for lp in faces.iter().flatten() {
        for (k, &c) in lp.iter().enumerate() {
            if c != i {
                continue;
            }
            let prev = lp.get((k + lp.len() - 1) % lp.len());
            let next = lp.get((k + 1) % lp.len());
            out.extend(prev.into_iter().chain(next).copied());
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Move corner `vertex` of the solid to `to`.
///
/// Every face around the corner that is still flat within `tol` keeps its loops. A face that
/// would bend is split into the triangle from the corner's two neighbours along that face to the
/// moved corner, and the rest of the face, which keeps its plane. That split needs the corner to
/// be convex in the face and the triangle it cuts off to hold no other corner of the face.
///
/// # Errors
/// Refused, with the reason: a face of the solid that is not flat; a corner that is not convex
/// in a face that must split; a move that collapses an edge, folds or turns a face over, or makes
/// the solid cross itself.
pub fn move_vertex(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    vertex: usize,
    to: Point3,
    tol: f64,
) -> Result<PolyhedronEdit> {
    const OP: &str = "move vertex";
    check_input(points, faces, tol)?;
    if !finite(to) {
        return Err(refuse(OP, "the target point must be finite"));
    }
    if vertex >= points.len() || !faces.iter().flatten().flatten().any(|&i| i == vertex) {
        return Err(refuse(OP, "the corner is not on the solid"));
    }
    let before = planes(points, faces, tol)?;
    let mut moved_points = points.to_vec();
    if let Some(slot) = moved_points.get_mut(vertex) {
        *slot = to;
    }
    let points_after = &moved_points;
    for j in neighbours(faces, vertex) {
        if point(points_after, j)?.distance(to) <= tol {
            return Err(refuse(
                OP,
                "the corner would land on the next corner along an edge, which collapses that edge",
            ));
        }
    }
    let mut out = Vec::with_capacity(faces.len() + 4);
    for (fi, (loops, old)) in faces.iter().zip(&before).enumerate() {
        if !loops.iter().flatten().any(|&i| i == vertex) {
            out.push(frame(points_after, loops, old.n, fi, FaceChange::Kept)?);
            continue;
        }
        // Still flat: the same loops with the corner moved.
        if let Some(plane) = plane_of(points_after, loops, tol)? {
            if flat(points_after, loops, &plane, tol)? {
                if plane.n.dot(old.n) <= 0.0
                    || !loops_keep_their_turn(points, points_after, loops, old.n, plane.n, tol)?
                {
                    return Err(refuse(
                        OP,
                        "the move would turn a face or a hole in it inside out",
                    ));
                }
                out.push(frame(
                    points_after,
                    loops,
                    plane.n,
                    fi,
                    FaceChange::Reshaped,
                )?);
                continue;
            }
        }
        // Bent: cut off the triangle at the corner.
        let mut rest = loops.clone();
        let mut triangle = None;
        for lp in &mut rest {
            let Some(k) = lp.iter().position(|&i| i == vertex) else {
                continue;
            };
            if lp.iter().filter(|&&i| i == vertex).count() > 1 {
                return Err(refuse(OP, "the corner meets a face more than once"));
            }
            let len = lp.len();
            let (Some(&a), Some(&b)) = (lp.get((k + len - 1) % len), lp.get((k + 1) % len)) else {
                return Err(refuse(OP, "an empty loop"));
            };
            let (pa, pv, pb) = (point(points, a)?, point(points, vertex)?, point(points, b)?);
            if (pv - pa).cross(pb - pv).dot(old.n) <= tol * tol {
                return Err(refuse(
                    OP,
                    "a face around the corner would bend, and the corner is not convex in that face, so the face cannot be split through it",
                ));
            }
            if len == 3 {
                return Err(refuse(
                    OP,
                    "a hole in a face around the corner is a triangle, and splitting the face would close it",
                ));
            }
            // No other corner of the face inside the triangle cut off.
            let cut = [(pa, pv), (pv, pb), (pb, pa)];
            for &i in loops.iter().flatten() {
                if i == a || i == b || i == vertex {
                    continue;
                }
                let p = point(points, i)?;
                if cut
                    .iter()
                    .all(|&(s, e)| (e - s).cross(p - s).dot(old.n) >= -tol * tol)
                {
                    return Err(refuse(
                        OP,
                        "a face around the corner would bend, and another corner of it is in the way of the split",
                    ));
                }
            }
            lp.remove(k);
            triangle = Some(vec![a, vertex, b]);
        }
        let triangle = triangle.ok_or_else(|| refuse(OP, "the corner is not on the face"))?;
        let tri = [triangle];
        // Any turn of the triangle is a valid corner; one folded flat onto the rest of the face
        // is found below, as the solid crossing itself.
        let tri_plane = plane_of(points_after, &tri, tol)?
            .ok_or_else(|| refuse(OP, "the move would fold a face around the corner flat"))?;
        let rest_plane = plane_of(points_after, &rest, tol)?
            .filter(|p| p.n.dot(old.n) > 0.0)
            .ok_or_else(|| {
                refuse(
                    OP,
                    "the move would fold a face around the corner over itself",
                )
            })?;
        if !loops_keep_their_turn(points, points_after, &rest, old.n, rest_plane.n, tol)? {
            return Err(refuse(
                OP,
                "the move would turn a face or a hole in it inside out",
            ));
        }
        out.push(frame(
            points_after,
            &rest,
            rest_plane.n,
            fi,
            FaceChange::Split,
        )?);
        out.push(frame(
            points_after,
            &tri,
            tri_plane.n,
            fi,
            FaceChange::Split,
        )?);
    }
    let edit = PolyhedronEdit {
        points: moved_points.clone(),
        faces: out,
    };
    let mut moved = vec![false; points.len()];
    if let Some(m) = moved.get_mut(vertex) {
        *m = true;
    }
    if crosses_itself(&edit, &moved, tol) {
        return Err(refuse(
            OP,
            "the move would make the solid cross itself or touch itself",
        ));
    }
    if enclosed_volume(&edit.points, &edit_loops(&edit))? <= tol * tol * tol {
        return Err(refuse(OP, "the move would turn the solid inside out"));
    }
    Ok(edit)
}

/// The point on the three planes `n · x = d`; `None` where two of them run parallel or the
/// three meet along a line.
fn meet(planes: [(Vec3, f64); 3]) -> Option<Point3> {
    let [(a, da), (b, db), (c, dc)] = planes;
    // The normals are unit vectors, so the determinant is the sine-like volume of their frame;
    // below a millionth the point runs off by a million times the planes' distances.
    let det = a.triple_product(b, c);
    if det.abs() < 1e-6 {
        return None;
    }
    let x = (b.cross(c) * da + c.cross(a) * db + a.cross(b) * dc) / det;
    finite(x).then_some(x)
}

/// Turn face `face` of the solid by `angle` (radians), right-handed about the line through
/// `origin` along `axis`. [`outward_axis`] gives the direction for which a positive angle turns
/// the face outward.
///
/// Each corner of the face moves to where the turned plane meets the planes of the faces beside
/// it at that corner. A corner with more than two such faces moves only when their planes still
/// meet the turned plane at one point.
///
/// # Errors
/// Refused, with the reason: a face of the solid that is not flat; a corner where the turned
/// plane runs along the other faces' meeting line, or where more than two faces would need a new
/// edge; a turn that collapses or flips an edge, turns a face inside out, or makes the solid
/// cross itself.
pub fn rotate_face(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    face: usize,
    origin: Point3,
    axis: Vec3,
    angle: f64,
    tol: f64,
) -> Result<PolyhedronEdit> {
    const OP: &str = "rotate face";
    check_input(points, faces, tol)?;
    if !finite(origin) || !finite(axis) || !angle.is_finite() {
        return Err(refuse(OP, "the axis and the angle must be finite"));
    }
    let axis = axis
        .unitize()
        .map_err(|_| refuse(OP, "the axis needs a direction"))?;
    let before = planes(points, faces, tol)?;
    let (Some(loops), Some(old)) = (faces.get(face), before.get(face)) else {
        return Err(refuse(OP, "the face is not on the solid"));
    };
    let n1 = old.n.rotate_vec_about_axis(axis, angle);
    let o1 = origin + (old.o - origin).rotate_vec_about_axis(axis, angle);
    let d1 = n1.dot(o1);
    let mut corners: Vec<usize> = loops.iter().flatten().copied().collect();
    corners.sort_unstable();
    corners.dedup();
    let mut after = points.to_vec();
    let mut moved = vec![false; points.len()];
    for &c in &corners {
        let p = point(points, c)?;
        // The distinct planes of the other faces at this corner.
        let mut others: Vec<Plane> = Vec::new();
        for (fi, (lp, pl)) in faces.iter().zip(&before).enumerate() {
            if fi == face || !lp.iter().flatten().any(|&i| i == c) {
                continue;
            }
            if !others.iter().any(|q| q.n.dot(pl.n) > 1.0 - 1e-12) {
                others.push(*pl);
            }
        }
        let (first, second) = match others.as_slice() {
            [] => return Err(refuse(OP, "a corner of the face meets no other face")),
            [only] => {
                // A corner along a straight edge: it slides along that edge's new line.
                let along = only.n.cross(n1).unitize().map_err(|_| {
                    refuse(OP, "the turned face would lie flat on a face beside it")
                })?;
                (*only, Plane { n: along, o: p })
            }
            _ => {
                // The two most different planes decide; the others must agree.
                let mut best = None;
                let mut best_angle = -1.0;
                for (i, a) in others.iter().enumerate() {
                    for b in others.iter().skip(i + 1) {
                        let s = a.n.cross(b.n).length();
                        if s > best_angle {
                            best_angle = s;
                            best = Some((*a, *b));
                        }
                    }
                }
                best.ok_or_else(|| refuse(OP, "a corner of the face meets no other face"))?
            }
        };
        let x = meet([
            (first.n, first.n.dot(first.o)),
            (second.n, second.n.dot(second.o)),
            (n1, d1),
        ])
        .ok_or_else(|| {
            refuse(
                OP,
                "at a corner of the face, the turned plane runs along the edge between the faces beside it",
            )
        })?;
        if others.iter().any(|q| q.height(x).abs() > tol) {
            return Err(refuse(
                OP,
                "a corner of the face meets more than two other faces, and turning the face would need a new edge there",
            ));
        }
        if x.distance(p) > tol {
            if let (Some(slot), Some(m)) = (after.get_mut(c), moved.get_mut(c)) {
                *slot = x;
                *m = true;
            }
        }
    }
    // The turned face stays near the solid: a corner sent past ten times the solid's size is a
    // turn close to lying along a face beside it.
    let (lo, hi) = bounds(points);
    let reach = 10.0 * (hi - lo).length().max(tol);
    let middle = (lo + hi) * 0.5;
    if after.iter().any(|p| p.distance(middle) > reach) {
        return Err(refuse(
            OP,
            "the turn is too close to lying along a face beside it: a corner would move more than ten times the solid's size",
        ));
    }
    // Each edge at a moved corner keeps its direction and some length.
    for &c in &corners {
        for j in neighbours(faces, c) {
            let (p, q) = (point(points, c)?, point(points, j)?);
            let (p1, q1) = (point(&after, c)?, point(&after, j)?);
            if p1.distance(q1) <= tol || (q1 - p1).dot(q - p) <= 0.0 {
                return Err(refuse(
                    OP,
                    "the turn is too large: an edge beside the face would shrink to nothing or flip over",
                ));
            }
        }
    }
    let mut out = Vec::with_capacity(faces.len());
    for (fi, (lp, old_plane)) in faces.iter().zip(&before).enumerate() {
        let touched = lp
            .iter()
            .flatten()
            .any(|&i| moved.get(i).copied().unwrap_or(false));
        if !touched && fi != face {
            out.push(frame(&after, lp, old_plane.n, fi, FaceChange::Kept)?);
            continue;
        }
        let plane = plane_of(&after, lp, tol)?
            .ok_or_else(|| refuse(OP, "the turn would shrink a face to nothing"))?;
        if plane.n.dot(old_plane.n) <= 0.0
            || !loops_keep_their_turn(points, &after, lp, old_plane.n, plane.n, tol)?
        {
            return Err(refuse(
                OP,
                "the turn would turn a face or a hole in it inside out",
            ));
        }
        if !flat(&after, lp, &plane, tol)? {
            return Err(refuse(
                OP,
                "a face beside the turned face would bend, so the turn needs a new edge",
            ));
        }
        out.push(frame(&after, lp, plane.n, fi, FaceChange::Reshaped)?);
    }
    let edit = PolyhedronEdit {
        points: after,
        faces: out,
    };
    if crosses_itself(&edit, &moved, tol) {
        return Err(refuse(
            OP,
            "the turn would make the solid cross itself or touch itself",
        ));
    }
    if enclosed_volume(&edit.points, &edit_loops(&edit))? <= tol * tol * tol {
        return Err(refuse(OP, "the turn would turn the solid inside out"));
    }
    Ok(edit)
}

/// The smallest box around the points: its lowest and highest corners.
pub(crate) fn bounds(points: &[Point3]) -> (Point3, Point3) {
    let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut hi = -lo;
    for p in points {
        lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
        hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
    }
    if lo.x > hi.x {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    (lo, hi)
}

/// `axis` or its reverse: the one about which a positive turn of face `face` moves the face's
/// middle out along its normal (right-handed about the result). `None` when the axis runs
/// within a hundredth of the face's size of its middle, where the choice is not stable, or the
/// face is not on the solid.
pub fn outward_axis(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    face: usize,
    origin: Point3,
    axis: Vec3,
    tol: f64,
) -> Option<Vec3> {
    let axis = axis.unitize().ok()?;
    let loops = faces.get(face)?;
    let plane = plane_of(points, loops, tol).ok()??;
    let corners: Vec<Point3> = loops
        .iter()
        .flatten()
        .filter_map(|&i| points.get(i).copied())
        .collect();
    let (lo, hi) = bounds(&corners);
    let push = axis.cross(plane.o - origin).dot(plane.n);
    if !push.is_finite() || push.abs() <= 1e-2 * (hi - lo).length() {
        return None;
    }
    Some(if push < 0.0 { -axis } else { axis })
}

/// A point inside face `face`, well clear of its boundary, near its corner `vertex`: on the
/// line that halves the corner's angle, a quarter of the shorter side in (half that, or less,
/// where the face is narrow there). `None` when the corner is not on the face or no such point
/// lies inside it.
pub fn point_in_face_near_corner(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    face: usize,
    vertex: usize,
    tol: f64,
) -> Option<Point3> {
    let loops = faces.get(face)?;
    let plane = plane_of(points, loops, tol).ok()??;
    let edited = frame(points, loops, plane.n, face, FaceChange::Kept).ok()?;
    for lp in loops {
        let Some(k) = lp.iter().position(|&i| i == vertex) else {
            continue;
        };
        let len = lp.len();
        let (a, b) = (lp.get((k + len - 1) % len)?, lp.get((k + 1) % len)?);
        let (pa, pv, pb) = (points.get(*a)?, points.get(vertex)?, points.get(*b)?);
        let (la, ua) = (*pa - *pv).length_and_unit()?;
        let (lb, ub) = (*pb - *pv).length_and_unit()?;
        // The halving line; where the sides run straight on, square to them in the plane.
        let half = (ua + ub).unitize().unwrap_or_else(|_| plane.n.cross(ub));
        let reach = 0.25 * la.min(lb);
        for scale in [1.0, 0.5, 0.25, 0.125] {
            for sign in [1.0, -1.0] {
                let q = *pv + half * (sign * scale * reach);
                if strictly_inside(&edited, params(&edited, q), tol.max(1e-3 * reach)) {
                    return Some(q);
                }
            }
        }
    }
    None
}

/// A point inside face `face`, clear of its boundary, beside the middle of its side from `a` to
/// `b` (either way round). `None` when that side is not on the face or no such point lies inside.
pub fn point_in_face_near_side(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    face: usize,
    a: usize,
    b: usize,
    tol: f64,
) -> Option<Point3> {
    let loops = faces.get(face)?;
    let plane = plane_of(points, loops, tol).ok()??;
    let edited = frame(points, loops, plane.n, face, FaceChange::Kept).ok()?;
    let on = loops.iter().any(|lp| {
        lp.iter().enumerate().any(|(k, &i)| {
            let j = lp.get((k + 1) % lp.len()).copied();
            (i == a && j == Some(b)) || (i == b && j == Some(a))
        })
    });
    if !on {
        return None;
    }
    let (pa, pb) = (points.get(a)?, points.get(b)?);
    let (len, t) = (*pb - *pa).length_and_unit()?;
    let middle = (*pa + *pb) * 0.5;
    let across = plane.n.cross(t);
    for scale in [0.1, 0.05, 0.02, 0.01] {
        for sign in [1.0, -1.0] {
            let q = middle + across * (sign * scale * len);
            if strictly_inside(&edited, params(&edited, q), tol.max(1e-3 * scale * len)) {
                return Some(q);
            }
        }
    }
    None
}

/// The faces of the solid around corner `vertex`, in input order.
pub fn faces_at_corner(faces: &[Vec<Vec<usize>>], vertex: usize) -> Vec<usize> {
    faces
        .iter()
        .enumerate()
        .filter(|(_, loops)| loops.iter().flatten().any(|&i| i == vertex))
        .map(|(fi, _)| fi)
        .collect()
}

/// The corners every one of `picked` (face indices) has, nearest `near` first.
pub fn corners_of_faces(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    picked: &[usize],
    near: Point3,
) -> Vec<usize> {
    let mut common: Option<Vec<usize>> = None;
    for &fi in picked {
        let Some(loops) = faces.get(fi) else {
            return Vec::new();
        };
        let mut own: Vec<usize> = loops.iter().flatten().copied().collect();
        own.sort_unstable();
        own.dedup();
        common = Some(match common {
            None => own,
            Some(c) => c
                .into_iter()
                .filter(|i| own.binary_search(i).is_ok())
                .collect(),
        });
    }
    let mut out = common.unwrap_or_default();
    out.sort_by(|&i, &j| {
        let d = |k: usize| points.get(k).map_or(f64::INFINITY, |p| p.distance(near));
        d(i).total_cmp(&d(j))
    });
    out
}

/// The edge between faces `a` and `b` nearest `near`: a point on it (its end nearest `near`'s
/// side) and its direction, run the way `like` points. `None` when the faces share no edge or
/// `like` is square to it.
pub fn edge_between_faces(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    a: usize,
    b: usize,
    near: Point3,
    like: Vec3,
) -> Option<(Point3, Vec3)> {
    let shared = corners_of_faces(points, faces, &[a, b], near);
    let loops = faces.get(a)?;
    let mut best: Option<(f64, Point3, Vec3)> = None;
    for lp in loops {
        for (k, &i) in lp.iter().enumerate() {
            let j = *lp.get((k + 1) % lp.len())?;
            if !shared.contains(&i) || !shared.contains(&j) {
                continue;
            }
            let (p, q) = (*points.get(i)?, *points.get(j)?);
            let along = (q - p).dot(like);
            if !along.is_finite() || along == 0.0 {
                continue;
            }
            let d = if along < 0.0 { p - q } else { q - p };
            let gap = nearest_segment(&[(p, q)], near).map_or(f64::INFINITY, |(_, g)| g);
            if best.as_ref().is_none_or(|(g, ..)| gap < *g) {
                best = Some((gap, p, d));
            }
        }
    }
    best.map(|(_, p, d)| (p, d))
}

/// The face whose inside or boundary holds `at` within `tol`: the nearest by distance to its
/// plane among those whose loops hold the point's projection.
pub fn face_at(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    at: Point3,
    tol: f64,
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (fi, loops) in faces.iter().enumerate() {
        let Ok(Some(plane)) = plane_of(points, loops, tol) else {
            continue;
        };
        let h = plane.height(at).abs();
        if h > tol {
            continue;
        }
        let Ok(face) = frame(points, loops, plane.n, fi, FaceChange::Kept) else {
            continue;
        };
        let q = params(&face, at);
        let on = strictly_inside(&face, q, 0.0) || near_boundary(&face, q, tol);
        if on && best.is_none_or(|(_, b)| h < b) {
            best = Some((fi, h));
        }
    }
    best.map(|(fi, _)| fi)
}

pub(crate) fn near_boundary(face: &EditedFace, q: [f64; 2], tol: f64) -> bool {
    for lp in &face.loops {
        for (k, &(_, a)) in lp.iter().enumerate() {
            let Some(&(_, b)) = lp.get((k + 1) % lp.len()) else {
                continue;
            };
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 {
                (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (ex, ey) = (a[0] + t * dx - q[0], a[1] + t * dy - q[1]);
            if ex * ex + ey * ey <= tol * tol {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box from the origin to `(sx, sy, sz)`: corners numbered by bits (x = 1, y = 2, z = 4),
    /// faces outward and counter-clockwise.
    fn cuboid(sx: f64, sy: f64, sz: f64) -> (Vec<Point3>, Vec<Vec<Vec<usize>>>) {
        let points = (0..8)
            .map(|i| {
                Point3::new(
                    if i & 1 == 0 { 0.0 } else { sx },
                    if i & 2 == 0 { 0.0 } else { sy },
                    if i & 4 == 0 { 0.0 } else { sz },
                )
            })
            .collect();
        let faces = vec![
            vec![vec![0, 2, 3, 1]], // bottom, -z
            vec![vec![4, 5, 7, 6]], // top, +z
            vec![vec![0, 1, 5, 4]], // front, -y
            vec![vec![2, 6, 7, 3]], // back, +y
            vec![vec![0, 4, 6, 2]], // left, -x
            vec![vec![1, 3, 7, 5]], // right, +x
        ];
        (points, faces)
    }

    fn volume(edit: &PolyhedronEdit) -> f64 {
        // The divergence theorem over the triangles of each face's fan (convex faces).
        let mut v = 0.0;
        for f in &edit.faces {
            for lp in &f.loops {
                let Some(&(a, _)) = lp.first() else { continue };
                for w in lp.windows(2).skip(1) {
                    let (p, q, r) = (edit.points[a], edit.points[w[0].0], edit.points[w[1].0]);
                    v += p.dot(q.cross(r)) / 6.0;
                }
            }
        }
        v
    }

    #[test]
    fn a_corner_moved_up_splits_the_top_and_keeps_the_sides() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        // Corner 7 (10, 10, 10) up by 5: the right and back faces stay flat, the top splits.
        let e = move_vertex(&p, &f, 7, Point3::new(10.0, 10.0, 15.0), 1e-7).unwrap();
        assert_eq!(e.faces.len(), 7);
        let changes: Vec<FaceChange> = e.faces.iter().map(|f| f.change).collect();
        assert_eq!(
            changes.iter().filter(|c| **c == FaceChange::Split).count(),
            2
        );
        assert_eq!(
            changes
                .iter()
                .filter(|c| **c == FaceChange::Reshaped)
                .count(),
            2
        );
        // The box plus the tetrahedron over the top's triangle: 1000 + 50 * 5 / 3.
        assert!(
            (volume(&e) - (1000.0 + 250.0 / 3.0)).abs() < 1e-9,
            "{}",
            volume(&e)
        );
    }

    #[test]
    fn a_corner_moved_in_its_faces_plane_keeps_that_face() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        // Corner 7 along +x within the top and back planes: the right face splits.
        let e = move_vertex(&p, &f, 7, Point3::new(14.0, 10.0, 10.0), 1e-7).unwrap();
        assert_eq!(e.faces.len(), 7);
        assert!((volume(&e) - (1000.0 + 4.0 * 50.0 / 3.0)).abs() < 1e-9);
    }

    #[test]
    fn a_corner_pushed_through_the_solid_is_refused() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        let e = move_vertex(&p, &f, 7, Point3::new(-5.0, -5.0, -5.0), 1e-7);
        assert!(e.is_err());
        let onto = move_vertex(&p, &f, 7, Point3::new(10.0, 10.0, 0.0), 1e-7);
        assert!(onto.unwrap_err().to_string().contains("collapses"));
    }

    #[test]
    fn a_face_turned_about_its_edge_tilts_the_top_and_keeps_the_rest() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        // The top about its back edge (y = 10, z = 10), right-handed about +x by 30°: the front
        // edge drops by 10 tan(30°). About -x the same angle raises it as far.
        let a = 30f64.to_radians();
        let e = rotate_face(&p, &f, 1, Point3::new(0.0, 10.0, 10.0), Vec3::X, a, 1e-7).unwrap();
        let drop = 10.0 * a.tan();
        assert!((e.points[4].z - (10.0 - drop)).abs() < 1e-9);
        assert!((e.points[5].z - (10.0 - drop)).abs() < 1e-9);
        assert!((e.points[6].z - 10.0).abs() < 1e-12);
        assert!((volume(&e) - (1000.0 - 10.0 * 10.0 * drop / 2.0)).abs() < 1e-9);
        let up = rotate_face(&p, &f, 1, Point3::new(0.0, 10.0, 10.0), -Vec3::X, a, 1e-7).unwrap();
        assert!((up.points[4].z - (10.0 + drop)).abs() < 1e-9);
    }

    #[test]
    fn a_turn_is_right_handed_even_with_the_axis_through_the_middle() {
        // Audit: the old outward flip swapped sides when the axis crossed the face's middle.
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        let a = 10f64.to_radians();
        for y in [5.0, 5.000_000_001, 4.999_999_999] {
            let e = rotate_face(&p, &f, 1, Point3::new(0.0, y, 10.0), Vec3::X, a, 1e-7).unwrap();
            // Right-handed about +x: the front (y = 0) drops, the back rises.
            assert!(e.points[4].z < 10.0 && e.points[6].z > 10.0, "{y}");
        }
        // The outward direction is not given where the axis runs through the middle...
        assert_eq!(
            outward_axis(&p, &f, 1, Point3::new(0.0, 5.0, 10.0), Vec3::X, 1e-7),
            None
        );
        // ...and is given along an edge: about the back edge, -x turns the top outward.
        let out = outward_axis(&p, &f, 1, Point3::new(0.0, 10.0, 10.0), Vec3::X, 1e-7).unwrap();
        assert!((out - (-Vec3::X)).length() < 1e-12);
    }

    #[test]
    fn a_turn_close_to_ninety_degrees_is_refused() {
        // Audit: 1.5707963 rad (a tenth of a micro-radian short of 90°) sent a corner to
        // z = 3.7e8 mm.
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        let e = rotate_face(
            &p,
            &f,
            1,
            Point3::new(0.0, 10.0, 10.0),
            Vec3::X,
            std::f64::consts::FRAC_PI_2 - 3e-8,
            1e-7,
        );
        assert!(e.is_err());
    }

    /// A prism `h` tall over the counter-clockwise `outer` outline with counter-clockwise
    /// `holes` through it: bottom points first, then top points.
    fn prism(
        outer: &[[f64; 2]],
        holes: &[Vec<[f64; 2]>],
        h: f64,
    ) -> (Vec<Point3>, Vec<Vec<Vec<usize>>>) {
        let mut rings: Vec<Vec<usize>> = Vec::new();
        let mut flat: Vec<[f64; 2]> = Vec::new();
        for ring in std::iter::once(outer).chain(holes.iter().map(Vec::as_slice)) {
            rings.push((flat.len()..flat.len() + ring.len()).collect());
            flat.extend_from_slice(ring);
        }
        let n = flat.len();
        let mut points: Vec<Point3> = flat.iter().map(|q| Point3::new(q[0], q[1], 0.0)).collect();
        points.extend(flat.iter().map(|q| Point3::new(q[0], q[1], h)));
        let top = |r: &Vec<usize>| r.iter().map(|i| i + n).collect::<Vec<_>>();
        let rev = |r: Vec<usize>| r.into_iter().rev().collect::<Vec<_>>();
        let mut bottom = vec![rev(rings[0].clone())];
        bottom.extend(rings.iter().skip(1).cloned());
        let mut upper = vec![top(&rings[0])];
        upper.extend(rings.iter().skip(1).map(|r| rev(top(r))));
        let mut faces = vec![bottom, upper];
        for (k, r) in rings.iter().enumerate() {
            for (j, &a) in r.iter().enumerate() {
                let b = r[(j + 1) % r.len()];
                faces.push(vec![if k == 0 {
                    vec![a, b, b + n, a + n]
                } else {
                    vec![b, a, a + n, b + n]
                }]);
            }
        }
        (points, faces)
    }

    #[test]
    fn a_corner_snapped_onto_another_corner_of_the_same_solid_is_refused() {
        // Audit: an L prism (20 x 20, arms 10 wide, 10 tall); corner (20, 10, 10) onto (0, 20, 0)
        // was accepted, inside out in part.
        let l = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 10.0],
            [10.0, 10.0],
            [10.0, 20.0],
            [0.0, 20.0],
        ];
        let (p, f) = prism(&l, &[], 10.0);
        assert!((enclosed_volume(&p, &f).unwrap() - 3000.0).abs() < 1e-9);
        let e = move_vertex(&p, &f, 8, Point3::new(0.0, 20.0, 0.0), 1e-7);
        assert!(e.is_err(), "{e:?}");
        // Onto a point in the middle of an edge it is not on, or a face it is not on: refused too.
        assert!(move_vertex(&p, &f, 8, Point3::new(10.0, 15.0, 10.0), 1e-7).is_err());
        assert!(move_vertex(&p, &f, 8, Point3::new(5.0, 20.0, 5.0), 1e-7).is_err());
        // A move inside the solid's own space stays allowed.
        assert!(move_vertex(&p, &f, 8, Point3::new(22.0, 10.0, 12.0), 1e-7).is_ok());
    }

    #[test]
    fn a_hole_corner_moved_out_of_its_hole_is_refused() {
        // Audit: a 30 x 30 x 10 plate with a 10 x 10 hole; hole corner (10, 20, 10) to (25, 5, 10)
        // was accepted with the hole turned over (volume 8500).
        let hole = vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]];
        let (p, f) = prism(
            &[[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
            &[hole],
            10.0,
        );
        assert!((enclosed_volume(&p, &f).unwrap() - 8000.0).abs() < 1e-9);
        let corner = p
            .iter()
            .position(|q| q.distance(Point3::new(10.0, 20.0, 10.0)) < 1e-12)
            .unwrap();
        assert!(move_vertex(&p, &f, corner, Point3::new(25.0, 5.0, 10.0), 1e-7).is_err());
        // Within the hole's own space the move is fine: the hole grows.
        let e = move_vertex(&p, &f, corner, Point3::new(9.0, 21.0, 10.0), 1e-7).unwrap();
        assert!(enclosed_volume(&e.points, &edit_loops(&e)).unwrap() < 8000.0);
    }

    #[test]
    fn a_corner_pushed_through_a_tetrahedron_is_refused() {
        // Audit: the kernel itself refuses a result that is inside out.
        let p = vec![
            Point3::new(0.0, 0.0, 0.0),
            Point3::new(10.0, 0.0, 0.0),
            Point3::new(0.0, 10.0, 0.0),
            Point3::new(0.0, 0.0, 10.0),
        ];
        let f = vec![
            vec![vec![0, 2, 1]],
            vec![vec![0, 1, 3]],
            vec![vec![0, 3, 2]],
            vec![vec![1, 2, 3]],
        ];
        assert!((enclosed_volume(&p, &f).unwrap() - 1000.0 / 6.0).abs() < 1e-9);
        for to in [
            [2.0, 2.0, -5.0],
            [3.0, 3.0, -0.5],
            [1.0, 1.0, -20.0],
            [-1.0, -1.0, -1.0],
        ] {
            let e = move_vertex(&p, &f, 3, Point3::new(to[0], to[1], to[2]), 1e-7);
            assert!(e.is_err(), "{to:?}: {e:?}");
        }
    }

    #[test]
    fn a_turn_that_flips_an_edge_is_refused() {
        let (p, f) = cuboid(10.0, 10.0, 2.0);
        let e = rotate_face(
            &p,
            &f,
            1,
            Point3::new(0.0, 10.0, 2.0),
            Vec3::X,
            60f64.to_radians(),
            1e-7,
        );
        assert!(e.unwrap_err().to_string().contains("too large"));
    }

    #[test]
    fn faces_and_corners_are_found_by_point() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        assert_eq!(face_at(&p, &f, Point3::new(5.0, 5.0, 10.0), 1e-6), Some(1));
        assert_eq!(face_at(&p, &f, Point3::new(5.0, 0.0, 5.0), 1e-6), Some(2));
        assert_eq!(face_at(&p, &f, Point3::new(5.0, 5.0, 11.0), 1e-6), None);
        assert_eq!(
            nearest_vertex(&p, Point3::new(9.0, 9.5, 10.2)).map(|v| v.0),
            Some(7)
        );
        let segs = [(p[0], p[1]), (p[1], p[3])];
        let (i, d) = nearest_segment(&segs, Point3::new(5.0, -2.0, 0.0)).unwrap();
        assert_eq!(i, 0);
        assert!((d - 2.0).abs() < 1e-12);
    }
}
