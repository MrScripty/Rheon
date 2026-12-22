//! Exercise the same draft commands, admission, worker and saved run as Simulate contents.
use super::*;
use rheon::{
    recording::{VOXEL_MATERIAL_PLIC_CUT_SOLVER, VOXEL_MATERIAL_PLIC_SOLVER},
    voxel_material::PhaseTransport,
};

fn example(name: &str) -> App {
    let mut app = App::default();
    assert!(
        !app.configure_arguments(["--example".to_owned(), name.to_owned()])
            .unwrap()
    );
    app.recording_directory = root().join("plic").to_string_lossy().into_owned();
    app
}

#[test]
fn new_draft_uses_plic_and_loading_a_legacy_draft_restores_donor() {
    let mut app = App::default();
    app.scene.contents.new_grid_edge = Some(16);
    app.scene.contents.create_requested = true;
    app.service_initial_contents_commands(&egui::Context::default());
    assert!(app.scene.contents.editor.is_some(), "{}", app.status);
    assert!(app.voxel_geometric_interface);
    app.configure_arguments(["--example".into(), "bracket".into()])
        .unwrap();
    assert!(!app.voxel_geometric_interface);
    app.voxel_geometric_interface = true;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("heat transfer")
    );
    app.voxel_thermal = None;
    app.voxel_solid.cut.as_mut().unwrap().local_transport = true;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("local cut-cell")
    );
    app.voxel_solid.cut.as_mut().unwrap().local_transport = false;
    app.voxel_momentum_transport = MomentumTransport::Centered;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("donor-cell momentum")
    );
    assert!(app.voxel_geometric_interface);
    assert!(app.worker.is_none());
}

#[test]
fn dam_break_roundtrips_and_replays_the_recorded_method_after_an_edit() {
    let mut app = example("dam-break");
    assert!(app.voxel_geometric_interface);
    assert_eq!(app.steps, 120);
    let draft = root().canonicalize().unwrap().join("dam.json");
    app.draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();
    app.voxel_geometric_interface = false;
    app.draft_file_action(DraftFileAction::Load(draft)).unwrap();
    assert!(app.voxel_geometric_interface);
    app.steps = 2;
    app.start_contents().unwrap();
    let (set, before) = reader(&finish_with_timeout(&mut app, Duration::from_secs(60)));
    assert!(app.rows[0].label.contains("PLIC"));
    assert!(set.members[0].spec.geometric_interface());
    assert_eq!(before.run().solver, VOXEL_MATERIAL_PLIC_SOLVER);
    let mut initial = Vec::new();
    for i in 0..=2 {
        let selected = before.select(i).unwrap();
        let record = RecordedVoxelMaterial::decode(before.run(), &selected).unwrap();
        assert_eq!(
            record.metadata.phase_transport,
            PhaseTransport::PlicWithInterfaceSubsteps
        );
        assert_eq!(record.transport_substeps().is_some(), i > 0);
        let f = record.liquid_fraction;
        assert!((f.iter().sum::<f64>() - 880.).abs() < 1e-8);
        if i == 0 {
            for (idx, &value) in f.iter().enumerate() {
                let inside = idx % 16 < 5 && idx / 16 % 16 < 11;
                assert_eq!(value, if inside { 1. } else { 0. });
            }
            initial = f;
        } else if i == 1 {
            // The first transport sees the prescribed initial rest state.
            // Gravity and pressure then establish a nonzero face field.
            assert!(f == initial);
            assert!(record.velocity[0].iter().any(|u| u.abs() > 1e-3));
        } else {
            assert!(
                f.iter()
                    .enumerate()
                    .any(|(cell, &value)| cell % 16 >= 5 && value > 1e-4)
            );
        }
    }
    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_geometric_interface = false;
    app.rerun_voxel(set).unwrap();
    let (_, after) = reader(&finish_with_timeout(&mut app, Duration::from_secs(60)));
    compare(&before, &after);
}

#[test]
fn plic_multigrid_bracket_records_cut_volumes_and_open_face_exchange() {
    let mut app = example("bracket");
    app.voxel_geometric_interface = true;
    app.voxel_thermal = None;
    app.voxel_solid.cut.as_mut().unwrap().local_transport = false;
    app.voxel_pressure_backend = PressureBackend::Multigrid;
    app.start_contents().unwrap();
    let (set, archive) = reader(&finish_with_timeout(&mut app, Duration::from_secs(60)));
    assert!(set.members[0].spec.geometric_interface());
    assert_eq!(archive.run().solver, VOXEL_MATERIAL_PLIC_CUT_SOLVER);
    let selected = archive.select(2).unwrap();
    let r = RecordedVoxelMaterial::decode(archive.run(), &selected).unwrap();
    assert_eq!(
        r.metadata.phase_transport,
        PhaseTransport::PlicWithInterfaceSubsteps
    );
    assert_eq!(r.metadata.pressure_backend, PressureBackend::Multigrid);
    assert!(r.cut_cell_geometry.is_some() && r.interval_open_transport.is_some());
    assert!(r.cut_phase_masses_kg.is_some() && r.cut_transport_substeps.is_some());
}

#[test]
fn translating_mask_with_transverse_inflow_keeps_both_records_on_rerun() {
    let mut app = app();
    let grid = app
        .scene
        .contents
        .editor
        .as_ref()
        .unwrap()
        .document()
        .geometry()
        .clone();
    app.voxel_periodic_axes[2] = true;
    app.voxel_solid.mask = Some(SolidMask::from_cells(&grid, [[2; 3]]).unwrap());
    app.voxel_solid.motion = SolidMotion::Prescribed {
        initial_velocity_m_s: [0., 0., 0.03],
        acceleration_m_s2: [0.; 3],
    };
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    app.voxel_open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    assert!(app.contents_run_readiness().is_err());
    app.voxel_geometric_interface = true;
    app.start_contents().unwrap();
    let (original, archive) = reader(&finish(&mut app));
    for i in 1..=2 {
        let selected = archive.select(i).unwrap();
        let frame = RecordedVoxelMaterial::decode(archive.run(), &selected).unwrap();
        assert!(frame.solid_mask.is_some());
        assert!((frame.solid_frame.unwrap().translation_m[2] - 0.03 * frame.time).abs() < 1e-14);
        let inlet = frame.interval_open_transport.unwrap().exchange[0][0];
        assert!((inlet.volume_in_m3[0] - 0.1 * frame.dt.unwrap()).abs() < 1e-14);
    }
    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_open = OpenBoundaries::default();
    app.voxel_solid.motion = SolidMotion::Fixed;
    app.voxel_geometric_interface = false;
    app.rerun_voxel(original).unwrap();
    let (_, after) = reader(&finish(&mut app));
    compare(&archive, &after);
}

#[test]
fn interface_estimate_follows_same_size_mesh_replacements_and_open_faces() {
    let mut app = example("bracket");
    let grid = app
        .scene
        .contents
        .editor
        .as_ref()
        .unwrap()
        .document()
        .geometry()
        .clone();
    let solid = &mut app.voxel_solid;
    let cut = solid.cut.take().unwrap();
    let check = |solid: &VoxelSolidControls, periodic, open| {
        let exact = run_sets::voxel_material::with_interface_payload(
            0,
            &grid,
            periodic,
            open,
            None,
            solid.mask.as_ref(),
            solid.cut.as_ref(),
        )
        .unwrap();
        for _ in 0..2 {
            assert_eq!(solid.interface_bytes(&grid, periodic, open).unwrap(), exact);
        }
        exact
    };
    let closed = OpenBoundaries::default();
    let periodic = app.voxel_periodic_axes;
    solid.mask = Some(SolidMask::from_cells(&grid, [[2; 3]]).unwrap());
    let one = check(solid, periodic, closed);
    solid.mask = Some(SolidMask::from_cells(&grid, [[2; 3], [3, 2, 2]]).unwrap());
    assert_ne!(check(solid, periodic, closed), one);
    assert_ne!(check(solid, [false; 3], closed), one);
    solid.mask = None;
    solid.cut = Some(cut);
    let bracket = check(solid, periodic, closed);
    assert_ne!(check(solid, periodic, app.voxel_open), bracket);
    assert!(solid.interface_estimate.borrow().is_some());
    app.configure_arguments(["--example".into(), "dam-break".into()])
        .unwrap();
    assert!(app.voxel_solid.interface_estimate.borrow().is_none());
}

#[test]
#[ignore = "128³ integration run uses over 1 GiB RAM and 180 MiB local storage"]
fn plic_128_mask_multigrid_cold_open() {
    let grid = GridGeometry::new([128; 3], [1. / 128.; 3], [0.; 3]).unwrap();
    let mut app = app_with_grid(grid.clone());
    app.steps = 1;
    app.materials.config.gravity = [0.; 3];
    app.voxel_solid.mask = Some(SolidMask::from_cells(&grid, [[63; 3], [64, 63, 63]]).unwrap());
    app.voxel_geometric_interface = true;
    app.voxel_pressure_backend = PressureBackend::Multigrid;
    app.recording_record_mib = 81;
    app.recording_database_mib = 256;
    app.start_contents().unwrap();
    let path = finish_with_timeout(&mut app, Duration::from_secs(420));
    drop(app);
    let (spec, archive) = reader(&path);
    assert!(spec.members[0].spec.geometric_interface());
    let selected = archive.select(1).unwrap();
    let r = RecordedVoxelMaterial::decode(archive.run(), &selected).unwrap();
    assert_eq!(r.grid.counts(), [128; 3]);
    assert_eq!(
        r.metadata.phase_transport,
        PhaseTransport::PlicWithInterfaceSubsteps
    );
    assert_eq!(r.metadata.pressure_backend, PressureBackend::Multigrid);
    assert!(r.solid_mask.is_some());
    assert_eq!(r.transport_substeps(), Some([1, 1]));
    assert!(r.liquid_fraction.iter().all(|&f| f == 0. || f == 1.));
    assert!(r.liquid_fraction.contains(&1.));
}
