//! Compare regions with the analytical footprint areas and patch reactions.
use super::*;
use rheon::voxel_material::WallStripRegion;

fn monitored(cut: &CutCellGeometry, edges: bool, limit: usize) -> Simulation {
    let mut sim = model(
        cut,
        PressureBackend::Multigrid,
        limit,
        MU,
        1.,
        openings(true, 1.),
    );
    sim.enable_integrated_inlet_ramp(2.5 * DT).unwrap();
    if edges {
        sim.enable_edge_wall_strips(SPLIT).unwrap();
    } else {
        sim.enable_wall_strips(SPLIT).unwrap();
    }
    sim.enable_cut_pressure_response(Axis::X, |w| w.area_vector_m2[0] < 0., || false)
        .unwrap();
    sim
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a:e} vs {b:e}");
}

#[test]
fn each_wall_has_two_tangential_area_shares_and_one_shear_force() {
    let cut = prism(LOW, HIGH);
    for edges in [false, true] {
        let mut sim = monitored(&cut, edges, LIMIT);
        sim.enable_wall_strip_audit().unwrap();
        let (step, _, loads) = sim.step_with_open_wall_loads(DT, |_| false).unwrap();
        let response = step.pressure_response.unwrap();
        for (n, rows) in sim.wall_strip_audit().unwrap().iter().enumerate() {
            let [refined, edge, margin, conflict, other] = *rows;
            let a = (n + 1) % 3;
            let b = (n + 2) % 3;
            let eligible = |inset: f64| {
                let span = |d: usize| HIGH[d].floor() - LOW[d].ceil() - 2. * inset;
                let (u, v) = (span(a), span(b));
                2. * H[a] * H[b] * ((u - 1.) * v + u * (v - 1.))
            };
            let total = 4. * H[a] * H[b] * (HIGH[a] - LOW[a]) * (HIGH[b] - LOW[b]);
            close(refined.area_m2, eligible(if edges { 0. } else { 1. }));
            close(edge.area_m2, total - eligible(0.));
            close(margin.area_m2, eligible(0.) - refined.area_m2);
            assert_eq!(conflict, WallStripRegion::default());
            assert_eq!(other, WallStripRegion::default());
            if edges {
                assert_eq!(margin, WallStripRegion::default());
            }
            for d in 0..3 {
                let expected = loads
                    .iter()
                    .zip(cut.walls())
                    .map(|(load, w)| load.shear_pa[d] * w.area_vector_m2[n].abs())
                    .sum();
                close(rows.iter().map(|r| r.shear_n[d]).sum(), expected);
            }
            close(refined.pressure_n, response.strip_wall_n[n]);
            close(edge.pressure_n + margin.pressure_n, response.fallback_n[n]);
            assert!(edge.pressure_n.abs() > 1e-10);
            if !edges {
                assert!(margin.pressure_n.abs() > 1e-10);
            }
        }
    }
}

#[test]
fn cancellation_and_shortening_never_publish_a_rejected_partition() {
    let cut = prism(LOW, HIGH);
    let mut a = monitored(&cut, true, LIMIT);
    let mut b = monitored(&cut, true, LIMIT);
    let mut control = monitored(&cut, true, LIMIT);
    a.enable_wall_strip_audit().unwrap();
    b.enable_wall_strip_audit().unwrap();
    let mut previous = None;
    for interval in [DT, 1., DT] {
        assert!(matches!(
            a.step(interval, |s| s == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(a.wall_strip_audit().copied(), previous);
        let r = a.step(interval, |_| false).unwrap();
        if interval == 1. {
            assert!(r.attempts > 1);
        }
        let direct = b.step(r.dt, |_| false).unwrap();
        let plain = control.step(r.dt, |_| false).unwrap();
        assert_eq!(r.pressure_response, direct.pressure_response);
        assert_eq!(r.pressure_response, plain.pressure_response);
        assert_eq!(a.wall_strip_audit(), b.wall_strip_audit());
        assert!(control.wall_strip_audit().is_none());
        same_state(&a, &control);
        previous = a.wall_strip_audit().copied();
        assert!(previous.is_some());
    }
}

#[test]
fn setup_requires_both_models_and_checks_temporary_storage_before_publication() {
    let cut = prism(LOW, HIGH);
    let mut plain = ramped(&cut, PressureBackend::Multigrid);
    assert_eq!(
        plain.enable_wall_strip_audit(),
        Err(Error::UnsupportedWallStripAudit)
    );
    let mut sim = monitored(&cut, false, LIMIT);
    let before = sim.allocated_bytes();
    sim.enable_wall_strip_audit().unwrap();
    let after = sim.allocated_bytes();
    assert!(after >= before + 2 * 15 * size_of::<WallStripRegion>());
    assert_eq!(
        sim.enable_wall_strip_audit(),
        Err(Error::UnsupportedWallStripAudit)
    );
    assert_eq!(sim.allocated_bytes(), after);
    let mut tight = monitored(&cut, false, after);
    // The geometric classification needs temporary sorted wall indices.
    assert!(matches!(
        tight.enable_wall_strip_audit(),
        Err(Error::BufferLimit { .. })
    ));
    assert_eq!(tight.allocated_bytes(), before);
    assert!(
        tight
            .step(DT, |_| false)
            .unwrap()
            .pressure_response
            .is_some()
    );
    assert!(tight.wall_strip_audit().is_none());
}
