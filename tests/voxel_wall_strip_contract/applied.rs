//! The whole-solid pressure response targets the impulse delivered by
//! the projection. Surface reconstruction remains a separate observable.
use super::*;
use rheon::voxel_material::CutPressureBalance;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 2e-10, "{a:e} vs {b:e}");
}

fn check(s: &Simulation, step: Step, audit: OpenMomentum, d: usize) -> CutPressureBalance {
    let state = s.state();
    let b = state
        .cut_pressure_balance_for(state.pressure().unwrap())
        .unwrap();
    let r = step.pressure_response.unwrap();
    assert!(r.applied);
    assert_eq!(r.patches, state.cut_cell_geometry().unwrap().walls().len());
    assert_eq!(b.total.patches, r.patches);
    close(r.cell_force_n, b.total.cell_n[d]);
    close(r.force_n, b.total.applied_n[d]);
    assert!(r.residual_n.abs() < 1e-9, "{r:?}");
    for component in 0..3 {
        let inferred = (audit.solid_pressure_ns[component]
            - audit.pressure_discretization_ns[component])
            / step.dt;
        close(b.total.applied_n[component], inferred);
        close(
            b.total.linear_n[component],
            step.solid_load.unwrap().pressure.force_n[component],
        );
    }
    b
}

// At rest the first projection comes entirely from the prescribed
// pressures. Swapping the ends reverses the gradient but adds a gauge.
fn reversal(backend: PressureBackend) -> Vector {
    let cut = prism(LOW, HIGH);
    std::array::from_fn(|d| {
        let [positive, negative] = [false, true].map(|reverse| {
            let mut open = openings(false, 1.);
            open.0.swap(0, d);
            if reverse {
                open.0[d].reverse();
            }
            let mut s = model(&cut, backend, LIMIT, MU, 1., open);
            s.enable_applied_pressure_response(AXES[d], || false)
                .unwrap();
            let (step, audit) = s.step_with_open_momentum(DT, |_| false).unwrap();
            let b = check(&s, step, audit, d);
            assert_eq!(b.total, b.unrefined);
            let r = step.pressure_response.unwrap();
            close(r.force_n, r.prescribed_n);
            assert!((r.force_n - b.total.linear_n[d]).abs() > 1e-8);
            r.force_n
        });
        assert!(positive > 1e-4);
        close(positive, -negative);
        positive
    })
}

#[test]
fn reversing_the_pressure_drop_reverses_the_applied_reaction_on_each_axis() {
    reversal(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_recovers_the_same_signed_pressure_reactions() {
    let cpu = reversal(PressureBackend::Multigrid);
    let gpu = reversal(PressureBackend::CudaMultigrid);
    for (a, b) in cpu.into_iter().zip(gpu) {
        close(a, b);
    }
}

#[test]
fn oblique_pressure_response_tracks_the_open_momentum_audit() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-octahedron.obj");
    let data = rheon::mesh_import::import_mesh(&path, Default::default()).unwrap();
    let mesh =
        CollisionMesh::new(data.vertices, data.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([16; 3], [1. / 16.; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut s = model(
        &cut,
        PressureBackend::Multigrid,
        LIMIT,
        MU,
        1.,
        openings(false, 1.),
    );
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s.step(DT, |_| false).unwrap();
    let (step, audit) = s.step_with_open_momentum(DT, |_| false).unwrap();
    check(&s, step, audit, 0);
    let r = step.pressure_response.unwrap();
    assert!(r.oblique_n.abs() > 1e-10);
    assert_eq!(r.fallback_n, [0.; 3]);
}

// Independent per-cell check for the three coverage groups. Sum the
// two incident X links of each wet wall cell once across all fragments.
fn check_groups(s: &Simulation, b: CutPressureBalance) {
    let state = s.state();
    let cut = state.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let pressure = state.pressure().unwrap();
    let mut seen = vec![false; grid.cell_len()];
    let mut expected = [0.; 3];
    for unit in state.cut_wall_units() {
        let u = unit.unwrap();
        let i = u.wall.cell;
        let group = match u.strip_fraction.iter().sum::<f64>() {
            0. => 0,
            2. => 2,
            _ => 1,
        };
        expected[group] -= u.wall.area_vector_m2[0] * pressure[i];
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        for high in [0, 1] {
            let face = [i % 16 + high, i / 16 % 16, i / 256];
            let a = cut.open_areas(Axis::X)[grid.face_index(Axis::X, face).unwrap()];
            if a > 0. {
                let jump = pressure[i + high] - pressure[i + high - 1];
                expected[group] += 0.5 * (cut.fluid_volumes()[i] / H[0] - a) * jump;
            }
        }
    }
    for (group, force) in [b.unrefined, b.mixed, b.refined].into_iter().zip(expected) {
        assert!(group.patches > 0);
        close(group.applied_n[0], force);
    }
}

#[test]
fn cancelled_wall_audits_publish_neither_a_response_nor_new_region_totals() {
    let cut = prism(LOW, HIGH);
    let mut s = ramped(&cut, PressureBackend::Multigrid);
    let mut plain = ramped(&cut, PressureBackend::Multigrid);
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s.enable_wall_strip_audit().unwrap();
    for _ in 0..2 {
        let last = s.last_report().and_then(|v| v.pressure_response);
        let rows = s.wall_strip_audit().copied();
        assert!(matches!(
            s.step_with_open_momentum(DT, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(s.last_report().and_then(|v| v.pressure_response), last);
        assert_eq!(s.wall_strip_audit().copied(), rows);
        same_state(&s, &plain);
        let (step, audit) = s.step_with_open_momentum(DT, |_| false).unwrap();
        let (_, bare) = plain.step_with_open_momentum(DT, |_| false).unwrap();
        assert_eq!(audit, bare);
        same_state(&s, &plain);
        check_groups(&s, check(&s, step, audit, 0));
        let r = step.pressure_response.unwrap();
        for (n, rows) in s.wall_strip_audit().unwrap().iter().enumerate() {
            close(rows[0].pressure_n, r.strip_wall_n[n]);
            close(
                rows[1..].iter().map(|v| v.pressure_n).sum(),
                r.fallback_n[n],
            );
        }
    }
}

#[test]
fn setup_and_pressure_input_guards_leave_the_probe_slot_and_state_intact() {
    let cut = prism(LOW, HIGH);
    let build = |phase| {
        model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            phase,
            openings(false, phase),
        )
    };
    let mut s = build(1.);
    let before = s.allocated_bytes();
    let rejected = Err(Error::UnsupportedPressureResponse);
    let mut calls = 0;
    assert_eq!(
        s.enable_applied_pressure_response(Axis::X, || {
            calls += 1;
            calls >= 3
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(s.allocated_bytes(), before);
    assert!(s.cut_pressure_impulse_weights(Axis::X).is_none());
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    let bytes = s.allocated_bytes();
    assert_eq!(
        s.enable_applied_pressure_response(Axis::Y, || false),
        rejected
    );
    assert_eq!(
        s.enable_cut_pressure_response(Axis::Z, |_| true, || false),
        rejected
    );
    assert_eq!(s.allocated_bytes(), bytes);
    let grid = cut.geometry();
    let mut p = vec![1.; grid.cell_len()];
    let mut mixed = build(0.5);
    assert_eq!(
        mixed.enable_applied_pressure_response(Axis::X, || false),
        rejected
    );
    assert_eq!(
        mixed.state().cut_pressure_balance_for(&p),
        Err(Error::UnsupportedPressureBalance)
    );
    let bare = Simulation::new(grid.clone(), MaterialPair::water_air(), &p, config(LIMIT)).unwrap();
    assert_eq!(
        bare.state().cut_pressure_balance_for(&p),
        Err(Error::GeometryMismatch)
    );
    assert_eq!(
        s.state().cut_pressure_balance_for(&p[1..]),
        Err(Error::GeometryMismatch)
    );
    p[grid.cell_index([7; 3]).unwrap()] = f64::NAN;
    s.state().cut_pressure_balance_for(&p).unwrap();
    p[0] = f64::NAN;
    assert_eq!(
        s.state().cut_pressure_balance_for(&p),
        Err(Error::ArithmeticFailure)
    );
    assert!(s.state().pressure().is_none() && s.last_report().is_none());

    let mut surface = build(1.);
    surface
        .enable_cut_pressure_response(Axis::X, |_| true, || false)
        .unwrap();
    assert_eq!(
        surface.enable_applied_pressure_response(Axis::X, || false),
        rejected
    );
    let step = surface.step(DT, |_| false).unwrap();
    let r = step.pressure_response.unwrap();
    assert!(!r.applied);
    close(r.force_n, step.solid_load.unwrap().pressure.force_n[0]);
    s.step(DT, |_| false).unwrap();
    same_state(&s, &surface);
}
