//! End-to-end saved cut recipes use the actual App worker and cold SQLite reader.
use super::*;
use std::fs;

fn grid(edge: u64) -> GridGeometry {
    GridGeometry::new([edge; 3], [1. / edge as f64; 3], [0.; 3]).unwrap()
}
fn bracket(edge: u64) -> App {
    let grid = grid(edge);
    let mut app = app_with_grid(grid.clone());
    let source = root().join("bracket.obj");
    fs::write(
        &source,
        include_bytes!("../../../examples/scenes/cut-bracket.obj"),
    )
    .unwrap();
    app.voxel_solid.path = source.to_string_lossy().into_owned();
    app.voxel_solid.import_cut(&grid).unwrap();
    fs::remove_file(source).unwrap();
    let editor = app.scene.contents.editor.as_mut().unwrap();
    editor
        .begin(ContentsBrush {
            operation: BrushOperation::Replace,
            material: ContentsMaterial::Water,
            radius: 0.21,
            axis: 2,
            layer: edge as usize / 2,
            depth: BrushDepth::Volume,
        })
        .unwrap();
    let inner = edge as usize * 3 / 8;
    let center = grid
        .cell_position([inner, inner, edge as usize / 2])
        .unwrap();
    editor.segment(center, center).unwrap();
    assert!(editor.commit().unwrap());
    app.recording_database_mib = 4;
    app
}

#[test]
fn cut_bracket_draft_worker_archive_and_replay_without_mesh() {
    use crate::history::LoadMetric;
    use rheon::recording::{
        VOXEL_MATERIAL_CENTERED_CUT_SOLVER, VOXEL_MATERIAL_CUT_CELL_SOLVER,
        VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER, voxel_cut_mesh_sha256,
    };
    for (local, method) in [
        (false, MomentumTransport::DonorCell),
        (true, MomentumTransport::DonorCell),
        (false, MomentumTransport::Centered),
        (false, MomentumTransport::Incremental),
    ] {
        let (draft_version, input_version, solver) = match method {
            MomentumTransport::Incremental => (10, 23, VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER),
            MomentumTransport::Centered => (8, 20, VOXEL_MATERIAL_CENTERED_CUT_SOLVER),
            _ => (7, 19, VOXEL_MATERIAL_CUT_CELL_SOLVER),
        };
        let mut authored = bracket(16);
        authored.voxel_momentum_transport = method;
        let draft = root().join("cut.json");
        authored.voxel_solid.cut.as_mut().unwrap().local_transport = local;
        if !local {
            authored.voxel_thermal = Some(ThermalSetup::default());
        }
        let cut = authored.voxel_solid.cut.clone().unwrap();
        let geometry = cut.geometry();
        assert!(geometry.occupied_count() > 0);
        assert!((geometry.solid_volume_m3() - (0.58 * 0.58 - 0.37 * 0.37) * 0.44).abs() < 1e-12);
        authored
            .draft_file_action(DraftFileAction::Save(draft.clone()))
            .unwrap();
        let serialized = fs::read_to_string(&draft).unwrap();
        assert!(!serialized.contains("bracket.obj"));
        let body: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        assert_eq!(body["schema_version"], draft_version);
        assert_eq!(body["settings"]["cut"]["local_transport"], local);
        let mut loaded = app();
        loaded.recording_database_mib = 4;
        loaded
            .draft_file_action(DraftFileAction::Load(draft))
            .unwrap();
        assert_eq!(loaded.voxel_solid.cut.as_ref(), Some(&cut));
        loaded.voxel_pressure_backend = PressureBackend::Multigrid;
        loaded.start_contents().unwrap();
        let path = finish(&mut loaded);
        let body: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            body["revision"]["members"][0]["spec"]["schema_version"],
            input_version
        );
        let (original, archive) = reader(&path);
        assert_eq!(original.members[0].spec.cut(), Some(&cut));
        assert_eq!(archive.run().solver, solver);
        assert_eq!(original.members[0].spec.momentum_transport(), method);
        assert_eq!(archive.count().unwrap(), 3);
        let first =
            RecordedVoxelMaterial::decode(archive.run(), &archive.select(0).unwrap()).unwrap();
        let last =
            RecordedVoxelMaterial::decode(archive.run(), &archive.select(2).unwrap()).unwrap();
        assert_eq!(last.metadata.local_transport, local);
        assert_eq!(last.metadata.momentum_transport, method);
        assert!(!last.metadata.cuda_viscosity && !last.metadata.cuda_momentum);
        assert_eq!(last.cut_cell_geometry.as_ref(), Some(geometry));
        assert_eq!(
            last.metadata.cut_mesh_sha256,
            Some(voxel_cut_mesh_sha256(geometry.source_mesh()))
        );
        assert_eq!(last.temperature_kelvin.is_some(), !local);
        assert!(last.interval_pressure.is_some() && last.interval_solid_load.is_some());
        let history = loaded.history.as_ref().unwrap();
        let load = last.interval_solid_load.unwrap();
        for axis in 0..3 {
            let samples = history.load_history(0, LoadMetric::Force(axis)).unwrap();
            assert_eq!(samples.len(), 2);
            assert_eq!(
                samples[1],
                (
                    last.time,
                    load.pressure.force_n[axis] + load.viscosity.force_n[axis]
                )
            );
        }
        let peak = history.load_history(0, LoadMetric::PeakShear).unwrap();
        assert_eq!(peak.len(), 2);
        assert_eq!(peak[0].1, 0.);
        assert_eq!(peak[1].0, last.time);
        assert!(peak[1].1 > 0.);
        let spacing = history.load_history(0, LoadMetric::PeakYPlus).unwrap();
        assert_eq!(spacing.len(), 2);
        assert_eq!(spacing[0], (peak[0].0, 0.));
        assert_eq!(spacing[1].0, last.time);
        assert!(spacing[1].1 > 0.);
        assert!(last.cut_transport_substeps.is_some());
        let mut saw_cut_water = false;
        let mut saw_dry_water = false;
        let initial = loaded.scene.contents.editor.as_ref().unwrap().document();
        for (index, &volume) in geometry.fluid_volumes().iter().enumerate() {
            if initial.cells()[index] != 1 {
                continue;
            }
            if volume == 0. {
                assert_eq!(first.liquid_fraction[index], 0.);
                saw_dry_water = true;
            } else if volume < first.grid.cell_volume() {
                assert_eq!(first.liquid_fraction[index], 1.);
                saw_cut_water = true;
            }
        }
        assert!(saw_cut_water && saw_dry_water);
        for (before, after) in first
            .cut_phase_masses_kg
            .unwrap()
            .into_iter()
            .zip(last.cut_phase_masses_kg.unwrap())
        {
            assert!((before - after).abs() < 1e-9);
        }
        drop(loaded);
        let mut fresh = app();
        fresh.rerun_voxel(original).unwrap();
        let (_, rerun) = reader(&finish(&mut fresh));
        compare(&archive, &rerun);
    }
}

#[test]
fn cut_bracket_keeps_previous_geometry_on_error_and_refuses_incompatible_runs() {
    let mut authored = bracket(16);
    let prior = authored.voxel_solid.cut.clone();
    let path = root().join("sheet.obj");
    fs::write(&path, "v .2 .2 .2\nv .7 .2 .2\nv .7 .7 .2\nf 1 2 3\n").unwrap();
    authored.voxel_solid.path = path.to_string_lossy().into_owned();
    assert!(authored.voxel_solid.import_cut(&grid(16)).is_err());
    assert_eq!(authored.voxel_solid.cut, prior);
    assert!(authored.voxel_estimate(&grid(20)).is_err());
    authored.voxel_surface_tension = 0.07;
    assert!(authored.capture_contents_request().is_err());
    authored.voxel_surface_tension = 0.;
    authored.voxel_solid.cut.as_mut().unwrap().local_transport = true;
    authored.voxel_thermal = Some(ThermalSetup::default());
    assert!(authored.capture_contents_request().is_err());
    authored.voxel_thermal = None;
    authored.voxel_momentum_transport = MomentumTransport::LimitedLinear;
    assert!(authored.capture_contents_request().is_err());
    assert!(!Path::new(&authored.recording_directory).exists());
    let draft = root().join("draft.json");
    authored
        .draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&fs::read(&draft).unwrap()).unwrap();
    for (field, value) in [
        ("/schema_version", serde_json::json!(6)),
        ("/settings/cut/local_transport", serde_json::json!(false)),
        (
            "/settings/cut/placed_mesh_base64",
            serde_json::json!("AAAA"),
        ),
        ("/settings/cut", serde_json::Value::Null),
    ] {
        let mut tampered = body.clone();
        *tampered.pointer_mut(field).unwrap() = value;
        fs::write(&draft, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(
            authored
                .draft_file_action(DraftFileAction::Load(draft.clone()))
                .is_err()
        );
        assert!(authored.voxel_solid.cut.as_ref().unwrap().local_transport);
    }
}

#[test]
#[ignore = "requires a CUDA device and cuda feature"]
fn cut_bracket_cuda_bulk_replays_on_cpu() {
    use rheon::voxel_material::MomentumTransport;
    for (method, version) in [
        (MomentumTransport::Centered, 22),
        (MomentumTransport::DonorCell, 19),
        (MomentumTransport::Incremental, 23),
    ] {
        let local = method == MomentumTransport::DonorCell;
        let mut run = bracket(16);
        run.voxel_solid.cut.as_mut().unwrap().local_transport = local;
        run.voxel_momentum_transport = method;
        run.voxel_pressure_backend = PressureBackend::CudaMultigrid;
        run.start_contents().unwrap();
        let path = finish(&mut run);
        let body: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let spec = &body["revision"]["members"][0]["spec"];
        assert_eq!(spec["schema_version"], version);
        if method == MomentumTransport::Centered {
            assert_eq!(spec["input"]["method"], "cuda_centered_ssprk3_v1");
        }
        let (original, archive) = reader(&path);
        let last =
            RecordedVoxelMaterial::decode(archive.run(), &archive.select(2).unwrap()).unwrap();
        assert!(
            last.metadata.local_transport == local
                && last.metadata.cuda_momentum
                && last.metadata.cuda_viscosity
        );
        run.rerun_voxel_on(original, PressureBackend::Cpu).unwrap();
        let (_, cpu) = reader(&finish(&mut run));
        let other = RecordedVoxelMaterial::decode(cpu.run(), &cpu.select(2).unwrap()).unwrap();
        assert_eq!(other.metadata.local_transport, local);
        assert_eq!(
            other.metadata.momentum_transport,
            last.metadata.momentum_transport
        );
        assert!(!other.metadata.cuda_viscosity && !other.metadata.cuda_momentum);
        assert_eq!(
            last.metadata.cut_mesh_sha256,
            other.metadata.cut_mesh_sha256
        );
        for (a, b) in last.liquid_fraction.iter().zip(&other.liquid_fraction) {
            assert!((a - b).abs() < 1e-9);
        }
    }
}

#[test]
#[ignore = "128³ requires 2 GiB host memory and 180 MiB temporary storage"]
fn cut_bracket_128_runs_and_cold_opens_multigrid() {
    let mut app = bracket(128);
    app.steps = 1;
    app.voxel_solid.cut.as_mut().unwrap().local_transport = true;
    app.voxel_pressure_backend = PressureBackend::Multigrid;
    app.materials.config.gravity = [0.; 3];
    let path = root().join("cut-ui");
    app.recording_directory = path.to_string_lossy().into_owned();
    app.recording_database_mib = 128;
    app.recording_record_mib = 64;
    assert!(
        app.start_contents()
            .unwrap_err()
            .contains("per-record limit")
    );
    app.recording_record_mib = 96;
    assert!(app.start_contents().unwrap_err().contains("fields alone"));
    assert!(!path.exists());
    app.recording_database_mib = 256;
    app.start_contents().unwrap();
    let finished = finish_with_timeout(&mut app, Duration::from_secs(180));
    drop(app);
    let saved = run_sets::source::SavedRunSet::open(&finished).unwrap();
    let spec = &saved.voxel().unwrap().members[0].spec;
    assert!(spec.cut().unwrap().local_transport);
    let (_, archive) = reader(&finished);
    let last = RecordedVoxelMaterial::decode(archive.run(), &archive.select(1).unwrap()).unwrap();
    assert_eq!(last.grid.counts(), [128; 3]);
    assert_eq!(
        last.cut_cell_geometry.as_ref(),
        Some(spec.cut().unwrap().geometry())
    );
    drop(archive);
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn periodic_bracket_example_runs_and_reopens_with_incremental_pressure() {
    let mut desktop = App::default();
    desktop
        .draft_file_action(DraftFileAction::Example(
            crate::draft_bar::Example::PeriodicBracket,
        ))
        .unwrap();
    assert_eq!((desktop.size, desktop.steps), (16, 32));
    assert_eq!(
        desktop.voxel_momentum_transport,
        MomentumTransport::Incremental
    );
    assert_eq!(desktop.voxel_periodic_axes, [true; 3]);
    assert!(desktop.voxel_open.is_empty());
    assert!(desktop.scene.contents.inspect_cut);
    desktop.contents_run_readiness().unwrap();
    let path = root().join("periodic");
    desktop.recording_directory = path.to_string_lossy().into_owned();
    desktop.voxel_pressure_backend = PressureBackend::Multigrid;
    desktop.start_contents().unwrap();
    let saved = finish_with_timeout(&mut desktop, Duration::from_secs(120));
    drop(desktop);
    let (revision, archive) = reader(&saved);
    assert_eq!(
        revision.members[0].spec.momentum_transport(),
        MomentumTransport::Incremental
    );
    assert_eq!(
        archive.run().solver,
        rheon::recording::VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER
    );
    let last = RecordedVoxelMaterial::decode(archive.run(), &archive.select(32).unwrap()).unwrap();
    assert_eq!(last.time, 0.0625);
    assert!(last.interval_solid_load.unwrap().pressure.force_n[0] > 0.);
    drop(archive);
    fs::remove_dir_all(path).unwrap();
}
