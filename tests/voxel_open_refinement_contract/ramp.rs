//! Verify physical time, boundary data and integrated fluxes independently
//! of the predictor, including scratch reuse after an abandoned trial.
use super::*;
use rheon::voxel_material::{AdaptiveCutCells, TemporalTolerance};

const DURATION: f64 = 4. * DT;

fn ramped(n: [u64; 3], backend: PressureBackend) -> Simulation {
    let mut sim = setup(n, 1., channel(1.), backend);
    sim.enable_inlet_ramp(DURATION).unwrap();
    sim
}

fn check_speed(s: &State, expected: f64) {
    let Some(OpenFace::VelocityInlet { speed_m_s, .. }) = s.open_boundaries().0[0][0] else {
        panic!("missing velocity inlet");
    };
    assert!((speed_m_s - expected).abs() <= 4. * f64::EPSILON * expected);
    let mut faces = channel(1.);
    faces.0[0][0] = Some(OpenFace::VelocityInlet {
        speed_m_s,
        inflow: reservoir(1.),
    });
    assert_eq!(s.open_boundaries(), faces);
    let [nx, ny, nz] = s.geometry().counts();
    assert!(
        (rate(s, 0)
            - expected * (ny * nz) as f64 * s.geometry().spacing()[1] * s.geometry().spacing()[2])
            .abs()
            < 1e-13
    );
    if !s.refinement_axes().contains(&true) {
        assert!((rate(s, nx) - expected).abs() < 1e-11);
    }
}

#[test]
fn requires_a_fresh_velocity_inlet_and_rejects_changes_atomically() {
    let fresh = || setup([8; 3], 1., channel(1.), PressureBackend::Multigrid);
    let mut closed = setup(
        [8; 3],
        1.,
        OpenBoundaries::default(),
        PressureBackend::Multigrid,
    );
    assert!(matches!(
        closed.enable_inlet_ramp(DURATION),
        Err(Error::InvalidInletRamp)
    ));
    let mut sim = fresh();
    let other = fresh();
    for t in [f64::NAN, f64::INFINITY, -1., 0., f64::from_bits(1)] {
        assert!(matches!(
            sim.enable_inlet_ramp(t),
            Err(Error::InvalidInletRamp)
        ));
        assert_eq!(sim.inlet_ramp_duration_s(), None);
        assert_eq!(sim.state().open_boundaries(), channel(1.));
        same(sim.state(), other.state());
    }
    sim.step(DT, |_| false).unwrap();
    assert!(matches!(
        sim.enable_inlet_ramp(DURATION),
        Err(Error::InvalidInletRamp)
    ));
    let mut sim = ramped([8; 3], PressureBackend::Multigrid);
    assert!(matches!(
        sim.enable_inlet_ramp(DT),
        Err(Error::InvalidInletRamp)
    ));
    assert_eq!(sim.inlet_ramp_duration_s(), Some(DURATION));
    assert_eq!(sim.target_open_boundaries(), channel(1.));
    check_speed(sim.state(), 0.);
}

fn nested(dims: [u64; 3], backend: PressureBackend) -> RefinedCutCells {
    let mut flow = RefinedCutCells::new(ramped(dims, backend), 2, LIMIT).unwrap();
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_subface_pressure().unwrap();
    flow.enable_viscous_coupling().unwrap();
    flow.initialize_balanced_inlet(|_| false).unwrap();
    flow
}

#[test]
fn full_coverage_matches_uniform_through_ramp_and_plateau() {
    let mut flow = nested([8; 3], PressureBackend::Multigrid);
    let mut uniform = ramped([16; 3], PressureBackend::Multigrid);
    for fraction in [5. / 32., 0.5, 27. / 32., 1., 1.] {
        let r = flow.step(DT, |_| false).unwrap();
        let expected = uniform.step(DT, |_| false).unwrap();
        assert_eq!(r.composite_open_exchange, expected.transport.open_exchange);
        same(flow.fine(), uniform.state());
        check_speed(flow.fine(), SPEED * fraction);
        assert_eq!((r.startup_passes, r.refresh_passes), (0, 0));
    }
}

fn grow(backend: PressureBackend) {
    let mut flow = nested([10, 16, 16], backend);
    flow.enable_adaptive_growth(6, 1e-12).unwrap();
    let mut before = 0.;
    let mut total = 0.;
    for (i, fraction) in [5. / 32., 0.5, 27. / 32., 1., 1.].into_iter().enumerate() {
        check_speed(flow.coarse(), before);
        if i < 2 {
            let original = flow.block();
            assert!(matches!(
                flow.step(DT, |stage| stage == Stage::BeforeCommit),
                Err(Error::Cancelled)
            ));
            assert_eq!(flow.block(), original);
            assert!(flow.fine().open_boundaries().is_empty());
            check_speed(flow.coarse(), before);
            if i == 0 {
                assert_eq!(flow.initialize_balanced_inlet(|_| false).unwrap(), 2);
                check_speed(flow.coarse(), 0.);
            }
        }
        let r = flow.step(DT, |_| false).unwrap();
        let [inlet, outlet] = r.composite_open_exchange[0];
        assert!((inlet.volume_in_m3[0] - DT * before).abs() < 1e-15);
        assert!((outlet.volume_out_m3[0] - DT * before).abs() < 1e-14);
        assert!((inlet.momentum_in_kg_m_s[0] - 2. * DT * before * before).abs() < 1e-15);
        total += inlet.volume_in_m3[0];
        before = SPEED * fraction;
        check_speed(flow.coarse(), before);
        if i > 0 {
            assert_eq!(flow.fine().refinement_axes(), [false, i == 1, i == 1]);
            check_speed(flow.fine(), before);
        }
        assert!(r.fine.projection.actual_divergence_max < 1e-8);
    }
    assert!((total - 2.5 * DT * SPEED).abs() < 1e-15);
}

#[test]
fn growth_exposes_the_inlet_mid_ramp_and_cancellation_preserves_the_clock() {
    grow(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_growth_exposes_the_inlet_mid_ramp() {
    grow(PressureBackend::CudaMultigrid);
}

#[test]
fn partial_block_refreshes_pressure_until_its_history_no_longer_contains_acceleration() {
    let mut flow = nested([10; 3], PressureBackend::Multigrid);
    for counts in [(2, 0), (0, 2), (0, 2), (0, 2), (0, 2), (0, 0)] {
        let r = flow.step(DT, |_| false).unwrap();
        assert_eq!((r.startup_passes, r.refresh_passes), counts);
    }
}

#[test]
fn adaptive_trials_sample_each_accepted_half_step_even_after_rejection() {
    let mut uniform = ramped([8; 3], PressureBackend::Multigrid);
    let mut adaptive = AdaptiveCutCells::new(
        ramped([8; 3], PressureBackend::Multigrid),
        TemporalTolerance {
            phase_m3: 1.,
            speed_m_s: 1.,
            force_n: 0.01,
            torque_n_m: 1.,
        },
    )
    .unwrap();
    assert!(matches!(
        adaptive.step(DT, |stage| stage == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    same(adaptive.state(), uniform.state());
    check_speed(adaptive.state(), 0.);
    for i in 0..2 {
        let r = adaptive.step(DT, |_| false).unwrap();
        if i == 0 {
            assert!(r.rejected_intervals > 0);
        }
        for half in r.halves {
            let control = uniform.step(0.5 * r.dt, |_| false).unwrap();
            assert_eq!(
                half.transport.open_exchange,
                control.transport.open_exchange
            );
        }
        same(adaptive.state(), uniform.state());
        assert_eq!(
            adaptive.state().open_boundaries(),
            uniform.state().open_boundaries()
        );
    }
}

fn prescribed(t: f64) -> f64 {
    let s = (t / DURATION).min(1.);
    SPEED * (3. * s.powi(2) - 2. * s.powi(3))
}

fn volume_per_area(t: f64, dt: f64) -> f64 {
    // Independent antiderivative of the cubic, extended linearly past completion.
    let distance = |time: f64| {
        let s = (time / DURATION).min(1.);
        SPEED * (DURATION * (s.powi(3) - 0.5 * s.powi(4)) + (time - DURATION).max(0.))
    };
    distance(t + dt) - distance(t)
}

fn check_integrated(inlet: OpenExchange, t: f64, dt: f64, area: f64) {
    let distance = volume_per_area(t, dt);
    let volume = area * distance;
    // The transport stage uses a single advecting field. Its momentum
    // flux is mass times the interval-average speed.
    let impulse = 2. * volume * (distance / dt);
    assert!(
        (inlet.volume_in_m3[0] - volume).abs() < 1e-11 * volume,
        "{inlet:?} expected {volume:e}"
    );
    assert!(
        (inlet.momentum_in_kg_m_s[0] - impulse).abs() < 1e-11 * impulse,
        "{inlet:?} expected {impulse:e}"
    );
    assert_eq!(inlet.volume_in_m3[1], 0.);
    assert_eq!(inlet.volume_out_m3, [0.; 2]);
    assert_eq!(inlet.momentum_in_kg_m_s[1..], [0.; 2]);
}

fn integrated(n: [u64; 3], backend: PressureBackend) -> Simulation {
    let mut sim = setup(n, 1., channel(1.), backend);
    sim.enable_integrated_inlet_ramp(DURATION).unwrap();
    assert!(sim.uses_integrated_inlet_ramp());
    check_speed(sim.state(), 0.);
    sim
}

fn integrated_growth(
    backend: PressureBackend,
) -> (RefinedCutCells, Vec<rheon::voxel_material::SolidLoad>) {
    let mut flow = RefinedCutCells::new(integrated([10, 8, 16], backend), 2, LIMIT).unwrap();
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_subface_pressure().unwrap();
    flow.enable_viscous_coupling().unwrap();
    flow.enable_subface_viscosity().unwrap();
    assert_eq!(flow.initialize_balanced_inlet(|_| false).unwrap(), 2);
    flow.enable_adaptive_growth(6, 1e-12).unwrap();

    let mut loads = Vec::new();
    let mut total = 0.;
    for (i, dt) in [DT, DT, 2.5 * DT, 0.5 * DT].into_iter().enumerate() {
        let start = flow.coarse().time();
        check_speed(flow.coarse(), prescribed(start));
        if i == 1 {
            // A discarded trial would both expose the physical inlet and
            // pass the end of the ramp. Retry with a different duration.
            let snapshot = |s: &State| {
                (
                    s.generation(),
                    s.time(),
                    s.open_boundaries(),
                    s.pressure().map(<[f64]>::to_vec),
                    s.liquid_fraction().to_vec(),
                    AXES.map(|axis| s.velocity(axis).to_vec()),
                )
            };
            let before = [snapshot(flow.coarse()), snapshot(flow.fine())];
            let block = flow.block();
            let old = flow.last_report().unwrap();
            assert!(matches!(
                flow.step(DURATION, |s| s == Stage::BeforeCommit),
                Err(Error::Cancelled)
            ));
            assert_eq!(before, [snapshot(flow.coarse()), snapshot(flow.fine())]);
            assert_eq!(block, flow.block());
            assert_eq!(
                old.composite_open_exchange,
                flow.last_report().unwrap().composite_open_exchange
            );
        }
        let report = flow.step(dt, |_| false).unwrap();
        let load = report.fine.solid_load.unwrap();
        if i == 0 {
            // The accepted state started at rest. The nonzero mean flow
            // must already reach the solid in the interior child.
            assert!(load.viscosity.force_n[0] > 0.);
            assert!(load.pressure.force_n[0] > 0.);
        }
        loads.push(load);
        let fine = flow.fine();
        assert_eq!(fine.refinement_axes(), [i == 0, false, i < 2]);
        assert_eq!(report.transfer_divergence_s_inv.is_some(), i == 1 || i == 2);
        for level in [report.coarse, report.fine] {
            assert_eq!(level.interval_start, start);
            assert_eq!(level.dt, dt);
            assert!((level.time - start - dt).abs() < 1e-16);
            assert!(level.projection.actual_divergence_max < 1e-8);
        }
        check_speed(flow.coarse(), prescribed(start + dt));
        if i == 0 {
            assert!(fine.open_boundaries().is_empty());
        } else {
            check_speed(fine, prescribed(start + dt));
            // After the first growth the fine block omits one of the
            // sixteen coarse Z rows on each side of the inlet.
            let area = if i == 1 { 14. / 16. } else { 1. };
            check_integrated(report.fine.transport.open_exchange[0][0], start, dt, area);
        }
        check_integrated(report.coarse.transport.open_exchange[0][0], start, dt, 1.);
        let [inlet, outlet] = report.composite_open_exchange[0];
        check_integrated(inlet, start, dt, 1.);
        assert!((outlet.volume_out_m3[0] - inlet.volume_in_m3[0]).abs() < 1e-13);
        total += inlet.volume_in_m3[0];
        if i < 2 {
            assert!(report.interface_flux_error_m3_s < 1e-13);
            let pressure = report.subface_pressure.unwrap();
            assert!(pressure.moment_correction_max_m_s.unwrap().is_finite());
            let viscosity = report.interface_viscosity.unwrap();
            assert!(viscosity.identity_error_j <= viscosity.arithmetic_budget_j);
            assert!(viscosity.work_error_w <= viscosity.work_budget_w);
        } else {
            assert_eq!(
                report.composite_open_exchange,
                report.fine.transport.open_exchange
            );
            assert!(report.interface_viscosity.is_none());
        }
    }
    // The four accepted intervals cover the whole ramp plus one DT.
    assert!((total - SPEED * (DURATION / 2. + DT)).abs() < 1e-14);
    (flow, loads)
}

#[test]
fn integrated_growth_uses_only_the_accepted_interval_on_physical_tiles() {
    integrated_growth(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_integrated_growth_preserves_volume_and_momentum() {
    let (cpu, a) = integrated_growth(PressureBackend::Multigrid);
    let (cuda, b) = integrated_growth(PressureBackend::CudaMultigrid);
    let close = |a: &[f64], b: &[f64]| {
        assert_eq!(a.len(), b.len());
        assert!(a.iter().chain(b).all(|x| x.is_finite()));
        let peak = a
            .iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0., f64::max);
        assert!(peak < 1e-8, "difference {peak:e}");
    };
    for (a, b) in [(cpu.coarse(), cuda.coarse()), (cpu.fine(), cuda.fine())] {
        close(a.pressure().unwrap(), b.pressure().unwrap());
        for axis in AXES {
            close(a.velocity(axis), b.velocity(axis));
        }
    }
    for (x, y) in a.iter().zip(b) {
        close(&x.pressure.force_n, &y.pressure.force_n);
        close(&x.viscosity.force_n, &y.viscosity.force_n);
    }
}

#[test]
fn integrated_full_coverage_retries_with_the_new_mean_and_matches_uniform() {
    let backend = PressureBackend::Multigrid;
    let mut flow = RefinedCutCells::new(integrated([8; 3], backend), 2, LIMIT).unwrap();
    let mut uniform = integrated([16; 3], backend);
    let report = flow.step(0.5, |_| false).unwrap();
    assert!(report.fine.attempts > 1);
    let dt = report.fine.dt;
    let accepted = uniform.step(dt, |_| false).unwrap();
    assert_eq!(accepted.dt, dt);
    check_integrated(report.composite_open_exchange[0][0], 0., dt, 1.);
    assert_eq!(
        report.composite_open_exchange,
        accepted.transport.open_exchange
    );
    same(flow.fine(), uniform.state());
    check_speed(flow.fine(), prescribed(dt));
}

#[test]
fn integrated_step_doubling_resamples_each_half_after_rejection() {
    let fresh = || integrated([8; 3], PressureBackend::Multigrid);
    let mut uniform = fresh();
    let mut adaptive = AdaptiveCutCells::new(
        fresh(),
        TemporalTolerance {
            phase_m3: 1.,
            speed_m_s: 1.,
            force_n: 0.01,
            torque_n_m: 1.,
        },
    )
    .unwrap();
    for i in 0..2 {
        let r = adaptive.step(DT, |_| false).unwrap();
        if i == 0 {
            assert!(r.rejected_intervals > 0);
            assert!(r.dt < DT);
        }
        let mut total = 0.;
        let start = uniform.state().time();
        for half in r.halves {
            assert_eq!(half.dt, 0.5 * r.dt);
            assert_eq!(half.interval_start, uniform.state().time());
            let expected = uniform.step(half.dt, |_| false).unwrap();
            let inlet = half.transport.open_exchange[0][0];
            check_integrated(inlet, half.interval_start, half.dt, 1.);
            total += inlet.volume_in_m3[0];
            assert_eq!(
                half.transport.open_exchange,
                expected.transport.open_exchange
            );
        }
        assert!((total - volume_per_area(start, r.dt)).abs() < 1e-15);
        same(adaptive.state(), uniform.state());
        check_speed(adaptive.state(), prescribed(adaptive.state().time()));
    }
}
