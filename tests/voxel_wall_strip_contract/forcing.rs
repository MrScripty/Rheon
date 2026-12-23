//! Temporary wall acceleration must leave only viscous impulses on the grid.
use super::*;

fn resting(
    cut: &CutCellGeometry,
    gravity: f64,
    momentum_transport: MomentumTransport,
) -> Simulation {
    let mut open = OpenBoundaries::default();
    if momentum_transport != MomentumTransport::Incremental {
        open.0[0] = [openings(false, 1.).0[0][1]; 2];
    }
    stationary(cut, gravity, momentum_transport, open)
}

fn stationary(
    cut: &CutCellGeometry,
    gravity: f64,
    momentum_transport: MomentumTransport,
    open: OpenBoundaries,
) -> Simulation {
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [gravity, 0., 0.],
            ..config(LIMIT)
        },
        Physics {
            open_boundaries: open,
            momentum_transport,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        cut,
    )
    .unwrap()
}

fn monitor(s: &mut Simulation) {
    s.enable_cut_pressure_response(Axis::X, |w| w.area_vector_m2[0] < 0., || false)
        .unwrap();
    s.enable_wall_strip_audit().unwrap();
}

fn work(step: Step) -> [f64; 2] {
    let v = step.viscosity;
    [v.strip_source_work_j, v.strip_reset_work_j]
}

fn check(s: &Simulation, step: Step, audit: OpenMomentum, patches: &[CutWallLoad]) {
    loads::check(s, step, audit, patches);
    let r = step.pressure_response.unwrap();
    assert!(r.residual_n.abs() < 1e-9, "{r:?}");
    for (n, rows) in s.wall_strip_audit().unwrap().iter().enumerate() {
        let fallback: f64 = rows[1..].iter().map(|row| row.pressure_n).sum();
        assert!((rows[0].pressure_n - r.strip_wall_n[n]).abs() < 1e-12);
        assert!((fallback - r.fallback_n[n]).abs() < 1e-12);
        let reaction = audit.solid_normal_ns[n] + audit.constrained_shear_ns[n];
        assert!((audit.viscosity_residual_ns[n] + reaction).abs() < 2e-11);
        assert!(
            (audit.pressure_residual_ns[n] - audit.pressure_discretization_ns[n]).abs() < 2e-11
        );
    }
}

#[test]
fn forcing_is_a_pre_step_option_without_an_extra_field() {
    let cut = prism(LOW, HIGH);
    let mut s = resting(&cut, 0., MomentumTransport::Centered);
    let rejected = Err(Error::UnsupportedWallStrips);
    assert!(!s.uses_wall_strip_forcing());
    assert_eq!(s.enable_wall_strip_forcing(), rejected);
    s.enable_wall_strips(SPLIT).unwrap();
    let bytes = s.allocated_bytes();
    assert!(!s.uses_wall_strip_forcing());
    s.enable_wall_strip_forcing().unwrap();
    assert_eq!(s.enable_wall_strip_forcing(), rejected);
    assert!(s.uses_wall_strip_forcing());
    assert_eq!(s.allocated_bytes(), bytes);

    let mut incremental = resting(&cut, 0., MomentumTransport::Incremental);
    incremental.enable_wall_strips(SPLIT).unwrap();
    assert_eq!(incremental.enable_wall_strip_forcing(), rejected);
    assert!(!incremental.uses_wall_strip_forcing());
}

#[test]
fn sealed_gravity_does_not_create_a_startup_boundary_layer() {
    let cut = prism(LOW, HIGH);
    let mut s = stationary(
        &cut,
        0.8,
        MomentumTransport::Centered,
        OpenBoundaries::default(),
    );
    s.enable_edge_wall_strips(SPLIT).unwrap();
    s.enable_wall_strip_forcing().unwrap();
    for i in 0..3 {
        let step = s.step(DT, |_| false).unwrap();
        if i == 0 {
            assert_eq!(work(step), [0.; 2]);
        }
        for axis in AXES {
            let max = s
                .state()
                .velocity(axis)
                .iter()
                .copied()
                .map(f64::abs)
                .fold(0., f64::max);
            assert!(max < 1e-10, "{axis:?} {max:e}");
        }
        assert!(
            step.viscosity
                .wall_reaction
                .force_n
                .iter()
                .all(|f| f.abs() < 1e-10)
        );
    }
}

#[test]
fn uniform_gravity_drives_shear_from_rest_and_accelerates_the_grid_once() {
    let cut = prism(LOW, HIGH);
    let g = 0.8;
    let mut s = resting(&cut, g, MomentumTransport::Centered);
    let mut control = resting(&cut, g, MomentumTransport::Centered);
    for flow in [&mut s, &mut control] {
        flow.enable_wall_strips(SPLIT).unwrap();
        monitor(flow);
    }
    s.enable_wall_strip_forcing().unwrap();
    let (step, audit, patches) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (base, unforced, bare) = control.step_with_open_wall_loads(DT, |_| false).unwrap();
    check(&s, step, audit, &patches);
    assert!(bare.iter().all(|load| load.shear_pa == [0.; 3]));
    assert_eq!(work(base), [0.; 2]);
    assert_eq!(audit.gravity_ns, unforced.gravity_ns);
    assert!(audit.gravity_ns[0] > 0.);
    let r = step.pressure_response.unwrap();
    assert_eq!(r.forcing_n, base.pressure_response.unwrap().forcing_n);
    assert_eq!(r.transport_n, [0.; 3]);
    assert_eq!(r.fallback_n, [0.; 3]);
    assert!(r.strip_n.iter().any(|f| f.abs() > 1e-12));

    // Each X column spans one cut parent, two full refined parents
    // and one unsplit neighbour. Half of each footprint goes to each patch.
    let mut mass = 0.;
    for (load, unit) in patches.iter().zip(s.state().cut_wall_units()) {
        let u = unit.unwrap();
        let share = u.strip_fraction[0];
        assert_eq!(load.shear_pa[1..], [0.; 2]);
        if share == 0. {
            assert_eq!(load.shear_pa[0], 0.);
            continue;
        }
        assert!(load.shear_pa[0] > 0.);
        let area = u.wall.area_vector_m2;
        let n = area.iter().position(|a| *a != 0.).unwrap();
        let wet = if area[n] < 0. {
            LOW[n].fract()
        } else {
            1. - HIGH[n].fract()
        };
        mass += share * area[n].abs() * RHO * H[n] * (wet + 3.);
    }
    // Before removing the predictor, the X momentum in these columns
    // is mass * du minus the measured impulse on the wall.
    let du = g * step.dt;
    let [source, reset] = work(step);
    assert!(source.abs() > 1e-12);
    let expected = du * (audit.solid_viscosity_ns[0] - 0.5 * mass * du);
    assert!(
        (reset - expected).abs() < 1e-16,
        "{reset:e} vs {expected:e}"
    );
    assert!((step.viscosity.prescribed_work_j - (source + reset)).abs() < 1e-16);
}

#[test]
fn pressure_history_changes_only_covered_shear_after_the_first_projection() {
    let cut = prism(LOW, HIGH);
    let build = || {
        let mut s = model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            1.,
            openings(false, 1.),
        );
        s.enable_wall_strips_to_depth(SPLIT, 0.082).unwrap();
        monitor(&mut s);
        s
    };
    let (mut s, mut control) = (build(), build());
    s.enable_wall_strip_forcing().unwrap();
    let (first, audit, initial) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (_, _, bare) = control.step_with_open_wall_loads(DT, |_| false).unwrap();
    check(&s, first, audit, &initial);
    assert_eq!(work(first), [0.; 2]);
    assert_eq!(initial, bare);
    same_state(&s, &control);
    assert_eq!(
        control.enable_wall_strip_forcing(),
        Err(Error::UnsupportedWallStrips)
    );
    assert!(!control.uses_wall_strip_forcing());

    let (step, audit, patches) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (base, _, bare) = control.step_with_open_wall_loads(DT, |_| false).unwrap();
    check(&s, step, audit, &patches);
    let (r, b) = (
        step.pressure_response.unwrap(),
        base.pressure_response.unwrap(),
    );
    assert_eq!(r.forcing_n, [0.; 3]);
    assert_eq!(r.prior_n, b.prior_n);
    assert_eq!(r.transport_n, b.transport_n);
    assert_eq!(r.fallback_n, b.fallback_n);
    assert_ne!(r.strip_n, b.strip_n);
    // The first pressure drop accelerates the liquid along +X. Reversing
    // the predictor gradient would reduce the new drag on the side walls.
    assert!(step.viscosity.wall_reaction.force_n[0] > base.viscosity.wall_reaction.force_n[0]);
    assert_eq!(work(base), [0.; 2]);
    let [source, reset] = work(step);
    assert!(source.abs() > 1e-12 && reset.abs() > 1e-12);
    assert!((step.viscosity.prescribed_work_j - (source + reset)).abs() < 1e-16);
    let mut peak = [0_f64; 3];
    for ((a, b), unit) in patches.iter().zip(bare).zip(s.state().cut_wall_units()) {
        for (d, share) in unit.unwrap().strip_fraction.into_iter().enumerate() {
            let i = (2. * share) as usize;
            peak[i] = peak[i].max((a.shear_pa[d] - b.shear_pa[d]).abs());
        }
    }
    assert_eq!(peak[0], 0.);
    assert!(peak[1] > 1e-8 && peak[2] > 1e-8, "{peak:?}");
}

#[test]
fn first_hold_interval_discards_the_last_ramp_acceleration() {
    let cut = prism(LOW, HIGH);
    for length in [2., 2.5] {
        let mut s = model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            1.,
            openings(true, 1.),
        );
        s.enable_wall_strips(SPLIT).unwrap();
        s.enable_wall_strip_forcing().unwrap();
        s.enable_integrated_inlet_ramp(length * DT).unwrap();
        while s.state().time() < length * DT {
            let step = s.step(DT, |_| false).unwrap();
            assert_ne!(work(step), [0.; 2]);
        }
        let hold = s.step(1.5 * DT, |_| false).unwrap();
        assert_eq!(work(hold), [0.; 2]);
        assert!(hold.viscosity.wall_reaction.force_n[0].abs() > 0.);
        let next = s.step(DT, |_| false).unwrap();
        assert_ne!(work(next), [0.; 2]);
    }
}

#[test]
fn cancelled_and_shortened_ramps_replay_only_the_accepted_prediction() {
    let cut = prism(LOW, HIGH);
    let build = || {
        let mut s = ramped(&cut, PressureBackend::Multigrid);
        s.enable_wall_strip_forcing().unwrap();
        monitor(&mut s);
        s
    };
    let (mut s, mut clean) = (build(), build());
    for request in [DT, 1., DT] {
        assert!(matches!(
            s.step_with_open_wall_loads(request, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        same_state(&s, &clean);
        assert_eq!(s.last_report().map(work), clean.last_report().map(work));
        assert_eq!(s.wall_strip_audit(), clean.wall_strip_audit());
        let (step, audit, patches) = s.step_with_open_wall_loads(request, |_| false).unwrap();
        if step.generation == 1 {
            // Only the provisional sample can drive these stages from rest.
            assert!(work(step).iter().all(|w| w.abs() > 1e-12));
        }
        if request == 1. {
            assert!(step.attempts > 1 && step.dt < request);
        }
        let (direct, expected, bare) = clean.step_with_open_wall_loads(step.dt, |_| false).unwrap();
        assert_eq!(direct.attempts, 1);
        assert_eq!(work(step), work(direct));
        assert_eq!(step.pressure_response, direct.pressure_response);
        assert_eq!(audit, expected);
        assert_eq!(patches, bare);
        assert_eq!(s.wall_strip_audit(), clean.wall_strip_audit());
        same_state(&s, &clean);
        check(&s, step, audit, &patches);
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_bulk_reproduces_forced_ramp_work_and_wall_shear() {
    let cut = prism(LOW, HIGH);
    let mut cpu = ramped(&cut, PressureBackend::Multigrid);
    let mut gpu = ramped(&cut, PressureBackend::CudaMultigrid);
    cpu.enable_wall_strip_forcing().unwrap();
    gpu.enable_wall_strip_forcing().unwrap();
    let mut active = false;
    for _ in 0..5 {
        let (a, _, expected) = cpu.step_with_open_wall_loads(DT, |_| false).unwrap();
        let (b, audit, patches) = gpu.step_with_open_wall_loads(DT, |_| false).unwrap();
        loads::check(&gpu, b, audit, &patches);
        active |= work(a)[0].abs() > 1e-12;
        for (x, y) in work(a).into_iter().zip(work(b)) {
            assert!((x - y).abs() < 1e-11);
        }
        for (x, y) in expected.iter().zip(patches) {
            for d in 0..3 {
                assert!((x.shear_pa[d] - y.shear_pa[d]).abs() < 1e-9);
            }
        }
    }
    assert!(active);
}
