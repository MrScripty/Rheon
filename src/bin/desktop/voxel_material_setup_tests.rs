//! Real App entry and cold saved constructor checks; no native-window claim.
use super::*;
use crate::{
    egui, voxel_material_authoring::DraftFileAction, voxel_material_integration_tests::root,
};
use rheon::{
    GridGeometry,
    initial_contents::*,
    recording::{RecordedVoxelMaterial, RecordingReader},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
fn finish(app: &mut App) -> PathBuf {
    finish_with_timeout(app, Duration::from_secs(10))
}
fn finish_with_timeout(app: &mut App, timeout: Duration) -> PathBuf {
    let deadline = Instant::now() + timeout;
    while !app.worker.as_ref().unwrap().handle.is_finished() {
        assert!(
            Instant::now() < deadline,
            "bounded App worker did not finish"
        );
        std::thread::yield_now();
    }
    app.poll(&egui::Context::default());
    assert!(app.status.starts_with("Complete"), "{}", app.status);
    app.running_request
        .as_ref()
        .unwrap()
        .manifest_receipt
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .clone()
}

#[test]
fn voxel_128_budget_covers_full_pressure_faces_and_extra_thermal_field() {
    let grid = GridGeometry::new([128; 3], [1.0 / 128.0; 3], [0.0; 3]).unwrap();
    let mut app = App::default();
    let dry = app.voxel_estimate(&grid).unwrap();
    let mib = MIB as u64;
    assert!(dry.selected_minimum > 640 * MIB);
    assert_eq!(dry.device_arrays, 0);
    assert_eq!(dry.recording.publication.div_ceil(MIB), 81);
    assert_eq!(
        dry.recording.minimum_database(1).unwrap(),
        144 * mib + 6 * 128 * 128 * 8
    );
    assert_eq!(dry.recording.recommended_intervals(1024 * mib).unwrap(), 11);
    assert_eq!(dry.recording.recommended_intervals(128 * mib).unwrap(), 0);
    app.voxel_thermal = Some(ThermalSetup::default());
    app.voxel_pressure_backend = PressureBackend::Multigrid;
    let thermal = app.voxel_estimate(&grid).unwrap();
    assert_eq!(thermal.recording.publication.div_ceil(MIB), 97);
    assert!(thermal.numerical_limit >= thermal.selected_minimum);
    assert!(
        thermal.numerical_limit <= rheon::recording::VoxelMaterialMetadata::MAX_NUMERICAL_BYTES
    );
    app.voxel_pressure_backend = PressureBackend::CudaMultigrid;
    let device = app.voxel_estimate(&grid).unwrap();
    assert_eq!(device.numerical_limit, thermal.numerical_limit);
    assert_eq!(device.device_arrays.div_ceil(MIB), 179);
    assert!(device.selected_minimum <= device.numerical_limit);
    assert_eq!(device.recording.publication, thermal.recording.publication);
    app.voxel_pressure_backend = PressureBackend::Cuda;
    assert_eq!(app.voxel_estimate(&grid).unwrap().device_arrays, 160 * MIB);
}

#[test]
#[ignore = "128³ integration run needs over 1 GiB RAM and 180 MiB local storage"]
fn voxel_128_app_saves_loads_runs_and_cold_opens_thermal_mask_and_multigrid() {
    let grid = GridGeometry::new([128; 3], [1.0 / 128.0; 3], [0.0; 3]).unwrap();
    let mut app = app_with_grid(grid.clone());
    app.steps = 1;
    app.materials.config.gravity = [0.0; 3];
    app.voxel_solid.mask = Some(SolidMask::from_cells(&grid, [[63; 3], [64, 63, 63]]).unwrap());
    app.voxel_thermal = Some(ThermalSetup::default());
    let output = root();
    let draft = output.join("draft.json");
    app.draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();
    assert!(std::fs::metadata(&draft).unwrap().len() > 3 * MIB as u64);
    app.draft_file_action(DraftFileAction::Load(draft)).unwrap();
    app.voxel_pressure_backend = PressureBackend::Multigrid;
    let path = output.join("worker");
    app.recording_directory = path.to_string_lossy().into();
    app.recording_database_mib = 128;
    app.recording_record_mib = 64;
    assert!(
        app.start_contents()
            .unwrap_err()
            .contains("per-record limit of at least 97 MiB")
    );
    app.recording_record_mib = 97;
    assert!(
        app.start_contents()
            .unwrap_err()
            .contains("fields alone require 177 MiB")
    );
    assert!(!path.exists());
    app.recording_database_mib = 256;
    app.start_contents().unwrap();
    let finished = finish_with_timeout(&mut app, Duration::from_secs(180));
    assert_eq!(app.rows[0].pixels.len(), 128 * 128);
    assert!(app.rows[0].label.contains("multigrid"));
    assert_eq!(app.history.as_ref().unwrap().preview_edge, 128);
    drop(app);
    let saved = run_sets::source::SavedRunSet::open(&finished).unwrap();
    let original = saved.voxel().unwrap();
    assert_eq!(
        original.members[0].spec.pressure_backend(),
        PressureBackend::Multigrid
    );
    let (_, reader) = reader(&finished);
    assert_eq!(reader.count().unwrap(), 2);
    assert_eq!(reader.status().unwrap().outcome, "completed");
    let raw = reader.select(1).unwrap();
    let record = RecordedVoxelMaterial::decode(reader.run(), &raw).unwrap();
    assert_eq!(record.metadata.pressure_backend, PressureBackend::Multigrid);
    assert_eq!(record.grid.counts(), [128; 3]);
    assert_eq!(record.liquid_fraction.len(), 128usize.pow(3));
    assert_eq!(
        record.liquid_fraction[grid.cell_index([1; 3]).unwrap()],
        1.0
    );
    assert_eq!(record.interval_pressure.unwrap().1.len(), 128usize.pow(3));
    for v in record.velocity {
        assert_eq!(v.len(), 128 * 128 * 129);
    }
    assert_eq!(record.temperature_kelvin.unwrap().len(), 128usize.pow(3));
    assert!(record.solid_mask.unwrap().contains_cell([63; 3]));
    drop(reader);
    std::fs::remove_dir_all(output).unwrap();
}
fn dab(editor: &mut ContentsEditor, material: ContentsMaterial, operation: BrushOperation) {
    let center = editor.document().geometry().cell_position([1; 3]).unwrap();
    editor
        .begin(ContentsBrush {
            operation,
            material,
            radius: 0.14,
            axis: 2,
            layer: 1,
            depth: BrushDepth::Layer,
        })
        .unwrap();
    editor.segment(center, center).unwrap();
    assert!(editor.commit().unwrap());
}
fn app() -> App {
    app_with_grid(GridGeometry::new([4; 3], [0.25; 3], [-0.0; 3]).unwrap())
}
fn app_with_grid(grid: GridGeometry) -> App {
    let mut app = App::default();
    app.size = grid.counts()[0] as u64;
    app.steps = 2;
    app.requested_dt = 0.001;
    app.history_budget_mib = 16;
    app.preview_resolution = crate::history::PreviewResolution::Adaptive;
    app.recording_database_mib = 1;
    app.recording_record_mib = 1;
    app.recording_directory = root().join("app-entry").to_string_lossy().into();
    app.cylinder = false;
    app.materials.config.gravity = [0.0, -1.0, 0.0];
    app.scene.create_contents(grid).unwrap();
    let editor = app.scene.contents.editor.as_mut().unwrap();
    editor.fill_air().unwrap();
    dab(editor, ContentsMaterial::Water, BrushOperation::Replace);
    app
}
fn reader(path: &Path) -> (VoxelRunSetRevision, Box<RecordingReader>) {
    let set = VoxelRunSetRevision::open(path).unwrap();
    let run_sets::MemberState::Ready(reader) =
        run_sets::voxel_material::run_set::open_member(path.parent().unwrap(), &set.members[0])
    else {
        panic!("closed voxel member not Ready")
    };
    (set, reader)
}
fn compare(before: &RecordingReader, after: &RecordingReader) {
    assert_ne!(before.run().identity.run_id, after.run().identity.run_id);
    assert_eq!(before.count().unwrap(), after.count().unwrap());
    for i in 0..before.count().unwrap() {
        let a = before.select(i).unwrap();
        let b = after.select(i).unwrap();
        assert_eq!(a.fields, b.fields);
        assert_eq!(a.generation, b.generation);
        assert_eq!(a.time.to_bits(), b.time.to_bits());
        assert_eq!(a.dt.map(f64::to_bits), b.dt.map(f64::to_bits));
    }
}

#[test]
fn spanning_box_scene_roundtrips_through_draft_and_replay() {
    use rheon::recording::VOXEL_MATERIAL_SPANNING_BOX_SOLVER;
    let mut authored = app();
    let planes = Some([[2, 1, 0], [3, 3, 4]]);
    authored.voxel_solid.planes = planes;
    authored.voxel_periodic_axes = [false, false, true];
    let inflow = Inflow {
        liquid_fraction: 0.4,
        temperature_kelvin: 293.15,
    };
    authored.voxel_open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow,
        }),
    ];
    let path = root().join("spanning-box.json");
    authored
        .draft_file_action(DraftFileAction::Save(path.clone()))
        .unwrap();
    let mut loaded = app();
    loaded
        .draft_file_action(DraftFileAction::Load(path))
        .unwrap();
    assert_eq!(loaded.voxel_solid.planes, planes);
    loaded.start_contents().unwrap();
    let finished = finish(&mut loaded);
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&finished).unwrap()).unwrap();
    assert_eq!(json["revision"]["members"][0]["spec"]["schema_version"], 16);
    let (original, archive) = reader(&finished);
    assert_eq!(archive.run().solver, VOXEL_MATERIAL_SPANNING_BOX_SOLVER);
    let accepted = archive.select(2).unwrap();
    let record = RecordedVoxelMaterial::decode(archive.run(), &accepted).unwrap();
    assert_eq!(
        record.metadata.solid_box.unwrap().spanning_axis(),
        Some(rheon::Axis::Z)
    );
    assert!(record.interval_solid_load.is_some() && record.interval_open_transport.is_some());
    assert_eq!(
        loaded
            .selected_frame()
            .1
            .unwrap()
            .voxel
            .as_ref()
            .unwrap()
            .solid_bounds,
        Some([[0.5, 0.25, 0.0], [0.75, 0.75, 1.0]])
    );
    loaded.voxel_solid.planes = None;
    loaded.rerun_voxel(original).unwrap();
    let (_, replay) = reader(&finish(&mut loaded));
    compare(&archive, &replay);
}

#[test]
fn no_slip_wall_selection_is_preserved_by_draft_and_cold_replay() {
    use rheon::{recording::VOXEL_MATERIAL_NO_SLIP_SOLVER, voxel_material::NoSlipWalls};
    let walls = NoSlipWalls([[false; 2], [true; 2], [false; 2]]);
    let mut authored = app();
    authored.voxel_no_slip_walls = walls;
    authored.voxel_periodic_axes = [true, true, false];
    assert!(
        authored
            .contents_run_readiness()
            .unwrap_err()
            .contains("no slip requires a solid wall")
    );
    authored.voxel_periodic_axes[1] = false;
    authored.materials.config.gravity = [1.0, 0.0, 0.0];
    let draft = root().join("no-slip-channel.json");
    authored
        .draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();

    let mut loaded = app();
    loaded
        .draft_file_action(DraftFileAction::Load(draft))
        .unwrap();
    assert_eq!(loaded.voxel_no_slip_walls, walls);
    loaded.start_contents().unwrap();
    let (original, before) = reader(&finish(&mut loaded));
    assert_eq!(original.members[0].spec.no_slip_walls(), walls);
    assert_eq!(before.run().solver, VOXEL_MATERIAL_NO_SLIP_SOLVER);
    let publication = before.select(2).unwrap();
    let record = RecordedVoxelMaterial::decode(before.run(), &publication).unwrap();
    assert_eq!(record.metadata.no_slip_walls, walls);
    let field = &record.velocity[0];
    let at = |y| record.grid.face_index(rheon::Axis::X, [0, y, 0]).unwrap();
    assert!(field[at(0)] < field[at(2)]);

    loaded.voxel_no_slip_walls = NoSlipWalls::default();
    loaded.rerun_voxel(original).unwrap();
    let (rerun, after) = reader(&finish(&mut loaded));
    assert_eq!(rerun.members[0].spec.no_slip_walls(), walls);
    compare(&before, &after);
}

#[test]
fn multigrid_rerun_uses_frozen_scene_and_preserves_original_recipe() {
    let mut app = app();
    app.voxel_periodic_axes[0] = true;
    app.voxel_solid.planes = Some([[2; 3], [3; 3]]);
    app.start_contents().unwrap();
    let original_path = finish(&mut app);
    let (baseline, _) = reader(&original_path);
    let source = std::fs::read(&original_path).unwrap();
    app.voxel_periodic_axes = [false; 3];
    app.voxel_solid.planes = None;
    app.rerun_voxel_on(baseline.clone(), PressureBackend::Multigrid)
        .unwrap();
    let (switched, archive) = reader(&finish(&mut app));
    let after = &switched.members[0].spec;
    assert_eq!(after.pressure_backend(), PressureBackend::Multigrid);
    assert_eq!(
        after
            .with_pressure_backend(PressureBackend::Cpu, after.execution().executor.clone())
            .unwrap(),
        baseline.members[0].spec
    );
    assert_eq!(std::fs::read(original_path).unwrap(), source);
    let accepted = archive.select(2).unwrap();
    let decoded = RecordedVoxelMaterial::decode(archive.run(), &accepted).unwrap();
    assert_eq!(
        decoded.metadata.pressure_backend,
        PressureBackend::Multigrid
    );
    assert!(decoded.metadata.solid_box.is_some());
    assert_eq!(decoded.metadata.periodic_axes, [true, false, false]);
}

#[test]
fn saved_cuda_recipe_can_run_on_cpu_and_preserve_the_source_manifest() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        verify_cuda_intent_on_cpu(backend);
    }
}

fn verify_cuda_intent_on_cpu(backend: PressureBackend) {
    let mut app = app();
    app.voxel_periodic_axes[0] = true;
    app.voxel_solid.planes = Some([[2; 3], [3; 3]]);
    app.start_contents().unwrap();
    let (baseline, before) = reader(&finish(&mut app));
    let spec = &baseline.members[0].spec;

    // An unrun CUDA intent exercises the cold switch on machines without CUDA.
    let mut original = baseline.clone();
    original.members[0].attempt = None;
    original.members[0].spec = spec
        .with_pressure_backend(backend, spec.execution().executor.clone())
        .unwrap();
    let original_path = root().join("cuda-voxel-intent.json");
    original.save_new(&original_path).unwrap();
    let original_bytes = std::fs::read(&original_path).unwrap();
    let opened = VoxelRunSetRevision::open(&original_path).unwrap();
    let parent = opened.digest().unwrap();
    if !backend.is_compiled() {
        let error = app.rerun_voxel(opened.clone()).unwrap_err();
        assert!(error.contains(pressure_backend_label(backend)), "{error}");
        assert!(app.worker.is_none());
    }
    app.rerun_voxel_on(opened, PressureBackend::Cpu).unwrap();
    let rerun_path = finish(&mut app);
    let (accepted, after) = reader(&rerun_path);
    let intent =
        VoxelRunSetRevision::open(&rerun_path.parent().unwrap().join("intent.json")).unwrap();
    assert_eq!(intent.parent_sha256, Some(parent));
    assert_eq!(&accepted.members[0].spec, spec);
    assert_eq!(std::fs::read(original_path).unwrap(), original_bytes);
    compare(&before, &after);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
fn cuda_switch_either_adopts_cuda_constructor_or_preserves_the_cpu_result() {
    use rheon::voxel_material::PressureBackend;
    let mut app = app();
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (baseline, _) = reader(&path);
    let retained = Arc::clone(app.history.as_ref().unwrap());
    let output = PathBuf::from(&app.recording_directory);
    let count = std::fs::read_dir(&output).unwrap().count();
    app.rerun_voxel_on(baseline, PressureBackend::Cuda).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.worker.as_ref().unwrap().handle.is_finished() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    app.poll(&egui::Context::default());
    if app.status.starts_with("Complete") {
        assert_eq!(
            app.running_request
                .as_ref()
                .unwrap()
                .voxel
                .as_ref()
                .unwrap()
                .spec()
                .pressure_backend(),
            PressureBackend::Cuda
        );
        assert!(!Arc::ptr_eq(app.history.as_ref().unwrap(), &retained));
    } else {
        assert!(
            app.status.contains("CUDA pressure unavailable"),
            "{}",
            app.status
        );
        assert!(Arc::ptr_eq(app.history.as_ref().unwrap(), &retained));
        assert!(
            app.status
                .contains("no new revision publication acknowledged")
        );
        assert_eq!(std::fs::read_dir(&output).unwrap().count(), count);
        assert!(path.is_file());
    }
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn app_loads_the_periodic_solid_scene_and_records_cuda_pressure() {
    use rheon::{recording::VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER, voxel_material::PressureBackend};
    let mut app = app();
    app.draft_file_action(DraftFileAction::Load(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/periodic-box-translation.json"),
    ))
    .unwrap();
    app.voxel_pressure_backend = PressureBackend::Cuda;
    app.start_contents().unwrap();
    let (original, archive) = reader(&finish(&mut app));
    assert_eq!(archive.run().solver, VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER);
    let last = archive.select(archive.count().unwrap() - 1).unwrap();
    let record = RecordedVoxelMaterial::decode(archive.run(), &last).unwrap();
    assert_eq!(record.metadata.pressure_backend, PressureBackend::Cuda);
    assert_eq!(record.metadata.periodic_axes, [true, false, false]);
    assert!(record.metadata.solid_box.is_some());
    assert!(record.interval_translation.is_some());
    assert!(record.interval_pressure.is_some());
    app.rerun_voxel_on(original, PressureBackend::Cpu).unwrap();
    let (rerun, archive) = reader(&finish(&mut app));
    assert_eq!(
        rerun.members[0].spec.pressure_backend(),
        PressureBackend::Cpu
    );
    assert!(!archive.run().configuration.starts_with("RVM10:"));
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn app_reruns_the_water_air_octahedron_scene_on_cuda() {
    for mode in [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
        MomentumTransport::Centered,
    ] {
        compare_octahedron_pressure_backends(mode, PressureBackend::Cpu, PressureBackend::Cuda);
    }
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn app_reruns_the_water_air_octahedron_scene_on_cuda_multigrid() {
    for mode in [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
        MomentumTransport::Centered,
    ] {
        compare_octahedron_pressure_backends(
            mode,
            PressureBackend::Multigrid,
            PressureBackend::CudaMultigrid,
        );
    }
}

fn compare_octahedron_pressure_backends(
    momentum: MomentumTransport,
    cpu_backend: PressureBackend,
    cuda_backend: PressureBackend,
) {
    use rheon::{
        recording::{
            VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER, VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER,
            VOXEL_MATERIAL_MULTIGRID_SOLVER, VOXEL_MATERIAL_SOLID_MASK_SOLVER,
        },
        voxel_material::OpenFace,
    };
    let mut app = app();
    app.draft_file_action(DraftFileAction::Load(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/voxelized-octahedron.json"),
    ))
    .unwrap();
    app.voxel_momentum_transport = momentum;
    app.voxel_pressure_backend = cpu_backend;
    app.start_contents().unwrap();
    let (original, cpu) = reader(&finish(&mut app));
    let cpu_spec = original.members[0].spec.clone();
    app.rerun_voxel_on(original, cuda_backend).unwrap();
    let (rerun, cuda) = reader(&finish(&mut app));
    let cuda_spec = &rerun.members[0].spec;
    assert_eq!(cpu_spec.pressure_backend(), cpu_backend);
    assert_eq!(cuda_spec.pressure_backend(), cuda_backend);
    assert!(
        app.rows[0]
            .label
            .contains(pressure_backend_label(cuda_backend))
    );
    assert_eq!(
        *cuda_spec,
        cpu_spec
            .with_pressure_backend(cuda_backend, cuda_spec.execution().executor.clone())
            .unwrap()
    );
    let solver = match momentum {
        MomentumTransport::DonorCell => VOXEL_MATERIAL_SOLID_MASK_SOLVER,
        MomentumTransport::LimitedLinear => VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER,
        MomentumTransport::Centered => rheon::recording::VOXEL_MATERIAL_CENTERED_SOLVER,
        MomentumTransport::Incremental => rheon::recording::VOXEL_MATERIAL_INCREMENTAL_SOLVER,
    };
    if cuda_backend.is_multigrid()
        && !matches!(
            momentum,
            MomentumTransport::Centered | MomentumTransport::Incremental
        )
    {
        assert_eq!(cpu.run().solver, VOXEL_MATERIAL_MULTIGRID_SOLVER);
        assert_eq!(cuda.run().solver, VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER);
    } else {
        assert_eq!(cpu.run().solver, solver);
        assert_eq!(cuda.run().solver, solver);
    }
    assert_eq!(cpu.count().unwrap(), 3);
    assert_eq!(cpu.count().unwrap(), cuda.count().unwrap());

    let max_difference = |left: &[f64], right: &[f64]| {
        assert_eq!(left.len(), right.len());
        left.iter()
            .zip(right)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0_f64, f64::max)
    };
    for generation in 1..=2 {
        let a = RecordedVoxelMaterial::decode(cpu.run(), &cpu.select(generation).unwrap()).unwrap();
        let b =
            RecordedVoxelMaterial::decode(cuda.run(), &cuda.select(generation).unwrap()).unwrap();
        assert_eq!(b.metadata.pressure_backend, cuda_backend);
        assert_eq!(b.metadata.momentum_transport, momentum);
        assert_eq!(b.metadata.periodic_axes, [true, false, false]);
        assert!(matches!(
            b.metadata.open_boundaries.0[1],
            [
                Some(OpenFace::Pressure { .. }),
                Some(OpenFace::VelocityInlet { .. })
            ]
        ));
        assert_eq!(b.metadata.open_boundaries.0[2], [None; 2]);
        assert_eq!(b.solid_mask, a.solid_mask);
        assert!(b.solid_mask.is_some());
        assert_eq!((a.generation, a.time, a.dt), (b.generation, b.time, b.dt));
        let speed = a
            .velocity
            .iter()
            .zip(&b.velocity)
            .map(|(x, y)| max_difference(x, y))
            .fold(0.0_f64, f64::max);
        let pressure = max_difference(
            &a.interval_pressure.as_ref().unwrap().1,
            &b.interval_pressure.as_ref().unwrap().1,
        );
        let temperature = max_difference(
            a.temperature_kelvin.as_ref().unwrap(),
            b.temperature_kelvin.as_ref().unwrap(),
        );
        let fraction = max_difference(&a.liquid_fraction, &b.liquid_fraction);
        let force = max_difference(
            &a.interval_solid_load.unwrap().pressure.force_n,
            &b.interval_solid_load.unwrap().pressure.force_n,
        );
        eprintln!(
            "{momentum:?} octahedron generation {generation}: speed={speed:e} m/s, pressure={pressure:e} Pa, temperature={temperature:e} K, fraction={fraction:e}, pressure force={force:e} N"
        );
        assert!(speed < 1e-7 && pressure < 1e-4);
        assert!(temperature < 1e-6 && fraction < 1e-8);
        assert!(force < 1e-5);
        for record in [&a, &b] {
            let transport = record.interval_open_transport.as_ref().unwrap();
            let inlet = transport.exchange[1][1].volume_in_m3;
            // One square metre at 0.1 m/s, with 40% liquid at the inlet.
            let volume = 0.1 * record.dt.unwrap();
            assert!(max_difference(&inlet, &[0.4 * volume, 0.6 * volume]) < 1e-15);
            assert!(transport.exchange[1][0].volume_out_m3.iter().sum::<f64>() > 0.0);
            assert!(transport.heat.unwrap()[1][1].incoming_j > 0.0);
        }
        if generation == 2 {
            let frame = app.selected_frame().1.unwrap();
            let history = app.history.as_ref().unwrap();
            assert_eq!(frame.step, 2);
            assert_eq!(history.voxel_solid, b.solid_mask);
            assert!(rendered_solid_edge_count(frame, history.voxel_solid.as_ref()) > 12);
            history.carrier_inspectors[0]
                .with_voxel(|live| {
                    assert_eq!(live.generation, b.generation);
                    assert_eq!(live.temperature_kelvin, b.temperature_kelvin);
                    assert_eq!(live.interval_pressure, b.interval_pressure);
                })
                .unwrap();
        }
    }
}

#[test]
fn limited_momentum_draft_and_frozen_replay_preserve_the_scheme() {
    use rheon::{
        recording::{VOXEL_MATERIAL_CENTERED_SOLVER, VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER},
        voxel_material::{MomentumTransport, NoSlipWalls},
    };
    for (method, version, solver) in [
        (
            MomentumTransport::LimitedLinear,
            6,
            VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER,
        ),
        (
            MomentumTransport::Centered,
            8,
            VOXEL_MATERIAL_CENTERED_SOLVER,
        ),
        (
            MomentumTransport::Incremental,
            9,
            rheon::recording::VOXEL_MATERIAL_INCREMENTAL_SOLVER,
        ),
    ] {
        let walls = NoSlipWalls([[false; 2], [false; 2], [true; 2]]);
        let mut authored = app();
        authored
            .draft_file_action(DraftFileAction::Load(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("examples/scenes/voxelized-octahedron.json"),
            ))
            .unwrap();
        assert_eq!(
            authored.voxel_momentum_transport,
            MomentumTransport::DonorCell
        );
        authored.voxel_momentum_transport = method;
        if method == MomentumTransport::Incremental {
            assert!(
                authored
                    .start_contents()
                    .unwrap_err()
                    .contains("Incremental pressure")
            );
            authored.voxel_open = Default::default();
        }
        authored.voxel_no_slip_walls = walls;
        let draft = root().join("limited-momentum.json");
        authored
            .draft_file_action(DraftFileAction::Save(draft.clone()))
            .unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&draft).unwrap()).unwrap();
        assert_eq!(body["schema_version"], version);

        let mut loaded = app();
        loaded
            .draft_file_action(DraftFileAction::Load(draft))
            .unwrap();
        assert_eq!(loaded.voxel_momentum_transport, method);
        assert_eq!(loaded.voxel_no_slip_walls, walls);
        loaded.start_contents().unwrap();
        let path = finish(&mut loaded);
        let (original, before) = reader(&path);
        assert_eq!(original.members[0].spec.momentum_transport(), method);
        assert_eq!(before.run().solver, solver);
        let sample = before.select(2).unwrap();
        let record = RecordedVoxelMaterial::decode(before.run(), &sample).unwrap();
        assert_eq!(record.metadata.momentum_transport, method);
        assert_eq!(record.metadata.no_slip_walls, walls);
        assert!(record.solid_mask.is_some());

        loaded.voxel_momentum_transport = MomentumTransport::DonorCell;
        loaded.rerun_voxel(original).unwrap();
        let (rerun, after) = reader(&finish(&mut loaded));
        assert_eq!(rerun.members[0].spec.momentum_transport(), method);
        compare(&before, &after);
    }
}

#[test]
fn voxel_liquid_pair_draft_and_replay_preserve_materials_and_diffusion() {
    use rheon::voxel_material::VoxelConstituents;
    let mut authored = app();
    let pair = LiquidPairSetup {
        density_kg_m3: [998.0, 1150.0],
        viscosity_pa_s: [0.001, 0.008],
        diffusivity_m2_s: Some(0.025),
    };
    authored.scene.contents.liquid_pair = Some(pair);
    authored.voxel_periodic_axes[0] = true;
    authored.voxel_solid.planes = Some([[2; 3], [3; 3]]);
    authored.materials.config.gravity = [0.0; 3];
    authored.requested_dt = 0.02;
    authored.voxel_thermal = Some(ThermalSetup {
        initial_kelvin: [305.0, 290.0],
        specific_heat_j_kg_k: [4000.0, 3800.0],
        conductivity_w_m_k: [0.6, 0.4],
        ..Default::default()
    });
    authored.voxel_surface_tension = 0.05;
    assert!(
        authored
            .contents_run_readiness()
            .unwrap_err()
            .contains("zero interfacial tension")
    );
    authored.voxel_surface_tension = 0.0;
    let draft = root().join("liquid-pair.json");
    authored
        .draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();

    let mut app = app();
    app.draft_file_action(DraftFileAction::Load(draft)).unwrap();
    assert_eq!(app.scene.contents.liquid_pair, Some(pair));
    assert_eq!(
        app.scene.contents.component_names(),
        ["Liquid A", "Liquid B"]
    );
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(
        original.members[0].spec.constituents(),
        VoxelConstituents::MiscibleLiquids {
            diffusivity_m2_s: 0.025
        }
    );
    let record = RecordedVoxelMaterial::decode(before.run(), &before.select(2).unwrap()).unwrap();
    assert_eq!(
        record.metadata.materials.gas().density(),
        pair.density_kg_m3[1]
    );
    let next = record.grid.cell_index([0, 1, 1]).unwrap();
    assert!(record.liquid_fraction[next] > 0.0);
    assert!(record.temperature_kelvin.as_ref().unwrap()[next] > 290.0);
    app.selected_frame();
    app.history.as_ref().unwrap().carrier_inspectors[0]
        .with_voxel(|live| {
            assert_eq!(
                live.metadata.fraction_field(),
                "component_a_volume_fraction"
            );
            assert_eq!(live.liquid_fraction, record.liquid_fraction);
        })
        .unwrap();

    app.scene.context = scene_ui::SceneContext::Draft;
    app.scene.contents.liquid_pair = Some(LiquidPairSetup::default());
    app.rerun_voxel(original).unwrap();
    let (_, after) = reader(&finish(&mut app));
    compare(&before, &after);
}
#[test]
fn app_periodic_water_air_runs_cold_inspects_and_reruns_frozen_faces() {
    let mut app = app();
    app.voxel_periodic_axes = [true, false, false];
    app.materials.config.gravity = [3.0, 0.0, 0.0];
    let frozen = app
        .capture_contents_request()
        .unwrap()
        .voxel
        .unwrap()
        .revision
        .members[0]
        .spec
        .clone();
    let saved = root().join("periodic-input.json");
    frozen.publish(&saved).unwrap();
    assert_eq!(
        FrozenInput::open(&saved).unwrap().periodic_axes(),
        [true, false, false]
    );

    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(original.members[0].spec, frozen);
    let selected = before.select(2).unwrap();
    let accepted = RecordedVoxelMaterial::decode(before.run(), &selected).unwrap();
    assert_eq!(accepted.metadata.periodic_axes, [true, false, false]);
    assert!(accepted.velocity[0][0] > 0.0);
    assert_eq!(accepted.velocity[0][0], accepted.velocity[0][4]);

    app.archive.path = path
        .parent()
        .unwrap()
        .join("run.sqlite")
        .to_string_lossy()
        .into();
    app.archive
        .open(frozen.execution().recording.limits())
        .unwrap();
    assert!(
        app.archive
            .inspector
            .related_voxel_payload_bytes(frozen.digest())
            .unwrap()
            > 0
    );

    app.archive.active = false;
    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_periodic_axes = [false, true, false];
    app.rerun_voxel(original).unwrap();
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(rerun.members[0].spec.periodic_axes(), [true, false, false]);
    compare(&before, &after);
}

#[test]
fn app_capillary_run_saves_the_coefficient_and_replays_it_after_draft_edits() {
    let mut app = app();
    app.voxel_surface_tension = 0.072;
    app.materials.config.gravity = [0.0; 3];
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(
        original.members[0].spec.surface_tension().to_bits(),
        0.072_f64.to_bits()
    );
    assert_eq!(
        before.run().solver,
        rheon::recording::VOXEL_MATERIAL_CAPILLARY_SOLVER
    );
    let selected = before.select(2).unwrap();
    let accepted = RecordedVoxelMaterial::decode(before.run(), &selected).unwrap();
    assert_eq!(
        accepted.metadata.surface_tension_n_m.to_bits(),
        0.072_f64.to_bits()
    );
    assert!(
        accepted
            .interval_pressure
            .unwrap()
            .1
            .iter()
            .any(|&p| p != 0.0)
    );

    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_surface_tension = 0.0;
    app.rerun_voxel(original).unwrap();
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(
        rerun.members[0].spec.surface_tension().to_bits(),
        0.072_f64.to_bits()
    );
    compare(&before, &after);
}

#[test]
fn app_wetting_run_saves_each_wall_angle_and_replays_after_draft_edits() {
    let mut app = app();
    let angles = WallContactAngles([[None; 2], [Some(61.25), None], [None, Some(120.5)]]);
    app.voxel_wall_contact_angles = angles;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("positive interfacial tension")
    );
    app.voxel_surface_tension = 0.072;
    app.voxel_periodic_axes = [true, true, false];
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("solid wall")
    );
    app.voxel_periodic_axes[1] = false;
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(original.members[0].spec.wall_contact_angles(), angles);
    assert_eq!(
        before.run().solver,
        rheon::recording::VOXEL_MATERIAL_WETTING_SOLVER
    );
    let selected = before.select(2).unwrap();
    let accepted = RecordedVoxelMaterial::decode(before.run(), &selected).unwrap();
    assert_eq!(accepted.metadata.wall_contact_angles, angles);

    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_wall_contact_angles = WallContactAngles::default();
    app.rerun_voxel(original).unwrap();
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(rerun.members[0].spec.wall_contact_angles(), angles);
    compare(&before, &after);
}

#[test]
fn app_heat_transfer_keeps_the_accepted_temperature_for_inspection_and_replay() {
    let mut app = app();
    app.voxel_surface_tension = 0.072;
    let setup = ThermalSetup {
        initial_kelvin: [305.0, 285.0],
        wall_temperature_kelvin: [[None; 2], [Some(315.0), None], [None; 2]],
        ..ThermalSetup::default()
    };
    app.voxel_thermal = Some(setup);
    app.voxel_periodic_axes = [true, true, false];
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("requires a solid face")
    );
    app.voxel_periodic_axes[1] = false;
    app.voxel_wall_contact_angles.0[1][0] = Some(65.0);
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(original.members[0].spec.thermal(), Some(setup));
    assert_eq!(
        before.run().solver,
        rheon::recording::VOXEL_MATERIAL_THERMAL_SOLVER
    );
    let constructor =
        RecordedVoxelMaterial::decode(before.run(), &before.select(0).unwrap()).unwrap();
    let initial = constructor.temperature_kelvin.unwrap();
    assert_eq!(initial[21], 305.0);
    assert_eq!(initial[0], 285.0);
    let accepted = RecordedVoxelMaterial::decode(before.run(), &before.select(2).unwrap()).unwrap();
    assert_eq!(accepted.metadata.surface_tension_n_m, 0.072);
    assert_eq!(accepted.metadata.wall_contact_angles.0[1][0], Some(65.0));
    let values = accepted.temperature_kelvin.unwrap();
    assert!(values[0] > initial[0]);
    assert!(values[21] < initial[21]);
    app.selected_frame();
    let inspector = &app.history.as_ref().unwrap().carrier_inspectors[0];
    inspector
        .with_voxel(|live| {
            assert_eq!(live.generation, 2);
            assert_eq!(live.temperature_kelvin.as_deref(), Some(values.as_slice()));
        })
        .unwrap();
    let ctx = egui::Context::default();
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 1400.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| inspector.ui(ui));
        },
    );
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().starts_with("Cell temperature "))
    }));

    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_thermal = None;
    app.rerun_voxel(original).unwrap();
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(rerun.members[0].spec.thermal(), Some(setup));
    compare(&before, &after);
}

#[test]
fn imported_fixed_box_runs_with_two_phases_and_replays_without_the_mesh_file() {
    let mut app = app();
    let source = root().join("aligned-cuboid.obj");
    std::fs::write(
        &source,
        concat!(
            "v 0 0 0\nv 0.25 0 0\nv 0 0.5 0\nv 0.25 0.5 0\n",
            "v 0 0 0.5\nv 0.25 0 0.5\nv 0 0.5 0.5\nv 0.25 0.5 0.5\n",
            "f 1 3 4\nf 1 4 2\nf 5 6 8\nf 5 8 7\n",
            "f 1 2 6\nf 1 6 5\nf 3 7 8\nf 3 8 4\n",
            "f 1 5 7\nf 1 7 3\nf 2 4 8\nf 2 8 6\n"
        ),
    )
    .unwrap();
    app.voxel_solid.path = source.to_string_lossy().into_owned();
    app.voxel_solid.translation = [0.5, 0.25, 0.25];
    let grid = app
        .scene
        .contents
        .editor
        .as_ref()
        .unwrap()
        .document()
        .geometry()
        .clone();
    app.voxel_solid.import(&grid).unwrap();
    let planes = [[2, 1, 1], [3, 3, 3]];
    assert_eq!(app.voxel_solid.planes, Some(planes));
    app.voxel_solid.translation[0] += 0.01;
    assert!(app.voxel_solid.import(&grid).is_err());
    assert_eq!(app.voxel_solid.planes, Some(planes));
    app.voxel_periodic_axes = [true, false, false];
    app.voxel_thermal = Some(ThermalSetup::default());
    app.materials.config.gravity = [2.0, -1.0, 0.0];
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(original.members[0].spec.solid_planes(), Some(planes));
    assert_eq!(
        before.run().solver,
        rheon::recording::VOXEL_MATERIAL_SOLID_SOLVER
    );
    let record = RecordedVoxelMaterial::decode(before.run(), &before.select(2).unwrap()).unwrap();
    let load = record.interval_solid_load.unwrap();
    assert!(load.pressure.force_n[0] > 0.0);
    assert!(load.viscosity.force_n[0] > 0.0);
    assert!(record.liquid_fraction.iter().any(|&f| f > 0.0));
    let dry = grid.cell_index([2, 1, 1]).unwrap();
    assert_eq!(record.temperature_kelvin.as_ref().unwrap()[dry], 0.0);
    let (_, frame) = app.selected_frame();
    let frame = frame.unwrap();
    assert_eq!(
        frame.voxel.as_ref().unwrap().solid_bounds,
        Some([[0.5, 0.25, 0.25], [0.75, 0.75, 0.75]])
    );
    assert_eq!(rendered_solid_edge_count(frame, None), 12);

    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_solid = VoxelSolidControls::default();
    // The admitted box is frozen as plane indices and replay makes no file read.
    std::fs::remove_file(source).unwrap();
    app.rerun_voxel(original).unwrap();
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(rerun.members[0].spec.solid_planes(), Some(planes));
    compare(&before, &after);
}

fn rendered_solid_edge_count(
    frame: Arc<crate::history::PreviewFrame>,
    mask: Option<&rheon::SolidMask>,
) -> usize {
    let mut viewport = crate::viewport::Viewport::default();
    viewport.set_voxel_mask(mask);
    let ctx = egui::Context::default();
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                viewport.show(ui, Some(frame.clone()), None, &[], 4, None)
            });
        },
    );
    output.shapes.iter().filter(|shape| {
        matches!(&shape.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == egui::Color32::from_rgb(245, 180, 65))
    }).count()
}

#[test]
fn imported_octahedron_draft_runs_and_replays_with_live_outline_after_source_removal() {
    use rheon::voxel_material::{Inflow, OpenFace};
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let mut authored = app_with_grid(grid.clone());
    let source = root().join("octahedron.obj");
    std::fs::write(
        &source,
        concat!(
            "v -1 0 0\nv 1 0 0\nv 0 -1 0\nv 0 1 0\nv 0 0 -1\nv 0 0 1\n",
            "f 1 5 3\nf 1 3 6\nf 1 4 5\nf 1 6 4\n",
            "f 2 3 5\nf 2 6 3\nf 2 5 4\nf 2 4 6\n"
        ),
    )
    .unwrap();
    authored.voxel_solid.path = source.to_string_lossy().into_owned();
    authored.voxel_solid.scale = 0.34;
    authored.voxel_solid.translation = [0.5; 3];
    authored.voxel_solid.import_convex(&grid).unwrap();
    let mask = authored.voxel_solid.mask.clone().unwrap();
    assert!(mask.contains_cell([3; 3]));
    assert!(!mask.contains_cell([2; 3]));
    authored.voxel_periodic_axes[0] = true;
    authored.voxel_thermal = Some(ThermalSetup::default());
    let inflow = Inflow {
        liquid_fraction: 0.4,
        temperature_kelvin: 300.0,
    };
    authored.voxel_open.0[1] = [
        Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow,
        }),
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
    ];
    let draft = root().join("octahedron-scene.json");
    authored
        .draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();
    std::fs::remove_file(source).unwrap();

    let mut loaded = app();
    loaded
        .draft_file_action(DraftFileAction::Load(draft))
        .unwrap();
    assert_eq!(loaded.voxel_solid.mask.as_ref(), Some(&mask));
    let authored_recipe = loaded.capture_contents_request().unwrap().voxel.unwrap();
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/voxelized-octahedron.json");
    loaded
        .draft_file_action(DraftFileAction::Load(example))
        .unwrap();
    let example_recipe = loaded.capture_contents_request().unwrap().voxel.unwrap();
    assert_eq!(example_recipe.spec(), authored_recipe.spec());
    loaded.start_contents().unwrap();
    let (original, archive) = reader(&finish(&mut loaded));
    assert!(original.members[0].spec.has_solid_mask());
    let sample = archive.select(2).unwrap();
    let record = RecordedVoxelMaterial::decode(archive.run(), &sample).unwrap();
    assert_eq!(record.solid_mask.as_ref(), Some(&mask));
    assert!(record.interval_solid_load.is_some() && record.interval_open_transport.is_some());
    assert!(record.liquid_fraction.iter().any(|&f| f != 0.0));
    let frame = loaded.selected_frame().1.unwrap();
    let live_mask = loaded
        .history
        .as_ref()
        .unwrap()
        .voxel_solid
        .as_ref()
        .unwrap();
    assert_eq!(live_mask, &mask);
    assert!(rendered_solid_edge_count(frame, Some(live_mask)) > 12);

    loaded.rerun_voxel(original).unwrap();
    let (_, rerun) = reader(&finish(&mut loaded));
    compare(&archive, &rerun);
}

#[test]
fn app_free_translation_publishes_world_pose_and_replays_its_frozen_scene() {
    let mut authored = app();
    authored.voxel_periodic_axes = [true, false, false];
    authored.voxel_solid.planes = Some([[2, 1, 1], [3, 3, 3]]);
    let motion = SolidMotion::FreeTranslation {
        axes: [true, false, false],
        mass_kg: 4.0,
        initial_velocity_m_s: [0.4, 0.0, 0.0],
        applied_force_n: [8.0, 0.0, 0.0],
    };
    authored.voxel_solid.motion = motion;
    authored.voxel_thermal = Some(ThermalSetup {
        initial_kelvin: [303.15, 293.15],
        ..Default::default()
    });
    authored.requested_dt = 0.025;
    authored.steps = 32;
    let captured = authored.capture_contents_request().unwrap().voxel.unwrap();
    let draft = root().join("box-translation.json");
    authored
        .draft_file_action(DraftFileAction::Save(draft.clone()))
        .unwrap();
    let mut app = app();
    let altered = draft.with_file_name("altered-translation.json");
    let bytes = std::fs::read(&draft).unwrap();
    let mut document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    document["settings"]["requested_steps"] = 31.into();
    std::fs::write(&altered, serde_json::to_vec(&document).unwrap()).unwrap();
    assert!(
        app.draft_file_action(DraftFileAction::Load(altered))
            .unwrap_err()
            .contains("initial draft digest")
    );
    assert_eq!(app.voxel_solid.motion, SolidMotion::Fixed);
    app.draft_file_action(DraftFileAction::Load(draft)).unwrap();
    let loaded = app.capture_contents_request().unwrap().voxel.unwrap();
    assert_eq!(
        captured.revision.members[0].spec,
        loaded.revision.members[0].spec
    );
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/periodic-box-translation.json");
    app.draft_file_action(DraftFileAction::Load(example))
        .unwrap();
    let example = app.capture_contents_request().unwrap().voxel.unwrap();
    assert_eq!(
        captured.revision.members[0].spec,
        example.revision.members[0].spec
    );
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(original.members[0].spec.solid_motion(), motion);
    assert_eq!(
        before.run().solver,
        rheon::recording::VOXEL_MATERIAL_MOVING_SOLVER
    );
    let initial = RecordedVoxelMaterial::decode(before.run(), &before.select(0).unwrap()).unwrap();
    assert_eq!(initial.solid_frame.unwrap().translation_m, [0.0; 3]);
    assert_eq!(initial.solid_frame.unwrap().velocity_m_s[0], 0.4);
    let accepted =
        RecordedVoxelMaterial::decode(before.run(), &before.select(app.steps).unwrap()).unwrap();
    let pose = accepted.solid_frame.unwrap();
    assert!(pose.translation_m[0] > 0.5, "{pose:?}");
    assert!(accepted.interval_translation.is_some());
    assert!(accepted.temperature_kelvin.is_some());
    let (_, frame) = app.selected_frame();
    let frame = frame.unwrap();
    assert_eq!(
        frame.voxel.as_ref().unwrap().solid_offset,
        pose.translation_m.map(|v| v as f32)
    );
    let inspector = &app.history.as_ref().unwrap().carrier_inspectors[0];
    inspector
        .with_voxel(|live| assert_eq!(live.solid_frame, Some(pose)))
        .unwrap();

    let crossing = (1..app.steps)
        .find(|&step| {
            let record =
                RecordedVoxelMaterial::decode(before.run(), &before.select(step).unwrap()).unwrap();
            (0.25..0.5).contains(&record.solid_frame.unwrap().translation_m[0])
        })
        .expect("the box straddles the seam in the saved scene");
    app.follow_live = false;
    app.timeline_step = crossing;
    let (_, preview) = app.selected_frame();
    assert_eq!(rendered_solid_edge_count(preview.unwrap(), None), 24);

    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_solid = VoxelSolidControls::default();
    app.rerun_voxel(original).unwrap();
    let (_, after) = reader(&finish(&mut app));
    compare(&before, &after);
}

#[test]
fn app_open_faces_record_a_two_phase_run_with_a_solid_and_replay_the_exchange() {
    let mut app = app();
    let water = Inflow {
        liquid_fraction: 1.0,
        temperature_kelvin: 308.0,
    };
    let air = Inflow {
        liquid_fraction: 0.0,
        temperature_kelvin: 285.0,
    };
    let mut open = OpenBoundaries::default();
    open.0[0][0] = Some(OpenFace::VelocityInlet {
        speed_m_s: 0.18,
        inflow: water,
    });
    app.voxel_open = open;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("prescribed pressure")
    );
    open.0[0][1] = Some(OpenFace::Pressure {
        pressure_pa: 3.0,
        inflow: air,
    });
    app.voxel_open = open;
    app.voxel_periodic_axes[2] = true;
    app.voxel_solid.planes = Some([[2; 3], [3; 3]]);
    app.voxel_thermal = Some(ThermalSetup::default());
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let (original, before) = reader(&path);
    assert_eq!(original.members[0].spec.open_boundaries(), open);
    assert_eq!(
        before.run().solver,
        rheon::recording::VOXEL_MATERIAL_OPEN_SOLVER
    );
    let initial = RecordedVoxelMaterial::decode(before.run(), &before.select(0).unwrap()).unwrap();
    assert_eq!(initial.velocity[0][0], 0.18);
    assert!(initial.interval_open_transport.is_none());
    let accepted = RecordedVoxelMaterial::decode(before.run(), &before.select(2).unwrap()).unwrap();
    assert!(accepted.interval_solid_load.is_some());
    let transfer = accepted.interval_open_transport.unwrap();
    assert!((transfer.exchange[0][0].volume_in_m3[0] - 0.00018).abs() < 1e-14);
    assert!(transfer.heat.unwrap()[0][0].incoming_j > 0.0);
    app.selected_frame();
    let inspector = &app.history.as_ref().unwrap().carrier_inspectors[0];
    inspector
        .with_voxel(|live| {
            assert_eq!(live.generation, 2);
            assert_eq!(
                live.interval_open_transport.as_ref().unwrap().exchange,
                transfer.exchange
            );
        })
        .unwrap();

    app.scene.context = scene_ui::SceneContext::Draft;
    app.voxel_open = OpenBoundaries::default();
    app.rerun_voxel(original).unwrap();
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(rerun.members[0].spec.open_boundaries(), open);
    compare(&before, &after);
}

#[test]
fn actual_app_save_load_capture_and_rerun_preserve_seed_and_charge_related_sources() {
    let mut app = app();
    let saved = root().join("painted-draft.json");
    let ids = app
        .scene
        .contents
        .editor
        .as_ref()
        .unwrap()
        .document()
        .cells()
        .to_vec();
    assert_eq!(ids.iter().filter(|&&id| id == 1).count(), 1);
    assert_eq!(ids[21], 1);
    app.draft_file_action(DraftFileAction::Save(saved.clone()))
        .unwrap();
    app.scene
        .contents
        .editor
        .as_mut()
        .unwrap()
        .fill_air()
        .unwrap();
    app.draft_file_action(DraftFileAction::Load(saved)).unwrap();
    assert_eq!(
        app.scene
            .contents
            .editor
            .as_ref()
            .unwrap()
            .document()
            .cells(),
        ids
    );
    let captured = app.capture_contents_request().unwrap();
    let frozen = captured.voxel.as_ref().unwrap().revision.members[0]
        .spec
        .clone();
    assert!(
        captured.material.is_none()
            && captured.emitter.is_none()
            && !captured.observe
            && captured.threads == 1
    );
    assert_eq!(frozen.execution().gravity_m_s2, [0.0, -1.0, 0.0]);
    app.scene.contents.run_requested = true;
    app.service_initial_contents_commands(&egui::Context::default());
    assert!(app.worker.is_some() && app.pending_voxel.is_some());
    let original_path = finish(&mut app);
    let original_bytes = std::fs::read(&original_path).unwrap();
    let (original, before) = reader(&original_path);
    assert_eq!(original.members[0].spec, frozen);
    let ctor = RecordedVoxelMaterial::decode(before.run(), &before.select(0).unwrap()).unwrap();
    let expected = (0..64)
        .map(|i| if i == 21 { 1.0 } else { 0.0 })
        .collect::<Vec<_>>();
    assert_eq!(ctor.liquid_fraction, expected);
    assert!(ctor.interval_pressure.is_none());
    assert!(ctor.velocity.iter().flatten().all(|v| v.to_bits() == 0));
    app.run_sets.path = original_path.to_string_lossy().into();
    app.run_sets.open().unwrap();
    app.run_sets.active = false;
    app.archive.path = original_path
        .parent()
        .unwrap()
        .join("run.sqlite")
        .to_string_lossy()
        .into();
    app.archive
        .open(frozen.execution().recording.limits())
        .unwrap();
    app.archive.active = false;
    let related = app.run_sets.related_voxel_payload_bytes(&original).unwrap()
        + app
            .archive
            .inspector
            .related_voxel_payload_bytes(frozen.digest())
            .unwrap();
    assert!(related > original.owned_capacity().unwrap());
    let retained = app.retained_payload_for_voxel().unwrap();
    app.scene.context = scene_ui::SceneContext::Draft;
    app.scene
        .contents
        .editor
        .as_mut()
        .unwrap()
        .fill_air()
        .unwrap();
    // Change current settings deliberately; rerun must consume original recipe.
    app.steps = 7;
    app.requested_dt = 0.25;
    app.size = 8;
    app.domain_side = 2.0;
    app.cylinder = true;
    app.materials.config.gravity = [9.0, 0.0, 0.0];
    app.recording_database_mib = 2;
    let retained_after = app.retained_payload_for_voxel().unwrap();
    assert!(retained_after >= retained);
    app.rerun_voxel(original.clone()).unwrap();
    assert_eq!(
        app.pending_voxel
            .as_ref()
            .unwrap()
            .request
            .voxel
            .as_ref()
            .unwrap()
            .retained_payload_bytes,
        retained_after + related
    );
    let rerun_path = finish(&mut app);
    let (rerun, after) = reader(&rerun_path);
    assert_eq!(original.members[0].spec, rerun.members[0].spec);
    compare(&before, &after);
    assert_eq!(std::fs::read(original_path).unwrap(), original_bytes);
    let intent =
        VoxelRunSetRevision::open(&rerun_path.parent().unwrap().join("intent.json")).unwrap();
    assert_eq!(intent.parent_sha256, Some(original.digest().unwrap()));
}
#[test]
fn capture_refuses_vacuum_active_stroke_and_selected_unsupported_inputs_without_output() {
    let mut app = app();
    let target = PathBuf::from(&app.recording_directory);
    app.cylinder = true;
    assert!(
        app.capture_contents_request()
            .err()
            .unwrap()
            .contains("emitter")
    );
    app.cylinder = false;
    app.setup_workflow = crate::SetupWorkflow::AcceptedSession;
    assert!(
        app.capture_contents_request()
            .err()
            .unwrap()
            .contains("configured")
    );
    app.setup_workflow = crate::SetupWorkflow::Preview;
    dab(
        app.scene.contents.editor.as_mut().unwrap(),
        ContentsMaterial::Water,
        BrushOperation::Remove,
    );
    assert!(app.start_contents().unwrap_err().contains("Vacuum"));
    let e = app.scene.contents.editor.as_mut().unwrap();
    e.undo().unwrap();
    e.begin(ContentsBrush {
        operation: BrushOperation::Replace,
        material: ContentsMaterial::Water,
        radius: 0.1,
        axis: 2,
        layer: 1,
        depth: BrushDepth::Layer,
    })
    .unwrap();
    assert!(app.start_contents().unwrap_err().contains("active"));
    assert!(app.worker.is_none() && !target.exists());
}
#[test]
fn capture_uses_original_document_spacing_instead_of_current_native_scalar_preferences() {
    let mut app = app();
    app.scene.context = scene_ui::SceneContext::Draft;
    let e = ContentsEditor::new(
        InitialContents::new(
            rheon::SceneObjectId(100),
            GridGeometry::new([6; 3], [0.1; 3], [-0.0; 3]).unwrap(),
            ContentsMaterial::Air,
        )
        .unwrap(),
    );
    app.scene.adopt_loaded_contents(e).unwrap();
    app.size = 32;
    app.domain_side = 4.0;
    let r = app.capture_contents_request().unwrap();
    assert_eq!(r.size, 6);
    assert_eq!(r.domain_side.to_bits(), (0.1_f64 * 6.0).to_bits());
    assert_ne!((r.domain_side / 6.0).to_bits(), 0.1_f64.to_bits());
    app.launch_request(r).unwrap();
    let path = finish(&mut app);
    let (_, r) = reader(&path);
    assert_eq!(
        r.run().spacing.map(f64::to_bits),
        [0.1_f64; 3].map(f64::to_bits)
    );
    assert_eq!(
        r.run().origin.map(f64::to_bits),
        [-0.0_f64; 3].map(f64::to_bits)
    );
}
#[test]
fn actual_app_cold_rerun_opens_original_recipe_in_a_fresh_process() {
    let mut app = app();
    app.start_contents().unwrap();
    let path = finish(&mut app);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "voxel_material_setup::tests::cold_app_child",
            "--ignored",
            "--nocapture",
        ])
        .env("RHEON_VOXEL_COLD_APP_INPUT", &path)
        .status()
        .unwrap();
    assert!(status.success());
}
#[test]
#[ignore = "executed only by actual_app_cold_rerun_opens_original_recipe_in_a_fresh_process"]
fn cold_app_child() {
    let path = PathBuf::from(std::env::var_os("RHEON_VOXEL_COLD_APP_INPUT").unwrap());
    let (original, before) = reader(&path);
    let mut app = App::default();
    app.steps = 19;
    app.size = 64;
    app.requested_dt = 0.125;
    app.materials.config.gravity = [3.0, 2.0, 1.0];
    app.history_budget_mib = 16;
    app.recording_directory = path
        .parent()
        .unwrap()
        .join("fresh-app-rerun")
        .to_string_lossy()
        .into();
    assert!(app.scene.contents.editor.is_none());
    app.rerun_voxel(original.clone()).unwrap();
    let path = finish(&mut app);
    let (after_set, after) = reader(&path);
    assert_eq!(original.members[0].spec, after_set.members[0].spec);
    compare(&before, &after);
    assert_eq!(
        app.history
            .as_ref()
            .unwrap()
            .active_track
            .load(Ordering::Relaxed),
        0
    );
}
#[test]
fn new_capture_enforces_authoring_density_but_saved_adaptive_replay_keeps_original_bits() {
    let mut app = app();
    app.start_contents().unwrap();
    let source = finish(&mut app);
    let (mut saved, _) = reader(&source);
    let old_history = Arc::clone(app.history.as_ref().unwrap());
    let old_frozen = app
        .running_request
        .as_ref()
        .unwrap()
        .voxel
        .as_ref()
        .unwrap()
        .revision
        .members[0]
        .spec
        .digest();
    app.scene.context = scene_ui::SceneContext::Draft;
    let editor = ContentsEditor::new(
        InitialContents::new(
            rheon::SceneObjectId(100),
            GridGeometry::new([4; 3], [0.0003; 3], [0.0; 3]).unwrap(),
            ContentsMaterial::Air,
        )
        .unwrap(),
    );
    app.scene.adopt_loaded_contents(editor).unwrap();
    let before = run_sets::voxel_material::DraftRevision::capture(
        app.scene.contents.editor.as_ref().unwrap(),
    )
    .unwrap()
    .digest();
    let selected = app.scene.selected();
    let refused = root().join("density-refusal");
    app.recording_directory = refused.to_string_lossy().into();
    assert!(
        app.capture_contents_request()
            .err()
            .unwrap()
            .contains("1000 cells/m")
    );
    assert!(app.start_contents().unwrap_err().contains("1000 cells/m"));
    assert!(app.worker.is_none() && !refused.exists() && app.rows.len() == 1);
    assert!(Arc::ptr_eq(&old_history, app.history.as_ref().unwrap()));
    assert_eq!(
        app.running_request
            .as_ref()
            .unwrap()
            .voxel
            .as_ref()
            .unwrap()
            .revision
            .members[0]
            .spec
            .digest(),
        old_frozen
    );
    assert_eq!(app.scene.selected(), selected);
    assert_eq!(
        run_sets::voxel_material::DraftRevision::capture(
            app.scene.contents.editor.as_ref().unwrap()
        )
        .unwrap()
        .digest(),
        before
    );
    let mut policy = saved.members[0].spec.execution().clone();
    policy.requested_steps = 1;
    policy.requested_dt_s = 0.00001;
    policy.gravity_m_s2 = [0.0; 3];
    saved.members[0].spec =
        FrozenInput::capture(app.scene.contents.editor.as_ref().unwrap(), policy).unwrap();
    saved.members[0].attempt = None;
    app.rerun_voxel(saved).unwrap();
    let path = finish(&mut app);
    let (_, reader) = reader(&path);
    assert_eq!(
        reader.run().spacing.map(f64::to_bits),
        [0.0003_f64; 3].map(f64::to_bits)
    );
    assert_eq!(reader.run().counts, [4; 3]);
}

#[path = "voxel_material_cut_tests.rs"]
mod cut_tests;

#[path = "voxel_material_interface_tests.rs"]
mod interface;
