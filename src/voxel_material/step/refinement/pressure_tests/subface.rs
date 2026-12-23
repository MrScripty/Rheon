//! Integrate each of the four pressure impulses using only published fields.
use super::*;

mod hydrostatic;
mod moment;

fn coupled(case: Setup, backend: PressureBackend) -> RefinedCutCells {
    let mut flow = scene(case, backend);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    if case == Setup::ViscousPeriodic {
        flow.enable_viscous_coupling().unwrap();
    }
    flow.enable_subface_pressure().unwrap();
    flow
}

// Reconstruct the change over a positive quarter-cell displacement.
// At a physical end the available pressure samples span only one cell.
fn slope(state: &State, cell: [usize; 3], d: usize) -> f64 {
    let n = state.geometry().counts()[d];
    let (mut lo, mut hi) = (cell, cell);
    let span = if state.periodic_axes()[d] {
        lo[d] = (cell[d] + n - 1) % n;
        hi[d] = (cell[d] + 1) % n;
        2
    } else {
        lo[d] = cell[d].saturating_sub(1);
        hi[d] = (cell[d] + 1).min(n - 1);
        hi[d] - lo[d]
    };
    (pressure(state, hi) - pressure(state, lo)) / (4 * span) as f64
}

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual:e} expected {expected:e} within {tolerance:e}"
    );
}

fn advance(flow: &mut RefinedCutCells, dt: f64) -> RefinedStepReport {
    let old = Axis::ALL.map(|axis| flow.fine().velocity(axis).to_vec());
    let r = flow.step(dt, |_| false).unwrap();
    assert_eq!(r.fine.dt, dt);
    assert_eq!(r.pressure_passes, 2);
    let mut peak = 0_f64;
    let (mut square, mut area) = (0., 0.);
    let (mut applied, mut residual, mut trace, mut covariance) = (0., 0., 0., 0.);
    for t in tiles(flow) {
        let d = t.normal;
        let x = slope(flow.coarse(), t.exterior_cell, (d + 1) % 3);
        let y = slope(flow.coarse(), t.exterior_cell, (d + 2) % 3);
        let old_mean = t.fine_faces.iter().map(|&i| old[d][i]).sum::<f64>() / 4.;
        let mass = 0.5 * RHO * flow.fine().geometry().cell_volume();
        let mut momentum = 0.;
        let mut missing = 0.;
        for (k, i) in t.fine_faces.into_iter().enumerate() {
            let outside = [-x - y, x - y, -x + y, x + y][k];
            let inside = t.fine_pressures[k] - t.fine;
            let speed = flow.fine().velocity(Axis::ALL[d])[i] - t.fine_speed;
            let increment = speed - (old[d][i] - old_mean);
            let target = t.sign * dt * (inside - outside) / (0.75 * RHO * t.width);
            let error = target - increment;
            peak = peak.max(error.abs());
            square += error * error * t.area / 4.;
            area += t.area / 4.;
            momentum += mass * increment;
            missing += mass * error;
            applied += mass * increment * speed;
            residual += mass * error * speed;
            trace += t.sign * dt * t.area * (2. * inside + outside) * speed / 12.;
        }
        // Neither the applied nor the unserved deviations change tile momentum.
        close(momentum, 0., 2e-17);
        close(missing, 0., 2e-17);
        close(t.fine_speed, t.u, 1e-10);
        covariance += t.sign * dt * t.area * (t.fine_power_per_area - t.fine * t.fine_speed);
    }
    let sub = r.subface_pressure.as_ref().unwrap();
    close(sub.maximum_m_s, peak, 2e-14);
    close(sub.rms_m_s, (square / area).sqrt(), 2e-14);
    close(sub.applied_work_j, applied, 2e-17);
    close(sub.residual_work_j, residual, 2e-17);
    close(sub.trace_work_j, trace, 2e-17);
    close(
        sub.trace_work_j + sub.applied_work_j + sub.residual_work_j,
        covariance,
        2e-17,
    );
    r
}

#[test]
fn subface_work_includes_periodic_wrap_and_one_sided_exterior_slopes() {
    for case in [Setup::PressureChannel, Setup::ViscousPeriodic] {
        let mut flow = coupled(case, PressureBackend::Multigrid);
        let first = advance(&mut flow, DT);
        audit(&flow, &first, None);
        assert!(first.subface_pressure.unwrap().applied_work_j > 0.);
        advance(&mut flow, DT);
        let changed = advance(&mut flow, DT / 2.);
        assert_eq!(changed.refresh_passes, 2);
    }
}

#[test]
fn subface_pressure_preserves_hydrostatic_head_across_both_tangents() {
    let mut flow = coupled(Setup::Hydrostatic, PressureBackend::Multigrid);
    for dt in [DT, DT / 2.] {
        let r = advance(&mut flow, dt);
        assert!(r.subface_pressure.unwrap().maximum_m_s < 1e-10);
        assert!(r.pressure_residual_max_m_s.unwrap() < 1e-10);
        for state in [flow.coarse(), flow.fine()] {
            for axis in Axis::ALL {
                assert!(state.velocity(axis).iter().all(|u| u.abs() < 1e-10));
            }
        }
    }
}

#[test]
fn subface_pressure_needs_shared_advection_and_passes_and_resets_on_reconfiguration() {
    let mut f = scene(Setup::Rest, PressureBackend::Multigrid);
    assert!(f.enable_subface_pressure().is_err());
    f.enable_two_way_with_independent_advection(2, 2);
    assert!(f.enable_subface_pressure().is_err());
    f.enable_two_way_with_pressure_passes(2, 2, 0);
    assert!(f.enable_subface_pressure().is_err());
    f.enable_two_way_with_pressure_passes(2, 2, 1);
    f.enable_subface_pressure().unwrap();
    f.enable_two_way_with_pressure_passes(2, 2, 2);
    assert!(f.step(DT, |_| false).unwrap().subface_pressure.is_none());
    let mut full = coupled(Setup::Full, PressureBackend::Multigrid);
    let r = full.step(DT, |_| false).unwrap();
    assert_eq!(r.pressure_passes, 0);
    assert!(r.subface_pressure.is_none());
}

fn compare_reports(a: &RefinedCutCells, b: &RefinedCutCells, tolerance: f64) {
    compare(a, b, tolerance);
    let values = |f: &RefinedCutCells| {
        let s = f.last_report().unwrap().subface_pressure.unwrap();
        [
            s.maximum_m_s,
            s.rms_m_s,
            s.applied_work_j,
            s.trace_work_j,
            s.residual_work_j,
        ]
    };
    for (x, y) in values(a).into_iter().zip(values(b)) {
        close(x, y, tolerance);
    }
}

#[test]
fn cancellation_preserves_subface_history_and_variable_step_pressure_impulse() {
    let mut a = coupled(Setup::Periodic, PressureBackend::Multigrid);
    let mut b = coupled(Setup::Periodic, PressureBackend::Multigrid);
    advance(&mut a, DT);
    advance(&mut b, DT);
    assert!(matches!(
        a.step(0.75 * DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    compare_reports(&a, &b, 0.);
    advance(&mut a, DT);
    advance(&mut b, DT);
    compare_reports(&a, &b, 0.);

    // The twin has the same accepted deviations and advective predictor.
    // Omit the pressure corrections for this interval only.
    b.enable_two_way_with_pressure_passes(2, 2, 0);
    let control = b.step(DT / 2., |_| false).unwrap();
    assert!(control.subface_pressure.is_none());
    let changed = advance(&mut a, DT / 2.);
    audit(&a, &changed, Some(&b));
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn subface_pressure_and_work_match_cuda() {
    for case in [Setup::PressureChannel, Setup::ViscousPeriodic] {
        let mut cpu = coupled(case, PressureBackend::Multigrid);
        let mut gpu = coupled(case, PressureBackend::CudaMultigrid);
        for dt in [DT, DT / 2.] {
            advance(&mut cpu, dt);
            advance(&mut gpu, dt);
            compare_reports(&cpu, &gpu, 1e-8);
        }
    }
}

// The narrowest Z spacing is one eighth of X. Repeat the same
// projection from rest to isolate the pressure iteration from advection.
#[test]
#[ignore = "pressure convergence on stretched cells, in release mode"]
fn joint_pressure_converges_on_stretched_cells() {
    for lengths in [[1.; 3], [1., 1., 0.2], [0.125, 1., 1.]] {
        let mut before = None;
        for count in [1, 2, 4, 8, 16] {
            let mut flow = scaled_scene(Setup::Periodic, PressureBackend::Multigrid, lengths);
            flow.enable_two_way_with_pressure_passes(2, 2, count);
            flow.enable_subface_pressure().unwrap();
            let report = flow.step(DT, |_| false).unwrap();
            assert_eq!(report.fine.dt, DT);
            assert!(report.interface_flux_error_m3_s < 1e-15);
            let mean = audit(&flow, &report, None);
            let s = report.subface_pressure.unwrap();
            let variation = s.rms_m_s;
            let work = report.pressure_work_residual_j.unwrap();
            eprintln!(
                "lengths={lengths:?} count={count} mean={mean:.8e} variation={variation:.8e} work={work:.8e} trace={:.8e}",
                s.trace_work_j
            );
            let (m, v) = *before.get_or_insert((mean, variation));
            if count == 16 {
                assert!(mean < 0.25 * m && variation < 0.25 * v, "{lengths:?}");
            }
        }
    }
}

// A mean-only exterior cell cannot exert a differential normal force on
// the four children. Under gravity the fine pressures still vary along
// the interface, even for an exact affine hydrostatic pressure.
#[test]
fn adjoint_deviations_expose_hydrostatic_drift_at_a_refinement_boundary() {
    let mut flow = scene(Setup::Hydrostatic, PressureBackend::Multigrid);
    flow.enable_two_way_with_pressure_passes(2, 2, 8);
    flow.enable_mass_adjoint_subface_pressure().unwrap();
    let result = flow.step(DT, |_| false).unwrap();
    let sub = result.subface_pressure.unwrap();
    assert_eq!(sub.trace_work_j, 0.);
    let mut covariance = 0.;
    let mut peak = 0_f64;
    let mut delivered = 0.;
    for tile in tiles(&flow) {
        for (p, i) in tile.fine_pressures.into_iter().zip(tile.fine_faces) {
            let u = flow.fine().velocity(Axis::ALL[tile.normal])[i];
            peak = peak.max(u.abs());
            let w = u - tile.fine_speed;
            // Initially at rest with a uniform body force. All changes
            // of the velocity differences are pressure impulses.
            delivered += 0.5 * RHO * flow.fine().geometry().cell_volume() * w * w;
            covariance += tile.sign * DT * tile.area * (p - tile.fine) * w / 4.;
        }
    }
    assert!(peak > 1e-6 && delivered > 1e-12);
    close(sub.applied_work_j, delivered, 2e-17);
    close(sub.residual_work_j, covariance - delivered, 2e-17);
    assert!(result.interface_flux_error_m3_s < 1e-15);
    eprintln!("hydrostatic interface peak={peak:.8e} m/s applied={delivered:.8e} J");
}

#[test]
#[ignore = "pressure convergence on stretched cells, in release mode"]
fn adjoint_pressure_converges_on_stretched_cells() {
    for lengths in [[1.; 3], [1., 1., 0.2], [0.125, 1., 1.]] {
        let mut first = None;
        for passes in [1, 2, 4, 8, 16, 32] {
            let mut flow = scaled_scene(Setup::Periodic, PressureBackend::Multigrid, lengths);
            flow.enable_two_way_with_pressure_passes(2, 2, passes);
            flow.enable_mass_adjoint_subface_pressure().unwrap();
            let r = flow.step(DT, |_| false).unwrap();
            assert_eq!(r.fine.dt, DT);
            assert!(r.interface_flux_error_m3_s < 1e-15);
            let mean = r.pressure_residual_rms_m_s.unwrap();
            let sub = r.subface_pressure.unwrap();
            let variation = sub.rms_m_s;
            let work = r.pressure_work_residual_j.unwrap();
            assert_eq!(sub.trace_work_j, 0.);
            eprintln!(
                "lengths={lengths:?} count={passes} mean={mean:.8e} variation={variation:.8e} work={work:.8e} trace={:.8e}",
                sub.trace_work_j
            );
            let (m, v) = *first.get_or_insert((mean, variation));
            if passes == 32 {
                assert!(mean < m && variation < v, "{lengths:?}");
            }
        }
    }
}
