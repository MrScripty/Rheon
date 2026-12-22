//! Initial acceleration of a spherical gas bubble in otherwise still liquid.
//! Bothe et al. (2025), https://doi.org/10.1098/rspa.2024.0957, Eq. (3.32).
//! Only the first projection is tested. This cannot qualify later deformation.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        GeometricTank, MaterialPair, MaterialProperties, PressureBackend,
        VoxelMaterialConfig as Config, VoxelMaterialPhysics as Physics,
        VoxelMaterialSimulation as Simulation,
    },
};
use std::f64::consts::PI;

const G: f64 = 9.81;
const RADIUS_M: f64 = 0.1;

// The cell lies in the positive octant in grid units. Integrate the
// vertical chord exactly for each midpoint sample of its horizontal area.
fn gas_fraction([x, y, z]: [usize; 3], radius: usize) -> f64 {
    const N: usize = 32;
    let r2 = radius.pow(2);
    if x * x + y * y + z * z >= r2 {
        return 0.;
    }
    if (x + 1).pow(2) + (y + 1).pow(2) + (z + 1).pow(2) <= r2 {
        return 1.;
    }
    let sample = |i: usize| (i as f64 + 0.5) / N as f64;
    let mut sum = 0.;
    for i in 0..N {
        for k in 0..N {
            let height =
                (r2 as f64 - (x as f64 + sample(i)).powi(2) - (z as f64 + sample(k)).powi(2))
                    .max(0.)
                    .sqrt();
            sum += (height - y as f64).clamp(0., 1.);
        }
    }
    sum / (N * N) as f64
}

fn initial_acceleration_error(pair: MaterialPair, radius: usize, widths: usize) -> f64 {
    let n = 2 * radius * widths;
    let h = RADIUS_M / radius as f64;
    let grid = GridGeometry::new([n as u64; 3], [h; 3], [0.; 3]).unwrap();
    let coord = |i: usize| [i % n, i / n % n, i / (n * n)];
    let water: Vec<_> = (0..grid.cell_len())
        .map(|i| {
            let octant = coord(i).map(|j| j.max(n - 1 - j) - n / 2);
            1. - gas_fraction(octant, radius)
        })
        .collect();
    let gas_cells = water.iter().map(|f| 1. - f).sum::<f64>();
    let volume_ratio = gas_cells * grid.cell_volume() / (4. / 3. * PI * RADIUS_M.powi(3));
    assert!(
        (volume_ratio - 1.).abs() < 2e-4,
        "volume ratio {volume_ratio}"
    );
    let config = Config {
        pressure: PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 1e-14,
            divergence_limit: 1e-7,
            max_iterations: 1600,
        },
        gravity: [0., -G, 0.],
        memory_limit: 1 << 30,
    };
    let sim = Simulation::new_with_pressure_backend(
        grid.clone(),
        pair,
        &water,
        config,
        Physics::default(),
        PressureBackend::Multigrid,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let report = tank.step(1e-4, |_| false).unwrap();
    assert!(tank.state().liquid_fraction() == water);
    assert!(report.projection.actual_divergence_max <= config.pressure.divergence_limit);
    // The first transport sees rest. Its centroid stays fixed. Use the
    // projected velocity averaged over gas volume, including mixed cells.
    let v = tank.state().velocity(Axis::Y);
    let mut rise = 0.;
    for (i, &f) in water.iter().enumerate().filter(|(_, f)| **f < 1.) {
        let [x, y, z] = coord(i);
        let vy = |j| v[grid.face_index(Axis::Y, [x, j, z]).unwrap()];
        rise += (1. - f) * 0.5 * (vy(y) + vy(y + 1));
    }
    let a = rise / (report.dt * gas_cells);
    let rho_l = pair.liquid().density();
    let rho_g = pair.gas().density();
    let exact = 2. * G * (rho_l - rho_g) / (rho_l + 2. * rho_g);
    let error = (a / exact - 1.).abs();
    eprintln!(
        "n={n} R/h={radius} L/D={widths} Vratio={volume_ratio} rho={rho_l}/{rho_g} a={a} exact={exact} relative error={error}"
    );
    error
}

#[test]
fn initial_buoyancy_resolves_both_density_ratios_under_refinement() {
    // This second pair has an exact acceleration of g/2. The air-in-water
    // approximation of 2g would be far outside the discretization allowance.
    let inviscid = MaterialPair::new(
        MaterialProperties::new(1000., 0.).unwrap(),
        MaterialProperties::new(500., 0.).unwrap(),
    );
    for pair in [MaterialPair::water_air(), inviscid] {
        let coarse = initial_acceleration_error(pair, 2, 4);
        let fine = initial_acceleration_error(pair, 4, 4);
        assert!(
            coarse < 0.4 && fine < 0.2 && fine < coarse,
            "{coarse} to {fine}"
        );
    }
}

#[test]
#[ignore = "three-dimensional pressure solves up to 96³, run with --release --include-ignored"]
fn water_air_acceleration_approaches_the_unbounded_solution() {
    // Increase sealed box side L at fixed resolution, then halve grid
    // spacing at fixed L. The analytic solution is for an infinite liquid.
    let pair = MaterialPair::water_air();
    let small = initial_acceleration_error(pair, 4, 4);
    let wide = initial_acceleration_error(pair, 4, 6);
    let fine = initial_acceleration_error(pair, 8, 6);
    assert!(wide < small && wide < 0.11, "{small} to {wide}");
    assert!(fine < 0.04 && fine < wide, "{wide} to {fine}");
}
