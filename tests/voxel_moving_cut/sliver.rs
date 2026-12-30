//! While a jug tips, the volume of a sliver of fluid can round to zero
//! before the openings around it do.
use super::*;
use std::f64::consts::TAU;

const CELL: f64 = 0.004;
/// Point on the outer edge of the rim, where the jug turns.
const LIP: [f64; 3] = [0.152, 0.123, 0.052];
const SIDES: usize = 48;

/// An open round vessel with an inner radius of 35 mm, turned about its lip.
fn jug(angle: f64) -> CollisionMesh {
    let [x, z] = [LIP[0] - 0.043, LIP[2]];
    let floor = LIP[1] - 0.1;
    let rings = [
        [0.043, floor - 0.008],
        [0.043, LIP[1]],
        [0.035, LIP[1]],
        [0.035, floor],
    ];
    let mut vertices = vec![[x, floor - 0.008, z], [x, floor, z]];
    for [r, y] in rings {
        vertices.extend((0..SIDES).map(|s| {
            let (sin, cos) = (TAU * (s as f64 + 0.3) / SIDES as f64).sin_cos();
            [x + r * cos, y, z + r * sin]
        }));
    }
    let (sin, cos) = angle.sin_cos();
    for v in &mut vertices {
        let [x, y] = [v[0] - LIP[0], v[1] - LIP[1]];
        v[0] = LIP[0] + x * cos + y * sin;
        v[1] = LIP[1] - x * sin + y * cos;
    }
    let at = |ring: usize, s: usize| 2 + ring * SIDES + s % SIDES;
    let mut faces = Vec::new();
    for s in 0..SIDES {
        faces.push([0, at(0, s), at(0, s + 1)]);
        for ring in 1..rings.len() {
            let [a, b] = [at(ring - 1, s), at(ring - 1, s + 1)];
            let [c, d] = [at(ring, s), at(ring, s + 1)];
            faces.extend([[a, c, b], [b, c, d]]);
        }
        faces.push([1, at(3, s + 1), at(3, s)]);
    }
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn tilt(t: f64) -> f64 {
    let s = t / 1.5;
    80_f64.to_radians() * s * s * (3. - 2. * s)
}

/// Tip the jug from each time to the next in one step. The shift moves the
/// grid planes along x.
fn tip(shift: f64, times: &[f64]) {
    let origin = [shift - 5. * CELL, 0., 0.];
    let grid = GridGeometry::new([48, 60, 26], [CELL; 3], origin).unwrap();
    let mut config = config();
    config.memory_limit = 2 << 30;
    // The error of a sliver is divided by its volume.
    config.pressure.divergence_limit = 1e-3;
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![0.; grid.cell_len()],
        config,
        Physics::default(),
        PressureBackend::Multigrid,
        &[&jug(tilt(times[0]))],
    )
    .unwrap();
    for t in times.windows(2) {
        let dt = t[1] - t[0];
        let wall = RigidWallVelocity {
            pivot_m: LIP,
            translation_m_s: [0.; 3],
            angular_velocity_rad_s: [0., 0., -(tilt(t[1]) - tilt(t[0])) / dt],
        };
        tank.step_bodies(dt, &[wall], |_| false)
            .unwrap_or_else(|e| panic!("from {}: {e:?}", t[0]));
    }
}

// Each sliver exists at the second time. The first interval ends there and
// the second one starts there, each with its own partition.
#[test]
fn a_sliver_without_volume_closes_its_openings() {
    tip(
        0.,
        &[0.387609622906632, 0.388728413775179, 0.389959083730581],
    );
}

#[test]
fn a_sliver_can_round_to_zero_in_one_partition_only() {
    tip(
        0.,
        &[0.549735727941290, 0.549842111524135, 0.549927220000000],
    );
}

#[test]
fn an_opening_that_closes_at_once_keeps_its_link() {
    // The mean opening over any such interval rounds to zero.
    tip(0.0013, &[0.6867000000000001, 0.6869, 0.6871]);
}

#[test]
fn a_corner_can_enter_a_voxel_slowly() {
    // At the end of its path the jug hardly moves. A corner then holds less
    // than a measurable volume of a voxel over a long time.
    tip(0.0029, &[1.4912161, 1.4913161, 1.4915161]);
}

/// The tip of an octahedron leaves one of the boxes of a divided voxel dry at
/// one pose. Such a box needs no proof that its fluid is connected.
#[test]
fn a_box_without_fluid_does_not_stop_a_body() {
    let mut center = [0.99, 0.91, 0.77];
    let vertices = (0..6)
        .map(|i| {
            let mut p = center;
            p[i / 2] += if i % 2 == 0 { 0.31 } else { -0.31 };
            p
        })
        .collect();
    let faces = (0..8_usize)
        .map(|octant| {
            let [a, b, c] = [octant & 1, 2 + (octant >> 1 & 1), 4 + (octant >> 2)];
            if octant.count_ones() % 2 == 0 {
                [a, b, c]
            } else {
                [a, c, b]
            }
        })
        .collect();
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([16, 14, 12], [0.125; 3], [0.; 3]).unwrap();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![1.; grid.cell_len()],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    for step in 0..4 {
        let wall = RigidWallVelocity {
            pivot_m: center,
            translation_m_s: [1.5, 0., 0.],
            angular_velocity_rad_s: [0.; 3],
        };
        tank.step_bodies(0.01, &[wall], |_| false)
            .unwrap_or_else(|e| panic!("step {step}: {e:?}"));
        center[0] += 0.015;
    }
}
