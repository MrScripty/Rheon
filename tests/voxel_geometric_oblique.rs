//! Multidirectional transport of an interface on a periodic cube.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        GeometricTank, MaterialPair, VoxelMaterialConfig as Config,
        VoxelMaterialSimulation as Simulation,
    },
};

fn translate(f: &[f64], speed: [f64; 3]) -> Vec<f64> {
    let grid = GridGeometry::new([4; 3], [0.125; 3], [0.; 3]).unwrap();
    let config = Config {
        pressure: PressureSettings {
            max_iterations: 1600,
            relative_residual: 1e-10,
            absolute_residual: 1e-14,
            divergence_limit: 1e-8,
        },
        gravity: [0.; 3],
        memory_limit: 64 << 20,
    };
    let sim = Simulation::new_with_periodic_axes(
        grid.clone(),
        MaterialPair::water_air(),
        f,
        config,
        [true; 3],
    )
    .unwrap();
    let mut tank = GeometricTank::with_interface_substeps(sim).unwrap();
    let gas: Vec<_> = f.iter().map(|x| 1. - x).collect();
    tank.enable_gas_tag(&gas, [[0.; 2]; 3]).unwrap();
    let dt = 0.125;
    let axes = [Axis::X, Axis::Y, Axis::Z];
    let force = [0, 1, 2].map(|d| vec![speed[d] / dt; grid.face_len(axes[d])]);
    tank.step_forced(dt, force.each_ref().map(Vec::as_slice), |_| false)
        .unwrap();
    let r = tank.step(dt, |_| false).unwrap();
    assert_eq!(r.dt, dt);
    assert!(r.transport.mass_courant <= 0.5);
    let y = tank.state().liquid_fraction();
    assert!((y.iter().sum::<f64>() - f.iter().sum::<f64>()).abs() < 1e-12);
    for (t, x) in tank.tagged_gas_fraction().unwrap().iter().zip(y) {
        assert!((t - (1. - x)).abs() < 1e-14);
    }
    y.to_vec()
}

#[test]
fn a_uniform_tangential_current_does_not_delay_normal_discharge() {
    // The slab is constant in Y and Z. A uniform X displacement of
    // 1/4 cell must drain its trailing mixed layer in one interval.
    let f: Vec<_> = (0..64).map(|i| [0., 0.25, 1., 1.][i % 4]).collect();
    let y = translate(&f, [0.25, 0.125, -0.0625]);
    for row in y.as_chunks::<4>().0 {
        for (x, target) in row.iter().zip([0.25, 0., 1., 1.]) {
            assert!((x - target).abs() < 1e-12, "{row:?}");
        }
    }
}

#[test]
fn almost_equal_plane_slopes_do_not_choose_a_preferred_axis() {
    // The two high faces of a nearly symmetric tetrahedral remnant
    // request more water together than the donor contains.
    for delta in [0., 1e-15, 1e-12] {
        let mut f = vec![0.; 64];
        let i = 1 + 4 + 16;
        f[i] = 0.01;
        f[i + 1] = 0.9 - delta;
        f[i + 4] = 0.9;
        f[i + 16] = 0.9;
        let y = translate(&f, [0.125, 0.125, -0.1875]);
        assert!(
            (y[i + 1] - y[i + 4]).abs() < 1e-11,
            "{delta:e} {} {}",
            y[i + 1],
            y[i + 4]
        );
    }
}

// The field should remain uniform even when the heavy phase leaves an
// almost empty cell. A rounded U*M/M can create transverse pressure noise
// which eventually gives an unrepresentable flow through a face.
fn translating_sphere(n: u64, steps: usize, speed: [f64; 3]) -> f64 {
    use rheon::voxel_material::{PressureBackend, VoxelMaterialPhysics, sphere_fractions};
    let dt = 1. / n as f64;
    let grid = GridGeometry::new([n; 3], [dt; 3], [0.; 3]).unwrap();
    let center = [0.364, 0.5283, 0.492];
    let volume = |p| sphere_fractions(&grid, p, 0.189, 1 << 28).unwrap();
    let water = volume(center);
    let sim = Simulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::water_air(),
        &water,
        Config {
            pressure: PressureSettings {
                max_iterations: 2000,
                relative_residual: 1e-9,
                absolute_residual: 1e-14,
                divergence_limit: 1e-6,
            },
            gravity: [0.; 3],
            memory_limit: 2 << 30,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )
    .unwrap();
    let axes = [Axis::X, Axis::Y, Axis::Z];
    let mut tank = GeometricTank::with_interface_substeps(sim).unwrap();
    let start = [0, 1, 2].map(|d| vec![speed[d] / dt; grid.face_len(axes[d])]);
    tank.step_forced(dt, start.each_ref().map(Vec::as_slice), |_| false)
        .unwrap();
    drop(start);
    let initial = water.iter().sum::<f64>();
    for _ in 0..steps {
        let report = tank.step(dt, |_| false).unwrap();
        assert_eq!(report.dt, dt);
        for (axis, u) in axes.into_iter().zip(speed) {
            assert!(
                tank.state().velocity(axis).iter().all(|&v| v == u),
                "{n}³ {axis:?}"
            );
        }
        assert!((report.transport.phase_volumes[0] / (initial * dt.powi(3)) - 1.).abs() < 1e-11);
    }
    let exact = volume(std::array::from_fn(|d| {
        center[d] + speed[d] * (dt * steps as f64)
    }));
    tank.state()
        .liquid_fraction()
        .iter()
        .zip(exact)
        .map(|(f, q)| (f - q).abs())
        .sum::<f64>()
        / initial
}

#[test]
fn resolved_uniform_velocity_survives_translation_through_density_jumps() {
    // A prescribed impulse records its kinetic work, proportional to v².
    // Keep both the speed and the per-face work representable.
    for v in [0., 1e-140] {
        assert!(translating_sphere(8, 8, [0.25, v, 0.]) < 0.25);
    }
}

#[test]
#[ignore = "32³ to 128³ refinement at fixed physical time, over 1 GiB of RAM"]
fn sharp_sphere_refines_under_translation() {
    for speed in [[0.25, 0., 0.], [0.125, 0.125, -0.0625]] {
        let mut previous = f64::INFINITY;
        for n in [32, 64, 128] {
            let error = translating_sphere(n, (n / 32) as usize, speed);
            eprintln!("{n}³ {speed:?} normalized volume error {error:e}");
            assert!(error < previous);
            previous = error;
        }
        assert!(previous < 0.01);
    }
}
