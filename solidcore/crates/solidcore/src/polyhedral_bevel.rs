//! Planar bevel: an equal-distance chamfer of edges of a polyhedral solid (every face a flat
//! polygon, every edge straight), for any mix of convex and concave edges and any number of
//! chamfered edges at a corner.
//!
//! The method is truncation. In each face, the line of every chamfered side moves into the face
//! by the distance, and the face's new corners are where its neighbouring side lines meet. Each
//! chamfered edge becomes a flat strip between its two moved lines, which run parallel to the
//! edge, so the strip is planar. At each corner of the solid, the new corners of the faces around
//! it make a ring: a flat ring closes the corner as one face, any other ring as a fan of
//! triangles about its middle. Where a ring lies in the plane of a face beside it (a corner with
//! one chamfered edge), it joins that face. Points that land on another face's side split that
//! side, so every edge has a face on each side.
//!
//! Where the full distance does not fit at an edge (a face it shrinks would turn over or cross
//! itself, or a corner ring would), that edge and its neighbours in the face get the largest
//! distance that fits, found by halving, but no less than half the distance; an edge where even
//! half does not fit stays sharp. The result lists the distance each edge got.
//!
//! Deviations: no upstream counterpart.

use std::collections::{BTreeSet, HashMap};

use crate::math::{Point3, Vec3};
use crate::polyhedral_edit::{self as pe, EditedFace, FaceChange, Plane};
use crate::{Result, SolidError};

const OP: &str = "planar bevel";

/// The most rounds of halving the distance at edges where it does not fit.
const HALVINGS: usize = 10;

/// The most points a bevel result may hold.
const MAX_POINTS: usize = 2_000_000;

fn refuse(reason: &'static str) -> SolidError {
    SolidError::InvalidInput {
        operation: OP,
        reason,
    }
}

/// What a result face was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BevelOrigin {
    /// What is left of input face `.0`.
    Face(usize),
    /// The chamfer of the input edge between points `.0 < .1`.
    Edge(usize, usize),
    /// The patch that closes the chamfers at input point `.0`.
    Corner(usize),
}

/// A face of the result.
#[derive(Clone, Debug, PartialEq)]
pub struct BevelFace {
    /// What it was made from.
    pub origin: BevelOrigin,
    /// Its plane frame and loops. `source` is the input face it came from, or one beside its
    /// edge or corner; `change` is `Reshaped` for what is left of an input face, else `Split`.
    pub face: EditedFace,
}

/// The distance one edge got.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BevelEdge {
    /// The edge's lower point.
    pub a: usize,
    /// The edge's higher point.
    pub b: usize,
    /// The distance it was chamfered at: the full one, a smaller one that fits (at least half),
    /// or 0 where even half does not fit or its faces lie in one plane.
    pub distance: f64,
}

/// A bevel's result.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanarBevel {
    /// The points: the input's first, index for index, then the new ones.
    pub points: Vec<Point3>,
    /// The faces, what is left of the input's first, in input order.
    pub faces: Vec<BevelFace>,
    /// Each edge asked for (every edge when none were named), in the order asked.
    pub edges: Vec<BevelEdge>,
}

/// A corner of a face loop.
#[derive(Clone, Copy, Debug)]
struct Corner {
    face: usize,
    /// The point before it, at it and after it along the loop.
    u: usize,
    v: usize,
    w: usize,
    /// The corner after it along the loop.
    next: usize,
}

struct Solid<'a> {
    points: &'a [Point3],
    faces: &'a [Vec<Vec<usize>>],
    planes: Vec<Plane>,
    corners: Vec<Corner>,
    /// Each face's loops as corner numbers.
    loops: Vec<Vec<Vec<usize>>>,
    /// The corner whose side runs from `.0` to `.1`.
    out_of: HashMap<(usize, usize), usize>,
    /// The edges, lower point first, and their numbers.
    edges: Vec<(usize, usize)>,
    edge_of: HashMap<(usize, usize), usize>,
    /// The corners at each point, around it.
    rings: Vec<Vec<usize>>,
    tol: f64,
}

fn key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

impl<'a> Solid<'a> {
    fn new(points: &'a [Point3], faces: &'a [Vec<Vec<usize>>], tol: f64) -> Result<Self> {
        pe::check_input(points, faces, tol)?;
        let planes = pe::planes(points, faces, tol)?;
        let mut corners = Vec::new();
        let mut loops = Vec::with_capacity(faces.len());
        let mut out_of = HashMap::new();
        for (fi, face) in faces.iter().enumerate() {
            let mut fl = Vec::with_capacity(face.len());
            for lp in face {
                let first = corners.len();
                let len = lp.len();
                for k in 0..len {
                    let (Some(&u), Some(&v), Some(&w)) = (
                        lp.get((k + len - 1) % len),
                        lp.get(k),
                        lp.get((k + 1) % len),
                    ) else {
                        return Err(refuse("an empty loop"));
                    };
                    if out_of.insert((v, w), corners.len()).is_some() {
                        return Err(refuse(
                            "an edge of the solid runs the same way in two faces, so the solid is not closed",
                        ));
                    }
                    corners.push(Corner {
                        face: fi,
                        u,
                        v,
                        w,
                        next: first + (k + 1) % len,
                    });
                }
                fl.push((first..first + len).collect());
            }
            loops.push(fl);
        }
        let mut edges = Vec::new();
        let mut edge_of = HashMap::new();
        for c in &corners {
            if !out_of.contains_key(&(c.w, c.v)) {
                return Err(refuse(
                    "an edge of the solid has a face on one side only, so the solid is not closed",
                ));
            }
            if c.v == c.w {
                return Err(refuse("an edge of the solid has no length"));
            }
            edge_of.entry(key(c.v, c.w)).or_insert_with(|| {
                edges.push(key(c.v, c.w));
                edges.len() - 1
            });
        }
        // The corners around each point: from a corner, across its outgoing side to the face
        // on the other side, and on to that face's corner at the same point.
        let mut rings = vec![Vec::new(); points.len()];
        let mut seen = vec![false; corners.len()];
        for start in 0..corners.len() {
            if seen.get(start).copied().unwrap_or(true) {
                continue;
            }
            let Some(v) = corners.get(start).map(|c| c.v) else {
                continue;
            };
            let mut ring = Vec::new();
            let mut c = start;
            loop {
                if let Some(s) = seen.get_mut(c) {
                    *s = true;
                }
                ring.push(c);
                let Some(cc) = corners.get(c) else { break };
                let twin = out_of.get(&(cc.w, cc.v)).copied();
                let Some(n) = twin.and_then(|t| corners.get(t)).map(|t| t.next) else {
                    break;
                };
                if n == start || ring.len() > corners.len() {
                    break;
                }
                c = n;
            }
            let slot = rings
                .get_mut(v)
                .ok_or_else(|| refuse("a face uses a point that is not in the list"))?;
            if !slot.is_empty() {
                return Err(refuse(
                    "the solid touches itself at a corner, where two separate fans of faces meet",
                ));
            }
            *slot = ring;
        }
        Ok(Self {
            points,
            faces,
            planes,
            corners,
            loops,
            out_of,
            edges,
            edge_of,
            rings,
            tol,
        })
    }

    fn point(&self, i: usize) -> Result<Point3> {
        pe::point(self.points, i)
    }

    fn edge(&self, a: usize, b: usize) -> usize {
        self.edge_of.get(&key(a, b)).copied().unwrap_or(usize::MAX)
    }

    fn normal(&self, face: usize) -> Vec3 {
        self.planes.get(face).map_or(Vec3::ZERO, |p| p.n)
    }

    /// Whether the faces on the two sides of an edge lie in one plane.
    fn flat(&self, e: usize) -> bool {
        let Some(&(a, b)) = self.edges.get(e) else {
            return true;
        };
        let (Some(c1), Some(c2)) = (self.out_of.get(&(a, b)), self.out_of.get(&(b, a))) else {
            return true;
        };
        let face = |c: &usize| self.corners.get(*c).map_or(usize::MAX, |c| c.face);
        self.normal(face(c1)).dot(self.normal(face(c2))) > 1.0 - 1e-10
    }
}

/// Points welded within a tolerance, on a grid of cells.
struct Welder {
    points: Vec<Point3>,
    grid: HashMap<(i64, i64, i64), Vec<usize>>,
    cell: f64,
    tol: f64,
}

impl Welder {
    fn new(start: &[Point3], tol: f64) -> Self {
        let mut w = Self {
            points: Vec::with_capacity(start.len() * 3),
            grid: HashMap::new(),
            cell: tol * 4.0,
            tol,
        };
        for p in start {
            let i = w.points.len();
            w.points.push(*p);
            w.grid.entry(w.cell_of(*p)).or_default().push(i);
        }
        w
    }

    fn cell_of(&self, p: Point3) -> (i64, i64, i64) {
        let c = |x: f64| (x / self.cell).floor().clamp(-1e15, 1e15) as i64;
        (c(p.x), c(p.y), c(p.z))
    }

    /// The index of a point within the tolerance of `p`, adding `p` when there is none.
    fn add(&mut self, p: Point3) -> Result<usize> {
        let (x, y, z) = self.cell_of(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = self.grid.get(&(x + dx, y + dy, z + dz)) {
                        for &i in list {
                            if self
                                .points
                                .get(i)
                                .is_some_and(|q| q.distance(p) <= self.tol)
                            {
                                return Ok(i);
                            }
                        }
                    }
                }
            }
        }
        if self.points.len() >= MAX_POINTS
            || !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
        {
            return Err(refuse(
                "the bevel would make too many points or a point that is not finite",
            ));
        }
        let i = self.points.len();
        self.points.push(p);
        self.grid.entry((x, y, z)).or_default().push(i);
        Ok(i)
    }
}

/// A face being built: loops of point indices and what it came from.
#[derive(Clone, Debug)]
struct Poly {
    loops: Vec<Vec<usize>>,
    origin: BevelOrigin,
    /// The input face whose plane it keeps, when it is what is left of one.
    plane: Option<usize>,
}

/// A build either gives faces or names the edges whose distance does not fit.
enum Outcome {
    Built(Vec<Point3>, Vec<BevelFace>),
    Blame(BTreeSet<usize>),
}

/// A side of a face in its plane: its ends, their point indices and the corner it belongs to.
type Side2 = ([f64; 2], [f64; 2], usize, usize, usize);

/// Drop repeated neighbours from a loop, counting it round.
fn dedup_loop(lp: &mut Vec<usize>) {
    lp.dedup();
    while lp.len() > 1 && lp.first() == lp.last() {
        lp.pop();
    }
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Whether two segments in a plane meet (touching counts), within `tol`.
fn segments_meet(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2], tol: f64) -> bool {
    let sub = |p: [f64; 2], q: [f64; 2]| [p[0] - q[0], p[1] - q[1]];
    let len = |v: [f64; 2]| (v[0] * v[0] + v[1] * v[1]).sqrt();
    let (r, s) = (sub(b, a), sub(d, c));
    let (lr, ls) = (len(r).max(f64::MIN_POSITIVE), len(s).max(f64::MIN_POSITIVE));
    // Signed distances of each segment's ends from the other's line.
    let (oc, od) = (cross2(r, sub(c, a)) / lr, cross2(r, sub(d, a)) / lr);
    let (oa, ob) = (cross2(s, sub(a, c)) / ls, cross2(s, sub(b, c)) / ls);
    if oc.min(od) > tol || oc.max(od) < -tol || oa.min(ob) > tol || oa.max(ob) < -tol {
        return false;
    }
    if oc.abs() <= tol && od.abs() <= tol {
        // Along one line: they meet where their spans overlap.
        let t = |p: [f64; 2]| (sub(p, a)[0] * r[0] + sub(p, a)[1] * r[1]) / lr;
        let (t0, t1) = (t(c).min(t(d)), t(c).max(t(d)));
        return t1 >= -tol && t0 <= lr + tol;
    }
    true
}

/// A unit frame in the plane square to `n`.
fn basis(n: Vec3) -> (Vec3, Vec3) {
    let helper = if n.x.abs() < 0.6 { Vec3::X } else { Vec3::Y };
    let u = n.cross(helper).unitize().unwrap_or(Vec3::Y);
    (u, n.cross(u))
}

/// Newell's normal of loops of the welded points.
fn newell(points: &[Point3], loops: &[Vec<usize>]) -> Result<Vec3> {
    pe::newell(points, loops)
}

/// Build the bevel with distance `dist[e]` at each edge `e` (0: left sharp).
fn build(solid: &Solid, dist: &[f64]) -> Result<Outcome> {
    let tol = solid.tol;
    let d_of = |a: usize, b: usize| dist.get(solid.edge(a, b)).copied().unwrap_or(0.0);
    let mut weld = Welder::new(solid.points, tol);
    let mut blame: BTreeSet<usize> = BTreeSet::new();
    let blame_edge = |blame: &mut BTreeSet<usize>, a: usize, b: usize| {
        let e = solid.edge(a, b);
        if dist.get(e).is_some_and(|d| *d > 0.0) {
            blame.insert(e);
        }
    };
    // The new points at each face corner: one, or two where the corner's sides run straight on
    // and only one of them moves (a step square to them).
    let mut seq: Vec<Vec<usize>> = Vec::with_capacity(solid.corners.len());
    for c in &solid.corners {
        let (d_in, d_out) = (d_of(c.u, c.v), d_of(c.v, c.w));
        if d_in == 0.0 && d_out == 0.0 {
            seq.push(vec![c.v]);
            continue;
        }
        let n = solid.normal(c.face);
        let (pu, pv, pw) = (solid.point(c.u)?, solid.point(c.v)?, solid.point(c.w)?);
        let t_in = (pv - pu)
            .unitize()
            .map_err(|_| refuse("an edge of the solid has no length"))?;
        let t_out = (pw - pv)
            .unitize()
            .map_err(|_| refuse("an edge of the solid has no length"))?;
        let (m_in, m_out) = (n.cross(t_in), n.cross(t_out));
        let turn = t_in.cross(t_out).dot(n);
        if turn.abs() < 1e-9 {
            if t_in.dot(t_out) < 0.0 {
                return Err(refuse(
                    "a face of the solid turns back on itself at a corner",
                ));
            }
            let a = if d_in == 0.0 {
                c.v
            } else {
                weld.add(pv + m_in * d_in)?
            };
            let b = if d_out == 0.0 {
                c.v
            } else {
                weld.add(pv + m_out * d_out)?
            };
            seq.push(if a == b { vec![a] } else { vec![a, b] });
            continue;
        }
        let a0 = pv + m_in * d_in;
        let b0 = pv + m_out * d_out;
        let s = (b0 - a0).cross(t_out).dot(n) / turn;
        seq.push(vec![weld.add(a0 + t_in * s)?]);
    }
    let first = |c: usize| {
        seq.get(c)
            .and_then(|s| s.first())
            .copied()
            .unwrap_or(usize::MAX)
    };
    let last = |c: usize| {
        seq.get(c)
            .and_then(|s| s.last())
            .copied()
            .unwrap_or(usize::MAX)
    };
    let at = |w: &Welder, i: usize| w.points.get(i).copied().unwrap_or(Vec3::ZERO);

    let mut polys: Vec<Poly> = Vec::new();
    // What is left of each face.
    for (fi, face_loops) in solid.loops.iter().enumerate() {
        let n = solid.normal(fi);
        let (bu, bv) = basis(n);
        let mut loops = Vec::with_capacity(face_loops.len());
        // Every side, with the corner whose outgoing side (or step) it is.
        let mut sides: Vec<Side2> = Vec::new();
        let flat2 = |p: Point3| [p.dot(bu), p.dot(bv)];
        let mut face_bad = false;
        for (li, lp) in face_loops.iter().enumerate() {
            let mut out = Vec::new();
            for &c in lp {
                let Some(cc) = solid.corners.get(c) else {
                    continue;
                };
                if let Some(s) = seq.get(c) {
                    if let [a, b] = s.as_slice() {
                        sides.push((flat2(at(&weld, *a)), flat2(at(&weld, *b)), *a, *b, c));
                    }
                    out.extend(s.iter().copied());
                }
                // The moved side must keep its direction and some length.
                let (s, e) = (last(c), first(cc.next));
                let dir = solid.point(cc.w)? - solid.point(cc.v)?;
                let (ps, pe_) = (at(&weld, s), at(&weld, e));
                if s == e || (pe_ - ps).dot(dir) <= tol * dir.length() {
                    let after = solid.corners.get(cc.next).map_or(cc.w, |n| n.w);
                    blame_edge(&mut blame, cc.u, cc.v);
                    blame_edge(&mut blame, cc.v, cc.w);
                    blame_edge(&mut blame, cc.w, after);
                }
                sides.push((flat2(ps), flat2(pe_), s, e, c));
            }
            dedup_loop(&mut out);
            // Each loop keeps its turn about the normal.
            let before = solid
                .faces
                .get(fi)
                .and_then(|f| f.get(li))
                .cloned()
                .unwrap_or_default();
            let was = newell(solid.points, std::slice::from_ref(&before))?.dot(n);
            let now = if out.len() >= 3 {
                newell(&weld.points, std::slice::from_ref(&out))?.dot(n)
            } else {
                0.0
            };
            if now.abs() <= tol * tol || (now > 0.0) != (was > 0.0) {
                face_bad = true;
            }
            let mut sorted = out.clone();
            sorted.sort_unstable();
            if sorted.windows(2).any(|w| matches!(w, [a, b] if a == b)) {
                face_bad = true;
            }
            loops.push(out);
        }
        // No two sides that share no point may meet.
        for (i, x) in sides.iter().enumerate() {
            for y in sides.iter().skip(i + 1) {
                if x.2 == y.2 || x.2 == y.3 || x.3 == y.2 || x.3 == y.3 {
                    continue;
                }
                if segments_meet(x.0, x.1, y.0, y.1, tol) {
                    for c in [x.4, y.4] {
                        if let Some(cc) = solid.corners.get(c) {
                            blame_edge(&mut blame, cc.u, cc.v);
                            blame_edge(&mut blame, cc.v, cc.w);
                        }
                    }
                }
            }
        }
        if face_bad {
            for &c in face_loops.iter().flatten() {
                if let Some(cc) = solid.corners.get(c) {
                    blame_edge(&mut blame, cc.v, cc.w);
                }
            }
        }
        polys.push(Poly {
            loops,
            origin: BevelOrigin::Face(fi),
            plane: Some(fi),
        });
    }
    // A strip along each chamfered edge.
    for (e, &(a, b)) in solid.edges.iter().enumerate() {
        if dist.get(e).is_none_or(|d| *d <= 0.0) {
            continue;
        }
        let (Some(&c1), Some(&c2)) = (solid.out_of.get(&(a, b)), solid.out_of.get(&(b, a))) else {
            continue;
        };
        let (Some(n1), Some(n2)) = (
            solid.corners.get(c1).map(|c| c.next),
            solid.corners.get(c2).map(|c| c.next),
        ) else {
            continue;
        };
        // The face with a→b uses its moved side forward, so the strip runs it backward.
        let mut lp = vec![first(n1), last(c1), first(n2), last(c2)];
        dedup_loop(&mut lp);
        if lp.len() < 3 {
            blame.insert(e);
            continue;
        }
        polys.push(Poly {
            loops: vec![lp],
            origin: BevelOrigin::Edge(a, b),
            plane: None,
        });
    }
    // A patch at each corner of the solid with a chamfered edge.
    for (v, ring) in solid.rings.iter().enumerate() {
        let touched = ring.iter().any(|&c| {
            solid
                .corners
                .get(c)
                .is_some_and(|cc| d_of(cc.v, cc.w) > 0.0 || d_of(cc.u, cc.v) > 0.0)
        });
        if !touched {
            continue;
        }
        let mut lp: Vec<usize> = ring
            .iter()
            .flat_map(|&c| seq.get(c).cloned().unwrap_or_default())
            .collect();
        lp.reverse();
        dedup_loop(&mut lp);
        if lp.len() < 3 {
            continue;
        }
        let blame_corner = |blame: &mut BTreeSet<usize>| {
            for &c in ring {
                if let Some(cc) = solid.corners.get(c) {
                    blame_edge(blame, cc.v, cc.w);
                }
            }
        };
        let mut sorted = lp.clone();
        sorted.sort_unstable();
        if sorted.windows(2).any(|w| matches!(w, [a, b] if a == b)) {
            blame_corner(&mut blame);
            continue;
        }
        let nn = newell(&weld.points, std::slice::from_ref(&lp))?;
        let Some((area2, n)) = nn.length_and_unit() else {
            continue;
        };
        if area2 <= tol * tol {
            // A ring with no area: the sides of the faces around it close the corner.
            continue;
        }
        let pts: Vec<Point3> = lp.iter().map(|&i| at(&weld, i)).collect();
        let middle = pts.iter().fold(Vec3::ZERO, |s, p| s + *p) / pts.len() as f64;
        let planar = pts.iter().all(|p| (*p - middle).dot(n).abs() <= tol);
        if planar {
            let (bu, bv) = basis(n);
            let flat2: Vec<[f64; 2]> = pts.iter().map(|p| [p.dot(bu), p.dot(bv)]).collect();
            let m = flat2.len();
            let mut crossing = false;
            for i in 0..m {
                for j in i + 2..m {
                    if i == 0 && j == m - 1 {
                        continue;
                    }
                    if let (Some(&a), Some(&b), Some(&c), Some(&d)) = (
                        flat2.get(i),
                        flat2.get((i + 1) % m),
                        flat2.get(j),
                        flat2.get((j + 1) % m),
                    ) {
                        crossing |= segments_meet(a, b, c, d, tol);
                    }
                }
            }
            if crossing {
                blame_corner(&mut blame);
                continue;
            }
            polys.push(Poly {
                loops: vec![lp],
                origin: BevelOrigin::Corner(v),
                plane: None,
            });
        } else {
            let mid = weld.add(middle)?;
            let m = lp.len();
            for i in 0..m {
                let (Some(&a), Some(&b)) = (lp.get(i), lp.get((i + 1) % m)) else {
                    continue;
                };
                let tri = vec![a, b, mid];
                let tn = newell(&weld.points, std::slice::from_ref(&tri))?;
                if tn.dot(n) <= tol * tol {
                    blame_corner(&mut blame);
                }
                polys.push(Poly {
                    loops: vec![tri],
                    origin: BevelOrigin::Corner(v),
                    plane: None,
                });
            }
        }
    }
    if !blame.is_empty() {
        return Ok(Outcome::Blame(blame));
    }
    let mut points = weld.points;
    split_at_points(&points, &mut polys, tol);
    merge_corners(&points, &mut polys, solid, tol);
    drop_straight_points(&points, &mut polys, tol);
    // Faces of the result, with their frames.
    let mut faces = Vec::with_capacity(polys.len());
    for poly in polys {
        if poly.loops.first().is_none_or(|l| l.len() < 3) {
            continue;
        }
        let n = match poly.plane {
            Some(f) => solid.normal(f),
            None => newell(&points, &poly.loops)?
                .unitize()
                .map_err(|_| refuse("a face of the bevel has no area"))?,
        };
        let (source, change) = match poly.origin {
            BevelOrigin::Face(f) => (f, FaceChange::Reshaped),
            BevelOrigin::Edge(a, b) => (
                solid
                    .out_of
                    .get(&(a, b))
                    .and_then(|c| solid.corners.get(*c))
                    .map_or(0, |c| c.face),
                FaceChange::Split,
            ),
            BevelOrigin::Corner(v) => (
                solid
                    .rings
                    .get(v)
                    .and_then(|r| r.first())
                    .and_then(|c| solid.corners.get(*c))
                    .map_or(0, |c| c.face),
                FaceChange::Split,
            ),
        };
        let face = pe::frame(&points, &poly.loops, n, source, change)?;
        faces.push(BevelFace {
            origin: poly.origin,
            face,
        });
    }
    if let Some((fi, a, b)) = self_intersection(&points, &faces, tol) {
        let mut blame = BTreeSet::new();
        let mut take = |o: BevelOrigin| match o {
            BevelOrigin::Face(f) => {
                for lp in solid.faces.get(f).into_iter().flatten() {
                    for (k, &x) in lp.iter().enumerate() {
                        if let Some(&y) = lp.get((k + 1) % lp.len()) {
                            blame_edge(&mut blame, x, y);
                        }
                    }
                }
            }
            BevelOrigin::Edge(x, y) => blame_edge(&mut blame, x, y),
            BevelOrigin::Corner(v) => {
                for &c in solid.rings.get(v).into_iter().flatten() {
                    if let Some(cc) = solid.corners.get(c) {
                        blame_edge(&mut blame, cc.v, cc.w);
                    }
                }
            }
        };
        if let Some(f) = faces.get(fi) {
            take(f.origin);
        }
        for f in &faces {
            let uses = f.face.loops.iter().any(|lp| {
                lp.iter().enumerate().any(|(k, &(i, _))| {
                    let j = lp.get((k + 1) % lp.len()).map(|c| c.0);
                    (i == a && j == Some(b)) || (i == b && j == Some(a))
                })
            });
            if uses {
                take(f.origin);
            }
        }
        if blame.is_empty() {
            return Err(refuse("the bevel would make the solid cross itself"));
        }
        return Ok(Outcome::Blame(blame));
    }
    points.shrink_to_fit();
    Ok(Outcome::Built(points, faces))
}

/// Split every side at the points of the result that lie on it, so each edge has one face on
/// each side.
fn split_at_points(points: &[Point3], polys: &mut [Poly], tol: f64) {
    let mut used: Vec<usize> = polys
        .iter()
        .flat_map(|p| p.loops.iter().flatten().copied())
        .collect();
    used.sort_unstable();
    used.dedup();
    let x_of = |i: usize| points.get(i).map_or(f64::NAN, |p| p.x);
    used.sort_by(|&a, &b| x_of(a).total_cmp(&x_of(b)));
    let xs: Vec<f64> = used.iter().map(|&i| x_of(i)).collect();
    for poly in polys.iter_mut() {
        for lp in &mut poly.loops {
            let mut out = Vec::with_capacity(lp.len());
            let len = lp.len();
            for k in 0..len {
                let (Some(&a), Some(&b)) = (lp.get(k), lp.get((k + 1) % len)) else {
                    continue;
                };
                out.push(a);
                let (Some(&p), Some(&q)) = (points.get(a), points.get(b)) else {
                    continue;
                };
                let d = q - p;
                let len2 = d.length_squared();
                if len2 <= tol * tol {
                    continue;
                }
                let (lo, hi) = (p.x.min(q.x) - tol, p.x.max(q.x) + tol);
                let start = xs.partition_point(|x| *x < lo);
                let mut on: Vec<(f64, usize)> = Vec::new();
                for (&x, &r) in xs.iter().zip(&used).skip(start) {
                    if x > hi {
                        break;
                    }
                    if r == a || r == b {
                        continue;
                    }
                    let Some(&pr) = points.get(r) else { continue };
                    let t = (pr - p).dot(d) / len2;
                    if t <= 0.0 || t >= 1.0 {
                        continue;
                    }
                    if (p + d * t).distance(pr) <= tol {
                        on.push((t, r));
                    }
                }
                on.sort_by(|x, y| x.0.total_cmp(&y.0));
                out.extend(on.into_iter().map(|(_, r)| r));
            }
            *lp = out;
        }
    }
}

/// The directed sides of a face's loops.
fn sides_of(loops: &[Vec<usize>]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for lp in loops {
        for (k, &a) in lp.iter().enumerate() {
            if let Some(&b) = lp.get((k + 1) % lp.len()) {
                out.push((a, b));
            }
        }
    }
    out
}

/// Join two faces in one plane that share sides: the sides they share go, the rest chain into
/// loops, the outer one first. `None` where the rest does not chain into one outer loop.
fn join(points: &[Point3], a: &[Vec<usize>], b: &[Vec<usize>], n: Vec3) -> Option<Vec<Vec<usize>>> {
    let mut sides = sides_of(a);
    sides.extend(sides_of(b));
    let all: BTreeSet<(usize, usize)> = sides.iter().copied().collect();
    let mut next: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(p, q) in &sides {
        if !all.contains(&(q, p)) {
            next.entry(p).or_default().push(q);
        }
    }
    let mut loops = Vec::new();
    let mut guard = 0usize;
    while let Some(&start) = next.iter().find(|(_, v)| !v.is_empty()).map(|(k, _)| k) {
        let mut lp = vec![start];
        let mut at = start;
        loop {
            guard += 1;
            if guard > sides.len() * 2 + 4 {
                return None;
            }
            let to = next.get_mut(&at)?.pop()?;
            if to == start {
                break;
            }
            lp.push(to);
            at = to;
        }
        loops.push(lp);
    }
    let area = |lp: &Vec<usize>| newell(points, std::slice::from_ref(lp)).map_or(0.0, |v| v.dot(n));
    let outer: Vec<usize> = (0..loops.len())
        .filter(|&i| loops.get(i).is_some_and(|l| area(l) > 0.0))
        .collect();
    let &[o] = outer.as_slice() else { return None };
    let mut out = vec![loops.get(o)?.clone()];
    out.extend(
        loops
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != o)
            .map(|(_, l)| l.clone()),
    );
    Some(out)
}

/// Join each corner patch to a face beside it that lies in its plane. A patch facing the same
/// way extends the face (where a chamfer ends at a wall it runs into); one facing the other way
/// lies on the face's corner and cuts it off (a corner with one chamfered edge cuts into the
/// face across from that edge).
fn merge_corners(points: &[Point3], polys: &mut Vec<Poly>, solid: &Solid, tol: f64) {
    let normal_of = |p: &Poly| -> Option<Vec3> {
        match p.plane {
            Some(f) => Some(solid.normal(f)),
            None => newell(points, &p.loops).ok()?.unitize().ok(),
        }
    };
    let mut alive = vec![true; polys.len()];
    for _ in 0..polys.len().min(10_000) {
        let mut owner: HashMap<(usize, usize), usize> = HashMap::new();
        for (i, p) in polys.iter().enumerate() {
            if alive.get(i).copied().unwrap_or(false) {
                for s in sides_of(&p.loops) {
                    owner.insert(s, i);
                }
            }
        }
        let mut merged = false;
        for c in 0..polys.len() {
            let Some(cp) = polys
                .get(c)
                .filter(|p| matches!(p.origin, BevelOrigin::Corner(_)))
            else {
                continue;
            };
            if !alive.get(c).copied().unwrap_or(false) {
                continue;
            }
            let Some(nc) = normal_of(cp) else { continue };
            for (a, b) in sides_of(&cp.loops) {
                let Some(&x) = owner.get(&(b, a)) else {
                    continue;
                };
                if x == c {
                    continue;
                }
                let Some(xp) = polys.get(x) else { continue };
                let Some(nx) = normal_of(xp) else { continue };
                let anchor = xp
                    .loops
                    .first()
                    .and_then(|l| l.first())
                    .and_then(|&i| points.get(i).copied());
                let Some(o) = anchor else { continue };
                let in_plane = cp
                    .loops
                    .iter()
                    .flatten()
                    .all(|&i| points.get(i).is_some_and(|p| (*p - o).dot(nx).abs() <= tol));
                if nc.dot(nx).abs() < 1.0 - 1e-9 || !in_plane {
                    continue;
                }
                let Some(loops) = join(points, &xp.loops, &cp.loops, nx) else {
                    continue;
                };
                if let Some(slot) = polys.get_mut(x) {
                    slot.loops = loops;
                }
                if let Some(a) = alive.get_mut(c) {
                    *a = false;
                }
                merged = true;
                break;
            }
            if merged {
                break;
            }
        }
        if !merged {
            break;
        }
    }
    let mut k = 0;
    polys.retain(|_| {
        let keep = alive.get(k).copied().unwrap_or(true);
        k += 1;
        keep
    });
}

/// Drop each point that only two sides meet at, running straight on: what is left of an
/// original corner a patch joined into a face, or a split point no edge needs.
fn drop_straight_points(points: &[Point3], polys: &mut [Poly], tol: f64) {
    for _ in 0..8 {
        let mut near: HashMap<usize, BTreeSet<usize>> = HashMap::new();
        for p in polys.iter() {
            for (a, b) in sides_of(&p.loops) {
                near.entry(a).or_default().insert(b);
                near.entry(b).or_default().insert(a);
            }
        }
        let straight: BTreeSet<usize> = near
            .iter()
            .filter_map(|(&v, ns)| {
                let mut it = ns.iter();
                let (Some(&a), Some(&b), None) = (it.next(), it.next(), it.next()) else {
                    return None;
                };
                let (pa, pv, pb) = (points.get(a)?, points.get(v)?, points.get(b)?);
                let (da, db) = (*pa - *pv, *pb - *pv);
                let off = da.cross(db).length() / (*pb - *pa).length().max(f64::MIN_POSITIVE);
                (off <= tol && da.dot(db) < 0.0).then_some(v)
            })
            .collect();
        if straight.is_empty() {
            return;
        }
        for p in polys.iter_mut() {
            for lp in &mut p.loops {
                lp.retain(|i| !straight.contains(i));
                dedup_loop(lp);
            }
            p.loops.retain(|l| l.len() >= 3);
        }
    }
}

/// An edge that meets a face of the result away from the corners they share: the face and the
/// edge's two points.
fn self_intersection(
    points: &[Point3],
    faces: &[BevelFace],
    tol: f64,
) -> Option<(usize, usize, usize)> {
    let mut edges: Vec<(usize, usize)> = faces
        .iter()
        .flat_map(|f| f.face.loops.iter())
        .flat_map(|lp| {
            lp.iter()
                .enumerate()
                .filter_map(|(k, &(a, _))| lp.get((k + 1) % lp.len()).map(|&(b, _)| key(a, b)))
        })
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let boxed = |ids: &mut dyn Iterator<Item = usize>| {
        let (mut lo, mut hi) = (
            Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY),
            Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY),
        );
        for i in ids {
            if let Some(p) = points.get(i) {
                lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
                hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            }
        }
        (lo, hi)
    };
    let edge_boxes: Vec<(Vec3, Vec3)> = edges
        .iter()
        .map(|&(a, b)| boxed(&mut [a, b].into_iter()))
        .collect();
    for (fi, f) in faces.iter().enumerate() {
        let ids: BTreeSet<usize> = f.face.loops.iter().flatten().map(|c| c.0).collect();
        let (lo, hi) = boxed(&mut ids.iter().copied());
        for (&(a, b), (elo, ehi)) in edges.iter().zip(&edge_boxes) {
            if elo.x > hi.x + tol
                || ehi.x < lo.x - tol
                || elo.y > hi.y + tol
                || ehi.y < lo.y - tol
                || elo.z > hi.z + tol
                || ehi.z < lo.z - tol
            {
                continue;
            }
            let (on_a, on_b) = (ids.contains(&a), ids.contains(&b));
            if on_a && on_b {
                continue;
            }
            let (Some(&p), Some(&q)) = (points.get(a), points.get(b)) else {
                continue;
            };
            if pe::segment_meets_face(&f.face, p, q, on_a, on_b, tol) {
                return Some((fi, a, b));
            }
        }
    }
    None
}

/// Bevel the solid's `edges` (pairs of point indices; every edge when `None`) by `distance`
/// along both faces of each.
///
/// Where the distance does not fit at an edge, that edge gets the largest distance that fits,
/// down to half; where even half does not fit, the edge stays sharp. Edges between faces in one
/// plane stay sharp.
///
/// # Errors
/// Refused, with the reason: a distance that is not a positive finite number; an edge that is
/// not on the solid; a solid that is not closed, has a face that is not flat, or touches itself
/// at a corner; a bevel that fits at no edge even at half the distance.
pub fn bevel(
    points: &[Point3],
    faces: &[Vec<Vec<usize>>],
    edges: Option<&[(usize, usize)]>,
    distance: f64,
    tol: f64,
) -> Result<PlanarBevel> {
    if !(distance.is_finite() && distance > tol) {
        return Err(refuse(
            "the distance must be a positive number larger than the tolerance",
        ));
    }
    let solid = Solid::new(points, faces, tol)?;
    let asked: Vec<usize> = match edges {
        // Every edge but those between faces in one plane, which have nothing to chamfer.
        None => (0..solid.edges.len()).filter(|&e| !solid.flat(e)).collect(),
        Some(list) => {
            let mut out = Vec::with_capacity(list.len());
            for &(a, b) in list {
                let e = solid
                    .edge_of
                    .get(&key(a, b))
                    .copied()
                    .ok_or_else(|| refuse("an edge to bevel is not on the solid"))?;
                if !out.contains(&e) {
                    out.push(e);
                }
            }
            out
        }
    };
    let mut cur = vec![0.0; solid.edges.len()];
    for &e in &asked {
        if solid.flat(e) {
            continue;
        }
        if let Some(d) = cur.get_mut(e) {
            *d = distance;
        }
    }
    let half = distance * 0.5;
    // First the full distance; edges blamed for a misfit drop to half, and those blamed at half
    // stay sharp.
    let mut halved: BTreeSet<usize> = BTreeSet::new();
    let mut built = None;
    for _ in 0..(solid.edges.len() * 2 + 4).min(4096) {
        match build(&solid, &cur)? {
            Outcome::Built(p, f) => {
                built = Some((p, f));
                break;
            }
            Outcome::Blame(blamed) => {
                for e in blamed {
                    let Some(d) = cur.get_mut(e) else { continue };
                    if halved.insert(e) {
                        *d = half;
                    } else {
                        *d = 0.0;
                    }
                }
            }
        }
    }
    let (mut points_out, mut faces_out) = built.ok_or_else(|| refuse("the bevel does not fit, even with the distance halved at the edges where it does not fit"))?;
    // Then grow each halved edge toward the full distance while the bevel still builds.
    let grow: Vec<usize> = halved
        .iter()
        .copied()
        .filter(|e| cur.get(*e).is_some_and(|d| *d > 0.0))
        .collect();
    if !grow.is_empty() {
        let mut lo: HashMap<usize, f64> = grow.iter().map(|&e| (e, half)).collect();
        let mut hi: HashMap<usize, f64> = grow.iter().map(|&e| (e, distance)).collect();
        let mut best = cur.clone();
        for _ in 0..HALVINGS {
            let mut trial = best.clone();
            for &e in &grow {
                if let (Some(l), Some(h), Some(t)) = (lo.get(&e), hi.get(&e), trial.get_mut(e)) {
                    *t = (l + h) * 0.5;
                }
            }
            match build(&solid, &trial)? {
                Outcome::Built(p, f) => {
                    for &e in &grow {
                        if let (Some(l), Some(t)) = (lo.get_mut(&e), trial.get(e)) {
                            *l = *t;
                        }
                    }
                    best = trial;
                    (points_out, faces_out) = (p, f);
                }
                Outcome::Blame(blamed) => {
                    let mut progress = false;
                    for e in blamed {
                        if let (Some(h), Some(t)) = (hi.get_mut(&e), trial.get(e)) {
                            *h = *t;
                            progress = true;
                        }
                    }
                    if !progress {
                        break;
                    }
                }
            }
        }
        cur = best;
    }
    let edges_out: Vec<BevelEdge> = asked
        .iter()
        .filter_map(|&e| {
            let &(a, b) = solid.edges.get(e)?;
            Some(BevelEdge {
                a,
                b,
                distance: cur.get(e).copied().unwrap_or(0.0),
            })
        })
        .collect();
    if edges_out.iter().all(|e| e.distance <= 0.0) {
        return Err(refuse(
            "the distance does not fit at any of the edges, even at half",
        ));
    }
    let loops: Vec<Vec<Vec<usize>>> = faces_out
        .iter()
        .map(|f| {
            f.face
                .loops
                .iter()
                .map(|lp| lp.iter().map(|c| c.0).collect())
                .collect()
        })
        .collect();
    if pe::enclosed_volume(&points_out, &loops)? <= tol * tol * tol {
        return Err(refuse("the bevel would turn the solid inside out"));
    }
    Ok(PlanarBevel {
        points: points_out,
        faces: faces_out,
        edges: edges_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prism `h` tall over the counter-clockwise outline: bottom points, then top points.
    fn prism(outline: &[[f64; 2]], h: f64) -> (Vec<Point3>, Vec<Vec<Vec<usize>>>) {
        let n = outline.len();
        let mut points: Vec<Point3> = outline
            .iter()
            .map(|q| Point3::new(q[0], q[1], 0.0))
            .collect();
        points.extend(outline.iter().map(|q| Point3::new(q[0], q[1], h)));
        let mut faces = vec![vec![(0..n).rev().collect()], vec![(n..2 * n).collect()]];
        for a in 0..n {
            let b = (a + 1) % n;
            faces.push(vec![vec![a, b, b + n, a + n]]);
        }
        (points, faces)
    }

    fn volume(b: &PlanarBevel) -> f64 {
        let loops: Vec<Vec<Vec<usize>>> = b
            .faces
            .iter()
            .map(|f| {
                f.face
                    .loops
                    .iter()
                    .map(|l| l.iter().map(|c| c.0).collect())
                    .collect()
            })
            .collect();
        pe::enclosed_volume(&b.points, &loops).unwrap()
    }

    /// Every edge of the result has exactly one face on each side.
    fn closed(b: &PlanarBevel) -> bool {
        let mut sides = HashMap::new();
        for f in &b.faces {
            for lp in &f.face.loops {
                for (k, &(a, _)) in lp.iter().enumerate() {
                    let c = lp[(k + 1) % lp.len()].0;
                    *sides.entry((a, c)).or_insert(0) += 1;
                }
            }
        }
        sides
            .iter()
            .all(|(&(a, c), &n)| n == 1 && sides.get(&(c, a)) == Some(&1))
    }

    fn square(l: f64) -> [[f64; 2]; 4] {
        [[0.0, 0.0], [l, 0.0], [l, l], [0.0, l]]
    }

    #[test]
    fn every_edge_of_a_box() {
        let (p, f) = prism(&square(10.0), 10.0);
        let b = bevel(&p, &f, None, 1.0, 1e-9).unwrap();
        assert!(closed(&b));
        // 6 faces, 12 strips, 8 corner triangles.
        assert_eq!(b.faces.len(), 26);
        assert!(b.edges.iter().all(|e| e.distance == 1.0));
        // By faces, (1/3) x distance from the middle x area: 6 squares of side 8 at 5, 12 strips
        // 8 long and sqrt 2 wide at 9 / sqrt 2, 8 triangles of side sqrt 2 at 13 / sqrt 3:
        // 640 + 288 + 52 / 3.
        let mid = Point3::new(5.0, 5.0, 5.0);
        let moved: Vec<Point3> = b.points.iter().map(|q| *q - mid).collect();
        let v = volume(&PlanarBevel {
            points: moved,
            ..b.clone()
        });
        assert!((v - (928.0 + 52.0 / 3.0)).abs() < 1e-9, "{v}");
    }

    #[test]
    fn one_edge_of_a_box_cuts_into_the_faces_at_its_ends() {
        let (p, f) = prism(&square(10.0), 10.0);
        // The top front edge, points 4 and 5.
        let b = bevel(&p, &f, Some(&[(4, 5)]), 2.0, 1e-9).unwrap();
        assert!(closed(&b));
        // The box less a prism of 2 x 2 / 2 x 10; the end triangles joined the side faces.
        assert!((volume(&b) - 980.0).abs() < 1e-9, "{}", volume(&b));
        assert_eq!(b.faces.len(), 7);
    }

    #[test]
    fn the_concave_edge_of_an_l_prism_adds_material() {
        let l = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 10.0],
            [10.0, 10.0],
            [10.0, 20.0],
            [0.0, 20.0],
        ];
        let (p, f) = prism(&l, 10.0);
        // The inside corner's upright edge: points 3 and 9.
        let b = bevel(&p, &f, Some(&[(3, 9)]), 1.0, 1e-9).unwrap();
        assert!(closed(&b));
        assert!((volume(&b) - 3005.0).abs() < 1e-9, "{}", volume(&b));
        assert_eq!(b.faces.len(), 9);
    }

    #[test]
    fn every_edge_of_an_l_prism_with_mixed_corners() {
        let l = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 10.0],
            [10.0, 10.0],
            [10.0, 20.0],
            [0.0, 20.0],
        ];
        let (p, f) = prism(&l, 10.0);
        let b = bevel(&p, &f, None, 1.0, 1e-9).unwrap();
        assert!(closed(&b));
        // 8 faces, 18 strips, 12 corners (two of them where two convex edges meet the concave one).
        assert_eq!(b.faces.len(), 38);
        assert!(b.edges.iter().all(|e| e.distance == 1.0));
        assert!(volume(&b) < 3000.0 && volume(&b) > 2900.0);
        // The corner where the concave edge meets the top: its two convex edges and the concave
        // one only, as in the case the stock chamfer refuses.
        let only = bevel(&p, &f, Some(&[(3, 9), (8, 9), (9, 10)]), 1.0, 1e-9).unwrap();
        assert!(closed(&only));
        assert!(only.edges.iter().all(|e| e.distance == 1.0));
    }

    /// A pyramid on the square of side 10 with its apex at `apex`: base points 0 to 3, apex 4.
    fn pyramid(apex: Point3) -> (Vec<Point3>, Vec<Vec<Vec<usize>>>) {
        let mut p: Vec<Point3> = square(10.0)
            .iter()
            .map(|q| Point3::new(q[0], q[1], 0.0))
            .collect();
        p.push(apex);
        let f = vec![
            vec![vec![3, 2, 1, 0]],
            vec![vec![0, 1, 4]],
            vec![vec![1, 2, 4]],
            vec![vec![2, 3, 4]],
            vec![vec![3, 0, 4]],
        ];
        (p, f)
    }

    #[test]
    fn a_pyramid_apex_where_four_chamfered_edges_meet() {
        let (p, f) = pyramid(Point3::new(5.0, 5.0, 8.0));
        let slants = [(0, 4), (1, 4), (2, 4), (3, 4)];
        let b = bevel(&p, &f, Some(&slants), 1.0, 1e-9).unwrap();
        assert!(closed(&b));
        // Base (an octagon now), 4 sides, 4 strips, a square at the apex.
        assert_eq!(b.faces.len(), 10);
        assert!(b.edges.iter().all(|e| e.distance == 1.0));
        // Off centre the apex ring is not flat: a fan of triangles closes it.
        let (p, f) = pyramid(Point3::new(3.0, 4.0, 8.0));
        let b = bevel(&p, &f, Some(&slants), 1.0, 1e-9).unwrap();
        assert!(closed(&b));
        assert!(b.faces.len() > 10);
        assert!(volume(&b) < 800.0 / 3.0);
    }

    #[test]
    fn a_second_pass_shrinks_where_the_first_left_narrow_faces() {
        let (p, f) = prism(&square(10.0), 10.0);
        let first = bevel(&p, &f, None, 1.0, 1e-9).unwrap();
        let loops: Vec<Vec<Vec<usize>>> = first
            .faces
            .iter()
            .map(|f| {
                f.face
                    .loops
                    .iter()
                    .map(|l| l.iter().map(|c| c.0).collect())
                    .collect()
            })
            .collect();
        let second = bevel(&first.points, &loops, None, 1.0, 1e-9).unwrap();
        assert!(closed(&second));
        // The first pass's strips are sqrt 2 wide: chamfering both their long edges by 1 does
        // not fit, so those edges shrink (never below half) or stay sharp.
        assert!(second.edges.iter().any(|e| e.distance < 1.0));
        assert!(second
            .edges
            .iter()
            .all(|e| e.distance == 0.0 || (0.5..=1.0).contains(&e.distance)));
        assert!(volume(&second) < volume(&first));
    }

    #[test]
    fn a_bevel_after_a_corner_move_split_a_face() {
        let (p, f) = prism(&square(10.0), 10.0);
        let moved = pe::move_vertex(&p, &f, 6, Point3::new(10.0, 10.0, 15.0), 1e-9).unwrap();
        let loops: Vec<Vec<Vec<usize>>> = moved
            .faces
            .iter()
            .map(|f| {
                f.loops
                    .iter()
                    .map(|l| l.iter().map(|c| c.0).collect())
                    .collect()
            })
            .collect();
        let b = bevel(&moved.points, &loops, None, 0.5, 1e-9).unwrap();
        assert!(closed(&b));
        assert!(b.edges.iter().all(|e| e.distance > 0.0));
        assert!(volume(&b) < 1000.0 + 250.0 / 3.0);
    }

    #[test]
    fn a_distance_too_large_for_every_edge_is_refused() {
        let (p, f) = prism(&square(10.0), 10.0);
        assert!(bevel(&p, &f, None, 30.0, 1e-9).is_err());
        assert!(bevel(&p, &f, None, -1.0, 1e-9).is_err());
        assert!(bevel(&p, &f, None, f64::NAN, 1e-9).is_err());
        assert!(bevel(&p, &f, Some(&[(0, 6)]), 1.0, 1e-9).is_err());
        // Between 5 and 10 every edge fits at half: 6 halves to 3, then grows toward 5.
        let b = bevel(&p, &f, None, 6.0, 1e-9).unwrap();
        assert!(closed(&b));
        assert!(
            b.edges
                .iter()
                .all(|e| e.distance >= 3.0 && e.distance < 5.0),
            "{:?}",
            b.edges
        );
    }
}
