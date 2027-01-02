//! The mesh of Wigley hulls.
use rheon::{CollisionMesh, MeshPolicy};
use std::{error::Error, f64::consts::PI};

/// Shape of a hull. All lengths but the first one are in units of it.
pub struct Form {
    /// In m.
    pub length: f64,
    pub beam: f64,
    pub draft: f64,
    pub freeboard: f64,
    /// Makes the ends fuller. Zero gives the plain hull.
    pub fullness: f64,
}

impl Form {
    /// Half of the breadth at `x` and the height `z`.
    pub fn breadth(&self, x: f64, z: f64) -> f64 {
        let depth = z.min(0.) / self.draft;
        let along = 4. * x * x;
        0.5 * self.beam * (1. - along) * (1. + self.fullness * along) * (1. - depth * depth)
    }

    /// The hull with vertical sides above the water, and its wetted surface at
    /// rest in squared lengths.
    pub fn mesh(&self, shift: f64) -> Result<(CollisionMesh, f64), Box<dyn Error>> {
        const ALONG: usize = 48;
        const BELOW: usize = 12;
        let heights = (0..=BELOW)
            .map(|k| -self.draft * (0.5 * PI * k as f64 / BELOW as f64).cos())
            .map(|z| if z.abs() < 1e-12 { 0. } else { z })
            .chain([self.freeboard])
            .collect::<Vec<_>>();
        let mut vertices = Vec::new();
        // Both sides share the keel, the bow and the stern.
        let mut sides = [const { Vec::new() }; 2];
        for (k, &z) in heights.iter().enumerate() {
            for i in 0..=ALONG {
                let x = i as f64 / ALONG as f64 - 0.5;
                let y = self.breadth(x, z);
                let edge = k == 0 || i == 0 || i == ALONG;
                for (side, sign) in [1., -1.].into_iter().enumerate() {
                    if side == 0 || !edge {
                        vertices.push([x, if edge { 0. } else { sign * y }, z]);
                    }
                    sides[side].push(vertices.len() - 1);
                }
            }
        }
        let row = ALONG + 1;
        let mut faces = Vec::new();
        let mut wetted = 0.;
        for (side, at) in sides.iter().enumerate() {
            for k in 0..heights.len() - 1 {
                for i in 0..ALONG {
                    let [a, b] = [at[k * row + i], at[k * row + i + 1]];
                    let [c, d] = [at[(k + 1) * row + i], at[(k + 1) * row + i + 1]];
                    // The diagonals of the front mirror those of the back, so no
                    // triangle lies flat between both sides.
                    let halves = if 2 * i < ALONG {
                        [[a, c, d], [a, d, b]]
                    } else {
                        [[a, c, b], [b, c, d]]
                    };
                    for [p, q, r] in halves {
                        if k < BELOW {
                            wetted += area([p, q, r].map(|v| vertices[v]));
                        }
                        faces.push(if side == 0 { [p, q, r] } else { [p, r, q] });
                    }
                }
            }
        }
        let deck = (heights.len() - 1) * row;
        for i in 0..ALONG {
            let [a, b] = [sides[0][deck + i], sides[0][deck + i + 1]];
            let [c, d] = [sides[1][deck + i], sides[1][deck + i + 1]];
            if a != c {
                faces.push([a, c, b]);
            }
            if b != d {
                faces.push([b, c, d]);
            }
        }
        for v in &mut vertices {
            v[1] -= shift;
            *v = v.map(|x| x * self.length);
        }
        let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface)?;
        Ok((mesh, wetted))
    }
}

fn area([a, b, c]: [[f64; 3]; 3]) -> f64 {
    let [u, v] = [b, c].map(|p| [p[0] - a[0], p[1] - a[1], p[2] - a[2]]);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    0.5 * cross.iter().map(|x| x * x).sum::<f64>().sqrt()
}
