//! Physical depth changes only the velocity partition of accepted columns.
use super::*;

fn fresh(cut: &CutCellGeometry, limit: usize) -> Simulation {
    let mut s = model(
        cut,
        PressureBackend::Multigrid,
        limit,
        MU,
        1.,
        openings(true, 1.),
    );
    s.enable_integrated_inlet_ramp(2.5 * DT).unwrap();
    s
}

#[test]
fn shallowest_column_limits_depth_before_profiles_are_published() {
    let cut = prism(LOW, HIGH);
    let mut solver = fresh(&cut, LIMIT);
    let before = solver.allocated_bytes();
    // The high X face has the shallowest reach on this anisotropic grid.
    let max = H[0] * (3. - HIGH[0].fract());
    for depth in [0., -0.01, f64::INFINITY, f64::NAN, max + 1e-8] {
        let error = solver
            .enable_edge_wall_strips_to_depth(32, depth)
            .unwrap_err();
        assert!(
            matches!(error, Error::InvalidWallStripDepth {max_m} if (max_m-max).abs() < 1e-14),
            "{error}"
        );
        assert_eq!(solver.allocated_bytes(), before);
        assert!(!solver.state().uses_planar_wall_traction());
        assert_eq!(solver.state().wall_strip_depth_m(), None);
        assert_eq!(solver.wall_strip_columns(), 0);
    }
    solver.enable_edge_wall_strips_to_depth(32, max).unwrap();
    assert_eq!(solver.state().wall_strip_depth_m(), Some(max));
    let full = solver.allocated_bytes();
    let mut tight = fresh(&cut, full - 1);
    assert!(matches!(tight.enable_edge_wall_strips_to_depth(32, max),
        Err(Error::BufferLimit {required, limit}) if required == limit+1));
    assert_eq!(tight.allocated_bytes(), before);
    assert_eq!(tight.state().wall_strip_depth_m(), None);
    tight.enable_edge_wall_strips_to_depth(32, 0.02).unwrap();
    assert!(tight.allocated_bytes() < full);
    assert_eq!(tight.wall_strip_columns(), solver.wall_strip_columns());
    assert_eq!(tight.wall_strip_conflicts(), solver.wall_strip_conflicts());
}

#[test]
fn first_layer_distance_tracks_physical_depth_on_both_sides_of_every_axis() {
    let cut = prism(LOW, HIGH);
    let mut baseline = fresh(&cut, LIMIT);
    baseline.enable_edge_wall_strips(SPLIT).unwrap();
    assert_eq!(baseline.state().wall_strip_depth_m(), None);
    let shares = |s: &Simulation| {
        s.state()
            .cut_wall_units()
            .map(|unit| unit.unwrap().strip_fraction)
            .collect::<Vec<_>>()
    };
    let expected = shares(&baseline);
    for depth in [0.011, 0.035, 0.11] {
        let mut solver = fresh(&cut, LIMIT);
        solver
            .enable_edge_wall_strips_to_depth(SPLIT, depth)
            .unwrap();
        assert_eq!(shares(&solver), expected);
        assert_eq!(solver.wall_strip_columns(), baseline.wall_strip_columns());
        let mut faces = [[0; 2]; 3];
        for unit in solver.state().cut_wall_units() {
            let unit = unit.unwrap();
            if unit.strip_fraction.iter().sum::<f64>() != 2. {
                continue;
            }
            let area = unit.wall.area_vector_m2;
            let n = area.iter().position(|&a| a != 0.).unwrap();
            let high = area[n] > 0.;
            let wet = if high {
                1. - HIGH[n].fract()
            } else {
                LOW[n].fract()
            };
            let length = depth.min(wet * H[n]);
            let count = (SPLIT as f64 * length / H[n]).round().max(1.);
            assert!((unit.normal_distance_m - length / (2. * count)).abs() < 1e-14);
            faces[n][usize::from(high)] += 1;
        }
        assert!(faces.into_iter().flatten().all(|n| n > 0));
    }
}

#[test]
fn cut_inside_a_parent_preserves_load_work_and_retry_contracts() {
    let cut = prism(LOW, HIGH);
    let build = || {
        let mut s = fresh(&cut, LIMIT);
        s.enable_wall_strips_to_depth(SPLIT, 0.082).unwrap();
        s.enable_cut_pressure_response(Axis::X, |wall| wall.area_vector_m2[0] < 0., || false)
            .unwrap();
        s.enable_wall_strip_audit().unwrap();
        s
    };
    let mut flow = build();
    let mut clean = build();
    let size = flow.allocated_bytes();
    for dt in [DT, 1., DT] {
        assert!(matches!(
            flow.step_with_open_wall_loads(dt, |s| s == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(flow.wall_strip_audit(), clean.wall_strip_audit());
        same_state(&flow, &clean);
        let (step, audit, loads) = flow.step_with_open_wall_loads(dt, |_| false).unwrap();
        if dt == 1. {
            assert!(step.attempts > 1);
        }
        let (direct, expected, patches) =
            clean.step_with_open_wall_loads(step.dt, |_| false).unwrap();
        assert_eq!(step.pressure_response, direct.pressure_response);
        assert_eq!(flow.wall_strip_audit(), clean.wall_strip_audit());
        assert_eq!(loads, patches);
        assert_eq!(audit, expected);
        same_state(&flow, &clean);
        loads::check(&flow, step, audit, &loads);
        assert_eq!(flow.allocated_bytes(), size);
        assert_eq!(flow.state().wall_strip_depth_m(), Some(0.082));
    }
    assert_eq!(
        flow.enable_wall_strips_to_depth(SPLIT, 0.01),
        Err(Error::UnsupportedWallStrips)
    );
}
