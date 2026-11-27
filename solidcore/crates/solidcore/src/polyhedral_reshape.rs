//! Two more direct edits of a polyhedral solid (every face a flat polygon, every edge straight),
//! beside [`crate::polyhedral_edit`]:
//!
//! - [`move_vertices`] moves several corners at once: an edge, a face, or any group. Each face
//!   that stays flat keeps its loops. A face that would bend keeps the part spanned by its
//!   corners that did not move, in its own plane, and the rest becomes flat pieces: one where a
//!   run of moved corners still lies in one plane with the two still corners beside it, else a
//!   fan of triangles. One moved corner is exactly [`crate::polyhedral_edit::move_vertex`]'s
//!   split.
//! - [`split_face`] splits a flat face along the straight line between two points on its outer
//!   boundary: a crease that [`move_vertices`] can fold. A point that is not a corner becomes one,
//!   on the face and on the face across that side.
//!
//! Both give a [`PolyhedronEdit`] and refuse, with a reason, a result that would cross itself or
//! turn inside out. Deviations: no upstream counterpart.

use crate::math::{Point3, Vec3};
use crate::polyhedral_edit::{self as pe, EditedFace, FaceChange, PolyhedronEdit};
use crate::{Result, SolidError};

/// The most corners one call may move.
pub const MAX_MOVES: usize = 10_000;

fn refuse(operation: &'static str, reason: &'static str) -> SolidError {
    SolidError::InvalidInput { operation, reason }
}

fn finite(p: Vec3) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

/// `p` moved by the affine map whose rows are `m` (`[a, b, c, d]`: `a x + b y + c z + d`).
pub fn affine(m: &[[f64; 4]; 3], p: Point3) -> Point3 {
    let row = |r: &[f64; 4]| {
        let [a, b, c, d] = *r;
        a * p.x + b * p.y + c * p.z + d
    };
    let [x, y, z] = m;
    Point3::new(row(x), row(y), row(z))
}

/// Whether every point of `ids` lies within `tol` of one plane, and that plane's unit normal
/// (`None` for fewer than three points or points on one line).
fn common_plane(points: &[Point3], ids: &[usize], tol: f64) -> Result<Option<Vec3>> {
    let lp = vec![ids.to_vec()];
    let Some(plane) = pe::plane_of(points, &lp, tol)? else {
        return Ok(None);
    };
    Ok(pe::flat(points, &lp, &plane, tol)?.then_some(plane.n))
}

/// The flat pieces a bent face becomes: the part spanned by its still corners, in its old plane,
/// and for each run of moved corners, one piece when the run lies in one plane with the still
/// corners beside it, else a fan of triangles from the first still corner.
fn split_bent(
    before: &[Point3],
    after: &[Point3],
    lp: &[usize],
    moved: &[bool],
    old_n: Vec3,
    tol: f64,
) -> Result<Vec<Vec<usize>>> {
    const OP: &str = "move vertices";
    let is_moved = |i: usize| moved.get(i).copied().unwrap_or(false);
    let still: Vec<usize> = lp.iter().copied().filter(|&i| !is_moved(i)).collect();
    let mut pieces = Vec::new();
    // Too few still corners to keep a piece of the old plane: the whole face as a fan.
    let keeps =
        still.len() >= 3 && pe::plane_of(after, std::slice::from_ref(&still), tol)?.is_some();
    if !keeps {
        let first = *lp.first().ok_or_else(|| refuse(OP, "an empty loop"))?;
        for w in lp.windows(2).skip(1) {
            if let [a, b] = w {
                pieces.push(vec![first, *a, *b]);
            }
        }
        return Ok(pieces);
    }
    // The still part must keep its turn, and no still corner may lie in a piece cut away.
    let rest = vec![still.clone()];
    let was = pe::newell(before, &rest)?.dot(old_n);
    if was <= tol * tol {
        return Err(refuse(
            OP,
            "a face that would bend is not convex where its moved corners are, so its still part cannot be kept",
        ));
    }
    pieces.push(still);
    let n = lp.len();
    let start = (0..n)
        .find(|&k| lp.get(k).is_some_and(|&i| !is_moved(i)))
        .ok_or_else(|| refuse(OP, "an empty loop"))?;
    let mut k = 0;
    while k < n {
        let at = |j: usize| lp.get((start + j) % n).copied().unwrap_or(usize::MAX);
        if is_moved(at(k)) {
            k += 1;
            continue;
        }
        // A run of moved corners after this still one.
        let mut j = k + 1;
        while j < n + 1 && is_moved(at(j)) {
            j += 1;
        }
        if j > k + 1 {
            let run: Vec<usize> = (k..=j).map(at).collect();
            // In the old face, the run's piece must hold no still corner.
            let cut: Vec<Point3> = run.iter().filter_map(|&i| before.get(i).copied()).collect();
            for &i in lp {
                if run.contains(&i) || is_moved(i) {
                    continue;
                }
                let Some(&p) = before.get(i) else { continue };
                if inside_convex(&cut, p, old_n, tol) {
                    return Err(refuse(
                        OP,
                        "a face that would bend has another corner in the way of the piece that bends",
                    ));
                }
            }
            if common_plane(after, &run, tol)?.is_some() {
                pieces.push(run);
            } else if let Some((&first, others)) = run.split_first() {
                for w in others.windows(2) {
                    if let [a, b] = w {
                        pieces.push(vec![first, *a, *b]);
                    }
                }
            }
        }
        k = j;
    }
    Ok(pieces)
}

/// Whether `p` lies inside or on the convex polygon `poly` (counter-clockwise about `n`).
fn inside_convex(poly: &[Point3], p: Point3, n: Vec3, tol: f64) -> bool {
    let m = poly.len();
    m >= 3
        && (0..m).all(|k| match (poly.get(k), poly.get((k + 1) % m)) {
            (Some(&a), Some(&b)) => (b - a).cross(p - a).dot(n) >= -tol * tol,
            _ => false,
        })
}

/// Move corners of the solid at once: `moves` gives each corner's point index and where it goes.
///
/// Each face that stays flat within `tol` keeps its loops. A face that would bend keeps the part
/// spanned by its still corners in its old plane; the rest becomes one flat piece per run of
/// moved corners where that run lies in one plane with the still corners beside it, else a fan
/// of triangles. A face with no three still corners off one line becomes a fan of triangles.
///
/// # Errors
/// Refused, with the reason: a face of the solid that is not flat; a corner not on the solid, a
/// repeated one or a target that is not finite; a face with a hole that would bend; a move that
/// collapses an edge, folds or turns a face over, or makes the solid cross or touch itself.
pub fn move_vertices(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    moves: &[(usize, Point3)],
    tol: f64,
) -> Result<PolyhedronEdit> {
    const OP: &str = "move vertices";
    pe::check_input(points, faces, tol)?;
    if moves.is_empty() || moves.len() > MAX_MOVES {
        return Err(refuse(OP, "give 1 to 10000 corners to move"));
    }
    let mut moved = vec![false; points.len()];
    let mut after = points.to_vec();
    for &(v, to) in moves {
        if !finite(to) {
            return Err(refuse(OP, "every target point must be finite"));
        }
        if v >= points.len() || !faces.iter().flatten().flatten().any(|&i| i == v) {
            return Err(refuse(OP, "a corner to move is not on the solid"));
        }
        match (moved.get_mut(v), after.get_mut(v)) {
            (Some(m), Some(slot)) if !*m => {
                *m = true;
                *slot = to;
            }
            _ => return Err(refuse(OP, "a corner is listed twice")),
        }
    }
    let before = pe::planes(points, faces, tol)?;
    // No edge may collapse.
    for loops in faces {
        for lp in loops {
            for (k, &a) in lp.iter().enumerate() {
                let b = *lp
                    .get((k + 1) % lp.len())
                    .ok_or_else(|| refuse(OP, "an empty loop"))?;
                if pe::point(&after, a)?.distance(pe::point(&after, b)?) <= tol {
                    return Err(refuse(OP, "two corners joined by an edge would land on each other, which collapses that edge"));
                }
            }
        }
    }
    let is_moved = |i: usize| moved.get(i).copied().unwrap_or(false);
    let mut out = Vec::with_capacity(faces.len() + 8);
    for (fi, (loops, old)) in faces.iter().zip(&before).enumerate() {
        if !loops.iter().flatten().any(|&i| is_moved(i)) {
            out.push(pe::frame(&after, loops, old.n, fi, FaceChange::Kept)?);
            continue;
        }
        if let Some(plane) = pe::plane_of(&after, loops, tol)? {
            if pe::flat(&after, loops, &plane, tol)? {
                if plane.n.dot(old.n) <= 0.0
                    || !pe::loops_keep_their_turn(points, &after, loops, old.n, plane.n, tol)?
                {
                    return Err(refuse(
                        OP,
                        "the move would turn a face or a hole in it inside out",
                    ));
                }
                out.push(pe::frame(&after, loops, plane.n, fi, FaceChange::Reshaped)?);
                continue;
            }
        }
        let [lp] = loops.as_slice() else {
            return Err(refuse(
                OP,
                "a face with a hole in it would bend; move corners so that it stays flat",
            ));
        };
        let pieces = split_bent(points, &after, lp, &moved, old.n, tol)?;
        for (k, piece) in pieces.iter().enumerate() {
            let one = vec![piece.clone()];
            let plane = pe::plane_of(&after, &one, tol)?
                .ok_or_else(|| refuse(OP, "the move would fold a piece of a face flat"))?;
            // The kept part stays in the old plane and must not turn over.
            if k == 0 && plane.n.dot(old.n) <= 0.0 {
                return Err(refuse(OP, "the move would fold a face over itself"));
            }
            out.push(pe::frame(&after, &one, plane.n, fi, FaceChange::Split)?);
        }
    }
    let edit = PolyhedronEdit {
        points: after,
        faces: out,
    };
    if pe::crosses_itself(&edit, &moved, tol) {
        return Err(refuse(
            OP,
            "the move would make the solid cross itself or touch itself",
        ));
    }
    if pe::enclosed_volume(&edit.points, &pe::edit_loops(&edit))? <= tol * tol * tol {
        return Err(refuse(OP, "the move would turn the solid inside out"));
    }
    Ok(edit)
}

/// A corner, or a side (its start's place in the loop) and a point on it.
type BoundaryHit = std::result::Result<usize, (usize, Point3)>;

/// The point on the outer boundary of `face` nearest `at`: on a corner when within `snap` of
/// one, else on a side. Gives `(Ok(corner))` or `(Err((side start position in the loop, point)))`.
fn on_boundary(face: &EditedFace, points: &[Point3], at: Point3, snap: f64) -> Option<BoundaryHit> {
    let lp = face.loops.first()?;
    let mut best: Option<(f64, BoundaryHit)> = None;
    for &(i, _) in lp {
        let p = *points.get(i)?;
        let d = p.distance(at);
        if d <= snap && best.as_ref().is_none_or(|(b, _)| d < *b) {
            best = Some((d, Ok(i)));
        }
    }
    if let Some((_, hit)) = best {
        return Some(hit);
    }
    for (k, &(i, _)) in lp.iter().enumerate() {
        let j = lp.get((k + 1) % lp.len())?.0;
        let (p, q) = (*points.get(i)?, *points.get(j)?);
        let d = q - p;
        let len2 = d.length_squared();
        if len2 <= 0.0 {
            continue;
        }
        let t = ((at - p).dot(d) / len2).clamp(0.0, 1.0);
        let x = p + d * t;
        let gap = x.distance(at);
        if best.as_ref().is_none_or(|(b, _)| gap < *b) {
            best = Some((gap, Err((k, x))));
        }
    }
    best.map(|(_, hit)| hit)
}

/// Split face `face` of the solid along the straight line from `from` to `to`, each snapped to
/// the face's outer boundary (onto a corner within `snap` of it). A snapped point on a side
/// becomes a new corner of the face and of the face across that side; holes go with the piece
/// that holds them. The two pieces keep the face's plane.
///
/// # Errors
/// Refused, with the reason: a face that is not on the solid or not flat; two points that snap
/// to one place, to the ends of one side, or along one side; a line that leaves the face.
pub fn split_face(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    face: usize,
    from: Point3,
    to: Point3,
    snap: f64,
    tol: f64,
) -> Result<PolyhedronEdit> {
    const OP: &str = "split face";
    pe::check_input(points, faces, tol)?;
    if !(finite(from) && finite(to) && snap.is_finite() && snap >= 0.0) {
        return Err(refuse(OP, "the points must be finite"));
    }
    let planes = pe::planes(points, faces, tol)?;
    let (Some(_), Some(plane)) = (faces.get(face), planes.get(face)) else {
        return Err(refuse(OP, "the face is not on the solid"));
    };
    let mut pts = points.to_vec();
    let mut faces_now: Vec<Vec<Vec<usize>>> = faces.to_vec();
    // Each end: a corner, or a new corner on a side of this face and of the face across it.
    let mut ends = [0usize; 2];
    for (slot, at) in ends.iter_mut().zip([from, to]) {
        let lp_now = faces_now
            .get(face)
            .and_then(|l| l.first())
            .cloned()
            .unwrap_or_default();
        let face_now = pe::frame(
            &pts,
            std::slice::from_ref(&lp_now),
            plane.n,
            face,
            FaceChange::Kept,
        )?;
        let hit = on_boundary(&face_now, &pts, at, snap)
            .ok_or_else(|| refuse(OP, "the face has no boundary"))?;
        *slot = match hit {
            Ok(corner) => corner,
            Err((k, x)) => {
                let a = *lp_now.get(k).ok_or_else(|| refuse(OP, "an empty loop"))?;
                let b = *lp_now
                    .get((k + 1) % lp_now.len())
                    .ok_or_else(|| refuse(OP, "an empty loop"))?;
                let new = pts.len();
                pts.push(x);
                // Into this face between a and b, and into the face across between b and a.
                for lp in faces_now.iter_mut().flatten() {
                    let len = lp.len();
                    let at_pair = (0..len).find(|&k| {
                        let (p, q) = (lp.get(k).copied(), lp.get((k + 1) % len).copied());
                        (p, q) == (Some(a), Some(b)) || (p, q) == (Some(b), Some(a))
                    });
                    if let Some(k) = at_pair {
                        lp.insert(k + 1, new);
                    }
                }
                new
            }
        };
    }
    let [s, e] = ends;
    let outer = faces_now
        .get(face)
        .and_then(|l| l.first())
        .cloned()
        .unwrap_or_default();
    let n = outer.len();
    let (Some(i), Some(j)) = (
        outer.iter().position(|&c| c == s),
        outer.iter().position(|&c| c == e),
    ) else {
        return Err(refuse(
            OP,
            "the line's ends are not on the face's outer boundary",
        ));
    };
    if i == j || (i + 1) % n == j || (j + 1) % n == i {
        return Err(refuse(
            OP,
            "the line's ends are one point or the two ends of one side: pick two points on different sides or corners",
        ));
    }
    let piece = |a: usize, b: usize| -> Vec<usize> {
        let mut out = Vec::new();
        let mut k = a;
        loop {
            out.push(outer.get(k).copied().unwrap_or(usize::MAX));
            if k == b {
                break;
            }
            k = (k + 1) % n;
        }
        out
    };
    let (one, two) = (piece(i, j), piece(j, i));
    // The line must run inside the face: its middle inside, and no side crossed.
    let (ps, pe_) = (pe::point(&pts, s)?, pe::point(&pts, e)?);
    let mid = (ps + pe_) * 0.5;
    let whole = pe::frame(
        &pts,
        faces_now.get(face).map(Vec::as_slice).unwrap_or_default(),
        plane.n,
        face,
        FaceChange::Kept,
    )?;
    let q = |p: Point3| {
        let d = p - whole.origin;
        [d.dot(whole.u), d.dot(whole.v)]
    };
    if !pe::strictly_inside(&whole, q(mid), tol) {
        return Err(refuse(OP, "the line between the points leaves the face"));
    }
    for lp in &whole.loops {
        for (k, &(a, pa)) in lp.iter().enumerate() {
            let Some(&(b, pb)) = lp.get((k + 1) % lp.len()) else {
                continue;
            };
            if [a, b].contains(&s) || [a, b].contains(&e) {
                continue;
            }
            if segments_cross(q(ps), q(pe_), pa, pb, tol) {
                return Err(refuse(
                    OP,
                    "the line between the points crosses the face's boundary",
                ));
            }
        }
    }
    let mut out_faces = Vec::with_capacity(faces_now.len() + 1);
    for (fi, (lps, pl)) in faces_now.iter().zip(&planes).enumerate() {
        if fi != face {
            let change = if lps == faces.get(fi).unwrap_or(lps) {
                FaceChange::Kept
            } else {
                FaceChange::Reshaped
            };
            out_faces.push(pe::frame(&pts, lps, pl.n, fi, change)?);
            continue;
        }
        let mut a = vec![one.clone()];
        let mut b = vec![two.clone()];
        // Each hole goes with the piece that holds it.
        let fa = pe::frame(&pts, &a, plane.n, fi, FaceChange::Split)?;
        for hole in lps.iter().skip(1) {
            let Some(&h) = hole.first() else { continue };
            if pe::strictly_inside(&fa, q_in(&fa, pe::point(&pts, h)?), 0.0) {
                a.push(hole.clone());
            } else {
                b.push(hole.clone());
            }
        }
        for lp in [a, b] {
            let area = pe::newell(&pts, &lp)?.dot(plane.n);
            if area <= tol * tol {
                return Err(refuse(OP, "a piece of the split face would have no area"));
            }
            out_faces.push(pe::frame(&pts, &lp, plane.n, fi, FaceChange::Split)?);
        }
    }
    Ok(PolyhedronEdit {
        points: pts,
        faces: out_faces,
    })
}

fn q_in(face: &EditedFace, p: Point3) -> [f64; 2] {
    let d = p - face.origin;
    [d.dot(face.u), d.dot(face.v)]
}

/// Whether segments `a`–`b` and `c`–`d` in a plane cross or touch, within `tol`.
fn segments_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2], tol: f64) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let len = |p: [f64; 2], q: [f64; 2]| {
        ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2))
            .sqrt()
            .max(f64::MIN_POSITIVE)
    };
    let (oc, od) = (orient(a, b, c) / len(a, b), orient(a, b, d) / len(a, b));
    let (oa, ob) = (orient(c, d, a) / len(c, d), orient(c, d, b) / len(c, d));
    oc.min(od) <= tol && oc.max(od) >= -tol && oa.min(ob) <= tol && oa.max(ob) >= -tol
}

#[cfg(test)]
mod tests {
    use super::*;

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
            vec![vec![0, 2, 3, 1]],
            vec![vec![4, 5, 7, 6]],
            vec![vec![0, 1, 5, 4]],
            vec![vec![2, 6, 7, 3]],
            vec![vec![0, 4, 6, 2]],
            vec![vec![1, 3, 7, 5]],
        ];
        (points, faces)
    }

    fn volume(e: &PolyhedronEdit) -> f64 {
        pe::enclosed_volume(&e.points, &pe::edit_loops(e)).unwrap()
    }

    #[test]
    fn an_edge_moved_up_tilts_the_top_and_keeps_every_face_flat() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        // The top front edge (corners 4 and 5) up by 5: the top tilts, the sides stretch.
        let e = move_vertices(
            &p,
            &f,
            &[
                (4, Point3::new(0.0, 0.0, 15.0)),
                (5, Point3::new(10.0, 0.0, 15.0)),
            ],
            1e-9,
        )
        .unwrap();
        assert_eq!(e.faces.len(), 6);
        // The box and a wedge 10 wide, 10 deep, 5 tall at the front: 1000 + 250.
        assert!((volume(&e) - 1250.0).abs() < 1e-9, "{}", volume(&e));
    }

    #[test]
    fn a_face_moved_out_whole_keeps_its_shape() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        let top: Vec<(usize, Point3)> = [4, 5, 6, 7]
            .iter()
            .map(|&i| (i, p[i] + Vec3::new(0.0, 0.0, 3.0)))
            .collect();
        let e = move_vertices(&p, &f, &top, 1e-9).unwrap();
        assert_eq!(e.faces.len(), 6);
        assert!((volume(&e) - 1300.0).abs() < 1e-9);
        // Turned by a matrix: a tilt of the top about its back edge stays one face.
        let (s, c) = (0.1f64.sin(), 0.1f64.cos());
        // About the line y = 10, z = 10 along x.
        let m = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, c, -s, 10.0 - 10.0 * c + 10.0 * s],
            [0.0, s, c, 10.0 - 10.0 * s - 10.0 * c],
        ];
        let tilt: Vec<(usize, Point3)> = [4, 5, 6, 7]
            .iter()
            .map(|&i| (i, affine(&m, p[i])))
            .collect();
        let e = move_vertices(&p, &f, &tilt, 1e-9).unwrap();
        assert_eq!(e.faces.len(), 6);
    }

    #[test]
    fn an_edge_moved_sideways_and_up_splits_the_faces_that_bend() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        // The top right edge (corners 5 and 7) out along x and up by different amounts: the
        // right face stays flat only if both move alike, so here it and the top bend.
        let e = move_vertices(
            &p,
            &f,
            &[
                (5, Point3::new(12.0, 0.0, 11.0)),
                (7, Point3::new(11.0, 10.0, 13.0)),
            ],
            1e-9,
        )
        .unwrap();
        assert!(e.faces.len() > 6);
        assert!(e.faces.iter().any(|f| f.change == FaceChange::Split));
        assert!(volume(&e) > 1000.0);
    }

    #[test]
    fn moves_that_collapse_or_cross_are_refused() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        assert!(move_vertices(&p, &f, &[(4, Point3::new(10.0, 0.0, 10.0))], 1e-9).is_err());
        assert!(move_vertices(
            &p,
            &f,
            &[
                (4, Point3::new(0.0, 0.0, -5.0)),
                (5, Point3::new(10.0, 0.0, -5.0))
            ],
            1e-9
        )
        .is_err());
        assert!(move_vertices(&p, &f, &[(4, Point3::ZERO), (4, Point3::ZERO)], 1e-9).is_err());
        assert!(move_vertices(&p, &f, &[], 1e-9).is_err());
    }

    #[test]
    fn a_face_split_across_then_folded_up() {
        let (p, f) = cuboid(10.0, 10.0, 10.0);
        // The top, from the middle of its front side to the middle of its back side.
        let e = split_face(
            &p,
            &f,
            1,
            Point3::new(5.0, 0.0, 10.0),
            Point3::new(5.0, 10.0, 10.0),
            1e-6,
            1e-9,
        )
        .unwrap();
        assert_eq!(e.faces.len(), 7);
        assert_eq!(e.points.len(), 10);
        assert!((volume(&e) - 1000.0).abs() < 1e-9);
        // Fold the crease up by 2: a ridge.
        let loops = pe::edit_loops(&e);
        let e2 = move_vertices(
            &e.points,
            &loops,
            &[
                (8, Point3::new(5.0, 0.0, 12.0)),
                (9, Point3::new(5.0, 10.0, 12.0)),
            ],
            1e-9,
        )
        .unwrap();
        // The box and a ridge prism 10 wide, 2 tall, 10 long: 1000 + 100.
        assert!((volume(&e2) - 1100.0).abs() < 1e-9, "{}", volume(&e2));
        // Corner to corner: no new point.
        let d = split_face(
            &p,
            &f,
            1,
            Point3::new(0.0, 0.0, 10.0),
            Point3::new(10.0, 10.0, 10.0),
            1e-6,
            1e-9,
        )
        .unwrap();
        assert_eq!(d.points.len(), 8);
        // Along one side, or to the next corner: refused.
        assert!(split_face(
            &p,
            &f,
            1,
            Point3::new(0.0, 0.0, 10.0),
            Point3::new(10.0, 0.0, 10.0),
            1e-6,
            1e-9
        )
        .is_err());
        assert!(split_face(
            &p,
            &f,
            1,
            Point3::new(2.0, 0.0, 10.0),
            Point3::new(7.0, 0.0, 10.0),
            1e-6,
            1e-9
        )
        .is_err());
    }
}
