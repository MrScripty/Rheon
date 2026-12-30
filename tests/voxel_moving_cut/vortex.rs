//! Momentum transport away from walls.
use super::*;
use rheon::voxel_material::{CrossingBodies, MaterialProperties, MomentumTransport};
use std::f64::consts::PI;

/// Share of the kinetic energy that a steady vortex keeps for `time`. It
/// fills a closed box without friction. A thin rod stands at its centre,
/// where the fluid is at rest.
fn kept_energy(cells: usize, method: MomentumTransport, time: f64) -> f64 {
    let h = 1. / cells as f64;
    let grid = GridGeometry::new([cells as u64, cells as u64, 4], [h; 3], [0.; 3]).unwrap();
    let r = 0.03 / H;
    let rod = box_mesh([4. - r, 4. - r, -2.], [4. + r, 4. + r, 32. * h + 2.]);
    let fluid = MaterialProperties::new(1000., 1e-6).unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&rod],
            crossed: [[false; 2], [false; 2], [true; 2]],
        },
    )
    .unwrap();
    tank.set_momentum_transport(method).unwrap();
    tank.initialize_velocity(REST, |axis, p| {
        // Faces lie at the low end of a cell along their own axis.
        let [x, y] = [0, 1].map(|d| {
            let shift = if axis == AXES[d] { 0. } else { 0.5 };
            PI * h * (p[d] as f64 + shift)
        });
        match axis {
            Axis::X => x.sin() * y.cos(),
            Axis::Y => -x.cos() * y.sin(),
            Axis::Z => 0.,
        }
    })
    .unwrap();
    let energy = |tank: &MovingCutTank| {
        AXES.map(|a| {
            let squares = tank.state().velocity(a).iter().map(|v| v * v);
            squares.sum::<f64>()
        })
        .iter()
        .sum::<f64>()
    };
    let before = energy(&tank);
    let mut dt = 0.2 * h;
    while time - tank.state().time() > 1e-9 {
        let left = time - tank.state().time();
        let step = tank.step_up_to(dt.min(left), |_| REST, |_| false).unwrap();
        dt = step.next_dt(0.4 * h);
    }
    energy(&tank) / before
}

#[test]
fn limited_momentum_keeps_a_vortex_alive() {
    let [donor, limited] = [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
    ]
    .map(|method| kept_energy(24, method, 1.));
    eprintln!("kept: donor {donor:.4}, limited {limited:.4}");
    // The speeds at the middle of a step must include the pressure. Without
    // it the limited method loses 0.25 of what the other one loses.
    assert!(limited < 1.001 && 1. - limited < 0.03 * (1. - donor));
}

/// Tube of 48 flat sides around the axis z, from below to above the tank. One
/// side is missing, since a closed tube would seal its water off.
fn drum(center: f64, radii: [f64; 2], height: f64) -> CollisionMesh {
    const SIDES: usize = 47;
    let [inner, outer] = radii;
    let rings = [(-1., outer), (-1., inner), (height, inner), (height, outer)];
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for (ring, (z, r)) in rings.into_iter().enumerate() {
        for k in 0..=SIDES {
            let (sin, cos) = (2. * PI * k as f64 / (SIDES + 1) as f64).sin_cos();
            vertices.push([center + r * cos, center + r * sin, z]);
        }
        for k in 0..SIDES {
            let [own, after] = [ring, (ring + 1) % 4].map(|ring| ring * (SIDES + 1) + k);
            faces.extend([[own, own + 1, after + 1], [own, after + 1, after]]);
        }
    }
    let [a, b, c, d] = [0, 1, 2, 3].map(|ring| ring * (SIDES + 1));
    faces.extend([[a, b, c], [a, c, d]]);
    let [a, b, c, d] = [a, b, c, d].map(|v| v + SIDES);
    faces.extend([[a, c, b], [a, d, c]]);
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

/// Share of the speed that water without friction loses next to the wall of a
/// drum. Both turn together, so every speed should stay the same.
fn lost_in_a_drum(method: MomentumTransport) -> f64 {
    const CELLS: usize = 24;
    const RADIUS: f64 = 0.36;
    let center = 0.503;
    let h = 1. / CELLS as f64;
    let grid = GridGeometry::new([CELLS as u64, CELLS as u64, 4], [h; 3], [0.; 3]).unwrap();
    let fluid = MaterialProperties::new(1000., 0.).unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&drum(center, [RADIUS, 0.44], 4. * h + 1.)],
            crossed: [[false; 2], [false; 2], [true; 2]],
        },
    )
    .unwrap();
    tank.set_momentum_transport(method).unwrap();
    let turn = RigidWallVelocity {
        pivot_m: [center, center, 0.],
        angular_velocity_rad_s: [0., 0., 1.],
        ..REST
    };
    // Speed of the drum in the middle of a face, and its distance from the
    // axis.
    let exact = |axis: Axis, p: [usize; 3]| {
        let [x, y] = [0, 1].map(|d| {
            let shift = if axis == AXES[d] { 0. } else { 0.5 };
            h * (p[d] as f64 + shift) - center
        });
        let speed = match axis {
            Axis::X => -y,
            Axis::Y => x,
            Axis::Z => 0.,
        };
        (speed, x.hypot(y))
    };
    // Faces can reach out of the wall with their middle inside of it.
    tank.initialize_velocity(turn, |axis, p| {
        let (speed, r) = exact(axis, p);
        if r < 0.4 { speed } else { 0. }
    })
    .unwrap();
    for _ in 0..20 {
        tank.step(0.02 * h, turn, |_| false).unwrap();
    }
    let state = tank.state();
    let cut = state.cut_cell_geometry().unwrap();
    let [mut kept, mut all] = [0.; 2];
    for axis in [Axis::X, Axis::Y] {
        let [nx, ny, _] = grid.face_counts(axis);
        for (i, v) in state.velocity(axis).iter().enumerate() {
            let (speed, r) = exact(axis, [i % nx, i / nx % ny, i / (nx * ny)]);
            if cut.open_areas(axis)[i] > 0. && (r - RADIUS).abs() < 0.5 * h {
                kept += v * speed;
                all += speed * speed;
            }
        }
    }
    1. - kept / all
}

#[test]
fn limited_momentum_turns_with_a_drum() {
    let [donor, limited] = [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
    ]
    .map(lost_in_a_drum);
    eprintln!("lost in a drum: donor {donor:.5}, limited {limited:.5}");
    assert!(donor > 0.005 && limited.abs() < 0.1 * donor);
}

#[test]
fn other_momentum_methods_are_refused() {
    let mesh = box_mesh([3.2, 3.3, 3.4], [4.7, 4.6, 4.5]);
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid(),
        MaterialPair::water_air(),
        &[1.; 512],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    let error = tank.set_momentum_transport(MomentumTransport::Centered);
    assert_eq!(error, Err(Error::InvalidSettings));
}

#[cfg(feature = "parallel")]
#[test]
fn limited_momentum_does_not_depend_on_the_thread_count() {
    let run = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| kept_energy(24, MomentumTransport::LimitedLinear, 0.1).to_bits())
    };
    let serial = run(1);
    assert!([2, 3].map(run).into_iter().all(|other| other == serial));
}
