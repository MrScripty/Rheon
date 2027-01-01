//! A Wigley hull, for the two ship examples.
use rheon::{CollisionMesh, MeshPolicy};
use std::{error::Error, f64::consts::PI};

/// Length in m. All other lengths are in units of it.
pub const LENGTH: f64 = 4.;
const BEAM: f64 = 0.1;
const DRAFT: f64 = 0.0625;
const FREEBOARD: f64 = 0.04;
pub const GRAVITY: f64 = 9.81;
/// Water at 15.6 °C. The measurements had Reynolds numbers of 5.57e6 and
/// 7.04e6 at Froude numbers of 0.25 and 0.316.
pub const VISCOSITY: f64 = 1.125e-6;
pub const DENSITY: f64 = 999.;
/// The bow and the stern are edges in the middle plane. Move this plane by a
/// part of a voxel into the hull, so that no edge lies in a wall of the tank.
pub const INSET: f64 = 0.06;

/// Half of the breadth at `x` and the height `z`.
fn breadth(x: f64, z: f64) -> f64 {
    let depth = z.min(0.) / DRAFT;
    0.5 * BEAM * (1. - 4. * x * x) * (1. - depth * depth)
}

/// The hull with vertical sides above the water, and its wetted surface at
/// rest in squared lengths.
pub fn hull(shift: f64) -> Result<(CollisionMesh, f64), Box<dyn Error>> {
    const ALONG: usize = 48;
    const BELOW: usize = 12;
    let heights = (0..=BELOW)
        .map(|k| -DRAFT * (0.5 * PI * k as f64 / BELOW as f64).cos())
        .map(|z| if z.abs() < 1e-12 { 0. } else { z })
        .chain([FREEBOARD])
        .collect::<Vec<_>>();
    let mut vertices = Vec::new();
    // Both sides share the keel, the bow and the stern.
    let mut sides = [const { Vec::new() }; 2];
    for (k, &z) in heights.iter().enumerate() {
        for i in 0..=ALONG {
            let x = i as f64 / ALONG as f64 - 0.5;
            let y = breadth(x, z);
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
        *v = v.map(|x| x * LENGTH);
    }
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface)?;
    Ok((mesh, wetted))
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
