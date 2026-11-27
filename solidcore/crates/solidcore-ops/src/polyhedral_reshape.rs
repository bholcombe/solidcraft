//! Moving several corners of a faceted solid record at once ([`move_vertices`]) and splitting a
//! flat face along a line between two points on its boundary ([`split_face`]). The kernel's
//! [`solidcore::polyhedral_reshape`] computes the new corners and faces; this module finds the
//! picked corners and face on the record, calls it, and writes the result with its history over
//! the input (operand 0), as [`crate::polyhedral_edit`] does.

use solidcore::math::Point3;
use solidcore::polyhedral_edit as edit;
use solidcore::polyhedral_reshape as kernel;
use solidcore_convert::{record_vec3, vec3};
use solidcore_record::brep::Brep;
use solidcore_record::Vec3;

use crate::polyhedral_edit::{faceted_loops, points, refused, tolerance, write, PolyhedralEdit};
use crate::Result;

/// Where moved corners go.
#[derive(Clone, Debug, PartialEq)]
pub enum Targets {
    /// One point per corner, in order.
    To(Vec<Vec3>),
    /// Every corner by the same offset.
    Offset(Vec3),
    /// Every corner through an affine map: rows `[a, b, c, d]` giving `a x + b y + c z + d`.
    Matrix([[f64; 4]; 3]),
}

/// The corners of `b` nearest each of `at` (each within `reach`), as point indices.
fn corners_at(pts: &[Point3], at: &[Vec3], reach: f64) -> Result<Vec<usize>> {
    at.iter()
        .map(|p| match edit::nearest_vertex(pts, vec3(*p)) {
            Some((i, d)) if d <= reach => Ok(i),
            _ => Err(refused("there is no corner of the solid at a picked point")),
        })
        .collect()
}

/// Move the corners of `b` at `corners` (each within `reach` of one) to `targets`. Faces that
/// stay flat keep their outline; a face that would bend keeps the part its still corners span and
/// the rest becomes flat pieces.
///
/// # Errors
/// [`crate::Error::Refused`] for a record with a curved face or edge, a pick with no corner
/// within `reach`, targets that do not match the corners, or a move the kernel refuses (with its
/// reason); a record the check refuses.
pub fn move_vertices(
    b: &Brep,
    corners: &[Vec3],
    targets: &Targets,
    reach: f64,
) -> Result<PolyhedralEdit> {
    let (loops, shell_of) = faceted_loops(b)?;
    let pts = points(b);
    let ids = corners_at(&pts, corners, reach)?;
    let moves: Vec<(usize, Point3)> = match targets {
        Targets::To(to) => {
            if to.len() != ids.len() {
                return Err(refused("give one target point for each corner"));
            }
            ids.iter().zip(to).map(|(&i, t)| (i, vec3(*t))).collect()
        }
        Targets::Offset(d) => {
            let m = [
                [1.0, 0.0, 0.0, d.x],
                [0.0, 1.0, 0.0, d.y],
                [0.0, 0.0, 1.0, d.z],
            ];
            ids.iter()
                .filter_map(|&i| pts.get(i).map(|p| (i, kernel::affine(&m, *p))))
                .collect()
        }
        Targets::Matrix(m) => ids
            .iter()
            .filter_map(|&i| pts.get(i).map(|p| (i, kernel::affine(m, *p))))
            .collect(),
    };
    let e =
        kernel::move_vertices(&pts, &loops, &moves, tolerance(b)).map_err(crate::error::status)?;
    write(b, &e, &shell_of)
}

/// The corners of the flat face of `b` at `at` (its outer loop, then its holes').
///
/// # Errors
/// [`crate::Error::Refused`] for a record with a curved face or edge, or no flat face at `at`.
pub fn face_corners(b: &Brep, at: Vec3) -> Result<Vec<Vec3>> {
    let (loops, _) = faceted_loops(b)?;
    let pts = points(b);
    let face = edit::face_at(&pts, &loops, vec3(at), tolerance(b).max(1e-6))
        .ok_or_else(|| refused("there is no flat face of the solid at the picked point"))?;
    Ok(loops
        .get(face)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|&i| pts.get(i).copied())
        .map(record_vec3)
        .collect())
}

/// Split the flat face of `b` at `face_at` along the line from `from` to `to`, each snapped to the
/// face's outer boundary (onto a corner within `snap`).
///
/// # Errors
/// [`crate::Error::Refused`] for a record with a curved face or edge, no flat face at `face_at`,
/// or a split the kernel refuses (with its reason); a record the check refuses.
pub fn split_face(
    b: &Brep,
    face_at: Vec3,
    from: Vec3,
    to: Vec3,
    snap: f64,
) -> Result<PolyhedralEdit> {
    let (loops, shell_of) = faceted_loops(b)?;
    let pts = points(b);
    let tol = tolerance(b);
    let face = edit::face_at(&pts, &loops, vec3(face_at), tol.max(1e-6))
        .ok_or_else(|| refused("there is no flat face of the solid at the picked point"))?;
    let e = kernel::split_face(&pts, &loops, face, vec3(from), vec3(to), snap, tol)
        .map_err(crate::error::status)?;
    write(b, &e, &shell_of)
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
    fn a_top_face_moves_up_by_an_offset() {
        let b = cube();
        let top = face_corners(&b, Vec3::new(5.0, 5.0, 10.0)).unwrap();
        assert_eq!(top.len(), 4);
        let e = move_vertices(&b, &top, &Targets::Offset(Vec3::new(0.0, 0.0, 3.0)), 1e-6).unwrap();
        let v = crate::faceted::faceted_volume(&e.body).unwrap().unwrap();
        assert!((v - 1300.0).abs() < 1e-9, "{v}");
        assert_eq!(e.body.faces.len(), 6);
    }

    #[test]
    fn a_split_top_folds_into_a_ridge() {
        let b = cube();
        let s = split_face(
            &b,
            Vec3::new(5.0, 5.0, 10.0),
            Vec3::new(5.0, 0.0, 10.0),
            Vec3::new(5.0, 10.0, 10.0),
            1e-6,
        )
        .unwrap();
        assert_eq!(s.body.faces.len(), 7);
        let crease = [Vec3::new(5.0, 0.0, 10.0), Vec3::new(5.0, 10.0, 10.0)];
        let e = move_vertices(
            &s.body,
            &crease,
            &Targets::Offset(Vec3::new(0.0, 0.0, 2.0)),
            1e-6,
        )
        .unwrap();
        let v = crate::faceted::faceted_volume(&e.body).unwrap().unwrap();
        assert!((v - 1100.0).abs() < 1e-9, "{v}");
    }
}
