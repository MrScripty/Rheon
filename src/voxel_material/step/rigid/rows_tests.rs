//! Whole runs with momentum carried row by row against the general way.
use super::MovingCutTank;
use crate::voxel_material::{
    CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenFace,
    PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
};
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings};

const N: [usize; 3] = [32, 19, 18];
const H: f64 = 0.05;
const CENTER: [f64; 3] = [0.83, 0.47, 0.44];

fn octahedron() -> CollisionMesh {
    let vertices = (0..6)
        .map(|i| {
            let mut p = CENTER;
            p[i / 2] += [0.24, 0.13, 0.17][i / 2] * if i % 2 == 0 { 1. } else { -1. };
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
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn tank(water: impl Fn([usize; 3]) -> f64, channel: bool) -> MovingCutTank {
    let grid = GridGeometry::new(N.map(|n| n as u64), [H; 3], [0.; 3]).unwrap();
    let fractions = (0..grid.cell_len())
        .map(|i| water([i % N[0], i / N[0] % N[1], i / (N[0] * N[1])]))
        .collect::<Vec<_>>();
    let mut physics = VoxelMaterialPhysics::default();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    if channel {
        physics.open_boundaries.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: 0.6,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.,
                inflow,
            }),
        ];
    }
    let config = VoxelMaterialConfig {
        gravity: if channel { [0.; 3] } else { [0., -9.81, 0.] },
        pressure: PressureSettings {
            relative_residual: 1e-9,
            absolute_residual: 1e-13,
            divergence_limit: 1e-4,
            max_iterations: 2000,
        },
        memory_limit: 1 << 30,
    };
    let material = |density, viscosity| MaterialProperties::new(density, viscosity).unwrap();
    MovingCutTank::new_with_crossing_bodies(
        grid,
        MaterialPair::new(material(1000., 1.), material(1.2, 1e-3)),
        &fractions,
        config,
        physics,
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&octahedron()],
            crossed: Default::default(),
        },
    )
    .unwrap()
}

/// Wider voxels around the path of the body.
fn stretched(mut tank: MovingCutTank) -> MovingCutTank {
    let wide = [[5, 5], [2, 3], [2, 2]];
    let stretch = crate::voxel_material::stretch::sample(&tank.sim.state.grid, wide);
    tank.sim.state.stretch = Some(stretch.clone());
    tank.sim.candidate.stretch = Some(stretch);
    let state = &tank.sim.state;
    let volumes = super::super::phase_volumes(state, state.liquid_fraction());
    tank.sim.reference_volumes = volumes.unwrap();
    tank
}

fn compare(make: impl Fn() -> MovingCutTank, method: MomentumTransport, steps: usize) {
    let mut pair = [make(), make()];
    pair[1].sim.transport.general_rows = true;
    for tank in &mut pair {
        tank.set_momentum_transport(method).unwrap();
    }
    let mut center = CENTER;
    for step in 0..steps {
        let motion = RigidWallVelocity {
            pivot_m: center,
            translation_m_s: [0.7, 0.1, -0.2],
            angular_velocity_rad_s: [0.5, -1., 3.],
        };
        let reports = pair.each_mut().map(|tank| {
            // Steps close to the limit also export more than half of a control.
            tank.step_up_to(0.9 * H, |_| motion, |_| false).unwrap()
        });
        let uneven = pair[0].sim.state.stretch.is_some();
        if !uneven {
            let [a, b] = reports.map(|r| format!("{r:?}"));
            assert_eq!(a, b, "step {step}");
        }
        for (x, v) in center.iter_mut().zip(motion.translation_m_s) {
            *x += reports[0].dt * v;
        }
        let [rows, general] = pair.each_ref().map(|tank| tank.state());
        if uneven {
            // The sizes enter in a different order.
            for axis in Axis::ALL {
                for (a, b) in rows.velocity(axis).iter().zip(general.velocity(axis)) {
                    assert!((a - b).abs() < 1e-9, "{axis:?} {a} {b}");
                }
            }
            let fractions = rows.liquid_fraction().iter().zip(general.liquid_fraction());
            for (a, b) in fractions {
                assert!((a - b).abs() < 1e-9, "{a} {b}");
            }
            continue;
        }
        for axis in Axis::ALL {
            let same = |(a, b): (&f64, &f64)| a.to_bits() == b.to_bits();
            let pairs = rows.velocity(axis).iter().zip(general.velocity(axis));
            assert_eq!(pairs.enumerate().find(|(_, p)| !same(*p)), None, "{axis:?}");
        }
        assert_eq!(rows.liquid_fraction(), general.liquid_fraction());
        assert_eq!(rows.pressure(), general.pressure());
    }
}

#[test]
fn rows_carry_momentum_like_the_general_way_below_a_surface() {
    let water = |[x, y, _]: [usize; 3]| match y {
        // A step in the surface sets the water in motion.
        0..9 => 1.,
        9..15 if x < 12 => 1.,
        _ => 0.,
    };
    for method in [
        MomentumTransport::LimitedLinear,
        MomentumTransport::DonorCell,
    ] {
        compare(|| tank(water, false), method, 4);
    }
}

#[test]
fn rows_carry_momentum_like_the_general_way_in_a_channel() {
    for method in [
        MomentumTransport::LimitedLinear,
        MomentumTransport::DonorCell,
    ] {
        compare(|| tank(|_| 1., true), method, 4);
    }
}

#[test]
fn rows_carry_momentum_like_the_general_way_through_wider_voxels() {
    let surface = |[x, y, _]: [usize; 3]| match y {
        0..9 => 1.,
        9..13 if x < 12 => 1.,
        _ => 0.,
    };
    for method in [
        MomentumTransport::LimitedLinear,
        MomentumTransport::DonorCell,
    ] {
        compare(|| stretched(tank(|_| 1., true)), method, 3);
        compare(|| stretched(tank(surface, false)), method, 3);
    }
}

/// The GPU takes most of the whole rows and changes no bit of the result.
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "needs a GPU"]
fn gpu_carries_momentum_like_the_host() {
    let surface = |[x, y, _]: [usize; 3]| match y {
        0..9 => 1.,
        9..15 if x < 12 => 1.,
        _ => 0.,
    };
    // Without room on the GPU the host takes over.
    let compare = |make: &dyn Fn() -> MovingCutTank, method, full| {
        let mut pair = [make(), make()];
        let mut device = crate::voxel_material::transport::SweepDevice::default();
        device.full = full;
        pair[1].sim.transport.sweep_device = Some(device);
        for tank in &mut pair {
            tank.set_momentum_transport(method).unwrap();
        }
        let mut center = CENTER;
        for step in 0..4 {
            let motion = RigidWallVelocity {
                pivot_m: center,
                translation_m_s: [0.7, 0.1, -0.2],
                angular_velocity_rad_s: [0.5, -1., 3.],
            };
            let reports = pair
                .each_mut()
                .map(|tank| tank.step_up_to(0.9 * H, |_| motion, |_| false).unwrap());
            for (x, v) in center.iter_mut().zip(motion.translation_m_s) {
                *x += reports[0].dt * v;
            }
            let [a, b] = reports.map(|r| format!("{r:?}"));
            assert_eq!(a, b, "{method:?}, step {step}");
            let [host, gpu] = pair.each_ref().map(|tank| tank.state());
            for axis in Axis::ALL {
                let pairs = host.velocity(axis).iter().zip(gpu.velocity(axis));
                let other = pairs
                    .enumerate()
                    .find(|(_, (a, b))| a.to_bits() != b.to_bits());
                assert_eq!(other, None, "{method:?}, step {step}, {axis:?}");
            }
            assert_eq!(host.liquid_fraction(), gpu.liquid_fraction());
            assert_eq!(host.pressure(), gpu.pressure());
        }
        let device = pair[1].sim.transport.sweep_device.as_ref().unwrap();
        let faces = Axis::ALL.map(|a| pair[1].state().velocity(a).len());
        let share = device.moved as f64 / (4 * faces.iter().sum::<usize>()) as f64;
        println!("{method:?}: {share:.2} of the faces on the GPU");
        assert!(if full { share == 0. } else { share > 0.4 }, "{share}");
    };
    for method in [
        MomentumTransport::LimitedLinear,
        MomentumTransport::DonorCell,
    ] {
        compare(&|| tank(|_| 1., true), method, false);
        compare(&|| tank(surface, false), method, false);
        compare(&|| tank(surface, false), method, true);
        compare(&|| stretched(tank(|_| 1., true)), method, false);
        compare(&|| stretched(tank(surface, false)), method, false);
    }
}

/// The flow around a body at rest already fits it. The step keeps the flow
/// without the first solve, which would not change it either.
#[test]
fn a_body_at_rest_needs_no_first_solve() {
    let surface = |[x, y, _]: [usize; 3]| match y {
        0..9 => 1.,
        9..13 if x < 12 => 1.,
        _ => 0.,
    };
    let cases: [&dyn Fn() -> MovingCutTank; 3] =
        [&|| tank(|_| 1., true), &|| tank(surface, false), &|| {
            stretched(tank(|_| 1., true))
        }];
    for make in cases {
        let mut pair = [make(), make()];
        pair[1].sim.projection.left_out = None;
        for step in 0..6 {
            let motion = RigidWallVelocity {
                pivot_m: CENTER,
                translation_m_s: if step < 2 { [0.7, 0.1, -0.2] } else { [0.; 3] },
                angular_velocity_rad_s: [0.; 3],
            };
            for tank in &mut pair {
                tank.step(0.2 * H, motion, |_| false).unwrap();
            }
            for axis in Axis::ALL {
                let [a, b] = pair.each_ref().map(|tank| tank.state().velocity(axis));
                let error = a.iter().zip(b).map(|(a, b)| (a - b).abs());
                assert!(error.fold(0., f64::max) < 1e-9, "step {step}, {axis:?}");
            }
            let [a, b] = pair.each_ref().map(|tank| tank.state().liquid_fraction());
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9));
        }
        // The flow still fits the moving body when the first of four steps at
        // rest begins.
        assert_eq!(pair[0].sim.projection.left_out, Some(3));
    }
}
