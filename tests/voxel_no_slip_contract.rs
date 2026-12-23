use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, NoSlipWalls, OpenBoundaries, OpenFace,
        VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use std::f64::consts::PI;

const NU: f64 = 0.25;
const ACCELERATION: f64 = 2.0;
const WALLS: NoSlipWalls = NoSlipWalls([[false; 2], [true; 2], [false; 2]]);

fn settings() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity: [ACCELERATION, 0.0, 0.0],
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-13,
            divergence_limit: 1e-9,
            max_iterations: 1000,
        },
        memory_limit: 8 << 20,
    }
}

fn starting_channel_speed(y: f64, t: f64) -> f64 {
    // The odd sine expansion of the steady parabola evolves by heat
    // diffusion to cancel the initial velocity at t=0.
    let decay: f64 = (1..100)
        .step_by(2)
        .map(|mode| {
            let wave = mode as f64 * PI;
            (wave * y).sin() * (-NU * wave * wave * t).exp() / wave.powi(3)
        })
        .sum();
    ACCELERATION / NU * (0.5 * y * (1.0 - y) - 4.0 * decay)
}

fn starting_wall_force(t: f64) -> f64 {
    let slope_decay: f64 = (1..100)
        .step_by(2)
        .map(|mode| {
            let wave = mode as f64 * PI;
            (-NU * wave * wave * t).exp() / wave.powi(2)
        })
        .sum();
    // Area times dynamic viscosity times the gradient at y=0, with rho=1.
    4.0 * ACCELERATION * (0.5 - 4.0 * slope_decay)
}

#[test]
fn pressure_projected_channel_from_rest_converges_to_the_no_slip_startup_profile() {
    let material = MaterialProperties::new(1.0, NU).unwrap();
    let errors = [6, 12, 24].map(|layers| {
        let h = 1.0 / layers as f64;
        let grid = GridGeometry::new([4, layers, 4], [0.5, h, 0.5], [0.0; 3]).unwrap();
        let mut flow = VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            MaterialPair::new(material, material),
            &vec![1.0; grid.cell_len()],
            settings(),
            VoxelMaterialPhysics {
                periodic_axes: [true, false, true],
                no_slip_walls: WALLS,
                ..Default::default()
            },
        )
        .unwrap();
        let total = 0.16;
        let steps = 20 * (layers / 6).pow(2);
        let dt = total / steps as f64;
        let mut previous_momentum = 0.0;
        let mut wall_force = [0.0; 2];
        for _ in 0..steps {
            let report = flow.step(dt, |_| false).unwrap();
            assert_eq!(report.dt, dt);
            assert!(report.projection.actual_divergence_max < 1e-9);
            let field = flow.state().velocity(Axis::X);
            let momentum: f64 = (0..layers as usize)
                .map(|j| field[grid.face_index(Axis::X, [0, j, 0]).unwrap()] * 4.0 * h)
                .sum();
            wall_force = report.viscosity.domain_wall_force_n[1].map(|force| force[0]);
            let load = wall_force[0] + wall_force[1];
            let expected_change = dt * (4.0 * ACCELERATION - load);
            assert!((momentum - previous_momentum - expected_change).abs() < 1e-12);
            previous_momentum = momentum;
        }
        assert!(wall_force[0] > 0.0);
        assert!((wall_force[0] - wall_force[1]).abs() < 1e-12);
        let field = flow.state().velocity(Axis::X);
        let error = (0..layers as usize)
            .map(|j| {
                let y = (j as f64 + 0.5) * h;
                let u = field[grid.face_index(Axis::X, [0, j, 0]).unwrap()];
                (u - starting_channel_speed(y, flow.state().time())).abs()
            })
            .fold(0.0_f64, f64::max);
        let force_error = (wall_force[0] - starting_wall_force(flow.state().time() - dt)).abs();
        eprintln!("{layers} layers, t={total} s, maximum speed error {error:e} m/s, wall force error {force_error:e} N");
        (error, force_error)
    });
    for [coarse, fine] in [[errors[0], errors[1]], [errors[1], errors[2]]] {
        assert!(fine.0 < 0.4 * coarse.0 && fine.1 < 0.4 * coarse.1);
    }
    assert!(errors[2].0 < 0.002 && errors[2].1 < 0.005);
}

#[test]
fn no_slip_rejects_open_and_periodic_faces_at_construction() {
    let grid = GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap();
    let create = |periodic_axes, open_boundaries| {
        VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            MaterialPair::water_air(),
            &vec![1.0; grid.cell_len()],
            settings(),
            VoxelMaterialPhysics {
                periodic_axes,
                open_boundaries,
                no_slip_walls: WALLS,
                ..Default::default()
            },
        )
    };
    assert!(matches!(
        create([false, true, false], OpenBoundaries::default()),
        Err(VoxelMaterialError::InvalidNoSlipWall {
            axis: Axis::Y,
            high: false
        })
    ));
    let mut faces = OpenBoundaries::default();
    faces.0[1][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.0,
        inflow: Inflow {
            liquid_fraction: 0.3,
            temperature_kelvin: 300.0,
        },
    });
    assert!(matches!(
        create([false; 3], faces),
        Err(VoxelMaterialError::InvalidNoSlipWall {
            axis: Axis::Y,
            high: true
        })
    ));
}
