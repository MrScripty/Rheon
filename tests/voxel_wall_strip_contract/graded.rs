//! Change the wall-normal resolution without relinquishing any strain rows.
use super::selection::{check_sources, close, fresh};
use super::*;
use rheon::voxel_material::WallStripFootprint;

const FINE: usize = 32;
const REDUCED: usize = 8;
const DEPTH: f64 = 0.11;
const CPU: PressureBackend = PressureBackend::Multigrid;

fn refine(p: WallStripFootprint) -> bool {
    // The two incoming Z columns at k=7 have different resolutions.
    p.positive && (p.tangent != Axis::Z || p.cells[1] / 256 < 8)
}

fn mixed(cut: &CutCellGeometry, backend: PressureBackend) -> Simulation {
    let mut s = fresh(cut, backend, LIMIT);
    s.enable_graded_edge_wall_strips_to_depth(FINE, REDUCED, DEPTH, refine)
        .unwrap();
    assert_eq!(s.wall_strip_columns(), 316);
    // Negative planes contribute 158 columns. The positive X and Y
    // planes each have three reduced Z links in every complete row.
    assert_eq!(s.wall_strip_reduced_columns(), 158 + 3 * (6 + 5));
    assert_eq!(s.wall_strip_excluded(), 0);
    assert_eq!(s.wall_strip_conflicts(), 0);
    s
}

fn instrument(s: &mut Simulation, backend: PressureBackend) {
    s.enable_wall_strip_forcing().unwrap();
    if backend.is_cuda() {
        s.enable_cuda_bulk(LIMIT).unwrap();
    }
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s.enable_wall_source_audit().unwrap();
}

#[test]
fn constant_grades_reproduce_the_corresponding_uniform_solve() {
    let cut = prism(LOW, HIGH);
    for (fine, count) in [(false, REDUCED), (true, FINE)] {
        let mut graded = fresh(&cut, CPU, LIMIT);
        let mut uniform = fresh(&cut, CPU, LIMIT);
        uniform
            .enable_edge_wall_strips_to_depth(count, DEPTH)
            .unwrap();
        graded
            .enable_graded_edge_wall_strips_to_depth(FINE, REDUCED, DEPTH, |_| fine)
            .unwrap();
        assert_eq!(graded.state().wall_strip_subdivisions(), Some(FINE));
        assert_eq!(graded.state().wall_strip_depth_m(), Some(DEPTH));
        assert_eq!(graded.wall_strip_columns(), uniform.wall_strip_columns());
        assert_eq!(
            graded.wall_strip_reduced_columns(),
            if fine { 0 } else { 316 }
        );
        assert_eq!(graded.wall_strip_excluded(), 0);
        for s in [&mut graded, &mut uniform] {
            instrument(s, CPU);
        }
        for _ in 0..2 {
            let (a, audit, patches) = graded.step_with_open_wall_loads(DT, |_| false).unwrap();
            let (b, control, reference) = uniform.step_with_open_wall_loads(DT, |_| false).unwrap();
            assert_eq!(a.pressure_response, b.pressure_response);
            assert_eq!(graded.wall_source_audit(), uniform.wall_source_audit());
            assert_eq!(graded.wall_strip_audit(), uniform.wall_strip_audit());
            assert_eq!(patches, reference);
            assert_eq!(audit, control);
            same_state(&graded, &uniform);
        }
    }
}

#[test]
fn grading_visits_exactly_the_surviving_slot_pairs_in_geometry_order() {
    let cut = edge::slot(&GridGeometry::new([16; 3], H, [0.; 3]).unwrap());
    let mut all = fresh(&cut, CPU, LIMIT);
    let mut graded = fresh(&cut, CPU, LIMIT);
    let mut pairs = Vec::new();
    all.enable_selected_edge_wall_strips_to_depth(FINE, DEPTH, |p| {
        pairs.push(p);
        true
    })
    .unwrap();
    let mut expected = pairs.into_iter();
    graded
        .enable_graded_edge_wall_strips_to_depth(FINE, 2, DEPTH, |p| {
            assert_eq!(Some(p), expected.next());
            p.positive
        })
        .unwrap();
    assert_eq!(expected.next(), None);
    assert_eq!(graded.wall_strip_columns(), 308);
    assert_eq!(graded.wall_strip_reduced_columns(), 154);
    assert_eq!(graded.wall_strip_conflicts(), 231);
    assert_eq!(graded.wall_strip_excluded(), 0);
}

#[test]
fn mixed_spacing_preserves_coverage_and_uses_the_coarsest_contact() {
    let cut = prism(LOW, HIGH);
    let mut graded = mixed(&cut, CPU);
    let uniform = |count| {
        let mut s = fresh(&cut, CPU, LIMIT);
        s.enable_edge_wall_strips_to_depth(count, DEPTH).unwrap();
        s
    };
    let mut low = uniform(REDUCED);
    let mut high = uniform(FINE);
    let slots = graded.wall_strip_profile_scalars();
    assert!(low.wall_strip_profile_scalars() < slots && slots < high.wall_strip_profile_scalars());
    assert!(graded.allocated_bytes() < high.allocated_bytes());
    // Before any velocity updates, all columns see the same bulk state.
    // First-interval shear on a component with two like contacts must
    // match the uniform simulation at that resolution.
    let first = |s: &mut Simulation| {
        s.enable_wall_strip_forcing().unwrap();
        s.step_with_open_wall_loads(DT, |_| false).unwrap().2
    };
    let (coarse, fine, loads) = (first(&mut low), first(&mut high), first(&mut graded));
    let mut changed = [false; 2];
    let mut transitions = 0;
    for (i, (a, b)) in graded
        .state()
        .cut_wall_units()
        .zip(high.state().cut_wall_units())
        .enumerate()
    {
        let (u, v) = (a.unwrap(), b.unwrap());
        assert_eq!(u.strip_fraction, v.strip_fraction);
        if u.strip_fraction.iter().sum::<f64>() != 2. {
            continue;
        }
        let area = u.wall.area_vector_m2;
        let n = area.iter().position(|&x| x != 0.).unwrap();
        let positive = area[n] > 0.;
        let k = u.wall.cell / 256;
        let reduced = !positive || (n != 2 && k >= 7);
        let count = if reduced { REDUCED } else { FINE };
        close(u.normal_distance_m, H[n] / (2. * count as f64));
        for d in [(n + 1) % 3, (n + 2) % 3] {
            if positive && d == 2 && k == 7 {
                // Each Z link supplies half its stress to both neighbours.
                // Cell 5 has only the outgoing link. Subtract its change
                // from cell 6's to recover the 6→7 link in isolation.
                let delta = |offset: usize| {
                    let cell = u.wall.cell - offset * 256;
                    let j = cut.walls().iter().position(|w| w.cell == cell).unwrap();
                    fine[j].shear_pa[d] - coarse[j].shear_pa[d]
                };
                close(
                    loads[i].shear_pa[d],
                    coarse[i].shear_pa[d] + delta(1) - delta(2),
                );
                transitions += 1;
                continue;
            }
            let full = positive && (d != 2 || k < 7);
            let expected = if full { &fine } else { &coarse };
            close(loads[i].shear_pa[d], expected[i].shear_pa[d]);
            changed[usize::from(full)] |=
                (coarse[i].shear_pa[d] - fine[i].shear_pa[d]).abs() > 1e-8;
        }
    }
    assert!(transitions > 0 && changed == [true; 2]);
}

#[test]
fn invalid_grades_and_a_short_budget_leave_the_configuration_reusable() {
    let cut = prism(LOW, HIGH);
    let limit = mixed(&cut, CPU).allocated_bytes() - 1;
    let mut s = fresh(&cut, CPU, limit);
    let before = s.allocated_bytes();
    for (fine, reduced) in [(0, 0), (32, 1), (2, 2), (8, 9), (33, 2), (32, usize::MAX)] {
        assert_eq!(
            s.enable_graded_edge_wall_strips_to_depth(fine, reduced, DEPTH, refine),
            Err(Error::UnsupportedWallStrips)
        );
    }
    assert!(matches!(
        s.enable_graded_edge_wall_strips_to_depth(FINE, REDUCED, 1., refine),
        Err(Error::InvalidWallStripDepth { .. })
    ));
    assert!(matches!(
        s.enable_graded_edge_wall_strips_to_depth(FINE, REDUCED, DEPTH, refine),
        Err(Error::BufferLimit { .. })
    ));
    assert_eq!(s.allocated_bytes(), before);
    assert_eq!(s.wall_strip_profile_scalars(), 0);
    assert_eq!(s.wall_strip_reduced_columns(), 0);
    assert!(!s.state().uses_wall_strips() && !s.state().uses_planar_wall_traction());
    s.enable_edge_wall_strips_to_depth(REDUCED, DEPTH).unwrap();
    assert_eq!(
        s.enable_graded_edge_wall_strips_to_depth(FINE, REDUCED, DEPTH, refine),
        Err(Error::UnsupportedWallStrips)
    );
}

#[test]
fn cancelled_and_shortened_steps_preserve_both_profile_histories() {
    let cut = prism(LOW, HIGH);
    let mut a = mixed(&cut, CPU);
    let mut b = mixed(&cut, CPU);
    for s in [&mut a, &mut b] {
        instrument(s, CPU);
    }
    let bytes = a.allocated_bytes();
    for request in [DT, 1., DT] {
        assert!(matches!(
            a.step(request, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        same_state(&a, &b);
        assert_eq!(a.wall_source_audit(), b.wall_source_audit());
        let (step, audit, patches) = a.step_with_open_wall_loads(request, |_| false).unwrap();
        if request == 1. {
            assert!(step.attempts > 1);
        }
        let control = b.step(step.dt, |_| false).unwrap();
        assert_eq!(step.pressure_response, control.pressure_response);
        assert_eq!(a.wall_source_audit(), b.wall_source_audit());
        assert_eq!(a.allocated_bytes(), bytes);
        same_state(&a, &b);
        check_sources(&a, step);
        loads::check(&a, step, audit, &patches);
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn graded_velocities_and_shear_agree_on_cpu_and_cuda() {
    let cut = prism(LOW, HIGH);
    let gpu = PressureBackend::CudaMultigrid;
    let mut a = mixed(&cut, CPU);
    let mut b = mixed(&cut, gpu);
    instrument(&mut a, CPU);
    instrument(&mut b, gpu);
    for _ in 0..2 {
        for s in [&mut a, &mut b] {
            let step = s.step(DT, |_| false).unwrap();
            check_sources(s, step);
        }
        for axis in AXES {
            for (x, y) in a
                .state()
                .velocity(axis)
                .iter()
                .zip(b.state().velocity(axis))
            {
                assert!((x - y).abs() < 1e-9);
            }
        }
        for (x, y) in endpoint(&a)
            .into_iter()
            .flatten()
            .zip(endpoint(&b).into_iter().flatten())
        {
            assert!((x - y).abs() < 1e-9);
        }
    }
}
