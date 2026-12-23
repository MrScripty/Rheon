//! Public contract for a minimum layer count in the first partially wet parent.
use super::selection::{check_sources, close, fresh};
use super::*;

const FINE: usize = 16;
const REDUCED: usize = 8;
const SHALLOW: f64 = 1. / 128.;
const DEEP: f64 = 0.085;
const CPU: PressureBackend = PressureBackend::Multigrid;

fn graded(
    cut: &CutCellGeometry,
    backend: PressureBackend,
    depth: f64,
    minimum: usize,
) -> Simulation {
    let mut s = fresh(cut, backend, LIMIT);
    s.enable_graded_edge_wall_strips_to_depth_with_minimum(FINE, REDUCED, depth, minimum, |p| {
        p.positive
    })
    .unwrap();
    assert_eq!(s.state().wall_strip_minimum_first_layers(), Some(minimum));
    assert_eq!(s.state().wall_strip_depth_m(), Some(depth));
    assert_eq!(s.state().wall_strip_subdivisions(), Some(FINE));
    assert_eq!(2 * s.wall_strip_reduced_columns(), s.wall_strip_columns());
    s
}

fn observe(s: &mut Simulation, backend: PressureBackend) {
    s.enable_wall_strip_forcing().unwrap();
    if backend.is_cuda() {
        s.enable_cuda_bulk(LIMIT).unwrap();
    }
    s.enable_applied_pressure_response(Axis::X, || false)
        .unwrap();
    s.enable_wall_source_audit().unwrap();
}

fn identical(mut a: Simulation, mut b: Simulation) {
    assert_eq!(a.wall_strip_columns(), b.wall_strip_columns());
    assert_eq!(
        a.wall_strip_profile_scalars(),
        b.wall_strip_profile_scalars()
    );
    for (u, v) in a.state().cut_wall_units().zip(b.state().cut_wall_units()) {
        let (u, v) = (u.unwrap(), v.unwrap());
        assert_eq!(u.strip_fraction, v.strip_fraction);
        assert_eq!(u.normal_distance_m, v.normal_distance_m);
    }
    observe(&mut a, CPU);
    observe(&mut b, CPU);
    for _ in 0..2 {
        let (step, audit, loads) = a.step_with_open_wall_loads(DT, |_| false).unwrap();
        let (other, budget, expected) = b.step_with_open_wall_loads(DT, |_| false).unwrap();
        assert_eq!(audit, budget);
        assert_eq!(loads, expected);
        assert_eq!(step.pressure_response, other.pressure_response);
        assert_eq!(a.wall_source_audit(), b.wall_source_audit());
        same_state(&a, &b);
    }
}

#[test]
fn one_reproduces_the_default_and_full_first_parents_ignore_the_minimum() {
    for (cut, minimum) in [(prism(LOW, HIGH), 1), (prism([4.; 3], [11.; 3]), REDUCED)] {
        let mut baseline = fresh(&cut, CPU, LIMIT);
        assert_eq!(baseline.state().wall_strip_minimum_first_layers(), None);
        baseline
            .enable_graded_edge_wall_strips_to_depth(FINE, REDUCED, SHALLOW, |p| p.positive)
            .unwrap();
        assert_eq!(baseline.state().wall_strip_minimum_first_layers(), Some(1));
        let explicit = graded(&cut, CPU, SHALLOW, minimum);
        assert!(explicit.wall_strip_columns() > 0);
        assert_eq!(baseline.allocated_bytes(), explicit.allocated_bytes());
        identical(baseline, explicit);
    }
}

#[test]
fn shallow_depth_preserves_the_unsplit_tail_and_matches_equal_physical_layers() {
    let cut = prism(LOW, HIGH);
    let s = graded(&cut, CPU, SHALLOW, 2);
    // The requested depth ends inside the first wet parent on all six
    // faces. Each column stores two fine layers, its remaining tail and
    // two intact following parents. The outermost neighbour has no mode.
    assert_eq!(s.wall_strip_columns(), 316);
    assert_eq!(s.wall_strip_profile_scalars(), 5 * 316);
    let mut uniform = fresh(&cut, CPU, LIMIT);
    // With 19 subdivisions the ratios on X,Y,Z are 19/8, 19/10,
    // and 19/12. All round to two without invoking a minimum.
    uniform
        .enable_edge_wall_strips_to_depth(19, SHALLOW)
        .unwrap();
    assert_eq!(uniform.state().wall_strip_minimum_first_layers(), Some(1));
    identical(s, uniform);
}

#[test]
fn both_grades_raise_only_short_first_layers_without_coarsening_finer_ones() {
    let cut = prism(LOW, HIGH);
    let baseline = graded(&cut, CPU, DEEP, 1);
    let s = graded(&cut, CPU, DEEP, REDUCED);
    // Negative walls use 8 subdivisions, positive walls use 16.
    // First wet counts before the floor are X (4,6), Y (2,8), Z (5,12).
    // The complete footprints form two 6×6 and four 5×6 rectangles.
    let extra = 60 * (4 + 2) + 49 * (6 + 3);
    assert_eq!(
        s.wall_strip_profile_scalars(),
        baseline.wall_strip_profile_scalars() + extra
    );
    let mut faces = [[0; 2]; 3];
    for (old, new) in baseline
        .state()
        .cut_wall_units()
        .zip(s.state().cut_wall_units())
    {
        let old = old.unwrap();
        let new = new.unwrap();
        assert_eq!(old.strip_fraction, new.strip_fraction);
        if new.strip_fraction.iter().sum::<f64>() != 2. {
            continue;
        }
        let area = new.wall.area_vector_m2;
        let n = area.iter().position(|&v| v != 0.).unwrap();
        let side = usize::from(area[n] > 0.);
        let wet = [[0.5, 0.375], [0.25, 0.5], [0.625, 0.75]][n][side];
        let count = [[8., 8.], [8., 8.], [8., 12.]][n][side];
        close(new.normal_distance_m, H[n] * wet / (2. * count));
        faces[n][side] += 1;
    }
    assert!(faces.into_iter().flatten().all(|count| count > 0));
}

#[test]
fn invalid_minimum_and_short_budget_roll_back_before_publication() {
    let cut = prism(LOW, HIGH);
    let bytes = graded(&cut, CPU, SHALLOW, REDUCED).allocated_bytes();
    let mut s = fresh(&cut, CPU, bytes - 1);
    let initial = s.allocated_bytes();
    for minimum in [0, REDUCED + 1, usize::MAX] {
        assert_eq!(
            s.enable_graded_edge_wall_strips_to_depth_with_minimum(
                FINE,
                REDUCED,
                SHALLOW,
                minimum,
                |_| panic!("invalid minimum reached selector"),
            ),
            Err(Error::UnsupportedWallStrips)
        );
    }
    let configure = |s: &mut Simulation, minimum| {
        s.enable_graded_edge_wall_strips_to_depth_with_minimum(
            FINE,
            REDUCED,
            SHALLOW,
            minimum,
            |p| p.positive,
        )
    };
    assert!(matches!(configure(&mut s, REDUCED),
        Err(Error::BufferLimit { required, limit }) if required == limit+1));
    assert_eq!(s.allocated_bytes(), initial);
    assert_eq!(s.state().wall_strip_minimum_first_layers(), None);
    assert_eq!(s.wall_strip_columns(), 0);
    assert_eq!(s.wall_strip_profile_scalars(), 0);
    assert!(!s.state().uses_planar_wall_traction());
    configure(&mut s, 1).unwrap();
    assert_eq!(configure(&mut s, 2), Err(Error::UnsupportedWallStrips));
    assert_eq!(s.state().wall_strip_minimum_first_layers(), Some(1));
    let mut exact = fresh(&cut, CPU, bytes);
    configure(&mut exact, REDUCED).unwrap();
    assert_eq!(exact.allocated_bytes(), bytes);
}

#[test]
fn cancelled_interval_preserves_the_accepted_profiles_and_source_response() {
    let cut = prism(LOW, HIGH);
    let mut flow = graded(&cut, CPU, DEEP, REDUCED);
    let mut clean = graded(&cut, CPU, DEEP, REDUCED);
    observe(&mut flow, CPU);
    observe(&mut clean, CPU);
    let bytes = flow.allocated_bytes();
    for _ in 0..2 {
        assert!(matches!(
            flow.step(DT, |s| s == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        same_state(&flow, &clean);
        assert_eq!(flow.wall_source_audit(), clean.wall_source_audit());
        let (step, audit, patches) = flow.step_with_open_wall_loads(DT, |_| false).unwrap();
        let reference = clean.step(DT, |_| false).unwrap();
        assert_eq!(step.pressure_response, reference.pressure_response);
        assert_eq!(flow.wall_source_audit(), clean.wall_source_audit());
        same_state(&flow, &clean);
        check_sources(&flow, step);
        loads::check(&flow, step, audit, &patches);
        assert_eq!(flow.allocated_bytes(), bytes);
        assert_eq!(
            flow.state().wall_strip_minimum_first_layers(),
            Some(REDUCED)
        );
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn wet_minimum_velocities_and_wall_stress_agree_on_cpu_and_cuda() {
    let cut = prism(LOW, HIGH);
    let gpu = PressureBackend::CudaMultigrid;
    let mut a = graded(&cut, CPU, DEEP, REDUCED);
    let mut b = graded(&cut, gpu, DEEP, REDUCED);
    observe(&mut a, CPU);
    observe(&mut b, gpu);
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
