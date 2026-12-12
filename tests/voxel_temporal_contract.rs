//! Whole-interval time comparison, conservation, rejection and replay.
#[path = "../examples/support/cut_cylinder.rs"]
mod cut_cylinder;
use rheon::{
    Axis, CutCellGeometry, GridGeometry, PressureSettings,
    voxel_material::{
        AdaptiveCutCells, MaterialPair, PressureBackend, TemporalTolerance, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage, VoxelMaterialState as State,
    },
};

const LIMIT: usize = 64 << 20;
const CPU: PressureBackend = PressureBackend::Multigrid;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const RELAXED: TemporalTolerance = TemporalTolerance {
    phase_m3: 1.,
    speed_m_s: 1.,
    force_n: 1e3,
    torque_n_m: 1e3,
};

fn geometry() -> CutCellGeometry {
    let grid = GridGeometry::new([16; 3], [1. / 16.; 3], [0.; 3]).unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &cut_cylinder::cylinder().unwrap(), LIMIT).unwrap()
}
fn configuration(limit: usize) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        memory_limit: limit,
        gravity: [0., 0., -9.81],
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
    }
}

fn model(cut: &CutCellGeometry, backend: PressureBackend, limit: usize) -> Simulation {
    let g = cut.geometry();
    let fraction: Vec<_> = (0..g.cell_len()).map(|i| f64::from(i % 16 < 8)).collect();
    let mut sim = Simulation::new_with_subcycled_cut_cells(
        g.clone(),
        MaterialPair::water_air(),
        &fraction,
        configuration(limit),
        VoxelMaterialPhysics::default(),
        backend,
        cut,
    )
    .unwrap();
    if backend.is_cuda() {
        sim.enable_cuda_bulk(LIMIT).unwrap();
    }
    sim
}
fn exact(a: &State, b: &State) {
    assert_eq!(a.generation(), b.generation());
    assert_eq!(a.time(), b.time());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.liquid_fraction(), b.liquid_fraction());
    for axis in AXES {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
}
fn phase_error(a: &State, b: &State) -> f64 {
    let v = a.cut_cell_geometry().unwrap().fluid_volumes();
    v.iter()
        .zip(a.liquid_fraction())
        .zip(b.liquid_fraction())
        .map(|((&v, &a), &b)| v * (a - b).abs())
        .sum()
}

fn compare_pair(backend: PressureBackend) {
    let cut = geometry();
    let mut coarse = model(&cut, backend, LIMIT);
    let mut fine = model(&cut, backend, LIMIT);
    let mut control = AdaptiveCutCells::new(model(&cut, backend, LIMIT), RELAXED).unwrap();
    let h = 0.006;
    let a = fine.step(h, |_| false).unwrap();
    let b = fine.step(h, |_| false).unwrap();
    let c = coarse.step(2. * h, |_| false).unwrap();
    assert_eq!(c.dt, 2. * h);
    let r = control.step(2. * h, |_| false).unwrap();
    assert_eq!(r.trials, 3);
    assert_eq!(r.rejected_intervals, 0);
    assert_eq!(r.halves[0].time, a.time);
    assert_eq!(r.halves[1].time, b.time);
    exact(control.state(), fine.state());
    assert!((r.difference.phase_m3 - phase_error(fine.state(), coarse.state())).abs() < 1e-15);
    let max = AXES
        .into_iter()
        .flat_map(|axis| {
            fine.state()
                .velocity(axis)
                .iter()
                .zip(coarse.state().velocity(axis))
        })
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    assert_eq!(max, r.difference.speed_m_s);
    let f = b.solid_load.unwrap().pressure.force_n;
    let g = c.solid_load.unwrap().pressure.force_n;
    assert!(
        ((f[0] - g[0]).hypot(f[1] - g[1]).hypot(f[2] - g[2]) - r.difference.force_n).abs() < 1e-14
    );
    for d in 0..3 {
        assert!((r.estimated_pressure_load.force_n[d] - (2. * f[d] - g[d])).abs() < 1e-12);
    }
    assert!(r.difference.maximum_ratio <= 1.);
    assert!(r.suggested_dt > r.dt);
}

#[test]
fn published_solution_is_two_conservative_steps_and_all_trials_have_one_start() {
    compare_pair(CPU);
}
#[test]
#[ignore = "requires CUDA and a supported NVIDIA GPU"]
fn device_doubling_matches_independent_device_steps() {
    compare_pair(PressureBackend::CudaMultigrid);
}

#[test]
fn insufficient_capacity_invalid_tolerances_and_unattainable_target_preserve_state() {
    let cut = geometry();
    let required = Simulation::minimum_payload_with_subcycled_cut_cells(&cut, CPU).unwrap()
        + AdaptiveCutCells::additional_payload(cut.geometry()).unwrap();
    assert!(
        matches!(AdaptiveCutCells::new(model(&cut,CPU,required-1),RELAXED),
        Err(Error::BufferLimit{required:n,..}) if n==required)
    );
    for bad in [0., f64::NAN, f64::INFINITY, -1.] {
        assert!(matches!(
            AdaptiveCutCells::new(
                model(&cut, CPU, required),
                TemporalTolerance {
                    force_n: bad,
                    ..RELAXED
                }
            ),
            Err(Error::InvalidTemporalTolerance)
        ));
    }
    let baseline = model(&cut, CPU, required);
    let mut sim = AdaptiveCutCells::new(
        model(&cut, CPU, required),
        TemporalTolerance {
            speed_m_s: 1e-24,
            ..RELAXED
        },
    )
    .unwrap();
    assert_eq!(sim.allocated_bytes(), required);
    let result = sim.step(0.012, |_| false);
    assert!(
        matches!(result, Err(Error::TemporalToleranceExceeded { .. })),
        "{result:?}"
    );
    exact(sim.state(), baseline.state());
    assert!(sim.last_report().is_none());
}

#[test]
fn tighter_force_gate_causes_retry_and_cancel_at_each_trial_replays_identically() {
    let cut = geometry();
    let build = || {
        AdaptiveCutCells::new(
            model(&cut, CPU, LIMIT),
            TemporalTolerance {
                force_n: 0.6,
                ..RELAXED
            },
        )
        .unwrap()
    };
    let mut sim = build();
    let mut clean = build();
    let initial = sim.step(0.012, |_| false).unwrap();
    clean.step(0.012, |_| false).unwrap();
    assert!(initial.dt < 0.012 && initial.rejected_intervals > 0 && initial.trials >= 6);
    assert!(initial.difference.force_n <= 0.6);
    for stop in 1..=4 {
        let mut seen = 0;
        let result = sim.step(0.012, |stage| {
            if stage == Stage::BeforeTransport {
                seen += 1;
            }
            (stop <= 3 && seen == stop && stage == Stage::Gravity)
                || (stop == 4 && stage == Stage::BeforeCommit)
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        exact(sim.state(), clean.state());
        assert_eq!(
            sim.last_report().unwrap().suggested_dt,
            initial.suggested_dt
        );
    }
    let r = sim.step(0.012, |_| false).unwrap();
    clean.step(0.012, |_| false).unwrap();
    exact(sim.state(), clean.state());
    assert!(r.dt <= initial.suggested_dt);
    assert!(r.difference.maximum_ratio <= 1.);
    assert_eq!(sim.state().generation(), 4);
    for (a, b) in initial.halves[0]
        .phase_masses
        .into_iter()
        .zip(r.halves[1].phase_masses)
    {
        assert!((a - b).abs() < 1e-11);
    }
}

#[test]
fn controlled_state_and_load_approach_a_small_step_reference() {
    let cut = geometry();
    let mut reference = model(&cut, CPU, LIMIT);
    let mut coarse = model(&cut, CPU, LIMIT);
    for _ in 0..24 {
        reference.step(0.0005, |_| false).unwrap();
    }
    coarse.step(0.012, |_| false).unwrap();
    let mut adaptive = AdaptiveCutCells::new(
        model(&cut, CPU, LIMIT),
        TemporalTolerance {
            force_n: 0.3,
            ..RELAXED
        },
    )
    .unwrap();
    for _ in 0..40 {
        let remaining = 0.012 - adaptive.state().time();
        if remaining < 1e-15 {
            break;
        }
        let r = adaptive.step(remaining, |_| false).unwrap();
        assert!(r.difference.maximum_ratio <= 1.);
    }
    assert!((adaptive.state().time() - reference.state().time()).abs() < 1e-15);
    let load = |r: rheon::voxel_material::VoxelMaterialStepReport| {
        r.solid_load.unwrap().pressure.force_n[0]
    };
    let target = load(reference.last_report().unwrap());
    let controlled = load(adaptive.last_report().unwrap().halves[1]);
    assert!(
        (controlled - target).abs() < 0.25 * (load(coarse.last_report().unwrap()) - target).abs()
    );
    assert!(
        phase_error(adaptive.state(), reference.state())
            < 0.25 * phase_error(coarse.state(), reference.state())
    );
}

#[test]
fn incremental_second_half_starts_with_the_midpoint_pressure() {
    let cut = geometry();
    let make = || {
        let g = cut.geometry();
        let fractions = (0..g.cell_len())
            .map(|i| f64::from(i % 16 < 8))
            .collect::<Vec<_>>();
        Simulation::new_with_cut_cells(
            g.clone(),
            MaterialPair::water_air(),
            &fractions,
            configuration(LIMIT),
            VoxelMaterialPhysics {
                momentum_transport: rheon::voxel_material::MomentumTransport::Incremental,
                ..Default::default()
            },
            CPU,
            &cut,
        )
        .unwrap()
    };
    let mut reference = make();
    let mut adaptive = AdaptiveCutCells::new(make(), RELAXED).unwrap();
    for _ in 0..2 {
        let report = adaptive.step(0.002, |_| false).unwrap();
        for half in report.halves {
            let expected = reference.step(half.dt, |_| false).unwrap();
            assert_eq!(half.solid_load, expected.solid_load);
        }
        exact(adaptive.state(), reference.state());
    }
}
