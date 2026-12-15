use super::*;
use rheon::{
    SolidBox,
    voxel_material::{
        AdaptiveCutCells, RefinedCutCells, SolidMotion, TemporalTolerance, ThermalConfig,
        ThermalInput, VoxelConstituents,
    },
};

fn unchanged(s: &mut Simulation, subdivisions: usize) {
    let bytes = s.allocated_bytes();
    let generation = s.state().generation();
    assert_eq!(
        s.enable_wall_strips(subdivisions),
        Err(Error::UnsupportedWallStrips)
    );
    assert_eq!(s.allocated_bytes(), bytes);
    assert_eq!(s.state().generation(), generation);
    assert_eq!(s.wall_strip_columns(), 0);
    assert_eq!(s.wall_strip_conflicts(), 0);
    assert!(!s.state().uses_wall_strips());
    assert!(!s.state().uses_planar_wall_traction());
}

#[test]
fn both_profiles_and_interval_patches_are_charged_before_publication() {
    let cut = prism(LOW, HIGH);
    let build = |limit| {
        model(
            &cut,
            PressureBackend::Multigrid,
            limit,
            MU,
            1.,
            openings(false, 1.),
        )
    };
    let mut s = build(LIMIT);
    let base = s.allocated_bytes();
    let state_bytes = s.state().allocated_bytes();
    for n in [0, 1, 33, usize::MAX] {
        unchanged(&mut s, n);
    }
    s.enable_wall_strips(32).unwrap();
    assert!(s.state().uses_wall_strips() && s.state().uses_planar_wall_traction());
    let total = s.allocated_bytes();
    // Each column has at least two full parents split 32 ways and a
    // wet layer. Accepted and trial deviations cannot alias each other.
    let profile = s.state().allocated_bytes() - state_bytes;
    assert!(profile >= s.wall_strip_columns() * 65 * size_of::<f64>());
    assert!(total >= base + 2 * profile);
    assert_eq!(s.enable_wall_strips(2), Err(Error::UnsupportedWallStrips));
    assert_eq!(s.allocated_bytes(), total);

    let mut tight = build(total - 1);
    assert!(matches!(
        tight.enable_wall_strips(32),
        Err(Error::BufferLimit {required,limit}) if required == limit+1
    ));
    assert_eq!(tight.allocated_bytes(), base);
    assert!(!tight.state().uses_wall_strips() && !tight.state().uses_planar_wall_traction());
    assert_eq!(tight.wall_strip_columns(), 0);
    tight.enable_wall_strips(2).unwrap();
    assert!(tight.allocated_bytes() < total);

    let mut exact = build(total);
    exact.enable_wall_strips(32).unwrap();
    assert_eq!(exact.allocated_bytes(), total);
    let patches = cut.walls().len() * size_of::<CutWallLoad>();
    assert!(matches!(
        exact.step_with_open_wall_loads(DT, |_| false),
        Err(Error::BufferLimit {required, limit}) if required == total+patches && limit == total
    ));
    assert!(exact.last_report().is_none());
    exact.step(DT, |_| false).unwrap();
    assert_eq!(exact.allocated_bytes(), total);
}

#[test]
fn require_eligible_wall_one_pure_phase_and_matching_reservoirs() {
    let cut = prism(LOW, HIGH);
    let build = |mu, phase, reservoir| {
        model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            mu,
            phase,
            openings(false, reservoir),
        )
    };
    for (mu, phase, reservoir) in [(0., 1., 1.), (MU, 0.5, 1.), (MU, 1., 0.), (MU, 0., 1.)] {
        unchanged(&mut build(mu, phase, reservoir), SPLIT);
    }
    let mut gas = build(MU, 0., 0.);
    gas.enable_wall_strips(2).unwrap();
    assert!(gas.wall_strip_columns() > 0);
    let mut late = build(MU, 1., 1.);
    late.step(DT, |_| false).unwrap();
    unchanged(&mut late, SPLIT);

    let tiny = prism([6.; 3], [9.; 3]);
    unchanged(
        &mut model(
            &tiny,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            1.,
            OpenBoundaries::default(),
        ),
        SPLIT,
    );
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    let phases = vec![1.; grid.cell_len()];
    let mut mixed = phases.clone();
    mixed[1] = 0.; // distant from all columns and at equal density
    let temperature = vec![300.; grid.cell_len()];
    let heat = Physics {
        thermal: Some(ThermalInput {
            temperature_kelvin: &temperature,
            config: ThermalConfig {
                specific_heat_j_kg_k: [1.; 2],
                conductivity_w_m_k: [0.1; 2],
                wall_temperature_kelvin: [[None; 2]; 3],
            },
        }),
        ..Default::default()
    };
    let diffusion = Physics {
        constituents: VoxelConstituents::MiscibleLiquids {
            diffusivity_m2_s: 0.01,
        },
        ..Default::default()
    };
    for (phase, physics) in [
        (&mixed, Physics::default()),
        (&phases, heat),
        (&phases, diffusion),
    ] {
        let mut s = Simulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            phase,
            config(LIMIT),
            physics,
            PressureBackend::Multigrid,
            &cut,
        )
        .unwrap();
        unchanged(&mut s, SPLIT);
    }
    let solid = SolidBox::new(grid, [4; 3], [10; 3]).unwrap();
    for (solid_box, solid_motion) in [
        (None, SolidMotion::Fixed),
        (Some(solid), SolidMotion::Fixed),
        (
            Some(solid),
            SolidMotion::Prescribed {
                initial_velocity_m_s: [0.; 3],
                acceleration_m_s2: [0.1, 0., 0.],
            },
        ),
    ] {
        let mut box_flow = Simulation::new_with_physics(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &phases,
            config(LIMIT),
            Physics {
                solid_box,
                solid_motion,
                periodic_axes: [true, false, false],
                ..Default::default()
            },
        )
        .unwrap();
        unchanged(&mut box_flow, SPLIT);
    }
}

#[test]
fn temporal_doubling_and_nested_grids_cannot_drop_the_wall_state() {
    let cut = prism(LOW, HIGH);
    let build = || {
        let mut s = model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            1.,
            OpenBoundaries::default(),
        );
        s.enable_wall_strips(SPLIT).unwrap();
        s
    };
    let tolerance = TemporalTolerance {
        phase_m3: 1.,
        speed_m_s: 1.,
        force_n: 1.,
        torque_n_m: 1.,
    };
    assert!(matches!(
        AdaptiveCutCells::new(build(), tolerance),
        Err(Error::UnsupportedAdaptiveModel)
    ));
    assert!(matches!(
        RefinedCutCells::new(build(), 2, 0),
        Err(Error::UnsupportedWallRefinement)
    ));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn legacy_recordings_cannot_silently_drop_profile_history() {
    use rheon::recording::{RecordingError, voxel_material_publication, voxel_material_run};
    let mut s = model(
        &prism(LOW, HIGH),
        PressureBackend::Multigrid,
        LIMIT,
        MU,
        1.,
        OpenBoundaries::default(),
    );
    s.enable_wall_strips(8).unwrap();
    let identity = rheon::SessionIdentity {
        run_id: 42,
        source_revision: "strips".into(),
    };
    assert!(matches!(
        voxel_material_run(identity, &s, [0; 32], "cut"),
        Err(RecordingError::Unsupported("wall strips"))
    ));
    assert!(matches!(
        voxel_material_publication(&s, 0, LIMIT),
        Err(RecordingError::Unsupported("wall strips"))
    ));
}
