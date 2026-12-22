//! Per-step reconstruction of an embedded solid with a reentrant corner.
#![cfg(not(target_arch = "wasm32"))]
use rheon::{recording::*, voxel_material::*, *};
use std::sync::atomic::{AtomicUsize, Ordering};

const LIMIT: usize = 16 << 20;
const RECORD: usize = 128 << 10;

fn grid() -> GridGeometry {
    GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap()
}

fn mesh() -> CollisionMesh {
    let (l, m, h) = (0.21875, 0.5, 0.78125);
    let xy = [[l, l], [h, l], [h, m], [m, m], [m, h], [l, h]];
    let vertices = [l, h]
        .into_iter()
        .flat_map(|z| xy.map(|[x, y]| [x, y, z]))
        .collect();
    let mut faces = Vec::new();
    for i in 1..5 {
        faces.extend([[0, i + 1, i], [6, i + 6, i + 7]]);
    }
    for i in 0..6 {
        let j = (i + 1) % 6;
        faces.extend([[i, j, j + 6], [i, j + 6, i + 6]]);
    }
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

#[test]
fn a_single_shell_record_cannot_publish_or_replay_an_assembly() {
    let grid = GridGeometry::new([16, 8, 8], [0.125; 3], [0.; 3]).unwrap();
    let first = mesh();
    let second = CollisionMesh::new(
        first
            .vertices()
            .iter()
            .map(|&[x, y, z]| [1. + x, y, z])
            .collect(),
        first.triangles().to_vec(),
        first.policy(),
    )
    .unwrap();
    let cut = CutCellGeometry::from_closed_bodies(&grid, &[&first, &second], LIMIT).unwrap();
    assert!(matches!(
        voxel_material_publication_bytes_with_cut_cells(&cut, false, false, true),
        Err(RecordingError::Unsupported("multiple cut bodies"))
    ));

    // A low-level surface encoding can carry arbitrary triangles. The
    // single-shell reconstruction contract must still reject this payload.
    let bytes = voxel_cut_mesh_bytes(cut.source_mesh()).unwrap();
    let decoded = decode_voxel_cut_mesh(&bytes).unwrap();
    assert_eq!(
        CutCellGeometry::from_closed_mesh(&grid, &decoded, LIMIT),
        Err(CutCellError::InvalidShell)
    );
}

fn simulation(
    backend: PressureBackend,
    local: bool,
    physics: VoxelMaterialPhysics<'_>,
) -> VoxelMaterialSimulation {
    let f = (0..512)
        .map(|i| if i % 8 < 4 { 1.0 } else { 0.25 })
        .collect::<Vec<_>>();
    with_fractions(backend, local, physics, &f)
}

fn with_fractions(
    backend: PressureBackend,
    local: bool,
    physics: VoxelMaterialPhysics<'_>,
    f: &[f64],
) -> VoxelMaterialSimulation {
    let grid = grid();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh(), LIMIT).unwrap();
    let config = VoxelMaterialConfig {
        gravity: [0.3, 0., -1.],
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        memory_limit: LIMIT,
    };
    let ctor = if local {
        VoxelMaterialSimulation::new_with_subcycled_cut_cells
    } else {
        VoxelMaterialSimulation::new_with_cut_cells
    };
    ctor(
        grid,
        MaterialPair::water_air(),
        f,
        config,
        physics,
        backend,
        &cut,
    )
    .unwrap()
}

fn run(sim: &VoxelMaterialSimulation) -> RecordingRun {
    voxel_material_run(
        SessionIdentity {
            run_id: 197,
            source_revision: "cut-cell-contract".into(),
        },
        sim,
        [73; 32],
        "embedded solid",
    )
    .unwrap()
}

struct Temp(std::path::PathBuf);

impl Temp {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rheon cut archive {} {}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir.join("run.sqlite"))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

fn field<'a>(step: &'a mut RecordedStep, name: &str) -> &'a mut RecordedField {
    step.fields.iter_mut().find(|f| f.name == name).unwrap()
}

fn replace_bytes(run: &mut RecordingRun, offset: usize, bytes: &[u8]) {
    let prefix = "RVM17:".len();
    for (i, b) in bytes.iter().enumerate() {
        let pos = prefix + 2 * (offset + i);
        run.configuration
            .replace_range(pos..pos + 2, &format!("{b:02x}"));
    }
}

#[test]
fn bounded_codec_preserves_order_and_refuses_invalid_coordinates_or_connectivity() {
    let mesh = mesh();
    let bytes = voxel_cut_mesh_bytes(&mesh).unwrap();
    assert_eq!(bytes.len(), voxel_cut_mesh_len(&mesh));
    let rebuilt = decode_voxel_cut_mesh(&bytes).unwrap();
    assert_eq!(rebuilt.vertices(), mesh.vertices());
    assert_eq!(rebuilt.triangles(), mesh.triangles());
    assert_eq!(rebuilt.policy(), mesh.policy());
    assert_eq!(
        voxel_cut_mesh_sha256(&mesh),
        voxel_cut_mesh_sha256(&rebuilt)
    );
    for len in [0, 12, 13, bytes.len() - 1] {
        assert!(decode_voxel_cut_mesh(&bytes[..len]).is_err());
    }
    for (offset, value) in [
        (0, 0),
        (4, 0),
        (4, 1),
        (5, 255),
        (9, 255),
        (bytes.len() - 1, 255),
    ] {
        let mut bad = bytes.clone();
        bad[offset] = value;
        assert!(decode_voxel_cut_mesh(&bad).is_err());
    }
    for (index, error) in [(5, 0xffff_ffffu32), (9, 0xffff_ffff)] {
        let mut bad = bytes.clone();
        bad[index..index + 4].copy_from_slice(&error.to_le_bytes());
        assert!(matches!(
            decode_voxel_cut_mesh(&bad),
            Err(RecordingError::Limit(_))
        ));
    }
    let mut bad = bytes.clone();
    bad[13..21].copy_from_slice(&f64::NAN.to_le_bytes());
    assert!(decode_voxel_cut_mesh(&bad).is_err());
}

#[test]
fn subnormal_phase_contributions_survive_publication_and_decode() {
    let mut f = vec![0.25; 512];
    f[1] = f64::MIN_POSITIVE;
    f[2] = f64::from_bits(8);
    let mut sim = with_fractions(PressureBackend::Multigrid, true, Default::default(), &f);
    let run = run(&sim);
    for ordinal in [0, 1] {
        if ordinal > 0 {
            sim.step(0.001, |_| false).unwrap();
        }
        let step = voxel_material_publication(&sim, ordinal, RECORD).unwrap();
        let decoded = RecordedVoxelMaterial::decode(&run, &step).unwrap();
        assert_eq!(decoded.liquid_fraction, sim.state().liquid_fraction());
        assert_eq!(decoded.liquid_fraction[2].to_bits(), 8);
    }
}

#[test]
fn cold_reopen_reconstructs_concave_geometry_without_the_original_input() {
    let dir = Temp::new();
    let limits = RecordingLimits {
        max_database_bytes: 1 << 20,
        max_record_bytes: RECORD,
        max_records: 2,
    };
    let report = {
        let mut sim = simulation(PressureBackend::Multigrid, true, Default::default());
        let mut writer = StepRecorder::create(&dir.0, run(&sim), limits).unwrap();
        writer
            .append(&voxel_material_publication(&sim, 0, RECORD).unwrap())
            .unwrap();
        let report = sim.step(0.001, |_| false).unwrap();
        writer
            .append(&voxel_material_publication(&sim, 1, RECORD).unwrap())
            .unwrap();
        writer
            .finish("completed", "closed mesh test", Some(1))
            .unwrap();
        report
    };
    let reader = RecordingReader::open(&dir.0, limits).unwrap();
    reader.verify().unwrap();
    for ordinal in [1, 0] {
        let selected = reader.select(ordinal).unwrap();
        let fields = RecordedVoxelMaterial::decode(reader.run(), &selected).unwrap();
        let cut = fields.cut_cell_geometry.as_ref().unwrap();
        let prism = 0.5625_f64.powi(3) * 0.75;
        assert!((cut.solid_volume_m3() - prism).abs() < 1e-12);
        assert!(fields.metadata.local_transport);
        assert_eq!(fields.metadata.pressure_backend, PressureBackend::Multigrid);
        assert!(fields.is_solid_cell([2, 2, 2]));
        assert!(!fields.is_solid_cell([4, 4, 4]));
        assert!(!fields.is_solid_cell([1, 3, 3]));
        assert!(
            (cut.open_areas(Axis::Y)[grid().face_index(Axis::Y, [1, 4, 3]).unwrap()]
                - 0.75 * 0.125 * 0.125)
                .abs()
                < 1e-15
        );
        if ordinal == 1 {
            assert_eq!(fields.cut_phase_masses_kg, Some(report.phase_masses));
            assert_eq!(fields.interval_solid_load, report.solid_load);
            assert_eq!(fields.cut_transport_substeps, Some([1, 1]));
        } else {
            assert!(fields.interval_solid_load.is_none());
            assert!(fields.cut_transport_substeps.is_none());
        }
        let cap = cut.construction_bytes();
        RecordedVoxelMaterial::decode_with_cut_limit(reader.run(), &selected, cap).unwrap();
        assert!(matches!(
            RecordedVoxelMaterial::decode_with_cut_limit(reader.run(), &selected, cap - 1),
            Err(RecordingError::Limit(_))
        ));
    }
}

#[test]
fn decoder_rejects_wrong_masses_dry_samples_and_cartesian_only_flux_balance() {
    let mut sim = simulation(PressureBackend::Cpu, false, Default::default());
    let run = run(&sim);
    sim.step(0.001, |_| false).unwrap();
    let raw = || voxel_material_publication(&sim, 1, RECORD).unwrap();
    let mut step = raw();
    RecordedVoxelMaterial::decode(&run, &step).unwrap();
    let dry = grid().cell_index([2, 2, 2]).unwrap();
    let blocked = grid().face_index(Axis::X, [3, 2, 2]).unwrap();
    for (name, index, tag) in [
        ("velocity_x", blocked, "voxel solid face speed"),
        ("liquid_fraction", dry, "voxel solid cell fraction"),
        ("interval_pressure", dry, "voxel solid cell pressure"),
        ("liquid_fraction", 0, "voxel cut phase mass"),
        ("phase_mass", 1, "voxel cut phase mass"),
    ] {
        let mut bad = raw();
        field(&mut bad, name).data[8 * index..8 * index + 8]
            .copy_from_slice(&0.875f64.to_le_bytes());
        assert!(
            matches!(RecordedVoxelMaterial::decode(&run,&bad), Err(RecordingError::Invalid(value)) if value==tag)
        );
    }
    for name in ["velocity_x", "velocity_y", "velocity_z"] {
        field(&mut step, name).data.fill(0);
    }
    // This closed circulation has a zero Cartesian divergence, but one
    // of the two Y faces is only three quarters open.
    for (axis, name, p, speed) in [
        (Axis::X, "velocity_x", [1, 3, 3], 1.),
        (Axis::Y, "velocity_y", [1, 4, 3], 1.),
        (Axis::X, "velocity_x", [1, 4, 3], -1.),
        (Axis::Y, "velocity_y", [0, 4, 3], -1.),
    ] {
        let start = grid().face_index(axis, p).unwrap() * 8;
        field(&mut step, name).data[start..start + 8].copy_from_slice(&f64::to_le_bytes(speed));
    }
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel field divergence"))
    ));
}

#[test]
fn mismatched_source_or_transport_cannot_be_appended_or_relabelled() {
    let sim = simulation(PressureBackend::Cpu, true, Default::default());
    let h = run(&sim);
    for name in ["cut_mesh", "cut_transport"] {
        let mut step = voxel_material_publication(&sim, 0, RECORD).unwrap();
        field(&mut step, name).data[0] ^= 1;
        assert!(RecordedVoxelMaterial::decode(&h, &step).is_err());
        let path = Temp::new();
        let mut writer = StepRecorder::create(&path.0, h.clone(), Default::default()).unwrap();
        assert!(writer.append(&step).is_err());
        assert_eq!(writer.recorded_count(), 0);
        drop(writer);
        assert_eq!(
            RecordingReader::open(&path.0, Default::default())
                .unwrap()
                .count()
                .unwrap(),
            0
        );
    }
    let mut bad = h.clone();
    bad.configuration
        .replace_range(bad.configuration.len() - 2.., "04");
    assert!(voxel_material_metadata(&bad).is_err());
    let mut bad = h.clone();
    bad.configuration
        .replace_range(bad.configuration.len() - 2.., "ff");
    assert!(voxel_material_metadata(&bad).is_err());
    let mut bad = h.clone();
    bad.solver = VOXEL_MATERIAL_MULTIGRID_SOLVER.into();
    assert!(voxel_material_metadata(&bad).is_err());
    let step = voxel_material_publication(&sim, 0, RECORD).unwrap();
    for (offset, value) in [(488, 1), (557, 3)] {
        let mut bad = h.clone();
        replace_bytes(&mut bad, offset, &[value]);
        voxel_material_metadata(&bad).unwrap();
        assert!(matches!(
            RecordedVoxelMaterial::decode(&bad, &step),
            Err(RecordingError::Invalid(
                "voxel cut transport mode or substeps"
            ))
        ));
    }
}

#[test]
fn matching_digest_still_requires_a_closed_mesh_and_sufficient_solver_memory() {
    let sim = simulation(PressureBackend::Cpu, true, Default::default());
    let mut header = run(&sim);
    let mut step = voxel_material_publication(&sim, 0, RECORD).unwrap();
    let mut too_small = header.clone();
    let needed = VoxelMaterialSimulation::minimum_payload_with_subcycled_cut_cells(
        sim.state().cut_cell_geometry().unwrap(),
        PressureBackend::Cpu,
    )
    .unwrap();
    replace_bytes(&mut too_small, 88, &((needed - 1) as u64).to_le_bytes());
    voxel_material_metadata(&too_small).unwrap();
    assert!(matches!(
        RecordedVoxelMaterial::decode(&too_small, &step),
        Err(RecordingError::Invalid("voxel cut numerical budget"))
    ));

    let source = mesh();
    let open = CollisionMesh::new(
        source.vertices().to_vec(),
        source.triangles()[1..].to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    let bytes = voxel_cut_mesh_bytes(&open).unwrap();
    let f = field(&mut step, "cut_mesh");
    f.dimensions[0] = bytes.len() as u64;
    f.data = bytes;
    replace_bytes(&mut header, 525, &voxel_cut_mesh_sha256(&open));
    assert!(matches!(
        RecordedVoxelMaterial::decode(&header, &step),
        Err(RecordingError::Invalid("voxel cut geometry"))
    ));
}

fn open_thermal(momentum_transport: MomentumTransport) -> VoxelMaterialPhysics<'static> {
    let inflow = Inflow {
        liquid_fraction: 0.5,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.02,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 1.,
            inflow,
        }),
    ];
    let thermal = ThermalInput {
        temperature_kelvin: &[290.; 512],
        config: ThermalConfig {
            specific_heat_j_kg_k: [3000., 1000.],
            conductivity_w_m_k: [0.5, 0.01],
            wall_temperature_kelvin: [[None; 2]; 3],
        },
    };
    VoxelMaterialPhysics {
        thermal: Some(thermal),
        momentum_transport,
        open_boundaries: open,
        periodic_axes: [false, true, false],
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a supported NVIDIA device and cuda feature"]
fn centered_cuda_bulk_matches_host_stages_and_records_ordinary_transport() {
    check_bulk(MomentumTransport::Centered);
}

#[test]
#[ignore = "requires a supported NVIDIA device and cuda feature"]
fn incremental_bulk_keeps_pressure_through_cancel_and_matches_host() {
    check_bulk(MomentumTransport::Incremental);
}

fn check_bulk(method: MomentumTransport) {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        let create = || {
            let mut physics = open_thermal(method);
            if method == MomentumTransport::Incremental {
                physics.open_boundaries = OpenBoundaries::default();
            }
            simulation(backend, false, physics)
        };
        let mut host = create();
        host.enable_cuda_viscosity(LIMIT).unwrap();
        let mut bulk = create();
        let required = backend.device_array_bytes(&grid()).unwrap()
            + VoxelMaterialSimulation::cuda_viscosity_device_bytes(&grid()).unwrap();
        assert!(bulk.enable_cuda_bulk(required - 1).is_err());
        assert!(!bulk.uses_cuda_momentum() && !bulk.uses_cuda_viscosity());
        bulk.enable_cuda_bulk(required).unwrap();
        let header = run(&bulk);
        for i in 1..=3 {
            if i == 2 {
                assert!(matches!(
                    bulk.step(0.001, |s| s == VoxelMaterialStage::BeforeCommit),
                    Err(VoxelMaterialError::Cancelled)
                ));
                assert_eq!(bulk.state().time(), host.state().time());
                assert_eq!(bulk.state().pressure(), host.state().pressure());
                assert_eq!(
                    bulk.state().liquid_fraction(),
                    host.state().liquid_fraction()
                );
                assert_eq!(bulk.temperature_kelvin(), host.temperature_kelvin());
            }
            let hr = host.step(0.001, |_| false).unwrap();
            let br = bulk.step(0.001, |_| false).unwrap();
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                assert_eq!(bulk.state().velocity(axis), host.state().velocity(axis));
            }
            assert_eq!(bulk.state().pressure(), host.state().pressure());
            assert_eq!(
                bulk.state().liquid_fraction(),
                host.state().liquid_fraction()
            );
            assert_eq!(bulk.temperature_kelvin(), host.temperature_kelvin());
            assert_eq!(hr.solid_load, br.solid_load);
            assert_eq!(hr.transport.open_exchange, br.transport.open_exchange);
            let publication = voxel_material_publication(&bulk, i, RECORD).unwrap();
            let record = RecordedVoxelMaterial::decode(&header, &publication).unwrap();
            assert!(record.metadata.cuda_momentum && record.metadata.cuda_viscosity);
            assert!(!record.metadata.local_transport);
            assert_eq!(record.metadata.momentum_transport, method);
            assert_eq!(
                record.temperature_kelvin.as_deref(),
                host.temperature_kelvin()
            );
        }
    }
}

#[test]
fn thermal_and_open_records_keep_transfers_and_loads() {
    let mut sim = simulation(
        PressureBackend::Multigrid,
        false,
        open_thermal(MomentumTransport::LimitedLinear),
    );
    let header = run(&sim);
    let init = voxel_material_publication(&sim, 0, RECORD).unwrap();
    RecordedVoxelMaterial::decode(&header, &init).unwrap();
    let r = sim.step(0.001, |_| false).unwrap();
    let cap = voxel_material_publication_bytes_with_cut_cells(
        sim.state().cut_cell_geometry().unwrap(),
        true,
        true,
        true,
    )
    .unwrap();
    let step = voxel_material_publication(&sim, 1, cap).unwrap();
    let record = RecordedVoxelMaterial::decode(&header, &step).unwrap();
    assert_eq!(
        record.metadata.momentum_transport,
        MomentumTransport::LimitedLinear
    );
    assert_eq!(
        record.temperature_kelvin.as_deref(),
        sim.temperature_kelvin()
    );
    assert_eq!(record.interval_solid_load, r.solid_load);
    assert_eq!(
        record.interval_open_transport.unwrap().exchange,
        r.transport.open_exchange
    );
}

#[test]
#[ignore = "requires a CUDA device and cuda feature"]
fn device_recording_retains_backend_and_both_operators() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        let mut sim = simulation(backend, true, Default::default());
        sim.enable_cuda_bulk(LIMIT).unwrap();
        let h = run(&sim);
        let report = sim.step(0.001, |_| false).unwrap();
        let selected = voxel_material_publication(&sim, 1, RECORD).unwrap();
        drop(sim);
        let record = RecordedVoxelMaterial::decode(&h, &selected).unwrap();
        assert_eq!(record.metadata.pressure_backend, backend);
        assert!(
            record.metadata.cuda_momentum
                && record.metadata.cuda_viscosity
                && record.metadata.local_transport
        );
        assert_eq!(record.cut_phase_masses_kg, Some(report.phase_masses));
    }
}

#[test]
fn centered_cut_solver_binds_the_momentum_tag_in_header_and_field() {
    let mut sim = simulation(
        PressureBackend::Multigrid,
        false,
        VoxelMaterialPhysics {
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
    );
    let header = run(&sim);
    assert_eq!(header.solver, VOXEL_MATERIAL_CENTERED_CUT_SOLVER);
    assert!(header.configuration.starts_with("RVM19:"));
    for _ in 0..2 {
        let r = sim.step(0.001, |_| false).unwrap();
        let stress = r.viscosity.cut_wall_shear.unwrap();
        assert!(
            stress.mean_magnitude_pa >= 0. && stress.peak_magnitude_pa >= stress.mean_magnitude_pa
        );
        if r.generation == 2 {
            assert!(stress.mean_magnitude_pa > 0.);
        }
    }
    let mut step = voxel_material_publication(&sim, 2, RECORD).unwrap();
    let decoded = RecordedVoxelMaterial::decode(&header, &step).unwrap();
    assert_eq!(
        decoded.metadata.momentum_transport,
        MomentumTransport::Centered
    );
    let mut old = header.clone();
    old.solver = VOXEL_MATERIAL_CUT_CELL_SOLVER.into();
    old.configuration = old.configuration.replacen("RVM19:", "RVM17:", 1);
    assert!(voxel_material_metadata(&old).is_err());
    field(&mut step, "cut_transport").data[0] ^= 1 << 6;
    assert!(RecordedVoxelMaterial::decode(&header, &step).is_err());
}

#[test]
fn incremental_cut_pressure_records_absolute_pressure_and_binds_both_tags() {
    let mut sim = simulation(
        PressureBackend::Multigrid,
        false,
        VoxelMaterialPhysics {
            momentum_transport: MomentumTransport::Incremental,
            ..Default::default()
        },
    );
    let header = run(&sim);
    assert_eq!(header.solver, VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER);
    assert!(header.configuration.starts_with("RVM21:"));
    for step in 1..=3 {
        sim.step(0.001, |_| false).unwrap();
        let mut publication = voxel_material_publication(&sim, step, RECORD).unwrap();
        let decoded = RecordedVoxelMaterial::decode(&header, &publication).unwrap();
        assert_eq!(
            decoded.metadata.momentum_transport,
            MomentumTransport::Incremental
        );
        assert_eq!(
            decoded
                .interval_pressure
                .as_ref()
                .map(|(_, p)| p.as_slice()),
            sim.state().pressure()
        );
        assert_eq!(
            decoded.interval_solid_load,
            sim.last_report().unwrap().solid_load
        );
        field(&mut publication, "cut_transport").data[0] ^= 1 << 5;
        assert!(RecordedVoxelMaterial::decode(&header, &publication).is_err());
    }
    for (solver, prefix) in [
        (VOXEL_MATERIAL_INCREMENTAL_SOLVER, "RVM20:"),
        (VOXEL_MATERIAL_CENTERED_CUT_SOLVER, "RVM19:"),
    ] {
        let mut forged = header.clone();
        forged.solver = solver.into();
        forged.configuration = forged.configuration.replacen("RVM21:", prefix, 1);
        assert!(voxel_material_metadata(&forged).is_err());
    }
}

#[test]
fn recording_distinguishes_reservoirs_from_developed_sections() {
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[2] = [1., 0.].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow,
        })
    });
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid(),
        MaterialPair::water_air(),
        &[1.; 512],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            open_boundaries: open,
            ..Default::default()
        },
    )
    .unwrap();
    let header = run(&sim);
    let initial = voxel_material_publication(&sim, 0, RECORD).unwrap();
    RecordedVoxelMaterial::decode(&header, &initial).unwrap();
    sim.enable_developed_pressure_ends().unwrap();
    let identity = SessionIdentity {
        run_id: 7,
        source_revision: "developed".into(),
    };
    assert!(matches!(
        voxel_material_run(identity, &sim, [0; 32], "channel"),
        Err(RecordingError::Unsupported("developed pressure ends"))
    ));
    assert!(matches!(
        voxel_material_publication(&sim, 0, RECORD),
        Err(RecordingError::Unsupported("developed pressure ends"))
    ));
}

#[test]
fn legacy_profiles_reject_ramped_inlets_even_at_target_speed() {
    for integrated in [false, true] {
        let mut sim = simulation(
            PressureBackend::Multigrid,
            false,
            open_thermal(MomentumTransport::Centered),
        );
        let dt = 1e-4;
        if integrated {
            sim.enable_integrated_inlet_ramp(dt).unwrap();
        } else {
            sim.enable_inlet_ramp(dt).unwrap();
        }
        assert_eq!(sim.step(dt, |_| false).unwrap().time, dt);
        assert_eq!(sim.state().open_boundaries(), sim.target_open_boundaries());
        let identity = SessionIdentity {
            run_id: 7,
            source_revision: "ramp".into(),
        };
        assert!(matches!(
            voxel_material_run(identity, &sim, [0; 32], "cut"),
            Err(RecordingError::Unsupported("time-dependent velocity inlet"))
        ));
        assert!(matches!(
            voxel_material_publication(&sim, 1, RECORD),
            Err(RecordingError::Unsupported("time-dependent velocity inlet"))
        ));
    }
}

#[test]
fn legacy_profiles_cannot_silently_drop_planar_traction() {
    let mut sim = simulation(PressureBackend::Multigrid, false, Default::default());
    sim.enable_planar_wall_traction().unwrap();
    let identity = SessionIdentity {
        run_id: 7,
        source_revision: "planar".into(),
    };
    assert!(matches!(
        voxel_material_run(identity, &sim, [0; 32], "cut"),
        Err(RecordingError::Unsupported("planar wall traction"))
    ));
    assert!(matches!(
        voxel_material_publication(&sim, 0, RECORD),
        Err(RecordingError::Unsupported("planar wall traction"))
    ));
}
