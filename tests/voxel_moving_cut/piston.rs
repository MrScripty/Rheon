//! Solids that divide the fluid into regions, each with an opening.
use super::*;
use rheon::voxel_material::CrossingBodies;
use rheon::voxel_material::MaterialProperties;

/// A slab across the whole duct, in cells along x.
fn slab(lo: f64, hi: f64) -> CollisionMesh {
    box_mesh([lo, -2., -3.], [hi, 11., 10.])
}

fn duct(
    open: [bool; 2],
    meshes: &[&CollisionMesh],
    fill: [f64; 2],
) -> Result<MovingCutTank, Error> {
    let mut physics = Physics::default();
    for (face, open) in physics.open_boundaries.0[0].iter_mut().zip(open) {
        *face = open.then_some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 293.15,
            },
        });
    }
    let initial = (0..512)
        .map(|i| fill[usize::from(i % 8 > 3)])
        .collect::<Vec<_>>();
    MovingCutTank::new_with_crossing_bodies(
        grid(),
        MaterialPair::water_air(),
        &initial,
        config(),
        physics,
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes,
            crossed: [[false; 2], [true; 2], [true; 2]],
        },
    )
}

/// The flow on both sides is uniform. The water resists with its mass.
fn push(piston: &CollisionMesh, thickness: f64) {
    let mut tank = duct([true; 2], &[piston], [1.; 2]).unwrap();
    let wet = 1. - thickness * H;
    let mass = MaterialPair::water_air().liquid().density() * wet;
    let acceleration = 0.4;
    let mut impulse = 0.;
    for _ in 0..25 {
        let start = tank.state().time();
        // Speed at the end of the step, which the flow takes over.
        let motion = |dt: f64| RigidWallVelocity {
            translation_m_s: [acceleration * (start + dt), 0., 0.],
            ..REST
        };
        let step = tank.step_up_to(0.04, motion, |_| false).unwrap();
        let speed = acceleration * step.time;
        for u in tank.state().velocity(Axis::X).chunks(9) {
            for side in [u[0], u[8]] {
                assert!((side - speed).abs() < 1e-9, "{side} {speed}");
            }
        }
        let [water, _] = step.transport.phase_volumes;
        assert!((water - wet).abs() < 1e-12);
        // The next step may move the water by 0.45 voxels.
        let next = step.next_dt(1e3);
        assert!((speed * next / H - 0.45).abs() < 1e-9, "{next}");
        assert_eq!(step.next_dt(0.5 * next), 0.5 * next);
        let load = tank.body_loads()[0].total();
        impulse += load.force_n[0] * step.dt;
        // The pressure at the centres of the voxels stands for that at the
        // walls. The error is at most half a layer of voxels on each side.
        let error = (impulse + mass * speed).abs() / (mass / wet * H * speed);
        assert!(error < 0.31, "{error}");
    }
}

#[test]
fn a_piston_that_fills_its_duct_moves_the_water_on_both_sides() {
    push(&slab(2.3, 4.6), 2.3);
}

#[test]
fn a_piston_thinner_than_a_voxel_still_seals() {
    push(&slab(2.35, 2.65), 0.3);
}

/// In steady flow without friction the plate holds what the piston pushes.
/// The edge of the plate cuts through a row of voxels.
#[test]
fn a_plate_with_a_gap_balances_the_piston() {
    let grid = GridGeometry::new([24, 8, 4], [H; 3], [0.; 3]).unwrap();
    let piston = slab(1.2, 2.4);
    let plate = box_mesh([8.8, 2.4, -3.], [9.3, 11., 10.]);
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 293.15,
        },
    }); 2];
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![1.; grid.cell_len()],
        config(),
        physics,
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&piston, &plate],
            crossed: [[false; 2], [true; 2], [true; 2]],
        },
    )
    .unwrap();
    // The piston travels 5 voxels.
    let motion = |body: usize, _: f64| RigidWallVelocity {
        translation_m_s: [if body == 0 { H } else { 0. }, 0., 0.],
        ..REST
    };
    let mut dt = 0.1;
    let mut impulse = [0.; 2];
    while tank.state().time() < 5. {
        let step = tank.step_bodies_up_to(dt, motion, |_| false).unwrap();
        dt = step.next_dt(0.1);
        if step.time > 4. {
            for (sum, load) in impulse.iter_mut().zip(tank.body_loads()) {
                *sum += load.total().force_n[0] * step.dt;
            }
        }
    }
    let ratio = -impulse[1] / impulse[0];
    assert!((ratio - 1.).abs() < 0.02, "{ratio}");
}

#[test]
fn a_piston_keeps_air_and_water_apart() {
    let piston = slab(3.7, 4.3);
    let mut tank = duct([true, false], &[&piston], [1.; 2]);
    // The water behind the piston has nowhere to go.
    assert!(tank.is_err());
    tank = duct([true; 2], &[&piston], [1., 0.]);
    // Voxels with both sides of the piston hold both phases.
    let mut tank = tank.unwrap();
    tank.initialize_liquid_half_space([1., 0., 0.], 4. * H)
        .unwrap();
    let motion = RigidWallVelocity {
        translation_m_s: [0.1, 0., 0.],
        ..REST
    };
    let mut position = 4.;
    for _ in 0..10 {
        let step = tank.step_up_to(0.1, |_| motion, |_| false).unwrap();
        position += 0.1 * step.dt / H;
        let [water, _] = step.transport.phase_volumes;
        assert!((water - (position - 0.3) * H).abs() < 1e-12);
    }
}

#[test]
fn a_region_without_an_opening_is_refused() {
    let [a, b] = [slab(2.2, 2.9), slab(5.1, 5.8)];
    for (open, meshes) in [([true; 2], &[&a, &b][..]), ([true, false], &[&a][..])] {
        let error = duct(open, meshes, [1.; 2]).err().unwrap();
        assert_eq!(error, Error::DisconnectedFluid);
    }
}

#[test]
fn the_next_step_respects_the_friction_of_thick_oil() {
    let mesh = box_mesh([3.2, 3.3, 3.4], [4.7, 4.6, 4.5]);
    let oil = MaterialProperties::new(900., 50.).unwrap();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid(),
        MaterialPair::new(oil, oil),
        &[1.; 512],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    let motion = |_| RigidWallVelocity {
        translation_m_s: [0.01, 0., 0.],
        ..REST
    };
    let first = tank.step_up_to(0.5, motion, |_| false).unwrap();
    assert!(first.retries > 0, "friction does not limit this step");
    let next = first.next_dt(0.5);
    assert!(next > 0.9 * first.dt && next < 0.5);
    let second = tank.step_up_to(next, motion, |_| false).unwrap();
    assert_eq!((second.retries, second.dt), (0, next));
}

#[test]
fn the_solver_leaves_a_margin_below_the_divergence_limit() {
    // Only the divergence decides when the solver stops. The check of the
    // corrected flow measures it again and may find a little more.
    let mut config = config();
    config.pressure = PressureSettings {
        relative_residual: 1.,
        absolute_residual: 1e9,
        divergence_limit: 1e-4,
        max_iterations: 500,
    };
    let mesh = box_mesh([3.2, 3.3, 3.4], [4.7, 4.6, 4.5]);
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid(),
        MaterialPair::water_air(),
        &[1.; 512],
        config,
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    for i in 0..20 {
        let speed = 0.3 + 0.2 * (i as f64).sin();
        let motion = |_| RigidWallVelocity {
            translation_m_s: [speed, 0.1, 0.],
            ..REST
        };
        let step = tank.step_up_to(0.01, motion, |_| false).unwrap();
        assert_eq!(step.retries, 0, "step {i}");
        let predicted = step.projection.pressure.predicted_divergence_max;
        assert!(predicted <= 0.5e-4, "step {i}: {predicted:e}");
        assert!(step.projection.actual_divergence_max <= 1e-4);
    }
}
