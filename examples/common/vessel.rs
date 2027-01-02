//! Round vessels.
use rheon::{CollisionMesh, MeshPolicy};
use std::{error::Error, f64::consts::TAU};

/// Turn a line of points, each with its distance from the upright axis and its
/// height, around that axis. It starts and ends on the axis, or closes itself.
/// `origin` is the place in the vessel that becomes the origin of the mesh.
pub fn revolve(line: &[[f64; 2]], origin: [f64; 3]) -> Result<CollisionMesh, Box<dyn Error>> {
    const PARTS: usize = 96;
    let mut points = Vec::new();
    // First point and number of points of each ring.
    let mut rings = Vec::new();
    for &[r, z] in line {
        let count = if r > 0. { PARTS } else { 1 };
        rings.push((points.len(), count));
        for p in 0..count {
            let (sin, cos) = (TAU * p as f64 / PARTS as f64).sin_cos();
            points.push([r * cos - origin[0], r * sin - origin[1], z - origin[2]]);
        }
    }
    let mut faces = Vec::new();
    let closed = line.first().is_some_and(|p| p[0] > 0.);
    let next = rings.iter().cycle().skip(1);
    for (k, (&(a, m), &(b, n))) in rings.iter().zip(next).enumerate() {
        if k + 1 == rings.len() && !closed {
            break;
        }
        for p in 0..PARTS {
            let q = (p + 1) % PARTS;
            let [a0, a1, b0, b1] = [a + p % m, a + q % m, b + p % n, b + q % n];
            if m > 1 {
                faces.push([a0, a1, b0]);
            }
            if n > 1 {
                faces.push([a1, b1, b0]);
            }
        }
    }
    Ok(CollisionMesh::new(
        points,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}
