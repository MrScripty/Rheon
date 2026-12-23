//! Publication and coupling contract for the experimental channel SST closure.
#[path = "../examples/support/cut_cylinder.rs"]
mod cut_cylinder;

use rheon::{
    Axis, CutCellGeometry, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation as Channel, MaterialPair, MaterialProperties, MomentumTransport,
        NoSlipWalls, PressureBackend, VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: usize = 8;
const CELLS: usize = N * N * N;
const MEMORY: usize = 64 << 20;
const NU: f64 = 0.01;
const DT: f64 = 0.002;

fn config(memory_limit: usize) -> Config {
    Config {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 1e-12,
            divergence_limit: 1e-7,
            max_iterations: 2000,
        },
        memory_limit,
    }
}

fn fluid(rho: f64, nu: f64) -> MaterialPair {
    let phase = MaterialProperties::new(rho, rho * nu).unwrap();
    MaterialPair::new(phase, phase)
}

fn model(normal: usize, rho: f64, nu: f64, limit: usize) -> Simulation {
    Simulation::new_with_pressure_backend(
        GridGeometry::new([N as u64; 3], [2. / N as f64; 3], [0.; 3]).unwrap(),
        fluid(rho, nu),
        &[0.; CELLS],
        config(limit),
        Physics {
            periodic_axes: std::array::from_fn(|d| d != normal),
            no_slip_walls: NoSlipWalls(std::array::from_fn(|d| [d == normal; 2])),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )
    .unwrap()
}

// Cyclic rotation from the reference channel (normal Y) to the given normal.
fn directions(normal: usize) -> [usize; 3] {
    [(normal + 2) % 3, normal, (normal + 1) % 3]
}

fn coordinates(i: usize) -> [usize; 3] {
    [i % N, i / N % N, i / (N * N)]
}

fn wave(i: usize) -> f64 {
    (std::f64::consts::TAU * (i as f64 + 0.5) / N as f64).sin()
}

fn fields(normal: usize) -> (Vec<f64>, Vec<f64>) {
    (0..CELLS)
        .map(|i| {
            let p = coordinates(i);
            let [x, y, z] = directions(normal).map(|d| wave(p[d]));
            let f = 0.25 * x + 0.5 * y + 0.125 * z;
            (0.125 + 0.025 * f, 16. + 4. * f)
        })
        .unzip()
}

fn flow(normal: usize, rho: f64) -> Channel {
    let mut c = Channel::new_channel(model(normal, rho, NU, MEMORY)).unwrap();
    let [x, y, z] = directions(normal);
    // Each tangential component is constant along its own axis.
    c.initialize_channel_velocity(|axis, p| {
        if axis == AXES[x] {
            wave(p[y]) * wave(p[z])
        } else if axis == AXES[z] {
            -0.75 * wave(p[y]) * wave(p[x])
        } else {
            0.
        }
    })
    .unwrap();
    c
}

fn active(normal: usize, rho: f64) -> Channel {
    let mut c = flow(normal, rho);
    let (k, omega) = fields(normal);
    c.enable_channel_sst(&k, &omega).unwrap();
    c
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 2e-9 * (1. + b.abs()), "{a} vs {b}");
}

#[test]
fn invalid_data_and_conflicting_closures_leave_the_previous_selection_intact() {
    let mut c = flow(1, 1.);
    let (k, w) = fields(1);
    for bad_len in [CELLS - 1, CELLS + 1] {
        let wrong = vec![1.; bad_len];
        assert!(c.enable_channel_sst(&wrong, &w).is_err());
        assert!(c.enable_channel_sst(&k, &wrong).is_err());
    }
    for bad in [-1., f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 0.] {
        let mut invalid = w.clone();
        invalid[CELLS - 1] = bad;
        assert!(c.enable_channel_sst(&k, &invalid).is_err());
        if bad != 0. {
            assert!(c.enable_channel_sst(&invalid, &w).is_err());
        }
    }
    assert!(c.channel_sst().is_none());
    c.enable_channel_sst(&k, &w).unwrap();
    assert!(c.enable_channel_wale(0.5).is_err());
    assert!(c.enable_channel_sst(&w, &k).is_err());
    assert_eq!(c.channel_sst(), Some((k.as_slice(), w.as_slice())));
    assert!(c.channel_sst_report().is_none());
    assert!(c.channel_eddy_viscosity().is_none());

    let mut wale = flow(1, 1.);
    wale.enable_channel_wale(0.5).unwrap();
    assert!(wale.enable_channel_sst(&k, &w).is_err());
    wale.step_channel(DT, |_| false).unwrap();
    assert!(wale.channel_sst().is_none());
    assert!(wale.channel_sst_report().is_none());
    assert!(wale.channel_eddy_viscosity().unwrap().mean_m2_s > 0.);
}

#[test]
fn sst_requires_a_fresh_viscous_channel() {
    let (k, w) = fields(1);
    let mut late = flow(1, 1.);
    late.step_channel(DT, |_| false).unwrap();
    assert!(late.enable_channel_sst(&k, &w).is_err());
    let mut inviscid = Channel::new_channel(model(1, 1., 0., MEMORY)).unwrap();
    assert!(inviscid.enable_channel_sst(&k, &w).is_err());

    let grid = GridGeometry::new([N as u64; 3], [1. / N as f64; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &cut_cylinder::cylinder().unwrap(), MEMORY)
        .unwrap();
    let sealed = Simulation::new_with_cut_cells(
        grid,
        fluid(1., NU),
        &[0.; CELLS],
        config(MEMORY),
        Physics::default(),
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    let mut sealed = Channel::new(sealed).unwrap();
    assert!(matches!(
        sealed.enable_channel_sst(&k, &w),
        Err(Error::InvalidSettings)
    ));
    assert!(sealed.channel_sst().is_none());
}

#[test]
fn failed_allocation_leaves_the_memory_available_for_wale() {
    let base = model(1, 1., NU, MEMORY).allocated_bytes();
    let limit = base + 2 * CELLS * size_of::<f64>() - 1;
    let mut c = Channel::new_channel(model(1, 1., NU, limit)).unwrap();
    let (k, w) = fields(1);
    assert!(matches!(
        c.enable_channel_sst(&k, &w),
        Err(Error::BufferLimit { .. })
    ));
    assert!(c.channel_sst().is_none());
    c.enable_channel_wale(0.5).unwrap();
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

#[test]
fn accepted_scalar_budgets_close_under_free_and_fixed_bulk_speed() {
    let mut c = active(1, 1.);
    for fixed in [false, true, false] {
        let (k, w) = c.channel_sst().unwrap();
        let before = [mean(k), mean(w)];
        if fixed {
            c.step_channel_at_bulk_speed(DT, Axis::X, 0.3, |_| false)
                .unwrap();
        } else {
            c.step_channel(DT, |_| false).unwrap();
        }
        let (k, w) = c.channel_sst().unwrap();
        assert_eq!((k.len(), w.len()), (CELLS, CELLS));
        assert!(k.iter().all(|&v| v.is_finite() && v >= 0.));
        assert!(w.iter().all(|&v| v.is_finite() && v > 0.));
        let r = c.channel_sst_report().unwrap();
        assert!((0.0..=1.).contains(&r.courant));
        assert!(r.k.wall < 0. && r.omega.wall > 0.);
        assert_eq!(r.k.cross_diffusion, 0.);
        for (s, start, end) in [(r.k, before[0], mean(k)), (r.omega, before[1], mean(w))] {
            assert!(s.production > 0. && s.destruction > 0.);
            let gain = s.production - s.destruction + s.cross_diffusion + s.wall;
            let tolerance = 2e-12 * (1. + start.abs() + end.abs());
            assert!((s.before - start).abs() < tolerance);
            assert!((s.after - end).abs() < tolerance);
            assert!((end - start - gain).abs() < tolerance);
            assert!(s.defect.abs() < tolerance);
        }
    }
}

#[test]
fn zero_energy_and_rest_do_not_generate_momentum_or_turbulent_viscosity() {
    let mut c = Channel::new_channel(model(1, 1., NU, MEMORY)).unwrap();
    c.enable_channel_sst(&[0.; CELLS], &[16.; CELLS]).unwrap();
    c.step_channel(DT, |_| false).unwrap();
    let (k, w) = c.channel_sst().unwrap();
    assert!(k.iter().all(|&x| x == 0.));
    assert!(w.iter().all(|&x| x.is_finite() && x > 0.));
    assert_eq!(c.channel_eddy_viscosity().unwrap().max_m2_s, 0.);
    let report = c.channel_sst_report().unwrap();
    assert_eq!(report.k.production, 0.);
    assert_eq!(report.omega.production, 0.);
    assert!(report.omega.destruction > 0. && report.omega.wall > 0.);
    for axis in AXES {
        assert!(c.state().velocity(axis).iter().all(|&u| u == 0.));
    }
}

fn same_accepted(a: &Channel, b: &Channel) {
    let (x, y) = (a.state(), b.state());
    assert_eq!(x.generation(), y.generation());
    assert_eq!(x.time(), y.time());
    assert_eq!(x.pressure(), y.pressure());
    assert_eq!(x.liquid_fraction(), y.liquid_fraction());
    for axis in AXES {
        assert_eq!(x.velocity(axis), y.velocity(axis));
    }
    assert_eq!(a.channel_sst(), b.channel_sst());
    assert_eq!(a.channel_sst_report(), b.channel_sst_report());
    assert_eq!(a.channel_eddy_viscosity(), b.channel_eddy_viscosity());
    let clock = |c: &Channel| c.last_report().map(|r| (r.generation, r.time, r.dt));
    assert_eq!(clock(a), clock(b));
}

#[test]
fn cancellation_and_stability_retry_preserve_accepted_state_and_reports() {
    let setup = || {
        let mut c = flow(1, 1.);
        // Strong diffusion makes the initial velocity-based step too large.
        c.enable_channel_sst(&[4.; CELLS], &[16.; CELLS]).unwrap();
        c
    };
    let mut c = setup();
    let mut control = setup();
    assert!(matches!(
        c.step_channel(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    same_accepted(&c, &control);
    c.step_channel(DT, |_| false).unwrap();
    control.step_channel(DT, |_| false).unwrap();
    for stop in [Stage::Viscosity, Stage::Projection, Stage::BeforeCommit] {
        assert!(matches!(
            c.step_channel_at_bulk_speed(DT, Axis::X, 0.2, |s| s == stop),
            Err(Error::Cancelled)
        ));
        same_accepted(&c, &control);
    }
    let retried = c.step_channel(1., |_| false).unwrap();
    assert!(retried.attempts > 1 && retried.dt < 1.);
    let direct = control.step_channel(retried.dt, |_| false).unwrap();
    assert_eq!(direct.attempts, 1);
    same_accepted(&c, &control);
}

#[test]
fn eddy_stress_changes_the_flow_and_scales_with_density_at_fixed_nu() {
    let mut plain = flow(1, 1.);
    let mut a = active(1, 1.);
    let mut b = active(1, 4.);
    let molecular = plain.step_channel(DT, |_| false).unwrap().viscosity;
    let x = a.step_channel(DT, |_| false).unwrap().viscosity;
    let y = b.step_channel(DT, |_| false).unwrap().viscosity;
    assert!(x.dissipation > molecular.dissipation);
    assert_ne!(plain.state().velocity(Axis::X), a.state().velocity(Axis::X));
    assert!(x.identity_error <= x.arithmetic_budget && x.work_error <= x.work_budget);
    near(x.spectral_bound, y.spectral_bound);
    near(x.dissipation * 4., y.dissipation);
    let eddy = a.channel_eddy_viscosity().unwrap();
    assert!(eddy.max_m2_s > eddy.mean_m2_s && eddy.mean_m2_s > 0.);
    near(
        eddy.mean_m2_s,
        b.channel_eddy_viscosity().unwrap().mean_m2_s,
    );
    let (ka, wa) = a.channel_sst().unwrap();
    let (kb, wb) = b.channel_sst().unwrap();
    for (&u, &v) in ka.iter().chain(wa).zip(kb.iter().chain(wb)) {
        near(u, v);
    }
    for axis in AXES {
        for (&u, &v) in a
            .state()
            .velocity(axis)
            .iter()
            .zip(b.state().velocity(axis))
        {
            near(u, v);
        }
    }
}

#[test]
fn rotating_the_channel_rotates_both_scalars_and_the_velocity() {
    let mut reference = active(1, 1.);
    reference.step_channel(DT, |_| false).unwrap();
    let grid = reference.state().geometry();
    let (k, w) = reference.channel_sst().unwrap();
    for normal in [0, 2] {
        let mut rotated = active(normal, 1.);
        rotated.step_channel(DT, |_| false).unwrap();
        let (rk, rw) = rotated.channel_sst().unwrap();
        let axes = directions(normal);
        for i in 0..CELLS {
            let p = coordinates(i);
            let q = axes.map(|d| p[d]);
            let j = grid.cell_index(q).unwrap();
            near(rk[i], k[j]);
            near(rw[i], w[j]);
            for (d, axis) in axes.map(|d| AXES[d]).into_iter().enumerate() {
                let a = grid.face_index(axis, p).unwrap();
                let b = grid.face_index(AXES[d], q).unwrap();
                near(
                    rotated.state().velocity(axis)[a],
                    reference.state().velocity(AXES[d])[b],
                );
            }
        }
    }
}
