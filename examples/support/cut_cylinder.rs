//! Shared mesh for the time refinement contract and the command-line case.
use rheon::{CollisionMesh, MeshPolicy};

pub const SIDES: usize = 64;
pub const RADIUS: f64 = 0.3125;

pub fn cylinder() -> Result<CollisionMesh, rheon::MeshCollisionError> {
    let mut vertices = vec![[0.5, 0.5, 0.25], [0.5, 0.5, 0.75]];
    let mut triangles = Vec::new();
    for i in 0..SIDES {
        let (sin, cos) = (std::f64::consts::TAU * i as f64 / SIDES as f64).sin_cos();
        for z in [0.25, 0.75] {
            vertices.push([0.5 + RADIUS * cos, 0.5 + RADIUS * sin, z]);
        }
        let a = 2 + 2 * i;
        let b = 2 + 2 * ((i + 1) % SIDES);
        triangles.extend([
            [0, b, a],
            [1, a + 1, b + 1],
            [a, b, b + 1],
            [a, b + 1, a + 1],
        ]);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid)
}
