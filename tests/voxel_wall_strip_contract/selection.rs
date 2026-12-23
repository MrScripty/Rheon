//! Selected wall columns and the signed pressure response per source patch.
use super::*;
use std::collections::BTreeSet;

const DEPTH: f64 = 0.082;

pub(super) fn fresh(cut: &CutCellGeometry, backend: PressureBackend, limit: usize) -> Simulation {
    let mut s = model(cut, backend, limit, MU, 1., openings(true, 1.));
    s.enable_integrated_inlet_ramp(2.5 * DT).unwrap();
    s
}

fn index(axis: Axis) -> usize {
    AXES.iter().position(|&a| a == axis).unwrap()
}

pub(super) fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 2e-11, "{a:e} vs {b:e}");
}

#[test]
fn selecting_every_complete_pair_matches_the_unfiltered_solver() {
    let cut = prism(LOW, HIGH);
    let mut all = fresh(&cut, PressureBackend::Multigrid, LIMIT);
    let mut control = fresh(&cut, PressureBackend::Multigrid, LIMIT);
    control
        .enable_edge_wall_strips_to_depth(SPLIT, DEPTH)
        .unwrap();
    let mut seen = BTreeSet::new();
    all.enable_selected_edge_wall_strips_to_depth(SPLIT, DEPTH, |pair| {
        let n = index(pair.normal);
        let t = index(pair.tangent);
        assert_ne!(n, t);
        assert!(seen.insert((n, pair.positive, t, pair.cells)));
        assert_eq!(pair.cells[1] - pair.cells[0], [1, 16, 256][t]);
        let plane = if pair.positive { HIGH[n] } else { LOW[n] };
        for (cell, center) in pair.cells.into_iter().zip(pair.centers_m) {
            let q = [cell % 16, cell / 16 % 16, cell / 256];
            assert_eq!(q[n], plane.floor() as usize);
            for d in 0..3 {
                if d == n {
                    close(center[d], plane * H[d]);
                } else {
                    assert!((LOW[d].ceil() as usize..HIGH[d].floor() as usize).contains(&q[d]));
                    close(center[d], (q[d] as f64 + 0.5) * H[d]);
                }
            }
        }
        true
    })
    .unwrap();
    // The six faces have two 6×6 and four 5×6 grids of complete cells.
    assert_eq!(seen.len(), 2 * 60 + 4 * 49);
    assert_eq!(all.wall_strip_columns(), seen.len());
    assert_eq!(all.wall_strip_excluded(), 0);
    assert_eq!(all.wall_strip_conflicts(), 0);
    assert_eq!(all.state().wall_strip_depth_m(), Some(DEPTH));
    for s in [&mut all, &mut control] {
        s.enable_wall_strip_forcing().unwrap();
        s.enable_applied_pressure_response(Axis::X, || false)
            .unwrap();
    }
    all.enable_wall_source_audit().unwrap();
    control.enable_wall_strip_audit().unwrap();
    for _ in 0..2 {
        let (a, audit, patches) = all.step_with_open_wall_loads(DT, |_| false).unwrap();
        let (b, reference, loads) = control.step_with_open_wall_loads(DT, |_| false).unwrap();
        assert_eq!(a.pressure_response, b.pressure_response);
        assert_eq!(all.wall_strip_audit(), control.wall_strip_audit());
        assert!(control.wall_source_audit().is_none());
        assert_eq!(audit, reference);
        assert_eq!(patches, loads);
        same_state(&all, &control);
        check_sources(&all, a);
    }
}

#[test]
fn empty_selection_rejects_without_consuming_the_configuration() {
    let cut = prism(LOW, HIGH);
    let mut s = fresh(&cut, PressureBackend::Multigrid, LIMIT);
    let before = s.allocated_bytes();
    let mut calls = 0;
    assert_eq!(
        s.enable_selected_edge_wall_strips_to_depth(SPLIT, DEPTH, |_| {
            calls += 1;
            false
        }),
        Err(Error::UnsupportedWallStrips)
    );
    assert_eq!(calls, 316);
    assert_eq!(s.allocated_bytes(), before);
    assert_eq!(s.wall_strip_columns(), 0);
    assert_eq!(s.wall_strip_excluded(), 0);
    assert!(!s.state().uses_planar_wall_traction());
    assert!(!s.state().uses_wall_strips());
    s.enable_edge_wall_strips_to_depth(SPLIT, DEPTH).unwrap();
    assert_eq!(s.wall_strip_columns(), calls);
}

#[test]
fn the_selector_never_sees_conflicting_columns_on_either_side_of_a_slot() {
    let cut = edge::slot(&GridGeometry::new([16; 3], H, [0.; 3]).unwrap());
    let mut s = fresh(&cut, PressureBackend::Multigrid, LIMIT);
    let mut calls = [0; 2];
    s.enable_selected_edge_wall_strips_to_depth(SPLIT, DEPTH, |pair| {
        assert_eq!(pair.normal, Axis::Z);
        calls[usize::from(pair.positive)] += 1;
        pair.positive
    })
    .unwrap();
    // Each cap retains 82 X and 72 Y pairs before selection. The two
    // opposing shelves lose 112 pairs each and the return loses seven.
    assert_eq!(calls, [154; 2]);
    assert_eq!(s.wall_strip_columns(), 154);
    assert_eq!(s.wall_strip_excluded(), 154);
    assert_eq!(s.wall_strip_conflicts(), 231);
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s.enable_wall_strip_audit().unwrap();
    s.step(DT, |_| false).unwrap();
    let rows = s.wall_strip_audit().unwrap();
    close(rows[0][3].area_m2, 7. * H[1] * H[2]);
    close(rows[1][3].area_m2, 224. * H[0] * H[2]);
    close(rows[2][3].area_m2, 0.);
    close(rows[2][0].area_m2, 154. * H[0] * H[1]);
    close(rows[2][4].area_m2, 154. * H[0] * H[1]);
}

fn selected(cut: &CutCellGeometry, backend: PressureBackend, limit: usize) -> Simulation {
    let mut s = fresh(cut, backend, limit);
    s.enable_selected_edge_wall_strips_to_depth(SPLIT, DEPTH, |pair| {
        let t = index(pair.tangent);
        !pair.positive || pair.centers_m[0][t] < 8. * H[t]
    })
    .unwrap();
    assert!(s.wall_strip_excluded() > 0);
    assert_eq!(s.wall_strip_columns() + s.wall_strip_excluded(), 316);
    s.enable_wall_strip_forcing().unwrap();
    if backend.is_cuda() {
        s.enable_cuda_bulk(limit).unwrap();
    }
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s
}

pub(super) fn check_sources(s: &Simulation, step: Step) {
    let r = step.pressure_response.unwrap();
    let sources = s.wall_source_audit().unwrap();
    let cut = s.state().cut_cell_geometry().unwrap();
    assert_eq!(sources.len(), cut.walls().len());
    let mut totals = [[0.; 4]; 3];
    let mut peak = [0_f64; 4];
    for (src, unit) in sources.iter().zip(s.state().cut_wall_units()) {
        let unit = unit.unwrap();
        let n = unit
            .wall
            .area_vector_m2
            .iter()
            .position(|&v| v != 0.)
            .unwrap();
        let values = [src.fallback_n, src.wall_n, src.primary_n, src.transverse_n];
        match unit.strip_fraction.iter().sum::<f64>() {
            0. => assert_eq!(values[1..], [0.; 3]),
            2. => assert_eq!(src.fallback_n, 0.),
            _ => {}
        }
        for (i, value) in values.into_iter().enumerate() {
            totals[n][i] += value;
            peak[i] = peak[i].max(value.abs());
        }
    }
    assert!(peak.into_iter().all(|v| v > 1e-14), "{peak:?}");
    for (n, [fallback, wall, primary, transverse]) in totals.into_iter().enumerate() {
        close(fallback, r.fallback_n[n]);
        close(wall, r.strip_wall_n[n]);
        close(transverse, r.strip_transverse_n[n]);
        // The wall impulse is already in the primary update.
        close(primary + transverse, r.strip_n[n]);
    }
}

#[test]
fn one_strip_distributes_signed_response_over_both_triangulated_footprints() {
    let cut = prism(LOW, HIGH);
    let grid = cut.geometry();
    let cells = [6, 7].map(|x| grid.cell_index([x, 7, 11]).unwrap());
    let make = || {
        model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            1.,
            openings(false, 1.),
        )
    };
    let mut flow = make();
    let mut plain = make();
    plain.enable_planar_wall_traction().unwrap();
    flow.enable_selected_edge_wall_strips_to_depth(SPLIT, DEPTH, |p| p.cells == cells)
        .unwrap();
    assert_eq!(flow.wall_strip_columns(), 1);
    flow.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    flow.enable_wall_source_audit().unwrap();
    // Pressure starts the flow with identical velocities in both runs.
    plain.step(DT, |_| false).unwrap();
    flow.step(DT, |_| false).unwrap();
    let (_, _, base) = plain.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (step, _, loads) = flow.step_with_open_wall_loads(DT, |_| false).unwrap();
    let r = step.pressure_response.unwrap();
    let face = grid.face_index(Axis::X, [7, 7, 11]).unwrap();
    let weight = flow.cut_pressure_impulse_weights(Axis::X).unwrap()[face];
    let mass = 0.5 * RHO * cells.map(|i| cut.fluid_volumes()[i]).iter().sum::<f64>();
    let mut pieces = 0;
    for (i, src) in flow.wall_source_audit().unwrap().iter().enumerate() {
        let patch = &cut.walls()[i];
        if !cells.contains(&patch.cell) {
            assert_eq!([src.wall_n, src.primary_n, src.transverse_n], [0.; 3]);
            continue;
        }
        pieces += 1;
        let area = patch.area_vector_m2[2].abs();
        let fraction = 0.5 * area / (H[0] * H[1]);
        // Subtract the half of planar shear outside the strip. The fluid
        // receives the opposite of the measured force on the solid.
        let shear = loads[i].shear_pa[0] - 0.5 * base[i].shear_pa[0];
        close(src.wall_n, -weight * shear * area / mass);
        close(src.transverse_n, fraction * r.strip_transverse_n[2]);
        close(
            src.primary_n,
            fraction * (r.strip_n[2] - r.strip_transverse_n[2]),
        );
    }
    assert_eq!(pieces, 4);
    assert!(r.strip_wall_n[2].abs() > 1e-9);
}

#[test]
fn cancelled_and_shortened_trials_do_not_publish_or_accumulate_sources() {
    let cut = prism(LOW, HIGH);
    let mut flow = selected(&cut, PressureBackend::Multigrid, LIMIT);
    let mut clean = selected(&cut, PressureBackend::Multigrid, LIMIT);
    for s in [&mut flow, &mut clean] {
        s.enable_wall_source_audit().unwrap();
        assert!(s.wall_source_audit().is_none());
    }
    for request in [DT, 1., DT] {
        assert!(matches!(
            flow.step(request, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        same_state(&flow, &clean);
        assert_eq!(flow.wall_source_audit(), clean.wall_source_audit());
        assert_eq!(flow.wall_strip_audit(), clean.wall_strip_audit());
        let (step, audit, loads) = flow.step_with_open_wall_loads(request, |_| false).unwrap();
        if request == 1. {
            assert!(step.attempts > 1);
        }
        let direct = clean.step(step.dt, |_| false).unwrap();
        assert_eq!(step.pressure_response, direct.pressure_response);
        assert_eq!(flow.wall_source_audit(), clean.wall_source_audit());
        assert_eq!(flow.wall_strip_audit(), clean.wall_strip_audit());
        same_state(&flow, &clean);
        check_sources(&flow, step);
        loads::check(&flow, step, audit, &loads);
    }
}

#[test]
fn source_storage_requires_strips_a_probe_and_an_unused_audit_slot() {
    let cut = prism(LOW, HIGH);
    let rejected = Err(Error::UnsupportedWallStripAudit);
    let mut no_strips = fresh(&cut, PressureBackend::Multigrid, LIMIT);
    no_strips
        .enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    assert_eq!(no_strips.enable_wall_source_audit(), rejected);
    let mut no_probe = ramped(&cut, PressureBackend::Multigrid);
    assert_eq!(no_probe.enable_wall_source_audit(), rejected);
    let mut s = selected(&cut, PressureBackend::Multigrid, LIMIT);
    let before = s.allocated_bytes();
    s.enable_wall_source_audit().unwrap();
    let after = s.allocated_bytes();
    assert!(after >= before + 2 * cut.walls().len() * size_of::<[f64; 4]>());
    assert_eq!(s.enable_wall_source_audit(), rejected);
    assert_eq!(s.enable_wall_strip_audit(), rejected);
    assert_eq!(s.allocated_bytes(), after);
    let mut tight = selected(&cut, PressureBackend::Multigrid, after - 1);
    assert!(matches!(
        tight.enable_wall_source_audit(),
        Err(Error::BufferLimit { .. })
    ));
    assert_eq!(tight.allocated_bytes(), before);
    assert!(tight.wall_source_audit().is_none());
    assert!(
        tight
            .step(DT, |_| false)
            .unwrap()
            .pressure_response
            .is_some()
    );
    assert!(tight.wall_strip_audit().is_none());
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn selected_wall_sources_match_between_cpu_and_cuda() {
    let cut = prism(LOW, HIGH);
    let mut cpu = selected(&cut, PressureBackend::Multigrid, LIMIT);
    let mut gpu = selected(&cut, PressureBackend::CudaMultigrid, LIMIT);
    cpu.enable_wall_source_audit().unwrap();
    gpu.enable_wall_source_audit().unwrap();
    for _ in 0..2 {
        for flow in [&mut cpu, &mut gpu] {
            let step = flow.step(DT, |_| false).unwrap();
            check_sources(flow, step);
        }
        let a = cpu.wall_source_audit().unwrap();
        let b = gpu.wall_source_audit().unwrap();
        for (x, y) in a.iter().zip(b) {
            close(x.fallback_n, y.fallback_n);
            close(x.wall_n, y.wall_n);
            close(x.primary_n, y.primary_n);
            close(x.transverse_n, y.transverse_n);
        }
    }
}
