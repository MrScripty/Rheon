#![cfg(not(target_arch = "wasm32"))]
use rheon::{recording::*, voxel_material::*, *};
use std::sync::atomic::{AtomicUsize, Ordering};
fn simulation() -> VoxelMaterialSimulation {
    let grid = GridGeometry::new([4; 3], [0.25; 3], [-0.0, -0.5, 0.125]).unwrap();
    let fractions = (0..64)
        .map(|i| if i % 4 < 2 && i / 16 < 2 { 1.0 } else { 0.0 })
        .collect::<Vec<_>>();
    VoxelMaterialSimulation::new(
        grid,
        MaterialPair::water_air(),
        &fractions,
        VoxelMaterialConfig {
            gravity: [-0.0, -1.0, 0.0],
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: 64 * 1024 * 1024,
        },
    )
    .unwrap()
}
fn header(sim: &VoxelMaterialSimulation) -> RecordingRun {
    voxel_material_run(
        SessionIdentity {
            run_id: 73,
            source_revision: "voxel-recording-test".into(),
        },
        sim,
        [37; 32],
        "test declaration; no benchmark/native validation",
    )
    .unwrap()
}

#[test]
fn fractional_solid_cannot_be_recorded_as_an_empty_domain_or_binary_mask() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let mesh = CollisionMesh::new(
        vec![
            [0.47, 0.47, 0.47],
            [0.59, 0.47, 0.47],
            [0.47, 0.59, 0.47],
            [0.47, 0.47, 0.59],
        ],
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, 64 << 20).unwrap();
    assert_eq!(cut.occupied_count(), 0);
    let mut sim = VoxelMaterialSimulation::new_with_cut_cells(
        grid,
        MaterialPair::water_air(),
        &[1.0; 512],
        simulation().config(),
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_CUT_CELL_SOLVER);
    assert!(run.configuration.starts_with("RVM17:"));
    assert!(is_voxel_material_solver(&run.solver));
    let m = voxel_material_metadata(&run).unwrap();
    assert_eq!(m.cut_mesh_sha256, Some(voxel_cut_mesh_sha256(&mesh)));
    assert!(m.solid_mask_sha256.is_none() && m.solid_box.is_none());
    for ordinal in [0, 1] {
        if ordinal == 1 {
            sim.step(0.001, |_| false).unwrap();
        }
        let cap = voxel_material_publication_bytes_with_cut_cells(&cut, ordinal == 1, false, false)
            .unwrap();
        assert!(matches!(
            voxel_material_publication(&sim, ordinal, cap - 1),
            Err(RecordingError::Limit(_))
        ));
        let step = voxel_material_publication(&sim, ordinal, cap).unwrap();
        assert!(step.field("solid_occupancy").is_none());
        assert_eq!(
            step.field("cut_mesh").unwrap().data,
            voxel_cut_mesh_bytes(&mesh).unwrap()
        );
        let record = RecordedVoxelMaterial::decode(&run, &step).unwrap();
        exact(&sim, &record);
        assert_eq!(record.cut_cell_geometry.as_ref(), Some(&cut));
        assert!(record.solid_mask.is_none());
        let mass = record.cut_phase_masses_kg.unwrap();
        let volume = (0.59_f64 - 0.47).powi(3) / 6.0;
        assert!((mass[0] - (1.0 - volume) * m.materials.liquid().density()).abs() < 1e-10);
        assert_eq!(mass[1], 0.0);
        assert!(record.allocated_bytes().unwrap() <= cap + cut.allocated_bytes());
        assert!(RecordedVoxelMaterial::decode(&header(&simulation()), &step).is_err());
    }
}

#[test]
fn periodic_spanning_box_records_force_and_zero_solid_seam_flux_on_each_axis() {
    verify_spanning_box(PressureBackend::Cpu);
    verify_spanning_box(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_steps_periodic_spanning_box() {
    verify_spanning_box(PressureBackend::Cuda);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_multigrid_records_open_spanning_box_and_sealed_mask() {
    verify_spanning_box(PressureBackend::CudaMultigrid);
    verify_multigrid_archive(PressureBackend::CudaMultigrid);
}

fn verify_spanning_box(backend: PressureBackend) {
    let axes = [Axis::X, Axis::Y, Axis::Z];
    for span in 0..3 {
        let stream = (span + 1) % 3;
        let cross = (span + 2) % 3;
        let mut counts = [4; 3];
        counts[stream] = 12;
        counts[cross] = 8;
        let grid = GridGeometry::new(counts, [0.125; 3], [0.0; 3]).unwrap();
        let mut periodic = [false; 3];
        periodic[span] = true;
        let mut lo = [0; 3];
        let mut hi = [4; 3];
        (lo[stream], hi[stream]) = (4, 7);
        (lo[cross], hi[cross]) = (3, 5);
        assert!(SolidBox::new(&grid, lo, hi).is_err());
        let solid = SolidBox::new_with_periodic_axes(&grid, lo, hi, periodic).unwrap();
        assert_eq!(solid.spanning_axis(), Some(axes[span]));
        let mut cut_short = hi;
        cut_short[span] -= 1;
        assert!(SolidBox::new_with_periodic_axes(&grid, lo, cut_short, periodic).is_err());

        let material = MaterialProperties::new(1.0, 0.01).unwrap();
        let inflow = Inflow {
            liquid_fraction: 1.0,
            temperature_kelvin: 293.15,
        };
        let mut open = OpenBoundaries::default();
        open.0[stream] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: 0.125,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.0,
                inflow,
            }),
        ];
        let mut walls = NoSlipWalls::default();
        walls.0[cross][1] = true;
        let mut config = simulation().config();
        config.gravity = [0.0; 3];
        let physics = VoxelMaterialPhysics {
            periodic_axes: periodic,
            no_slip_walls: walls,
            solid_box: Some(solid),
            open_boundaries: open,
            momentum_transport: MomentumTransport::LimitedLinear,
            ..Default::default()
        };
        let mut sim = VoxelMaterialSimulation::new_with_pressure_backend(
            grid.clone(),
            MaterialPair::new(material, material),
            &vec![1.0; grid.cell_len()],
            config,
            physics,
            backend,
        )
        .unwrap();
        let report = sim.step(0.01, |_| false).unwrap();
        assert_eq!(
            report.phase_masses,
            [(grid.cell_len() - 24) as f64 * grid.cell_volume(), 0.0]
        );
        assert!(report.projection.pressure.iterations > 0);
        assert!(report.projection.actual_divergence_max < 1e-8);
        let load = report.solid_load.unwrap();
        assert!(load.pressure.force_n[stream] > 0.0);
        assert_eq!(load.pressure.force_n[span], 0.0);
        assert!(load.viscosity.force_n[span].abs() < 1e-12);
        let mut paired = lo;
        paired[span] = counts[span] as usize;
        for p in [lo, paired] {
            let index = grid.face_index(axes[span], p).unwrap();
            assert_eq!(sim.state().velocity(axes[span])[index], 0.0);
        }

        let mut run = header(&sim);
        let (identifier, prefix) = match backend {
            PressureBackend::Multigrid => (VOXEL_MATERIAL_MULTIGRID_SOLVER, "RVM15:"),
            PressureBackend::CudaMultigrid => (VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER, "RVM16:"),
            PressureBackend::Cpu | PressureBackend::Cuda => {
                (VOXEL_MATERIAL_SPANNING_BOX_SOLVER, "RVM14:")
            }
        };
        assert_eq!(run.solver, identifier);
        assert!(run.configuration.starts_with(prefix));
        let sample = voxel_material_publication(&sim, 1, LIMIT).unwrap();
        let record = RecordedVoxelMaterial::decode(&run, &sample).unwrap();
        assert_eq!(record.metadata.solid_box, Some(solid));
        assert_eq!(
            record.metadata.momentum_transport,
            MomentumTransport::LimitedLinear
        );
        assert_eq!(record.metadata.pressure_backend, backend);
        assert_eq!(record.metadata.no_slip_walls, walls);
        exact(&sim, &record);
        let periodic_tag = prefix.len() + 2 * 128;
        run.configuration
            .replace_range(periodic_tag..periodic_tag + 2, "00");
        assert!(matches!(
            voxel_material_metadata(&run),
            Err(RecordingError::Invalid("voxel spanning box bounds"))
        ));
    }
}

#[test]
fn spanning_box_header_preserves_the_periodic_plane_at_256() {
    let grid = GridGeometry::new([4, 4, 256], [0.25; 3], [0.0; 3]).unwrap();
    let periodic_axes = [false, false, true];
    let solid =
        SolidBox::new_with_periodic_axes(&grid, [1, 1, 0], [3, 3, 256], periodic_axes).unwrap();
    let mut unpaired = periodic_axes;
    unpaired[2] = false;
    let fraction = vec![1.0; grid.cell_len()];
    let config = simulation().config();
    let physics = VoxelMaterialPhysics {
        solid_box: Some(solid),
        periodic_axes,
        ..Default::default()
    };
    assert!(matches!(
        VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            MaterialPair::water_air(),
            &fraction,
            config,
            VoxelMaterialPhysics {
                periodic_axes: unpaired,
                ..physics
            },
        ),
        Err(VoxelMaterialError::InvalidSolidBounds)
    ));
    assert!(
        SolidBox::new_with_periodic_axes(&grid, [1, 0, 0], [3, 4, 256], [false, true, true])
            .is_err()
    );
    let sim = VoxelMaterialSimulation::new_with_physics(
        grid,
        MaterialPair::water_air(),
        &fraction,
        config,
        physics,
    )
    .unwrap();
    let mut run = header(&sim);
    let metadata = voxel_material_metadata(&run).unwrap();
    assert_eq!(metadata.solid_box, Some(solid));
    assert_eq!(metadata.momentum_transport, MomentumTransport::DonorCell);
    let tag = run.configuration.len() - 2;
    run.configuration.replace_range(tag.., "02");
    assert!(matches!(
        voxel_material_metadata(&run),
        Err(RecordingError::Invalid("voxel momentum transport encoding"))
    ));
}

#[test]
fn elongated_voxel_domain_preserves_the_largest_interior_box_plane() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        check_elongated_voxel_archive(backend);
    }
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_steps_and_records_the_elongated_voxel_domain() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        check_elongated_voxel_archive(backend);
    }
}

fn check_elongated_voxel_archive(backend: PressureBackend) {
    let n = MAX_VOXEL_AXIS_CELLS;
    let grid = GridGeometry::new([n as u64, 4, 4], [0.125; 3], [0.0; 3]).unwrap();
    let solid = SolidBox::new(&grid, [n - 3, 1, 1], [n - 1, 3, 3]).unwrap();
    let fraction = vec![1.0; grid.cell_len()];
    let material = MaterialProperties::new(1.0, 0.003).unwrap();
    let reservoir = Inflow {
        liquid_fraction: 1.0,
        temperature_kelvin: 293.15,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.06,
            inflow: reservoir,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow: reservoir,
        }),
    ];
    let mut config = simulation().config();
    config.gravity = [0.0; 3];
    config.memory_limit = 8 << 20;
    let mut sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::new(material, material),
        &fraction,
        config,
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            solid_box: Some(solid),
            open_boundaries: open,
            ..Default::default()
        },
        backend,
    )
    .unwrap();
    let run = header(&sim);
    let limits = RecordingLimits {
        max_database_bytes: 16 << 20,
        max_record_bytes: 2 << 20,
        max_records: 2,
    };
    let path = path();
    // The upper planes need a second byte. A zero suffix is not canonical.
    let (head, high) = run.configuration.split_at(run.configuration.len() - 12);
    assert_eq!(high, "030000030000");
    let mut padded = run.clone();
    padded.configuration = format!("{head}000000000000");
    assert!(matches!(
        voxel_material_metadata(&padded),
        Err(RecordingError::Invalid("voxel solid box plane encoding"))
    ));
    let mut writer = StepRecorder::create(&path, run, limits).unwrap();
    writer
        .append(&voxel_material_publication(&sim, 0, limits.max_record_bytes).unwrap())
        .unwrap();
    let accepted = sim.step(0.01, |_| false).unwrap();
    assert!(accepted.projection.pressure.iterations > 0);
    assert!(accepted.projection.actual_divergence_max < 1e-8);
    assert_eq!(
        accepted.phase_masses,
        [(grid.cell_len() - 8) as f64 * grid.cell_volume(), 0.0]
    );
    assert!(accepted.solid_load.unwrap().pressure.force_n[0] > 0.0);
    writer
        .append(&voxel_material_publication(&sim, 1, limits.max_record_bytes).unwrap())
        .unwrap();
    drop(writer);
    let archive = RecordingReader::open(&path, limits).unwrap();
    let record = RecordedVoxelMaterial::decode(archive.run(), &archive.select(1).unwrap()).unwrap();
    assert_eq!(record.grid, grid);
    assert_eq!(record.metadata.solid_box, Some(solid));
    assert_eq!(record.metadata.pressure_backend, backend);
    assert!(record.is_solid_cell([n - 2, 1, 1]));
    assert!(!record.is_solid_cell([n - 1, 1, 1]));
    exact(&sim, &record);
}

#[test]
fn numerical_and_mask_constructors_reject_counts_outside_the_shared_range() {
    let material = MaterialPair::water_air();
    for count in [3, MAX_VOXEL_AXIS_CELLS as u64 + 1] {
        let grid = GridGeometry::new([count, 4, 4], [0.125; 3], [0.0; 3]).unwrap();
        let fraction = vec![1.0; grid.cell_len()];
        assert!(matches!(
            VoxelMaterialState::new(grid.clone(), material, &fraction, LIMIT),
            Err(VoxelMaterialError::UnsupportedCounts)
        ));
        assert!(matches!(
            VoxelMaterialSimulation::new(grid.clone(), material, &fraction, simulation().config()),
            Err(VoxelMaterialError::UnsupportedCounts)
        ));
        assert_eq!(
            SolidMask::from_cells(&grid, [[1; 3]]),
            Err(SolidMaskError::UnsupportedGrid)
        );
    }
}

#[test]
fn limited_momentum_archive_binds_the_method_and_checks_its_scratch_budget() {
    let seed = simulation();
    let state = seed.state();
    let grid = state.geometry();
    let method = MomentumTransport::LimitedLinear;
    let extra = method.additional_payload(grid).unwrap();
    let physics = VoxelMaterialPhysics {
        momentum_transport: method,
        ..Default::default()
    };
    let base = seed.allocated_bytes();
    let construct = |memory_limit| {
        VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            state.materials(),
            state.liquid_fraction(),
            VoxelMaterialConfig {
                memory_limit,
                ..seed.config()
            },
            physics,
        )
    };
    assert!(matches!(
        construct(base + extra - 1),
        Err(VoxelMaterialError::BufferLimit { required, .. }) if required == base + extra
    ));
    let mut sim = construct(base + extra).unwrap();
    assert_eq!(sim.allocated_bytes(), base + extra);
    sim.step(0.01, |_| false).unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER);
    assert_eq!(run.configuration.len(), "RVM13:".len() + 2 * 523);
    assert!(run.configuration.starts_with("RVM13:"));
    let sample = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let decoded = RecordedVoxelMaterial::decode(&run, &sample).unwrap();
    exact(&sim, &decoded);
    assert_eq!(decoded.metadata.momentum_transport, method);
    assert!(decoded.metadata.no_slip_walls.is_empty());
    assert!(decoded.solid_mask.is_none());
    assert_eq!(
        voxel_material_metadata(&header(&seed))
            .unwrap()
            .momentum_transport,
        MomentumTransport::DonorCell
    );

    let mut incompatible = run;
    incompatible.solver = VOXEL_MATERIAL_NO_SLIP_SOLVER.to_owned();
    incompatible.configuration = incompatible.configuration.replacen("RVM13:", "RVM12:", 1);
    assert!(matches!(
        voxel_material_metadata(&incompatible),
        Err(RecordingError::Invalid("voxel no-slip wall encoding"))
    ));
}

#[test]
fn cuda_archive_metadata_decodes_without_a_device_and_rejects_inconsistent_tags() {
    let sim = simulation();
    let cpu = header(&sim);
    assert_eq!(
        voxel_material_metadata(&cpu).unwrap().pressure_backend,
        PressureBackend::Cpu
    );

    // A synthetic typed header exercises cold decoding without claiming a GPU run.
    let sealed_fields = cpu.configuration.strip_prefix("RVM1:").unwrap();
    assert_eq!(sealed_fields.len(), 128 * 2);
    let mut cuda = cpu.clone();
    cuda.solver = VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER.into();
    cuda.configuration = format!("RVM10:{sealed_fields}{}", "00".repeat(488 - 128));
    let metadata = voxel_material_metadata(&cuda).unwrap();
    assert_eq!(metadata.pressure_backend, PressureBackend::Cuda);
    assert_eq!(metadata.constituents, VoxelConstituents::LiquidGas);
    assert_eq!(metadata.initial_input_sha256, [37; 32]);

    let mut mismatched = cuda.clone();
    mismatched.solver = VOXEL_MATERIAL_TWO_LIQUID_SOLVER.into();
    assert!(voxel_material_metadata(&mismatched).is_err());
    mismatched.configuration = mismatched.configuration.replacen("RVM10:", "RVM9:", 1);
    assert!(voxel_material_metadata(&mismatched).is_err());

    cuda.configuration.pop();
    cuda.configuration.push('1');
    assert!(voxel_material_metadata(&cuda).is_err());
}

#[test]
fn multigrid_archive_binds_mask_transport_and_lightest_fluid_gauge() {
    verify_multigrid_archive(PressureBackend::Multigrid);
}

fn verify_multigrid_archive(backend: PressureBackend) {
    let seed = simulation();
    let grid = seed.state().geometry();
    let mask = SolidMask::from_cells(grid, [[1, 1, 1], [1, 2, 1]]).unwrap();
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        seed.state().materials(),
        seed.state().liquid_fraction(),
        seed.config(),
        VoxelMaterialPhysics {
            momentum_transport: MomentumTransport::LimitedLinear,
            ..Default::default()
        },
        backend,
        &mask,
    )
    .unwrap();
    let run = header(&sim);
    let (solver, prefix) = if backend.is_cuda() {
        (VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER, "RVM16:")
    } else {
        (VOXEL_MATERIAL_MULTIGRID_SOLVER, "RVM15:")
    };
    assert_eq!(run.solver, solver);
    assert!(run.configuration.starts_with(prefix));
    assert!(is_voxel_material_solver(solver));
    sim.step(0.01, |_| false).unwrap();
    let mut publication = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let record = RecordedVoxelMaterial::decode(&run, &publication).unwrap();
    assert_eq!(record.metadata.pressure_backend, backend);
    exact(&sim, &record);
    assert_eq!(record.solid_mask.as_ref(), Some(&mask));
    assert_eq!(
        record.metadata.momentum_transport,
        MomentumTransport::LimitedLinear
    );
    let pressure = &record.interval_pressure.unwrap().1;
    assert_ne!(pressure[0], 0.0);
    // The first air cell in the authored field is index two.
    assert_eq!(pressure[2], 0.0);
    let field = publication
        .fields
        .iter_mut()
        .find(|f| f.name == "interval_pressure")
        .unwrap();
    assert!(field.stage.contains("minimum-density"));
    field.data[16..24].copy_from_slice(&1.0_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &publication),
        Err(RecordingError::Invalid("voxel pressure gauge"))
    ));
}

#[test]
fn cuda_multigrid_header_requires_matching_version_identifier_and_device_tag() {
    let mut run = header(&simulation());
    // Construct an independent metadata fixture, including the pressure byte
    // after the 488-byte binary liquid prefix, for readers without CUDA.
    let base = run.configuration.strip_prefix("RVM1:").unwrap();
    let payload = format!("{base}{}", "00".repeat(488 - 128));
    run.solver = VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER.into();
    for tag in ["00", "01", "02", "03", "04"] {
        run.configuration = format!("RVM16:{payload}{tag}{}0100", "00".repeat(34));
        let decoded = voxel_material_metadata(&run);
        if tag != "03" {
            assert!(matches!(
                decoded,
                Err(RecordingError::Invalid("voxel pressure backend encoding"))
            ));
            continue;
        }
        let decoded = decoded.unwrap();
        assert_eq!(decoded.pressure_backend, PressureBackend::CudaMultigrid);
        assert_eq!(decoded.momentum_transport, MomentumTransport::LimitedLinear);
        assert!(decoded.solid_mask_sha256.is_none());
        let mut mismatched = run.clone();
        mismatched.solver = VOXEL_MATERIAL_MULTIGRID_SOLVER.into();
        assert!(voxel_material_metadata(&mismatched).is_err());
        mismatched.configuration = mismatched.configuration.replacen("RVM16:", "RVM15:", 1);
        assert!(matches!(
            voxel_material_metadata(&mismatched),
            Err(RecordingError::Invalid("voxel pressure backend encoding"))
        ));
    }
}

#[test]
fn solid_mask_archive_binds_occupancy_to_each_selected_interval() {
    let seed = simulation();
    let grid = seed.state().geometry();
    let mask = SolidMask::from_cells(grid, [[1, 1, 1], [1, 2, 1], [2, 1, 1]]).unwrap();
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        seed.state().materials(),
        seed.state().liquid_fraction(),
        seed.config(),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, false],
            ..Default::default()
        },
        PressureBackend::Cpu,
        &mask,
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_SOLID_MASK_SOLVER);
    assert!(run.configuration.starts_with("RVM11:"));
    let limits = RecordingLimits {
        max_database_bytes: 4 << 20,
        max_record_bytes: LIMIT,
        max_records: 2,
    };
    let path = path();
    let mut writer = StepRecorder::create(&path, run.clone(), limits).unwrap();
    writer
        .append(&voxel_material_publication(&sim, 0, LIMIT).unwrap())
        .unwrap();
    sim.step(0.01, |_| false).unwrap();
    let mut publication = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    writer.append(&publication).unwrap();
    drop(writer);
    let reader = RecordingReader::open(&path, limits).unwrap();
    for ordinal in [1, 0] {
        let sample = reader.select(ordinal).unwrap();
        let decoded = RecordedVoxelMaterial::decode(reader.run(), &sample).unwrap();
        assert_eq!(decoded.solid_mask.as_ref(), Some(&mask));
        assert!(decoded.is_solid_cell([1, 2, 1]));
        assert!(!decoded.is_solid_cell([2, 2, 1]));
        assert_eq!(decoded.metadata.pressure_backend, PressureBackend::Cpu);
        if ordinal == 1 {
            exact(&sim, &decoded);
        }
    }

    publication
        .fields
        .iter_mut()
        .find(|f| f.name == "solid_occupancy")
        .unwrap()
        .data[0] ^= 1;
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &publication),
        Err(RecordingError::Invalid("voxel solid occupancy digest"))
    ));
}

#[test]
fn no_slip_archive_keeps_the_solid_mask_and_rejects_wall_tags_on_a_periodic_axis() {
    let seed = simulation();
    let grid = seed.state().geometry();
    let mask = SolidMask::from_cells(grid, [[1, 1, 1], [1, 2, 1]]).unwrap();
    let walls = NoSlipWalls([[false; 2], [false, true], [false; 2]]);
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        seed.state().materials(),
        seed.state().liquid_fraction(),
        seed.config(),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, false],
            no_slip_walls: walls,
            ..Default::default()
        },
        PressureBackend::Cpu,
        &mask,
    )
    .unwrap();
    sim.step(0.01, |_| false).unwrap();
    let step = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let mut run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_NO_SLIP_SOLVER);
    assert!(run.configuration.starts_with("RVM12:"));
    let decoded = RecordedVoxelMaterial::decode(&run, &step).unwrap();
    assert_eq!(decoded.metadata.no_slip_walls, walls);
    assert_eq!(decoded.solid_mask.as_ref(), Some(&mask));
    exact(&sim, &decoded);
    let len = run.configuration.len();
    run.configuration.replace_range(len - 2.., "09");
    assert!(matches!(
        voxel_material_metadata(&run),
        Err(RecordingError::Invalid("voxel no-slip wall faces"))
    ));
}

fn path() -> std::path::PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rheon-voxel-recording-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    dir.join("run.sqlite")
}
const LIMIT: usize = 128 * 1024;
fn exact(sim: &VoxelMaterialSimulation, record: &RecordedVoxelMaterial) {
    assert_eq!(record.liquid_fraction, sim.state().liquid_fraction());
    for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
        assert_eq!(record.velocity[d], sim.state().velocity(axis));
    }
    assert_eq!(record.metadata.initial_input_sha256, [37; 32]);
    assert_eq!(record.metadata.periodic_axes, sim.state().periodic_axes());
    assert_eq!(
        record.metadata.wall_contact_angles,
        sim.wall_contact_angles()
    );
    assert_eq!(
        record.metadata.surface_tension_n_m.to_bits(),
        sim.surface_tension().to_bits()
    );
    assert_eq!(record.metadata.thermal, sim.thermal_config());
    assert_eq!(
        record.metadata.open_boundaries,
        sim.state().open_boundaries()
    );
    assert_eq!(record.metadata.solid_box, sim.state().solid_box());
    assert_eq!(record.metadata.solid_motion, sim.solid_motion());
    assert_eq!(record.metadata.constituents, sim.constituents());
    assert_eq!(record.metadata.pressure_backend, sim.pressure_backend());
    assert_eq!(record.solid_frame, sim.state().solid_frame());
    assert_eq!(
        record.interval_translation,
        sim.last_report().and_then(|r| r.translation)
    );
    assert_eq!(
        record.interval_solid_load,
        sim.last_report().and_then(|r| r.solid_load)
    );
    assert_eq!(
        record.temperature_kelvin.as_deref(),
        sim.temperature_kelvin()
    );
    let a = record.metadata.materials;
    let b = sim.state().materials();
    assert_eq!(
        [
            a.liquid().density(),
            a.liquid().viscosity(),
            a.gas().density(),
            a.gas().viscosity()
        ]
        .map(f64::to_bits),
        [
            b.liquid().density(),
            b.liquid().viscosity(),
            b.gas().density(),
            b.gas().viscosity()
        ]
        .map(f64::to_bits)
    );
    assert_eq!(
        record.metadata.config.gravity.map(f64::to_bits),
        sim.config().gravity.map(f64::to_bits)
    );
    assert_eq!(record.grid, *sim.state().geometry());
    assert_eq!(record.generation, sim.state().generation());
    assert_eq!(record.time.to_bits(), sim.state().time().to_bits());
}

#[test]
fn binary_liquid_archives_preserve_constituent_identity_and_open_face_declarations() {
    let source = simulation();
    for constituents in [
        VoxelConstituents::ImmiscibleLiquids,
        VoxelConstituents::MiscibleLiquids {
            diffusivity_m2_s: 0.02,
        },
    ] {
        let state = source.state();
        let mut open = OpenBoundaries::default();
        open.0[1][1] = Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow: Inflow {
                liquid_fraction: 0.3,
                temperature_kelvin: 290.0,
            },
        });
        let materials = MaterialPair::new(
            MaterialProperties::new(998.0, 0.001).unwrap(),
            MaterialProperties::new(860.0, 0.004).unwrap(),
        );
        let mut sim = VoxelMaterialSimulation::new_with_physics(
            state.geometry().clone(),
            materials,
            state.liquid_fraction(),
            source.config(),
            VoxelMaterialPhysics {
                periodic_axes: [true, false, false],
                open_boundaries: open,
                constituents,
                ..Default::default()
            },
        )
        .unwrap();
        let mut run = header(&sim);
        assert_eq!(run.solver, VOXEL_MATERIAL_TWO_LIQUID_SOLVER);
        assert!(run.configuration.starts_with("RVM9:"));
        assert_eq!(run.configuration.len(), 5 + 2 * 488);
        sim.step(0.001, |_| false).unwrap();
        let accepted = voxel_material_publication(&sim, 1, LIMIT).unwrap();
        assert!(accepted.field("component_a_volume_fraction").is_some());
        assert!(accepted.field("liquid_fraction").is_none());
        let decoded = RecordedVoxelMaterial::decode(&run, &accepted).unwrap();
        assert!(decoded.interval_open_transport.is_some());
        exact(&sim, &decoded);

        let mode = 5 + 2 * 479;
        run.configuration.replace_range(mode..mode + 2, "00");
        assert!(matches!(
            voxel_material_metadata(&run),
            Err(RecordingError::Invalid("voxel binary liquid encoding")),
        ));
    }
}

#[test]
fn moving_box_archive_carries_exact_endpoint_pose_and_interval_impulse() {
    let source = simulation();
    let grid = source.state().geometry();
    let solid = SolidBox::new(grid, [2, 1, 1], [3, 3, 3]).unwrap();
    for motion in [
        SolidMotion::Prescribed {
            initial_velocity_m_s: [0.1, 0.0, 0.0],
            acceleration_m_s2: [0.25, 0.0, 0.0],
        },
        SolidMotion::FreeTranslation {
            axes: [true, false, false],
            mass_kg: 10.0,
            initial_velocity_m_s: [0.1, 0.0, 0.0],
            applied_force_n: [0.25, 0.0, 0.0],
        },
    ] {
        let mut sim = VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            source.state().materials(),
            source.state().liquid_fraction(),
            source.config(),
            VoxelMaterialPhysics {
                periodic_axes: [true, false, false],
                solid_box: Some(solid),
                solid_motion: motion,
                ..Default::default()
            },
        )
        .unwrap();
        let run = header(&sim);
        assert_eq!(run.solver, VOXEL_MATERIAL_MOVING_SOLVER);
        assert_eq!(run.configuration.len(), "RVM8:".len() + 2 * 329);
        assert!(sim.state().velocity(Axis::X).iter().any(|&v| v != 0.0));
        let constructor = voxel_material_publication(&sim, 0, LIMIT).unwrap();
        exact(
            &sim,
            &RecordedVoxelMaterial::decode(&run, &constructor).unwrap(),
        );
        assert!(
            constructor
                .field("solid_velocity")
                .unwrap()
                .evaluation_time
                .is_none()
        );

        sim.step(0.001, |_| false).unwrap();
        let mut accepted = voxel_material_publication(&sim, 1, LIMIT).unwrap();
        exact(
            &sim,
            &RecordedVoxelMaterial::decode(&run, &accepted).unwrap(),
        );
        assert_eq!(
            accepted.field("solid_fluid_impulse").is_some(),
            motion.uses_coupled_response()
        );
        let velocity = accepted
            .fields
            .iter_mut()
            .find(|f| f.name == "solid_velocity")
            .unwrap();
        velocity.data[8..16].copy_from_slice(&0.125_f64.to_le_bytes());
        assert!(matches!(
            RecordedVoxelMaterial::decode(&run, &accepted),
            Err(RecordingError::Invalid("voxel solid pose")),
        ));
    }
}

#[test]
fn open_recording_preserves_transfer_and_rejects_a_forged_inlet_speed() {
    let base = simulation();
    let grid = base.state().geometry();
    let inflow = Inflow {
        liquid_fraction: 0.5,
        temperature_kelvin: 298.0,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 3.0,
            inflow,
        }),
    ];
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        base.state().materials(),
        base.state().liquid_fraction(),
        base.config(),
        VoxelMaterialPhysics {
            open_boundaries: open,
            ..Default::default()
        },
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_OPEN_SOLVER);
    assert!(run.configuration.starts_with("RVM7:"));
    let initial = voxel_material_publication(&sim, 0, LIMIT).unwrap();
    exact(
        &sim,
        &RecordedVoxelMaterial::decode(&run, &initial).unwrap(),
    );
    let report = sim.step(0.001, |_| false).unwrap();
    let mut accepted = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let record = RecordedVoxelMaterial::decode(&run, &accepted).unwrap();
    exact(&sim, &record);
    assert_eq!(
        record.interval_open_transport.unwrap().exchange,
        report.transport.open_exchange
    );
    let field = accepted
        .fields
        .iter_mut()
        .find(|f| f.name == "velocity_x")
        .unwrap();
    field.data[..8].copy_from_slice(&0.2_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &accepted),
        Err(RecordingError::Invalid("voxel prescribed inlet speed"))
    ));
}

#[test]
fn fixed_box_record_preserves_loads_and_rejects_flow_inside_the_solid() {
    let base = simulation();
    let grid = base.state().geometry();
    let solid = SolidBox::new(grid, [1; 3], [2; 3]).unwrap();
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        base.state().materials(),
        base.state().liquid_fraction(),
        base.config(),
        VoxelMaterialPhysics {
            solid_box: Some(solid),
            ..Default::default()
        },
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_SOLID_SOLVER);
    assert!(run.configuration.starts_with("RVM6:"));
    let initial = voxel_material_publication(&sim, 0, LIMIT).unwrap();
    exact(
        &sim,
        &RecordedVoxelMaterial::decode(&run, &initial).unwrap(),
    );
    sim.step(0.001, |_| false).unwrap();
    let mut accepted = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    exact(
        &sim,
        &RecordedVoxelMaterial::decode(&run, &accepted).unwrap(),
    );
    assert!(accepted.field("solid_torque").is_some());

    let field = accepted
        .fields
        .iter_mut()
        .find(|f| f.name == "velocity_x")
        .unwrap();
    let start = grid.face_index(Axis::X, [1; 3]).unwrap() * 8;
    field.data[start..start + 8].copy_from_slice(&0.1_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &accepted),
        Err(RecordingError::Invalid("voxel solid face speed"))
    ));
}

#[test]
fn thermal_recordings_bind_temperature_units_range_and_face_configuration() {
    let sealed = simulation();
    let source = sealed.state();
    let input = vec![290.0; source.geometry().cell_len()];
    let config = ThermalConfig {
        specific_heat_j_kg_k: [4180.0, 1005.0],
        conductivity_w_m_k: [0.6, 0.026],
        wall_temperature_kelvin: [[None; 2], [Some(320.0), None], [None; 2]],
    };
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        source.geometry().clone(),
        source.materials(),
        source.liquid_fraction(),
        sealed.config(),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            thermal: Some(ThermalInput {
                config,
                temperature_kelvin: &input,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_THERMAL_SOLVER);
    assert!(run.configuration.starts_with("RVM5:"));
    let initial = voxel_material_publication(&sim, 0, LIMIT).unwrap();
    exact(
        &sim,
        &RecordedVoxelMaterial::decode(&run, &initial).unwrap(),
    );
    sim.step(0.001, |_| false).unwrap();
    let mut accepted = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    exact(
        &sim,
        &RecordedVoxelMaterial::decode(&run, &accepted).unwrap(),
    );
    assert_eq!(accepted.field("temperature").unwrap().units, "K");
    let field = accepted
        .fields
        .iter_mut()
        .find(|f| f.name == "temperature")
        .unwrap();
    field.data[..8].copy_from_slice(&(-1.0_f64).to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &accepted),
        Err(RecordingError::Invalid("voxel temperature range"))
    ));

    let mut invalid = run;
    let mask = "RVM5:".len() + 128 * 2;
    invalid.configuration.replace_range(mask..mask + 2, "07");
    assert!(matches!(
        voxel_material_metadata(&invalid),
        Err(RecordingError::Invalid("voxel thermal settings"))
    ));
}

#[test]
fn wetting_recording_preserves_face_angles_and_validates_periodic_compatibility() {
    let sealed = simulation();
    let mut sim = VoxelMaterialSimulation::new_with_wetting(
        sealed.state().geometry().clone(),
        sealed.state().materials(),
        sealed.state().liquid_fraction(),
        sealed.config(),
        [true, false, false],
        0.072,
        WallContactAngles([[None; 2], [Some(61.25), None], [None, Some(120.5)]]),
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_WETTING_SOLVER);
    assert!(run.configuration.starts_with("RVM4:"));
    sim.step(0.001, |_| false).unwrap();
    let step = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    exact(&sim, &RecordedVoxelMaterial::decode(&run, &step).unwrap());

    let mut invalid = run.clone();
    let mask = "RVM4:".len() + 128 * 2;
    invalid.configuration.replace_range(mask..mask + 2, "03");
    assert!(matches!(
        voxel_material_metadata(&invalid),
        Err(RecordingError::Invalid("voxel wall contact angles"))
    ));
    let mut empty = run;
    let angles = empty.configuration.len() - 6 * 16;
    empty
        .configuration
        .replace_range(angles.., &"0".repeat(6 * 16));
    assert!(matches!(
        voxel_material_metadata(&empty),
        Err(RecordingError::Invalid(
            "voxel wetting profile requires a contact angle"
        ))
    ));
}

#[test]
fn capillary_recording_declares_tension_and_rejects_a_nonpositive_coefficient() {
    let sealed = simulation();
    let mut sim = VoxelMaterialSimulation::new_with_surface_tension(
        sealed.state().geometry().clone(),
        sealed.state().materials(),
        sealed.state().liquid_fraction(),
        sealed.config(),
        [true, false, true],
        0.072,
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_CAPILLARY_SOLVER);
    assert!(run.configuration.starts_with("RVM3:"));
    sim.step(0.001, |_| false).unwrap();
    let step = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let decoded = RecordedVoxelMaterial::decode(&run, &step).unwrap();
    exact(&sim, &decoded);
    let mut invalid = run;
    let start = invalid.configuration.len() - 16;
    invalid
        .configuration
        .replace_range(start.., "0000000000000000");
    assert!(matches!(
        voxel_material_metadata(&invalid),
        Err(RecordingError::Invalid("voxel capillary coefficient"))
    ));
}

#[test]
fn periodic_recording_preserves_face_pairs_and_rejects_a_mismatched_copy() {
    let sealed = simulation();
    let mut config = sealed.config();
    config.gravity = [3.0, 0.0, 0.0];
    let mut sim = VoxelMaterialSimulation::new_with_periodic_axes(
        sealed.state().geometry().clone(),
        sealed.state().materials(),
        sealed.state().liquid_fraction(),
        config,
        [true, false, false],
    )
    .unwrap();
    let run = header(&sim);
    assert_eq!(run.solver, VOXEL_MATERIAL_PERIODIC_SOLVER);
    assert!(run.configuration.starts_with("RVM2:"));
    let limits = RecordingLimits {
        max_records: 2,
        max_record_bytes: LIMIT,
        max_database_bytes: 1024 * 1024,
    };
    let path = path();
    let mut writer = StepRecorder::create(&path, run.clone(), limits).unwrap();
    writer
        .append(&voxel_material_publication(&sim, 0, LIMIT).unwrap())
        .unwrap();
    sim.step(0.001, |_| false).unwrap();
    let accepted = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    writer.append(&accepted).unwrap();
    writer
        .finish("completed", "periodic component test", Some(1))
        .unwrap();
    drop(writer);

    let reader = RecordingReader::open(&path, limits).unwrap();
    let cold = RecordedVoxelMaterial::decode(reader.run(), &reader.select(1).unwrap()).unwrap();
    exact(&sim, &cold);
    assert!(cold.velocity[0][0] > 0.0);
    let mut bad = accepted;
    let upper = sim
        .state()
        .geometry()
        .face_index(Axis::X, [4, 0, 0])
        .unwrap()
        * 8;
    bad.fields[0].data[upper..upper + 8].copy_from_slice(&1.0_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &bad),
        Err(RecordingError::Invalid("voxel periodic seam velocity"))
    ));
    let mut invalid_mask = run;
    let mask_start = invalid_mask.configuration.len() - 2;
    invalid_mask.configuration.replace_range(mask_start.., "08");
    assert!(matches!(
        voxel_material_metadata(&invalid_mask),
        Err(RecordingError::Invalid("voxel periodic axes"))
    ));
}
#[test]
fn exact_constructor_and_accepted_fields_roundtrip_through_actual_sqlite() {
    let path = path();
    let mut sim = simulation();
    let run = header(&sim);
    let limits = RecordingLimits {
        max_records: 4,
        max_record_bytes: LIMIT,
        max_database_bytes: 1024 * 1024,
    };
    let mut writer = StepRecorder::create(&path, run.clone(), limits).unwrap();
    let initial = voxel_material_publication(&sim, 0, LIMIT).unwrap();
    assert!(initial.field("interval_pressure").is_none());
    let retained = RecordedVoxelMaterial::decode(&run, &initial).unwrap();
    exact(&sim, &retained);
    assert!(retained.interval_pressure.is_none());
    writer.append(&initial).unwrap();
    for ordinal in 1..=3 {
        sim.step(0.001, |_| false).unwrap();
        let step = voxel_material_publication(&sim, ordinal, LIMIT).unwrap();
        let decoded = RecordedVoxelMaterial::decode(&run, &step).unwrap();
        exact(&sim, &decoded);
        assert_eq!(
            decoded.interval_pressure.as_ref().unwrap().1,
            sim.state().pressure().unwrap()
        );
        assert_eq!(step.field("interval_pressure").unwrap().scalar_type, "f64");
        writer.append(&step).unwrap();
    }
    // Earlier inspection values own their bytes despite subsequent simulation.
    assert_eq!(retained.generation, 0);
    assert_eq!(retained.liquid_fraction.iter().sum::<f64>(), 16.0);
    writer
        .finish("completed", "three accepted component intervals", Some(3))
        .unwrap();
    drop(writer);
    let reader = RecordingReader::open(&path, limits).unwrap();
    assert_eq!(reader.status().unwrap().outcome, "completed");
    let step = reader.select(3).unwrap();
    let cold = RecordedVoxelMaterial::decode(reader.run(), &step).unwrap();
    exact(&sim, &cold);
    assert!(RecordedCarrier::decode(reader.run(), &step).is_err());
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
#[test]
fn strict_field_method_and_interval_validation_refuses_reinterpretation() {
    let mut sim = simulation();
    sim.step(0.001, |_| false).unwrap();
    let run = header(&sim);
    let make = || voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let mut wrong = run.clone();
    wrong.solver = "rheon-carrier-full-box-v1/jacobi-pcg".into();
    assert!(matches!(
        RecordedVoxelMaterial::decode(&wrong, &make()),
        Err(RecordingError::Unsupported("voxel recording method"))
    ));
    wrong = run.clone();
    wrong.configuration.push('0');
    assert!(matches!(
        RecordedVoxelMaterial::decode(&wrong, &make()),
        Err(RecordingError::Invalid("voxel configuration length"))
    ));
    let mut step = make();
    step.fields[0].scalar_type = "f32".into();
    assert!(RecordedVoxelMaterial::decode(&run, &step).is_err());
    let mut step = make();
    step.fields[0].association = "cell_center".into();
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel field schema"))
    ));
    let mut step = make();
    step.fields[3].data[..8].copy_from_slice(&1.1_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel fraction range"))
    ));
    let mut step = make();
    step.fields[0].data[..8].copy_from_slice(&1.0_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel closed wall velocity"))
    ));
    let mut step = make();
    step.fields[4].evaluation_time = Some(step.time);
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel pressure interval"))
    ));
    let mut step = make();
    step.fields[4].data[..8].copy_from_slice(&1.0_f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel pressure gauge"))
    ));
    let mut step = make();
    step.fields.pop();
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel field inventory"))
    ));
}
#[test]
fn payload_admission_and_cancelled_step_keep_exact_last_accepted_publication() {
    let mut sim = simulation();
    assert!(matches!(
        voxel_material_publication(&sim, 0, 1),
        Err(RecordingError::Limit("voxel publication payload"))
    ));
    sim.step(0.001, |_| false).unwrap();
    let before = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    let mut reached = false;
    assert!(matches!(
        sim.step(0.001, |stage| {
            if stage == VoxelMaterialStage::BeforeCommit {
                reached = true;
                true
            } else {
                false
            }
        }),
        Err(VoxelMaterialError::Cancelled)
    ));
    assert!(reached);
    let after = voxel_material_publication(&sim, 1, LIMIT).unwrap();
    assert_eq!(before.fields, after.fields);
    assert_eq!(before.controls, after.controls);
    assert_eq!(before.time, after.time);
}

#[test]
fn exported_publication_budget_admits_constructor_and_accepted_payload() {
    let mut sim = simulation();
    for ordinal in 0..=1 {
        let accepted = ordinal != 0;
        let budget = voxel_material_publication_bytes(sim.state().geometry(), accepted).unwrap();
        let publication = voxel_material_publication(&sim, ordinal, budget).unwrap();
        assert_eq!(publication.fields.len(), if accepted { 5 } else { 4 });
        assert!(matches!(
            voxel_material_publication(&sim, ordinal, budget - 1),
            Err(RecordingError::Limit("voxel publication payload"))
        ));
        if !accepted {
            sim.step(0.001, |_| false).unwrap();
        }
    }
}

#[test]
fn interval_timestamp_preserves_original_clock_instead_of_inverse_subtraction() {
    let original = simulation();
    let mut sim = VoxelMaterialSimulation::new(
        original.state().geometry().clone(),
        original.state().materials(),
        original.state().liquid_fraction(),
        VoxelMaterialConfig {
            gravity: [0.0; 3],
            ..original.config()
        },
    )
    .unwrap();
    let mut exposed = false;
    for ordinal in 1..=3 {
        let start = sim.state().time();
        let report = sim.step(0.1, |_| false).unwrap();
        let step = voxel_material_publication(&sim, ordinal, LIMIT).unwrap();
        assert_eq!(report.interval_start.to_bits(), start.to_bits());
        assert_eq!(
            step.field("interval_pressure")
                .unwrap()
                .evaluation_time
                .unwrap()
                .to_bits(),
            start.to_bits()
        );
        exposed |= (report.time - report.dt).to_bits() != start.to_bits();
    }
    assert!(exposed, "fixture must expose inverse-subtraction rounding");
}

#[test]
fn centered_momentum_binds_the_accepted_state_and_retries_each_cancelled_stage() {
    let seed = simulation();
    let state = seed.state();
    for (method, solver, prefix) in [
        (
            MomentumTransport::Centered,
            VOXEL_MATERIAL_CENTERED_SOLVER,
            "RVM18:",
        ),
        (
            MomentumTransport::Incremental,
            VOXEL_MATERIAL_INCREMENTAL_SOLVER,
            "RVM20:",
        ),
    ] {
        let limit = seed.allocated_bytes() + method.additional_payload(state.geometry()).unwrap();
        let construct = |memory_limit| {
            VoxelMaterialSimulation::new_with_physics(
                state.geometry().clone(),
                state.materials(),
                state.liquid_fraction(),
                VoxelMaterialConfig {
                    memory_limit,
                    ..seed.config()
                },
                VoxelMaterialPhysics {
                    momentum_transport: method,
                    ..Default::default()
                },
            )
        };
        assert!(
            matches!(construct(limit-1),Err(VoxelMaterialError::BufferLimit{required,..}) if required==limit)
        );
        let mut sim = construct(limit).unwrap();
        assert_eq!(sim.allocated_bytes(), limit);
        assert_eq!(sim.state().cut_wall_shear_pa().count(), 0);
        assert_eq!(sim.state().cut_wall_shear_estimates().count(), 0);
        sim.step(0.002, |_| false).unwrap();
        let run = header(&sim);
        assert_eq!(run.solver, solver);
        assert!(run.configuration.starts_with(prefix));
        let mut bad = run.clone();
        let end = bad.configuration.len();
        bad.configuration.replace_range(end - 4..end - 2, "01");
        assert!(voxel_material_metadata(&bad).is_err());
        let mut polls = 0;
        sim.step(0.002, |stage| {
            polls += usize::from(stage == VoxelMaterialStage::Transport);
            false
        })
        .unwrap();
        assert!(polls >= 3);
        let accepted = voxel_material_publication(&sim, 2, LIMIT).unwrap();
        let decoded = RecordedVoxelMaterial::decode(&run, &accepted).unwrap();
        assert_eq!(decoded.metadata.momentum_transport, method);
        exact(&sim, &decoded);
        for point in polls - 2..=polls {
            let mut retry = construct(limit).unwrap();
            retry.step(0.002, |_| false).unwrap();
            let previous = voxel_material_publication(&retry, 1, LIMIT).unwrap();
            let mut calls = 0;
            let cancelled = retry.step(0.002, |stage| {
                calls += usize::from(stage == VoxelMaterialStage::Transport);
                calls == point
            });
            assert!(matches!(cancelled, Err(VoxelMaterialError::Cancelled)));
            exact(
                &retry,
                &RecordedVoxelMaterial::decode(&run, &previous).unwrap(),
            );
            retry.step(0.002, |_| false).unwrap();
            exact(&retry, &decoded);
        }
    }
}

fn incremental_hydrostatic(backend: PressureBackend) {
    let seed = simulation();
    let grid = seed.state().geometry();
    let fractions = (0..64)
        .map(|i| if i / 4 % 4 < 2 { 1. } else { 0. })
        .collect::<Vec<_>>();
    let build = |open_boundaries| {
        VoxelMaterialSimulation::new_with_pressure_backend(
            grid.clone(),
            MaterialPair::water_air(),
            &fractions,
            seed.config(),
            VoxelMaterialPhysics {
                momentum_transport: MomentumTransport::Incremental,
                open_boundaries,
                ..Default::default()
            },
            backend,
        )
    };
    let mut open = OpenBoundaries::default();
    open.0[1][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 300.,
        },
    });
    assert!(matches!(
        build(open),
        Err(VoxelMaterialError::UnsupportedIncrementalPressure)
    ));
    let mut sim = build(Default::default()).unwrap();
    let h = header(&sim);
    for (step, dt) in [0.002, 0.001, 0.003].into_iter().enumerate() {
        sim.step(dt, |_| false).unwrap();
        let p = sim.state().pressure().unwrap();
        for j in 0..3 {
            let f = 0.5 * (fractions[4 * j] + fractions[4 * j + 4]);
            let rho = MaterialPair::water_air().liquid().density() * f
                + MaterialPair::water_air().gas().density() * (1. - f);
            assert!(
                (p[j * 4 + 4] - p[j * 4] + 0.25 * rho).abs() < 1e-6,
                "{backend:?} step {step}, j={j} rho={rho} residual {}",
                p[j * 4 + 4] - p[j * 4] + 0.25 * rho
            );
        }
        let publication = voxel_material_publication(&sim, step + 1, LIMIT).unwrap();
        exact(
            &sim,
            &RecordedVoxelMaterial::decode(&h, &publication).unwrap(),
        );
    }
}
#[test]
fn incremental_pressure_preserves_two_layer_hydrostatics() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        incremental_hydrostatic(backend);
    }
}
#[test]
#[ignore = "requires CUDA hardware"]
fn incremental_cuda_pressure_preserves_two_layer_hydrostatics() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        incremental_hydrostatic(backend);
    }
}
