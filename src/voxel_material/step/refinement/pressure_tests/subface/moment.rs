//! Measure the transpose from accepted face fluxes and coarse pressure jumps.
use super::*;
use std::collections::BTreeMap;

fn configure(flow: &mut RefinedCutCells, passes: u8) {
    flow.enable_two_way_with_pressure_passes(2, 2, passes);
    flow.enable_moment_subface_pressure().unwrap();
}

// In m^4/s. A tile's signed first moment goes equally to each
// available transverse link. At a physical end there is just one.
#[derive(Default)]
struct Link {
    current: f64,
    change: f64,
}

#[derive(Default)]
struct Audit {
    links: BTreeMap<(usize, [usize; 3]), Link>,
    area: f64,
    square: f64,
    peak: f64,
    applied: f64,
    residual: f64,
    trace: f64,
    covariance: f64,
}

impl Audit {
    fn tile(&mut self, flow: &RefinedCutCells, t: Tile, old: &[Vec<f64>; 3], dt: f64) {
        let outer = flow.coarse();
        let fine = flow.fine();
        let grid = fine.geometry();
        let axis = Axis::ALL[t.normal];
        let [nx, ny, _] = grid.face_counts(axis);
        let center = outer.geometry().cell_position(t.exterior_cell).unwrap();
        let old_mean = t.fine_faces.iter().map(|&i| old[t.normal][i]).sum::<f64>() / 4.;
        let mass = RHO * grid.cell_volume() / 2.;
        let mut net = 0.;
        for (i, p) in t.fine_faces.into_iter().zip(t.fine_pressures) {
            let q = [i % nx, i / nx % ny, i / (nx * ny)];
            let position = grid.face_position(axis, q).unwrap();
            let w = fine.velocity(axis)[i] - t.fine_speed;
            let change = w - (old[t.normal][i] - old_mean);
            let area = fine.cut_cell_geometry().unwrap().open_areas(axis)[i];
            let mut exterior = 0.;
            for d in 0..3 {
                if d == t.normal {
                    continue;
                }
                let offset = position[d] - center[d];
                exterior +=
                    offset * slope(outer, t.exterior_cell, d) * 4. / outer.geometry().spacing()[d];
                let n = outer.geometry().counts()[d];
                let j = t.exterior_cell[d];
                let periodic = outer.periodic_axes()[d];
                let available = |&x: &usize| periodic || (0 < x && x < n);
                let count = [j, j + 1].into_iter().filter(available).count();
                let share = t.sign * area * offset / count as f64;
                for index in [j, j + 1].into_iter().filter(available) {
                    let mut face = t.exterior_cell;
                    face[d] = index % n;
                    let link = self.links.entry((d, face)).or_default();
                    link.current += share * w;
                    link.change += share * change;
                }
            }
            let impulse = dt * t.sign * area * (p - t.fine - exterior);
            let missing = impulse - mass * change;
            net += missing;
            self.applied += mass * change * w;
            self.residual += missing * w;
            self.trace += dt * t.sign * area * exterior * w;
            self.peak = self.peak.max((missing / mass).abs());
            self.square += area * (missing / mass).powi(2);
            self.area += area;
        }
        close(net, 0., 2e-17);
        self.covariance += dt * t.sign * t.area * (t.fine_power_per_area - t.fine * t.fine_speed);
    }

    // Undo the pressure gradient on exterior coarse faces. From rest the
    // predictor is dt*g. Later a twin without pressure passes supplies
    // the identical transport and viscosity history at each link.
    fn check_links(&self, outer: &State, control: Option<&State>, r: &RefinedStepReport) -> f64 {
        let grid = outer.geometry();
        let dt = r.fine.dt;
        let volume = grid.cell_volume();
        let mut peak = 0_f64;
        let mut impulse = [0.; 3];
        let mut returned = 0.;
        let mut staggered = 0.;
        let mut seam_peak = 0_f64;
        for (&(d, face), link) in &self.links {
            let axis = Axis::ALL[d];
            let n = grid.counts()[d];
            let mut lo = face;
            lo[d] = (face[d] + n - 1) % n;
            let i = grid.face_index(axis, face).unwrap();
            let gradient = |s: &State| (pressure(s, face) - pressure(s, lo)) / grid.spacing()[d];
            let predictor = |s: &State| s.velocity(axis)[i] + dt * gradient(s) / RHO;
            let start = control.map_or(dt * G[d], predictor);
            let actual = predictor(outer) - start;
            let expected = link.change / volume;
            assert!(
                (actual - expected).abs() < 2e-14,
                "axis={axis:?} face={face:?} actual={actual:.16e} expected={expected:.16e}"
            );
            if face[d] == 0 {
                assert!(outer.periodic_axes()[d]);
                let mut other = face;
                other[d] = n;
                let j = grid.face_index(axis, other).unwrap();
                assert_eq!(outer.velocity(axis)[i], outer.velocity(axis)[j]);
                seam_peak = seam_peak.max(actual.abs());
            }
            peak = peak.max(actual.abs());
            impulse[d] += RHO * volume * actual;
            staggered += RHO * volume * actual * outer.velocity(axis)[i];
            // Use the entire final flux moment for pressure work, even
            // when part of that moment predates the current step.
            returned += dt * gradient(outer) * link.current;
        }
        let transfer = r.subface_pressure.unwrap().moment_transfer.unwrap();
        if outer.periodic_axes() == [true; 3] {
            // The viscous periodic fixture spans X and exercises an
            // actual wrapped transverse link in both directions.
            assert!(seam_peak > 1e-14);
        }
        close(transfer.returned_work_j, returned, 2e-17);
        close(transfer.staggered_work_j, staggered, 2e-17);
        close(
            transfer.paired_residual_j,
            r.pressure_work_residual_j.unwrap() + staggered - returned,
            2e-17,
        );
        close(transfer.change_max_m_s, peak, 2e-14);
        for (reported, measured) in transfer.impulse_ns.into_iter().zip(impulse) {
            close(reported, measured, 2e-15);
        }
        eprintln!(
            "moment dt={dt:.12e} passes={} mean={:.12e} deviations={:.12e} transfer={peak:.12e} seam={seam_peak:.12e} m/s impulse=[{:.12e},{:.12e},{:.12e}] Ns returned={returned:.12e} staggered={staggered:.12e} paired={:.12e} applied={:.12e} fine_residual={:.12e} residual={:.12e} J",
            r.pressure_passes,
            r.pressure_residual_rms_m_s.unwrap(),
            r.subface_pressure.unwrap().rms_m_s,
            impulse[0],
            impulse[1],
            impulse[2],
            transfer.paired_residual_j,
            self.applied,
            self.residual,
            r.pressure_work_residual_j.unwrap(),
        );
        returned
    }
}

fn checked_step(
    flow: &mut RefinedCutCells,
    dt: f64,
    control: Option<&RefinedCutCells>,
) -> RefinedStepReport {
    let old = Axis::ALL.map(|axis| flow.fine().velocity(axis).to_vec());
    let r = flow.step(dt, |_| false).unwrap();
    assert_eq!(r.fine.dt, dt);
    assert!(r.interface_flux_error_m3_s < 1e-15);
    assert_eq!(control.is_some(), r.fine.generation > 1);
    let mut measured = Audit::default();
    for t in tiles(flow) {
        // The child sees the closed volume rate. The stored parent
        // velocity precedes the conservative transport correction.
        let closure = r.parent_flux_correction_m3_s + r.interface_flux_error_m3_s;
        assert!(t.area * (t.fine_speed - t.u).abs() <= closure + 1e-18);
        measured.tile(flow, t, &old, dt);
    }
    let s = r.subface_pressure.unwrap();
    close(s.maximum_m_s, measured.peak, 2e-14);
    close(s.rms_m_s, (measured.square / measured.area).sqrt(), 2e-14);
    close(s.applied_work_j, measured.applied, 2e-17);
    close(s.residual_work_j, measured.residual, 2e-17);
    close(s.trace_work_j, measured.trace, 2e-17);
    close(
        s.applied_work_j + s.residual_work_j + s.trace_work_j,
        measured.covariance,
        2e-17,
    );
    let returned = measured.check_links(flow.coarse(), control.map(|f| f.coarse()), &r);
    close(returned, measured.trace, 2e-17);
    if flow.coarse().periodic_axes().contains(&true) {
        // The existing independent mean audit integrates the pressure
        // work before any return to tangential links. Restore only the
        // amount measured from those links for this comparison.
        let mut before = r;
        before.pressure_work_residual_j =
            Some(s.moment_transfer.unwrap().paired_residual_j + returned);
        audit(flow, &before, control);
    }
    r
}

#[test]
fn channel_returns_exterior_pressure_work_including_one_sided_links() {
    let mut flow = scene(Setup::PressureChannel, PressureBackend::Multigrid);
    configure(&mut flow, 2);
    let report = checked_step(&mut flow, DT, None);
    let s = report.subface_pressure.unwrap();
    assert!(s.trace_work_j.abs() > 1e-16);
    assert!(s.moment_transfer.unwrap().change_max_m_s > 1e-10);
    assert!(s.residual_work_j.abs() > 1e-17);
}

#[test]
fn cancellation_and_incremental_refresh_preserve_the_periodic_transfer() {
    let mut flow = scene(Setup::ViscousPeriodic, PressureBackend::Multigrid);
    let mut twin = scene(Setup::ViscousPeriodic, PressureBackend::Multigrid);
    for run in [&mut flow, &mut twin] {
        configure(run, 2);
    }
    let first = checked_step(&mut flow, DT, None);
    twin.step(DT, |_| false).unwrap();
    assert!(matches!(
        flow.step(0.75 * DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    compare_reports(&flow, &twin, 0.);
    let transfer = first.subface_pressure.unwrap().moment_transfer.unwrap();
    let saved = flow
        .last_report()
        .unwrap()
        .subface_pressure
        .unwrap()
        .moment_transfer
        .unwrap();
    assert_eq!(saved.returned_work_j, transfer.returned_work_j);
    assert_eq!(saved.change_max_m_s, transfer.change_max_m_s);
    assert_eq!(saved.impulse_ns, transfer.impulse_ns);
    for run in [&mut flow, &mut twin] {
        run.step(DT, |_| false).unwrap();
    }
    compare_reports(&flow, &twin, 0.);
    twin.enable_two_way_with_pressure_passes(2, 2, 0);
    let control = twin.step(DT / 2., |_| false).unwrap();
    assert_eq!(control.fine.dt, DT / 2.);
    let changed = checked_step(&mut flow, DT / 2., Some(&twin));
    assert_eq!(changed.refresh_passes, 2);
}

#[test]
fn sealed_oblique_head_balances_without_tangential_motion() {
    let mut flow = scene(Setup::Hydrostatic, PressureBackend::Multigrid);
    configure(&mut flow, 2);
    let first = checked_step(&mut flow, DT, None);
    for step in 1..=2 {
        let r = if step == 1 {
            first
        } else {
            flow.step(DT / 2., |_| false).unwrap()
        };
        let s = r.subface_pressure.unwrap();
        assert!(s.maximum_m_s < 1e-10);
        assert!(s.moment_transfer.unwrap().change_max_m_s < 1e-10);
        assert!(r.pressure_work_residual_j.unwrap().abs() < 1e-17);
        let mut speed = 0_f64;
        let mut error = 0_f64;
        for state in [flow.coarse(), flow.fine()] {
            let grid = state.geometry();
            let [nx, ny, _] = grid.counts();
            let p = state.pressure().unwrap();
            for (i, &volume) in state
                .cut_cell_geometry()
                .unwrap()
                .fluid_volumes()
                .iter()
                .enumerate()
            {
                if volume > 0. {
                    let q = [i % nx, i / nx % ny, i / (nx * ny)];
                    let head: f64 = (0..3)
                        .map(|d| RHO * G[d] * grid.spacing()[d] * q[d] as f64)
                        .sum();
                    error = error.max((p[i] - p[0] - head).abs());
                }
            }
            for axis in Axis::ALL {
                for &u in state.velocity(axis) {
                    speed = speed.max(u.abs());
                }
            }
        }
        eprintln!("sealed step={step} speed={speed:.12e} m/s pressure_error={error:.12e} Pa");
        assert!(speed < 1e-10 && error < 1e-8);
    }
}

#[test]
#[ignore = "stretched pressure channel, in release mode"]
fn both_pressure_residuals_decrease_on_four_to_one_cells() {
    let mut first = None;
    for passes in [1, 2, 4, 8, 16, 32] {
        let mut flow = scaled_scene(
            Setup::PressureChannel,
            PressureBackend::Multigrid,
            [1., 1., 0.5],
        );
        configure(&mut flow, passes);
        let report = checked_step(&mut flow, DT, None);
        assert_eq!(report.pressure_passes, passes);
        let mean = report.pressure_residual_rms_m_s.unwrap();
        let deviations = report.subface_pressure.unwrap().rms_m_s;
        let (m, s) = *first.get_or_insert((mean, deviations));
        if passes == 32 {
            assert!(mean < m && deviations < s);
        }
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn accepted_pressure_transfer_matches_cuda() {
    for case in [
        Setup::PressureChannel,
        Setup::ViscousPeriodic,
        Setup::Hydrostatic,
    ] {
        let mut cpu = scene(case, PressureBackend::Multigrid);
        let mut gpu = scene(case, PressureBackend::CudaMultigrid);
        for run in [&mut cpu, &mut gpu] {
            configure(run, 2);
            checked_step(run, DT, None);
        }
        compare_reports(&cpu, &gpu, 1e-8);
        let transfer = |run: &RefinedCutCells| {
            run.last_report()
                .unwrap()
                .subface_pressure
                .unwrap()
                .moment_transfer
                .unwrap()
        };
        let a = transfer(&cpu);
        let b = transfer(&gpu);
        close(a.change_max_m_s, b.change_max_m_s, 1e-10);
        close(a.returned_work_j, b.returned_work_j, 2e-15);
        for (x, y) in a.impulse_ns.into_iter().zip(b.impulse_ns) {
            close(x, y, 1e-10);
        }
    }
}
