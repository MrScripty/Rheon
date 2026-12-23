//! Physical fine depth with a gradual return to the coarse grid.
use super::selection::{check_sources, close, fresh};
use super::*;

const CPU: PressureBackend = PressureBackend::Multigrid;
const FINE: usize = 16;
const DEPTH: f64 = 1. / 128.;

fn tapered(cut: &CutCellGeometry, backend: PressureBackend, limit: usize) -> Simulation {
    let mut s = fresh(cut, backend, limit);
    s.enable_tapered_edge_wall_strips_to_depth(FINE, DEPTH)
        .unwrap();
    assert!(s.state().uses_tapered_wall_strips());
    assert!(s.state().uses_planar_wall_traction());
    assert_eq!(s.state().wall_strip_depth_m(), Some(DEPTH));
    assert_eq!(s.state().wall_strip_subdivisions(), Some(FINE));
    assert_eq!(s.state().wall_strip_minimum_first_layers(), Some(1));
    assert_eq!(s.wall_strip_reduced_columns(), 0);
    s
}

#[test]
fn extra_profile_slots_count_against_the_limit_before_publication() {
    let cut = prism(LOW, HIGH);
    let full = tapered(&cut, CPU, LIMIT);
    let bytes = full.allocated_bytes();
    let mut tight = fresh(&cut, CPU, bytes - 1);
    let before = tight.allocated_bytes();
    assert!(matches!(
        tight.enable_tapered_edge_wall_strips_to_depth(FINE, DEPTH),
        Err(Error::BufferLimit { required, limit }) if required == limit + 1
    ));
    assert_eq!(tight.allocated_bytes(), before);
    assert_eq!(tight.wall_strip_columns(), 0);
    assert_eq!(tight.wall_strip_profile_scalars(), 0);
    assert_eq!(tight.state().wall_strip_depth_m(), None);
    assert!(!tight.state().uses_tapered_wall_strips());
    assert!(!tight.state().uses_planar_wall_traction());
    tight.enable_edge_wall_strips_to_depth(FINE, DEPTH).unwrap();
    assert!(!tight.state().uses_tapered_wall_strips());

    // The longest columns on low X have two fine layers. The remaining
    // 3h/8, h, h intervals take 2, 2, 1 layers under tapering and one
    // each otherwise. Uniform profiles reserve that maximum per column.
    assert_eq!(full.wall_strip_columns(), 316);
    assert_eq!(tight.wall_strip_columns(), full.wall_strip_columns());
    assert_eq!(full.wall_strip_profile_scalars(), 7 * 316);
    assert_eq!(tight.wall_strip_profile_scalars(), 5 * 316);
    let extra = full.wall_strip_profile_scalars() - tight.wall_strip_profile_scalars();
    // Both accepted and trial modes, plus the larger implicit solve.
    assert!(bytes > tight.allocated_bytes() + 2 * extra * size_of::<f64>());
    let exact = tapered(&cut, CPU, bytes);
    assert_eq!(exact.allocated_bytes(), bytes);
    assert_eq!(
        exact.wall_strip_profile_scalars(),
        full.wall_strip_profile_scalars()
    );
}

#[test]
fn invalid_or_incompatible_selection_does_not_change_the_operator() {
    let cut = prism(LOW, HIGH);
    let mut s = fresh(&cut, CPU, LIMIT);
    let bytes = s.allocated_bytes();
    for split in [0, 1, 33, usize::MAX] {
        assert_eq!(
            s.enable_tapered_edge_wall_strips_to_depth(split, DEPTH),
            Err(Error::UnsupportedWallStrips)
        );
    }
    let max = H[0] * (3. - HIGH[0].fract());
    for depth in [0., -DEPTH, f64::NAN, f64::INFINITY, max + 1e-8] {
        assert!(matches!(
            s.enable_tapered_edge_wall_strips_to_depth(FINE, depth),
            Err(Error::InvalidWallStripDepth { max_m }) if (max_m - max).abs() < 1e-14
        ));
    }
    assert_eq!(s.allocated_bytes(), bytes);
    assert!(!s.state().uses_planar_wall_traction());
    assert!(!s.state().uses_wall_strips());
    assert!(!s.state().uses_tapered_wall_strips());
    s.enable_averaged_wall_traction().unwrap();
    assert_eq!(
        s.enable_tapered_edge_wall_strips_to_depth(FINE, DEPTH),
        Err(Error::UnsupportedWallStrips)
    );
    assert!(s.state().uses_averaged_wall_traction());
    assert!(!s.state().uses_tapered_wall_strips());

    let mut valid = tapered(&cut, CPU, LIMIT);
    assert_eq!(
        valid.enable_averaged_wall_traction(),
        Err(Error::UnsupportedPlanarTraction)
    );
    assert_eq!(
        valid.enable_edge_wall_strips_to_depth(FINE, DEPTH),
        Err(Error::UnsupportedWallStrips)
    );
    assert!(valid.state().uses_tapered_wall_strips());
    assert!(!valid.state().uses_averaged_wall_traction());
}

#[test]
fn no_extra_layers_reproduce_ordinary_storage_work_and_wall_loads() {
    let cut = prism(LOW, HIGH);
    let mut a = fresh(&cut, CPU, LIMIT);
    let mut b = fresh(&cut, CPU, LIMIT);
    // At split two the first transition spacing is already a full
    // parent width. Every remaining interval fits in one layer.
    a.enable_tapered_edge_wall_strips_to_depth(2, DEPTH)
        .unwrap();
    b.enable_edge_wall_strips_to_depth(2, DEPTH).unwrap();
    assert_eq!(a.wall_strip_profile_scalars(), 4 * 316);
    assert_eq!(
        a.wall_strip_profile_scalars(),
        b.wall_strip_profile_scalars()
    );
    assert_eq!(a.allocated_bytes(), b.allocated_bytes());
    for s in [&mut a, &mut b] {
        s.enable_wall_strip_forcing().unwrap();
    }
    let (step, audit, patches) = a.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (other, budget, raw) = b.step_with_open_wall_loads(DT, |_| false).unwrap();
    assert_eq!(work(step), work(other));
    assert_eq!(audit, budget);
    assert_eq!(patches, raw);
    same_state(&a, &b);
    assert!(a.state().uses_tapered_wall_strips());
    assert!(!b.state().uses_tapered_wall_strips());
}

#[test]
fn transition_changes_the_evolved_profile_but_preserves_the_first_sample() {
    let cut = prism(LOW, HIGH);
    let mut a = tapered(&cut, CPU, LIMIT);
    let mut b = fresh(&cut, CPU, LIMIT);
    b.enable_edge_wall_strips_to_depth(FINE, DEPTH).unwrap();
    assert_eq!(a.wall_strip_conflicts(), b.wall_strip_conflicts());
    assert_eq!(a.wall_strip_excluded(), b.wall_strip_excluded());
    for s in [&mut a, &mut b] {
        s.enable_wall_strip_forcing().unwrap();
        s.step(DT, |_| false).unwrap();
    }
    let mut faces = [[false; 2]; 3];
    let mut changed = false;
    for (u, v) in a.state().cut_wall_units().zip(b.state().cut_wall_units()) {
        let (u, v) = (u.unwrap(), v.unwrap());
        assert_eq!(u.stencil, v.stencil);
        assert_eq!(u.sample_cell, v.sample_cell);
        assert_eq!(u.sample_distance_m, v.sample_distance_m);
        assert_eq!(u.strip_fraction, v.strip_fraction);
        assert_eq!(u.normal_distance_m, v.normal_distance_m);
        if u.strip_fraction.iter().sum::<f64>() == 2. {
            let area = u.wall.area_vector_m2;
            let n = area.iter().position(|&d| d != 0.).unwrap();
            faces[n][usize::from(area[n] > 0.)] = true;
            // Depth covers 2, 1.6, 4/3 nominal layers along X, Y, Z.
            close(u.normal_distance_m, DEPTH / (2. * [2., 2., 1.][n]));
            changed |= u
                .shear_pa
                .into_iter()
                .zip(v.shear_pa)
                .any(|(x, y)| (x - y).abs() > 1e-10);
        }
    }
    assert!(faces.into_iter().flatten().all(|seen| seen));
    assert!(changed);
}

fn observed(cut: &CutCellGeometry, backend: PressureBackend) -> Simulation {
    let mut s = tapered(cut, backend, LIMIT);
    s.enable_wall_strip_forcing().unwrap();
    if backend.is_cuda() {
        s.enable_cuda_bulk(LIMIT).unwrap();
    }
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s.enable_wall_source_audit().unwrap();
    s
}

fn work(step: Step) -> [f64; 2] {
    let v = step.viscosity;
    [v.strip_source_work_j, v.strip_reset_work_j]
}

#[test]
fn cancelled_and_shortened_forcing_preserves_work_loads_and_source_response() {
    let cut = prism(LOW, HIGH);
    let mut flow = observed(&cut, CPU);
    let mut clean = observed(&cut, CPU);
    let bytes = flow.allocated_bytes();
    for request in [DT, 1., DT] {
        assert!(matches!(
            flow.step_with_open_wall_loads(request, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        same_state(&flow, &clean);
        assert_eq!(flow.wall_source_audit(), clean.wall_source_audit());
        assert_eq!(flow.last_report().map(work), clean.last_report().map(work));
        let (step, audit, patches) = flow.step_with_open_wall_loads(request, |_| false).unwrap();
        if step.generation == 1 {
            assert!(work(step).iter().all(|w| w.abs() > 1e-12));
        }
        if request == 1. {
            assert!(step.attempts > 1 && step.dt < request);
        }
        let (direct, expected, raw) = clean.step_with_open_wall_loads(step.dt, |_| false).unwrap();
        assert_eq!(direct.attempts, 1);
        assert_eq!(work(step), work(direct));
        assert_eq!(step.pressure_response, direct.pressure_response);
        assert_eq!(audit, expected);
        assert_eq!(patches, raw);
        assert_eq!(flow.wall_source_audit(), clean.wall_source_audit());
        same_state(&flow, &clean);
        check_sources(&flow, step);
        loads::check(&flow, step, audit, &patches);
        assert!(flow.state().uses_tapered_wall_strips());
        assert!(flow.uses_wall_strip_forcing());
        assert_eq!(flow.allocated_bytes(), bytes);
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn forced_transition_agrees_on_cpu_and_cuda() {
    let cut = prism(LOW, HIGH);
    let mut cpu = observed(&cut, CPU);
    let mut gpu = observed(&cut, PressureBackend::CudaMultigrid);
    for _ in 0..2 {
        let [a, b] = [&mut cpu, &mut gpu].map(|s| {
            let (step, audit, patches) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
            loads::check(s, step, audit, &patches);
            check_sources(s, step);
            work(step)
        });
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < 1e-11);
        }
        for axis in AXES {
            for (x, y) in cpu
                .state()
                .velocity(axis)
                .iter()
                .zip(gpu.state().velocity(axis))
            {
                assert!((x - y).abs() < 1e-9);
            }
        }
        for (x, y) in endpoint(&cpu)
            .into_iter()
            .flatten()
            .zip(endpoint(&gpu).into_iter().flatten())
        {
            assert!((x - y).abs() < 1e-9);
        }
    }
}
