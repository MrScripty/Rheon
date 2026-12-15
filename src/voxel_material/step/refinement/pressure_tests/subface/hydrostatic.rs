//! Separate the dynamic impulse from the work of a known pressure head.
use super::*;

fn configure(flow: &mut RefinedCutCells, passes: u8) {
    flow.enable_two_way_with_pressure_passes(2, 2, passes);
    flow.enable_hydrostatic_subface_pressure().unwrap();
}

// The physical domain fixes which components have a pressure potential.
// A child can have closed artificial ends even on a periodic parent axis.
fn head(position: [f64; 3], periodic: [bool; 3]) -> f64 {
    (0..3)
        .filter(|&d| !periodic[d])
        .map(|d| RHO * G[d] * position[d])
        .sum()
}

// Local viscosity leaves the initial deviations intact until projection.
// Integrate the dynamic pressure directly on the actual subface positions.
fn checked_step(flow: &mut RefinedCutCells, dt: f64) -> RefinedStepReport {
    let old = Axis::ALL.map(|axis| flow.fine().velocity(axis).to_vec());
    let r = flow.step(dt, |_| false).unwrap();
    assert_eq!(r.fine.dt, dt);
    assert!(r.interface_flux_error_m3_s < 1e-15);
    let fine = flow.fine();
    let grid = fine.geometry();
    let mass = RHO * grid.cell_volume() / 2.;
    let periodic = flow.coarse().periodic_axes();
    let mut peak = 0_f64;
    let (mut area, mut square) = (0., 0.);
    let (mut applied, mut residual, mut trace, mut total) = (0., 0., 0., 0.);
    for t in tiles(flow) {
        let d = t.normal;
        let axis = Axis::ALL[d];
        let [nx, ny, _] = grid.face_counts(axis);
        let potential = t.fine_faces.map(|i| {
            let q = [i % nx, i / nx % ny, i / (nx * ny)];
            head(grid.face_position(axis, q).unwrap(), periodic)
        });
        let dynamic = std::array::from_fn::<_, 4, _>(|k| t.fine_pressures[k] - potential[k]);
        let mean = dynamic.iter().sum::<f64>() / 4.;
        let reference = potential.iter().sum::<f64>() / 4.;
        let old_mean = t.fine_faces.iter().map(|&i| old[d][i]).sum::<f64>() / 4.;
        let mut net = 0.;
        for (k, i) in t.fine_faces.into_iter().enumerate() {
            let a = fine.cut_cell_geometry().unwrap().open_areas(axis)[i];
            let w = fine.velocity(axis)[i] - t.fine_speed;
            let delivered = mass * (w - (old[d][i] - old_mean));
            let missing = t.sign * dt * a * (dynamic[k] - mean) - delivered;
            net += missing;
            applied += delivered * w;
            residual += missing * w;
            trace += t.sign * dt * a * (potential[k] - reference) * w;
            peak = peak.max((missing / mass).abs());
            square += a * (missing / mass).powi(2);
            area += a;
        }
        close(net, 0., 2e-17);
        total += t.sign * dt * t.area * (t.fine_power_per_area - t.fine * t.fine_speed);
    }
    let s = r.subface_pressure.unwrap();
    close(s.maximum_m_s, peak, 2e-14);
    close(s.rms_m_s, (square / area).sqrt(), 2e-14);
    close(s.applied_work_j, applied, 2e-17);
    close(s.residual_work_j, residual, 2e-17);
    close(s.trace_work_j, trace, 2e-17);
    close(
        s.applied_work_j + s.residual_work_j + s.trace_work_j,
        total,
        2e-17,
    );
    r
}

// Compare all wet pressure samples and face speeds with either a
// hydrostatic state (free gauge) or a flow with the head removed.
fn check_fields(state: &State, dynamic: Option<&State>, periodic: [bool; 3]) {
    let grid = state.geometry();
    let [nx, ny, _] = grid.counts();
    let p = state.pressure().unwrap();
    let gauge = p[0] - head(grid.cell_position([0; 3]).unwrap(), periodic);
    let mut max_pressure = 0_f64;
    for (i, &volume) in state
        .cut_cell_geometry()
        .unwrap()
        .fluid_volumes()
        .iter()
        .enumerate()
    {
        if volume != 0. {
            let q = [i % nx, i / nx % ny, i / (nx * ny)];
            let pressure = dynamic.map_or(gauge, |s| s.pressure().unwrap()[i]);
            let expected = pressure + head(grid.cell_position(q).unwrap(), periodic);
            close(p[i], expected, 1e-8);
            max_pressure = max_pressure.max((p[i] - expected).abs());
        }
    }
    let mut max_speed = 0_f64;
    for axis in Axis::ALL {
        for (i, &u) in state.velocity(axis).iter().enumerate() {
            let expected = dynamic.map_or(0., |s| s.velocity(axis)[i]);
            close(u, expected, 1e-10);
            max_speed = max_speed.max((u - expected).abs());
        }
    }
    eprintln!(
        "dynamic={} cells={:?} pressure_error_pa={max_pressure:.8e} speed_error_m_s={max_speed:.8e}",
        dynamic.is_some(),
        grid.counts()
    );
}

#[test]
fn oblique_gravity_preserves_rest_through_incremental_steps_and_refresh() {
    let mut flow = scene(Setup::Hydrostatic, PressureBackend::Multigrid);
    assert_eq!(
        flow.parent.momentum_transport(),
        MomentumTransport::Incremental
    );
    configure(&mut flow, 2);
    for (dt, refresh) in [(DT, 0), (DT, 0), (DT / 2., 2)] {
        let r = checked_step(&mut flow, dt);
        assert_eq!(r.refresh_passes, refresh);
        assert_eq!(r.pressure_passes, 2);
        assert!(r.subface_pressure.unwrap().maximum_m_s < 1e-10);
        assert!(r.pressure_residual_max_m_s.unwrap() < 1e-10);
        for state in [flow.coarse(), flow.fine()] {
            check_fields(state, None, [false; 3]);
        }
    }
}

// Transfer only the nonperiodic body force to the prescribed pressures.
// The inlet is at x=0, so only the high-X reservoir changes.
fn reduced_pressure_channel(flow: &RefinedCutCells) -> RefinedCutCells {
    let state = flow.coarse();
    let mut open = state.open_boundaries();
    let Some(OpenFace::Pressure { pressure_pa, .. }) = &mut open.0[0][1] else {
        panic!("missing pressure outlet")
    };
    *pressure_pa -= RHO * G[0] * state.geometry().upper()[0];
    let parent = Simulation::new_with_cut_cells(
        state.geometry().clone(),
        state.materials(),
        state.liquid_fraction(),
        VoxelMaterialConfig {
            gravity: [0., G[1], G[2]],
            ..flow.parent.config
        },
        VoxelMaterialPhysics {
            periodic_axes: state.periodic_axes(),
            open_boundaries: open,
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        state.cut_cell_geometry().unwrap(),
    )
    .unwrap();
    let mut control = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
    control.enable_two_way_with_pressure_passes(2, 2, 2);
    control.enable_mass_adjoint_subface_pressure().unwrap();
    control
}

#[test]
fn moving_the_head_to_the_pressure_outlet_preserves_motion_and_dynamic_work() {
    let mut flow = scene(Setup::PressureChannel, PressureBackend::Multigrid);
    let periodic = flow.coarse().periodic_axes();
    assert_eq!(periodic, [false, true, true]);
    let mut reduced = reduced_pressure_channel(&flow);
    configure(&mut flow, 2);
    for dt in [DT, DT / 2.] {
        let r = checked_step(&mut flow, dt);
        let control = reduced.step(dt, |_| false).unwrap();
        assert_eq!(control.fine.dt, dt);
        if r.fine.generation == 1 {
            audit(&flow, &r, None);
        }
        check_fields(flow.coarse(), Some(reduced.coarse()), periodic);
        check_fields(flow.fine(), Some(reduced.fine()), periodic);
        let s = r.subface_pressure.unwrap();
        let c = control.subface_pressure.unwrap();
        assert!(s.applied_work_j.abs() > 1e-16);
        assert!(s.trace_work_j.abs() > 1e-16);
        assert_eq!(c.trace_work_j, 0.);
        close(s.applied_work_j, c.applied_work_j, 2e-15);
        close(s.residual_work_j, c.residual_work_j, 2e-15);
        close(
            r.pressure_work_residual_j.unwrap() - s.trace_work_j,
            control.pressure_work_residual_j.unwrap(),
            2e-15,
        );
        eprintln!(
            "dt={dt:e} applied={:e} residual={:e} trace={:e} J",
            s.applied_work_j, s.residual_work_j, s.trace_work_j
        );
    }
}

#[test]
fn periodic_driving_has_no_hydrostatic_component_on_interior_planes() {
    let mut flow = scene(Setup::Periodic, PressureBackend::Multigrid);
    let mut control = scene(Setup::Periodic, PressureBackend::Multigrid);
    assert_eq!(flow.coarse().periodic_axes(), [true; 3]);
    assert_eq!(flow.fine().periodic_axes(), [false; 3]);
    configure(&mut flow, 2);
    control.enable_two_way_with_pressure_passes(2, 2, 2);
    control.enable_mass_adjoint_subface_pressure().unwrap();
    let r = checked_step(&mut flow, DT);
    assert_eq!(r.subface_pressure.unwrap().trace_work_j, 0.);
    control.step(DT, |_| false).unwrap();
    compare_reports(&flow, &control, 0.);
    for axis in Axis::ALL {
        let u = flow.fine().velocity(axis);
        assert!(u.iter().sum::<f64>() * G[axis.index()] > 0.);
    }
}

#[test]
fn hydrostatic_pressure_requires_positive_passes_and_shared_advection() {
    let mut flow = scene(Setup::Rest, PressureBackend::Multigrid);
    let unsupported = Err(Error::UnsupportedWallRefinement);
    assert_eq!(flow.enable_hydrostatic_subface_pressure(), unsupported);
    flow.enable_two_way_with_independent_advection(2, 2);
    assert_eq!(flow.enable_hydrostatic_subface_pressure(), unsupported);
    flow.enable_two_way_with_pressure_passes(2, 2, 0);
    assert_eq!(flow.enable_hydrostatic_subface_pressure(), unsupported);
    configure(&mut flow, 1);
    flow.enable_two_way();
    assert!(flow.step(DT, |_| false).unwrap().subface_pressure.is_none());
}

#[test]
#[ignore = "channel pressure convergence on stretched cells, in release mode"]
fn stretched_channel_reduces_both_dynamic_residuals() {
    let mut first = None;
    // The normal spacing of Z tiles is one quarter of the X spacing.
    for passes in [1, 4, 16] {
        let mut flow = scaled_scene(
            Setup::PressureChannel,
            PressureBackend::Multigrid,
            [1., 1., 0.5],
        );
        configure(&mut flow, passes);
        let report = checked_step(&mut flow, DT);
        let mean = report.pressure_residual_rms_m_s.unwrap();
        let sub = report.subface_pressure.unwrap();
        let variation = sub.rms_m_s;
        eprintln!(
            "passes={passes} mean={mean:.8e} variation={variation:.8e} m/s residual={:.8e} trace={:.8e} J",
            sub.residual_work_j, sub.trace_work_j
        );
        let (m, v) = *first.get_or_insert((mean, variation));
        if passes == 16 {
            assert!(mean < m && variation < v);
        }
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn hydrostatic_rest_and_channel_work_match_cuda() {
    for case in [Setup::Hydrostatic, Setup::PressureChannel] {
        let mut cpu = scene(case, PressureBackend::Multigrid);
        let mut gpu = scene(case, PressureBackend::CudaMultigrid);
        configure(&mut cpu, 2);
        configure(&mut gpu, 2);
        for dt in [DT, DT / 2.] {
            checked_step(&mut cpu, dt);
            checked_step(&mut gpu, dt);
            compare_reports(&cpu, &gpu, 1e-8);
            if case == Setup::Hydrostatic {
                for state in [gpu.coarse(), gpu.fine()] {
                    check_fields(state, None, [false; 3]);
                }
            }
        }
    }
}
