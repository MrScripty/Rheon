//! A watertight rotating blade at the live scene's physical dimensions.
//! Integrate normal wall velocity on the four vertical sides independently
//! of the solver's clipped triangles and compare it to endpoint MAC flux.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MovingCutTank, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialState,
    },
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[path = "voxel_rotating_paddle/transaction.rs"]
mod transaction;

const H: f64 = 1. / 60.;
const DT: f64 = 1. / 240.;
const LIMIT: usize = 512 << 20;
const WATER: f64 = 0.095;
const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-10,
    absolute_residual: 1e-14,
    divergence_limit: 1e-7,
    max_iterations: 1600,
};
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn angle(step: usize) -> f64 {
    0.5 * FRAC_PI_2 * (1. - (TAU * step as f64 * DT).cos())
}

fn wall(omega: f64) -> RigidWallVelocity {
    RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0., -omega, 0.],
        pivot_m: [0.4, 0., 0.4],
    }
}

fn blade(first: usize) -> CollisionMesh {
    let (s, c) = angle(first).sin_cos();
    let vertices = (0_usize..8)
        .map(|i| {
            let r = [0.04, 0.24][i & 1];
            let y = [0.02, 0.16][(i >> 1) & 1];
            let a = [-0.025, 0.025][(i >> 2) & 1];
            [0.4 + c * r - s * a, y, 0.4 + s * r + c * a]
        })
        .collect();
    let triangles = vec![
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

fn setup(grid: GridGeometry, first: usize, split: bool) -> MovingCutTank {
    let mesh = blade(first);
    let [nx, ny, _] = grid.counts();
    // The blade is a vertical extrusion throughout the cell layer
    // containing the waterline. The same depth fraction applies to the
    // remaining fluid in every partly obstructed column of this layer.
    let fraction: Vec<_> = (0..grid.cell_len())
        .map(|i| (WATER / H - (i / nx % ny) as f64).clamp(0., 1.))
        .collect();
    let config = VoxelMaterialConfig {
        pressure: SETTINGS,
        gravity: [0., -9.81, 0.],
        memory_limit: LIMIT,
    };
    if split {
        return MovingCutTank::new_with_fragmented_prism(
            grid,
            MaterialPair::water_air(),
            &fraction,
            config,
            VoxelMaterialPhysics::default(),
            PressureBackend::Multigrid,
            &mesh,
        )
        .unwrap();
    }
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let sim = VoxelMaterialSimulation::new_with_cut_cells(
        grid,
        MaterialPair::water_air(),
        &fraction,
        config,
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    MovingCutTank::new(sim).unwrap()
}

// Clip an edge in the horizontal plane to a single grid square, then
// integrate the arclength coordinate along that edge. For the long sides
// the normal speed is ±ω r. On the short ends it is ∓ω a.
fn source([x, y, z]: [f64; 3], theta: f64, omega: f64) -> f64 {
    let height = ((y + H).min(0.16) - y.max(0.02)).max(0.);
    if height == 0. {
        return 0.;
    }
    let (s, c) = theta.sin_cos();
    let moment = |base: [f64; 2], tangent: [f64; 2], mut low: f64, mut high: f64| {
        for (d, start) in [x, z].into_iter().enumerate() {
            let a = (start - base[d]) / tangent[d];
            let b = (start + H - base[d]) / tangent[d];
            low = low.max(a.min(b));
            high = high.min(a.max(b));
        }
        0.5 * (high + low) * (high - low).max(0.)
    };
    let side = |a| moment([0.4 - s * a, 0.4 + c * a], [c, s], 0.04, 0.24);
    let end = |r| moment([0.4 + c * r, 0.4 + s * r], [-s, c], -0.025, 0.025);
    omega * height * (side(0.025) - side(-0.025) - end(0.24) + end(0.04))
}

fn endpoint(state: &VoxelMaterialState, theta: f64, omega: f64) -> f64 {
    let cut = state.cut_cell_geometry().unwrap();
    let grid = state.geometry();
    let [nx, ny, _] = grid.counts();
    let (s, c) = theta.sin_cos();
    let mut peak: f64 = 0.;
    let mut displaced = 0.;
    for (i, &v) in cut.fluid_volumes().iter().enumerate() {
        let p = [i % nx, i / nx % ny, i / (nx * ny)];
        let xyz = std::array::from_fn(|d| grid.origin()[d] + p[d] as f64 * H);
        let [x, y, z] = xyz;
        // A convex blade covers a whole voxel exactly when it encloses
        // all eight corners. This check is independent of triangle clipping.
        let inside = y >= 0.02
            && y + H <= 0.16
            && [x, x + H].into_iter().all(|u| {
                [z, z + H].into_iter().all(|w| {
                    let (dx, dz) = (u - 0.4, w - 0.4);
                    (0.04..=0.24).contains(&(c * dx + s * dz)) && (c * dz - s * dx).abs() <= 0.025
                })
            });
        assert_eq!(v == 0., inside, "cell {p:?}");
        let target = source(xyz, theta, omega);
        displaced += target.max(0.);
        let mut measured = 0.;
        for (d, a) in AXES.into_iter().enumerate() {
            let flux = |q| {
                let face = grid.face_index(a, q).unwrap();
                let area = cut.open_areas(a)[face];
                let speed = state.velocity(a)[face];
                assert!(speed.is_finite());
                if area == 0. {
                    assert_eq!(speed, 0.);
                }
                speed * area
            };
            let mut high = p;
            high[d] += 1;
            measured += flux(high) - flux(p);
        }
        peak = peak.max((target - measured).abs());
    }
    assert!(displaced > 1e-6);
    assert!(peak < 1e-12, "peak mismatch {peak:e} m³/s");
    peak
}

fn run(grid: GridGeometry, first: usize, last: usize) {
    let [nx, ny, nz] = grid.counts();
    let water = (nx * nz) as f64 * H * H * WATER - 0.20 * 0.05 * (WATER - 0.02);
    let gas = (nx * ny * nz) as f64 * H.powi(3) - 0.20 * 0.05 * 0.14 - water;
    let mut tank = setup(grid, first, false);
    let initial: f64 = tank
        .state()
        .cut_cell_geometry()
        .unwrap()
        .fluid_volumes()
        .iter()
        .zip(tank.state().liquid_fraction())
        .map(|(v, f)| v * f)
        .sum();
    assert!((initial - water).abs() < 1e-12);
    let reverse = first > last;
    if first != 0 {
        let omega = PI * FRAC_PI_2 * (TAU * first as f64 * DT).sin();
        tank.initialize_velocity(wall(if reverse { -omega } else { omega }), |_, _| 0.)
            .unwrap();
    }
    let mut peak: f64 = 0.;
    let mut births = 0;
    let mut deaths = 0;
    let mut work = 0.;
    for k in 0..first.abs_diff(last) {
        let i = if reverse { first - k } else { first + k };
        let j = if reverse { i - 1 } else { i + 1 };
        // Match the exact angle at each endpoint using the interval mean
        // angular speed. The solver prescribes constant angular velocity.
        let omega = (angle(j) - angle(i)) / DT;
        let r = tank
            .step(DT, wall(omega), |_| false)
            .unwrap_or_else(|e| panic!("{i} to {j}: {e:?}"));
        assert_eq!(r.generation, (k + 1) as u64);
        assert!(r.sweep_projection.actual_divergence_max <= SETTINGS.divergence_limit);
        assert!(r.projection.actual_divergence_max <= SETTINGS.divergence_limit);
        for (phase, target) in [water, gas].into_iter().enumerate() {
            assert!((r.transport.phase_volumes[phase] - target).abs() < 1e-12);
            assert!(r.cumulative_phase_errors_m3[phase] < 1e-12);
        }
        births += r.transport.new_fluid_cells;
        deaths += r.transport.new_dry_cells;
        work += r.sweep_pressure_work_j;
        peak = peak.max(endpoint(tank.state(), angle(j), omega));
        let fractions = tank.state().liquid_fraction();
        assert!(fractions.iter().all(|f| (0.0..=1.).contains(f)));
        let mixed = fractions.iter().filter(|&&f| f > 0.01 && f < 0.99).count();
        assert!(mixed > 0 && mixed < 2 * nx * nz);
    }
    eprintln!(
        "{nx}×{ny}×{nz}, interval {first} to {last}, {births} births, {deaths} deaths, {work:e} J pressure work, peak normal flux mismatch {peak:e} m³/s"
    );
    assert!(births > 0 && deaths > 0 && work.abs() > 1e-4);
}

#[test]
fn a_tip_separates_and_rejoins_wet_regions_on_both_sides_of_the_blade() {
    let grid = GridGeometry::at_cell_density([20, 12, 12], 60, [22. * H, 0., 20. * H]).unwrap();
    for (first, steps) in [(19, [20, 21, 20, 19]), (20, [19, 20, 21, 20])] {
        let mut tank = setup(grid.clone(), first, true);
        let mut i = first;
        let omega = PI * FRAC_PI_2 * (TAU * first as f64 * DT).sin();
        tank.initialize_velocity(wall(omega), |_, _| 0.).unwrap();
        let water = (20. * 12.) * H * H * WATER - 0.20 * 0.05 * (WATER - 0.02);
        for j in steps {
            let mean = (angle(j) - angle(i)) / DT;
            let r = tank
                .step(DT, wall(mean), |_| false)
                .unwrap_or_else(|e| panic!("{i} to {j}: {e:?}"));
            assert!(r.transport.max_fragment_error_m3 < 1e-15);
            assert!((r.transport.phase_volumes[0] - water).abs() < 1e-12);
            assert_eq!(r.transport.split_cells * 2, tank.fragments().count());
            assert!(r.sweep_projection.actual_divergence_max <= SETTINGS.divergence_limit);
            assert!(r.projection.actual_divergence_max <= SETTINGS.divergence_limit);
            let cell = tank.state().cut_cell_geometry().unwrap();
            if j == 20 {
                assert_eq!(r.transport.split_cells, 7);
                for part in tank.fragments() {
                    assert!(part.pressure_pa.unwrap().is_finite());
                    assert!((0.0..=1.).contains(&part.liquid_fraction));
                    let mut volume = 0.;
                    let mut liquid = 0.;
                    for f in tank.fragments().filter(|p| p.cell == part.cell) {
                        volume += f.volume_m3;
                        liquid += f.liquid_fraction * f.volume_m3;
                    }
                    assert!((volume - cell.fluid_volumes()[part.cell]).abs() < 1e-15);
                    assert!(
                        (liquid - volume * tank.state().liquid_fraction()[part.cell]).abs() < 1e-15
                    );
                }
                assert!(
                    tank.fragment_apertures()
                        .any(|a| a.area_m2 > 0. && a.velocity_m_s != 0.)
                );
            }
            endpoint(tank.state(), angle(j), mean);
            i = j;
        }
    }
}

#[test]
fn blade_crosses_grid_planes_in_both_directions() {
    // A smaller tank at the same voxel density and physical blade size.
    let grid = GridGeometry::at_cell_density([18, 12, 8], 60, [0.4, 0., 20. * H]).unwrap();
    run(grid.clone(), 12, 14);
    run(grid, 14, 12);
}

#[test]
#[ignore = "release-mode live tank with a 60/m cut blade"]
fn blade_starts_from_rest_and_moves_both_phases_in_the_live_tank() {
    let grid = GridGeometry::at_cell_density([48, 18, 48], 60, [0.; 3]).unwrap();
    // This interval ends at 5.453°. The following pose creates two
    // disconnected portions of fluid in one voxel.
    run(grid, 0, 19);
}
