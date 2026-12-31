//! Waves and streams that enter a tank.
use rheon::voxel_material::{
    CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
    OpenFace, PressureBackend, RegularWave, RigidWallVelocity, Stream, StretchedGrid,
    VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics, WaveSettings,
};
use rheon::{Axis, CollisionMesh, MeshPolicy, PressureSettings};
use std::sync::Arc;

const STILL: RigidWallVelocity = RigidWallVelocity::STATIONARY;
const DEPTH: f64 = 0.4;
const PERIOD: f64 = 0.8;
const INFLOW: Inflow = Inflow {
    liquid_fraction: 0.5,
    temperature_kelvin: 293.15,
};
const OUTLET: Option<OpenFace> = Some(OpenFace::Pressure {
    pressure_pa: 0.,
    inflow: Inflow {
        liquid_fraction: 0.,
        ..INFLOW
    },
});

/// A small body far above the water. The tank needs one.
fn body(center: [f64; 3]) -> CollisionMesh {
    let r = 0.031;
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| center[d] + if i >> d & 1 == 1 { r } else { -r }))
        .collect();
    let faces = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    CollisionMesh::new(vertices, faces.to_vec(), MeshPolicy::TwoSidedSurface).unwrap()
}

/// A flume along X with the inlet at its low end and the surface at z = 0.
fn flume(h: f64, length: f64) -> (StretchedGrid, MovingCutTank) {
    let core = [[0., length], [0., 8. * h], [-DEPTH, 0.4]];
    let domain = [[0., 3. * length], core[1], core[2]];
    let grid = StretchedGrid::new(h, core, domain, 1.15).unwrap();
    let [nx, ny, _] = grid.counts();
    let planes = grid.planes_m(Axis::Z);
    let initial = (0..grid.cell_len())
        .map(|i| f64::from(planes[i / (nx * ny)] < -1e-9))
        .collect::<Vec<_>>();
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 1.,
            inflow: INFLOW,
        }),
        OUTLET,
    ];
    physics.open_boundaries.0[2][1] = OUTLET;
    let material = |density, viscosity| MaterialProperties::new(density, viscosity).unwrap();
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(material(1000., 0.001), material(1.2, 2e-5)),
        &initial,
        VoxelMaterialConfig {
            gravity: [0., 0., -9.81],
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-11,
                divergence_limit: 1e-5,
                max_iterations: 2000,
            },
            memory_limit: 1 << 30,
        },
        physics,
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&body([0.5 * length + 0.003, 4. * h, 0.27])],
            crossed: Default::default(),
        },
    )
    .unwrap();
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)
        .unwrap();
    tank.set_outside_level(Some(0.)).unwrap();
    (grid, tank)
}

fn wave(height: f64, current: f64) -> RegularWave {
    RegularWave::new(WaveSettings {
        height_m: height,
        period_s: PERIOD,
        depth_m: DEPTH,
        level_m: 0.,
        gravity_m_s2: [0., 0., -9.81],
        direction: (Axis::X, true),
        current_m_s: current,
    })
    .unwrap()
}

#[test]
fn waves_enter_with_their_height_and_speed() {
    let wave = wave(0.05, 0.);
    let (grid, mut tank) = flume(0.025, 1.5);
    tank.set_stream(Axis::X, false, Arc::new(wave.clone()))
        .unwrap();
    let [nx, ny, nz] = grid.counts();
    let planes = grid.planes_m(Axis::X);
    // Fit a wave to the water level at some points over one period.
    let gauges = [4, 12, 20, 28];
    let mut sums = [[0.; 3]; 4];
    let start = 4. * PERIOD;
    loop {
        let time = tank.state().time();
        if time >= start + PERIOD {
            break;
        }
        let next = if time < start { start } else { start + PERIOD };
        let dt = tank
            .step_up_to(0.02_f64.min(next - time), |_| STILL, |_| false)
            .unwrap()
            .dt;
        if time >= start {
            let time = tank.state().time();
            for (sum, x) in sums.iter_mut().zip(gauges) {
                let fraction = tank.state().liquid_fraction();
                let column = (0..nz).map(|k| fraction[x + nx * (4 + ny * k)]);
                let level = column.sum::<f64>() * 0.025 - DEPTH;
                let (sin, cos) = (std::f64::consts::TAU * time / PERIOD).sin_cos();
                for (sum, part) in sum.iter_mut().zip([1., 2. * sin, 2. * cos]) {
                    *sum += dt / PERIOD * level * part;
                }
            }
        }
    }
    let k = std::f64::consts::TAU / wave.length_m();
    for (sum, x) in sums.iter().zip(gauges) {
        let height = 2. * sum[1].hypot(sum[2]);
        let phase = sum[1].atan2(sum[2]);
        let expected = k * 0.5 * (planes[x] + planes[x + 1]);
        let late = (phase - expected).sin().atan2((phase - expected).cos());
        println!("{x}: mean {:.4} height {height:.4} late {late:.3}", sum[0]);
        assert!(sum[0].abs() < 0.005);
        assert!((height / 0.05 - 1.).abs() < 0.1);
        assert!(late.abs() < 0.25);
    }
}

/// A stream whose speed grows with the height.
#[derive(Debug)]
struct Shear;

impl Stream for Shear {
    fn level_m(&self, _: f64, _: [f64; 3]) -> f64 {
        0.012
    }

    fn velocity_m_s(&self, _: f64, [_, _, z]: [f64; 3]) -> [f64; 3] {
        [if z < 0.012 { 0.4 + 0.5 * z } else { -0.1 }, 0., 0.]
    }
}

#[test]
fn the_right_volume_of_water_enters() {
    let (_, mut tank) = flume(0.05, 1.);
    tank.set_stream(Axis::X, false, Arc::new(Shear)).unwrap();
    let mut water = 0.;
    let mut gas = 0.;
    for _ in 0..5 {
        let step = tank.step_up_to(0.01, |_| STILL, |_| false).unwrap();
        let exchange = step.transport.open_exchange;
        let inlet = exchange[0][0];
        water += (inlet.volume_in_m3[0] - inlet.volume_out_m3[0]) / step.dt;
        gas += (inlet.volume_in_m3[1] - inlet.volume_out_m3[1]) / step.dt;
    }
    let depth = DEPTH + 0.012;
    let expected = 0.4 * (0.4 * depth + 0.25 * (0.012 * 0.012 - DEPTH * DEPTH));
    println!("{} {expected} {gas}", water / 5.);
    assert!((water / 5. / expected - 1.).abs() < 2e-3);
    assert!(gas < 0.);
}

#[test]
fn unsuitable_streams_are_refused() {
    let wave = Arc::new(wave(0.05, 0.1));
    let (_, mut tank) = flume(0.05, 1.);
    let before = tank.allocated_bytes();
    // No velocity inlet, and the axis of gravity.
    for (axis, high) in [(Axis::X, true), (Axis::Y, false), (Axis::Z, true)] {
        let error = tank.set_stream(axis, high, wave.clone());
        assert_eq!(error, Err(VoxelMaterialError::InvalidSettings));
    }
    assert_eq!(tank.allocated_bytes(), before);
    tank.set_stream(Axis::X, false, wave.clone()).unwrap();
    assert!(tank.allocated_bytes() > before);
    let error = tank.set_stream(Axis::X, false, wave.clone());
    assert_eq!(error, Err(VoxelMaterialError::InvalidSettings));
}
