//! The applied stencil, effective wall distance and solver lifecycle must agree.
use super::{
    Axis, Error, GridGeometry, RefinedCutCells, Simulation, VoxelMaterialPhysics, close, flow,
    prism,
};
use rheon::voxel_material::{
    AdaptiveCutCells, CutWallStencil, TemporalTolerance, VoxelMaterialStage as Stage,
    VoxelMaterialState as State,
};

fn model(phase: f64, mu: f64) -> Simulation {
    let grid = GridGeometry::new([12; 3], [0.125, 0.25, 0.125], [-1., 0., 0.]).unwrap();
    flow(
        &grid,
        &prism([-0.5, 0.9375, 0.5], [0., 1.8125, 1.]),
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            ..Default::default()
        },
        phase,
        mu,
    )
}

fn assert_default_samples(state: &State) {
    for units in state.cut_wall_units() {
        let u = units.unwrap();
        assert_eq!(u.stencil, CutWallStencil::FullCell);
        assert_eq!(u.normal_distance_m, u.sample_distance_m);
    }
}

#[test]
fn planar_requires_fresh_cuts_and_falls_back_for_mixed_and_inviscid_patches() {
    let mut sim = model(1., 0.01);
    let state = sim.state();
    let mut clear = Simulation::new(
        state.geometry().clone(),
        state.materials(),
        state.liquid_fraction(),
        sim.config(),
    )
    .unwrap();
    assert_eq!(
        clear.enable_planar_wall_traction(),
        Err(Error::UnsupportedPlanarTraction)
    );
    assert!(!clear.state().uses_planar_wall_traction());
    assert_default_samples(sim.state());
    sim.step(0.002, |_| false).unwrap();
    assert_eq!(
        sim.enable_planar_wall_traction(),
        Err(Error::UnsupportedPlanarTraction)
    );
    assert!(!sim.state().uses_planar_wall_traction());
    assert_default_samples(sim.state());

    for (phase, mu) in [(0.25, 0.01), (1., 0.)] {
        let mut enabled = model(phase, mu);
        let mut original = model(phase, mu);
        enabled.enable_planar_wall_traction().unwrap();
        for _ in 0..2 {
            enabled.step(0.002, |_| false).unwrap();
            original.step(0.002, |_| false).unwrap();
            assert!(enabled.state().uses_planar_wall_traction());
            assert_default_samples(enabled.state());
            assert_eq!(enabled.state().pressure(), original.state().pressure());
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                assert_eq!(
                    enabled.state().velocity(axis),
                    original.state().velocity(axis)
                );
            }
        }
    }
}

#[test]
fn effective_distance_drives_wall_units_on_both_sides_of_the_solid() {
    let mut sim = model(1., 0.01);
    let bytes = sim.allocated_bytes();
    sim.enable_planar_wall_traction().unwrap();
    assert_eq!(sim.allocated_bytes(), bytes);
    for _ in 0..2 {
        sim.step(0.002, |_| false).unwrap();
    }
    let state = sim.state();
    let mut found = [false; 3];
    for ((units, estimate), cubic) in state
        .cut_wall_units()
        .zip(state.cut_wall_shear_estimates())
        .zip(state.cut_wall_cubic_estimates())
    {
        let u = units.unwrap();
        assert_eq!(u.shear_pa, estimate.unwrap().matched_pa);
        assert_eq!(u.shear_pa, cubic.unwrap().matched_pa);
        let [a, b, c] = u.shear_pa;
        let friction = (a.hypot(b).hypot(c) / 4.).sqrt();
        close(u.friction_velocity_m_s, friction);
        close(
            u.y_plus.unwrap(),
            friction * u.normal_distance_m * 4. / 0.01,
        );
        match u.stencil {
            CutWallStencil::PlanarBlend { cut_weight } => {
                // Both Y walls have a wet fraction of 3/4. Their nominal cut
                // centres are a quarter cell from the surface.
                let ny = u.wall.area_vector_m2[1];
                assert_ne!(ny, 0.);
                found[usize::from(ny > 0.)] |= friction > 0.;
                close(cut_weight, 6. / 7.);
                close(u.sample_distance_m, 1.25 * 0.25);
                close(u.normal_distance_m, (1.25 - 6. / 7.) * 0.25);
            }
            CutWallStencil::PlanarExtrapolation => {
                found[2] = true;
                close(u.normal_distance_m, 0.0625);
                close(u.sample_distance_m, u.normal_distance_m);
            }
            CutWallStencil::FullCell => close(u.sample_distance_m, u.normal_distance_m),
        }
    }
    assert_eq!(found, [true; 3]);
}

#[test]
fn adaptive_half_steps_use_the_selected_traction_after_cancellation() {
    let build = || {
        let mut sim = model(1., 0.01);
        sim.enable_planar_wall_traction().unwrap();
        sim
    };
    let mut uniform = build();
    let mut adaptive = AdaptiveCutCells::new(
        build(),
        TemporalTolerance {
            phase_m3: 1.,
            speed_m_s: 1.,
            force_n: 1.,
            torque_n_m: 1.,
        },
    )
    .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            adaptive.step(0.002, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        let report = adaptive.step(0.002, |_| false).unwrap();
        for half in report.halves {
            uniform.step(half.dt, |_| false).unwrap();
        }
        assert!(adaptive.state().uses_planar_wall_traction());
        assert_eq!(adaptive.state().pressure(), uniform.state().pressure());
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            assert_eq!(
                adaptive.state().velocity(axis),
                uniform.state().velocity(axis)
            );
        }
    }
}

#[test]
fn child_replacement_and_retry_keep_the_parent_wall_operator() {
    let mut sim = model(1., 0.01);
    sim.enable_planar_wall_traction().unwrap();
    let mut flow = RefinedCutCells::new(sim, 2, 0).unwrap();
    flow.enable_adaptive_growth(4, 1e-12).unwrap();
    let initial = flow.block();
    flow.step(0.002, |_| false).unwrap();
    assert!(matches!(
        flow.step(0.002, |stage| stage == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(initial, flow.block());
    assert!(flow.fine().uses_planar_wall_traction());
    flow.step(0.002, |_| false).unwrap();
    assert_ne!(initial, flow.block());
    for state in [flow.coarse(), flow.fine()] {
        assert!(state.uses_planar_wall_traction());
        assert!(
            state
                .cut_wall_units()
                .any(|u| matches!(u.unwrap().stencil, CutWallStencil::PlanarBlend { .. }))
        );
    }
}

#[test]
fn a_phase_change_in_either_tangential_support_disables_the_whole_patch() {
    use rheon::voxel_material::PressureBackend;
    let sim = model(1., 0.01);
    let state = sim.state();
    let grid = state.geometry();
    let target = grid.cell_index([5, 7, 5]).unwrap();
    for changed in [
        [5, 7, 5],
        [6, 7, 5],
        [5, 8, 4],
        [5, 9, 5],
        [4, 9, 5],
        [5, 10, 5],
    ] {
        let mut phase = state.liquid_fraction().to_vec();
        phase[grid.cell_index(changed).unwrap()] = 0.;
        let mut run = Simulation::new_with_cut_cells(
            grid.clone(),
            state.materials(),
            &phase,
            sim.config(),
            Default::default(),
            PressureBackend::Multigrid,
            state.cut_cell_geometry().unwrap(),
        )
        .unwrap();
        run.enable_planar_wall_traction().unwrap();
        let sample = run
            .state()
            .cut_wall_units()
            .map(Result::unwrap)
            .find(|u| u.wall.cell == target && u.wall.area_vector_m2[1] > 0.)
            .unwrap();
        assert_eq!(
            matches!(sample.stencil, CutWallStencil::PlanarBlend { .. }),
            changed[1] == 10,
            "changed phase at {changed:?}"
        );
    }
}

#[test]
fn vanishing_slivers_lose_weight_and_missing_outer_support_uses_full_cells() {
    let grid = GridGeometry::new([12; 3], [1.; 3], [0.; 3]).unwrap();
    let wet = 1. / 4096.;
    for top in [8., 11.] {
        let mut run = flow(
            &grid,
            &prism([3.; 3], [8., top - wet, 8.]),
            Default::default(),
            1.,
            0.01,
        );
        run.enable_planar_wall_traction().unwrap();
        let mut count = 0;
        for row in run.state().cut_wall_units() {
            let u = row.unwrap();
            if u.wall.area_vector_m2[1] <= 0. {
                continue;
            }
            count += 1;
            close(u.sample_distance_m, 0.5 + wet);
            if top == 8. {
                let CutWallStencil::PlanarBlend { cut_weight } = u.stencil else {
                    panic!("unexpected stencil {:?}", u.stencil);
                };
                close(cut_weight, 2. * wet * (0.5 + wet) / (1. + wet));
                assert!((0.49..0.51).contains(&u.normal_distance_m));
            } else {
                assert_eq!(u.stencil, CutWallStencil::FullCell);
            }
        }
        assert!(count > 0);
    }
}
