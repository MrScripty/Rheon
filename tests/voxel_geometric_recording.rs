//! Independent wire checks and cold playback for PLIC inspection profiles.
#![cfg(not(target_arch = "wasm32"))]
use rheon::{recording::*, voxel_material::*, *};
use std::sync::atomic::{AtomicUsize, Ordering};

const LIMIT: usize = 16 << 20;
const H: f64 = 0.125;
const SCHEME: PhaseTransport = PhaseTransport::PlicWithInterfaceSubsteps;
type Sim = VoxelMaterialSimulation;

fn grid() -> GridGeometry {
    GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap()
}

fn config() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-13,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        gravity: [0.; 3],
        memory_limit: LIMIT,
    }
}

fn openings(axis: usize) -> OpenBoundaries {
    let mut open = OpenBoundaries::default();
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 293.15,
    };
    open.0[axis] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.25,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 1.,
            inflow,
        }),
    ];
    open
}

fn outlet(cut: bool, backend: PressureBackend) -> Sim {
    let g = grid();
    let physics = VoxelMaterialPhysics {
        open_boundaries: openings(0),
        ..Default::default()
    };
    // The outlet holds a thin film, so the reported number of momentum
    // updates must be recovered from the interval instead of assuming one.
    let f = [0., 0., 0., 0., 0., 0., 0., 0.01].repeat(64);
    let pair = MaterialPair::water_air();
    if !cut {
        return Sim::new_with_pressure_backend(g, pair, &f, config(), physics, backend).unwrap();
    }
    let geometry = tetrahedron(&g);
    Sim::new_with_cut_cells(g, pair, &f, config(), physics, backend, &geometry).unwrap()
}

fn tetrahedron(g: &GridGeometry) -> CutCellGeometry {
    let mesh = CollisionMesh::new(
        vec![
            [0.47; 3],
            [0.59, 0.47, 0.47],
            [0.47, 0.59, 0.47],
            [0.47, 0.47, 0.59],
        ],
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    CutCellGeometry::from_closed_mesh(g, &mesh, LIMIT).unwrap()
}

fn header(sim: &Sim) -> Result<RecordingRun, RecordingError> {
    voxel_material_run(
        SessionIdentity {
            run_id: 17,
            source_revision: "PLIC inspection".into(),
        },
        sim,
        [31; 32],
        "geometric recording test",
    )
}

struct Archive(std::path::PathBuf);

impl Archive {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rheon PLIC {} {}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path.join("run.sqlite"))
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

fn write_at_limit(sim: &Sim, ordinal: usize) -> RecordedStep {
    let state = sim.state();
    let accepted = state.generation() != 0;
    let open = !state.open_boundaries().is_empty();
    let cap = if let Some(cut) = state.cut_cell_geometry() {
        voxel_material_publication_bytes_with_cut_cells(cut, accepted, false, open)
    } else if state.solid_mask().is_some() {
        voxel_material_publication_bytes_with_mask(
            state.geometry(),
            accepted,
            false,
            open,
            sim.solid_motion(),
        )
    } else {
        voxel_material_publication_bytes_with_motion(
            state.geometry(),
            accepted,
            false,
            state.solid_box().is_some(),
            open,
            sim.solid_motion(),
        )
    }
    .unwrap();
    assert!(matches!(
        voxel_material_publication(sim, ordinal, cap - 1),
        Err(RecordingError::Limit(_))
    ));
    let step = voxel_material_publication(sim, ordinal, cap).unwrap();
    assert!(step.allocated_bytes().unwrap() <= cap);
    step
}

#[test]
fn cold_reopen_preserves_the_draining_film_pressure_load_and_exchange() {
    cold_reopen(PressureBackend::Multigrid, 0x90);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_pressure_preserves_the_geometric_archive_and_excludes_device_viscosity() {
    cold_reopen(PressureBackend::Cuda, 0x88);
    cold_reopen(PressureBackend::CudaMultigrid, 0x98);
    let mut sim = outlet(true, PressureBackend::Cuda);
    sim.enable_cuda_viscosity(LIMIT).unwrap();
    unrecordable(&GeometricTank::with_interface_substeps(sim).unwrap());
}

fn cold_reopen(backend: PressureBackend, flags: u8) {
    for cut in [false, true] {
        let path = Archive::new();
        let (solver, prefix, n, field) = if cut {
            (
                VOXEL_MATERIAL_PLIC_CUT_SOLVER,
                "RVM23:",
                558,
                "cut_transport",
            )
        } else {
            (
                VOXEL_MATERIAL_PLIC_SOLVER,
                "RVM22:",
                525,
                "interface_transport",
            )
        };
        let (report, pressure, fraction) = {
            let mut tank = GeometricTank::with_interface_substeps(outlet(cut, backend)).unwrap();
            let run = header(tank.simulation()).unwrap();
            assert_eq!(run.solver, solver);
            assert!(is_voxel_material_solver(&run.solver));
            assert!(run.configuration.starts_with(prefix));
            assert_eq!(run.configuration.len(), 6 + 2 * n);
            assert_eq!(&run.configuration[6 + 2 * 523..6 + 2 * 524], "04");
            let mut writer = StepRecorder::create(&path.0, run, Default::default()).unwrap();
            let initial = write_at_limit(tank.simulation(), 0);
            assert_eq!(initial.field(field).unwrap().data, [flags, 0, 0]);
            writer.append(&initial).unwrap();
            let report = tank.step(0.0625, |_| false).unwrap();
            assert!(report.transport.momentum_substeps > 1);
            assert_eq!(report.transport.phase_substeps, 1);
            let step = write_at_limit(tank.simulation(), 1);
            assert_eq!(
                step.field(field).unwrap().data,
                [flags, 1, report.transport.momentum_substeps as u8]
            );
            assert!(step.controls.starts_with(solver.split_once('/').unwrap().1));
            writer.append(&step).unwrap();
            writer.finish("completed", "outlet film", Some(1)).unwrap();
            (
                report,
                tank.state().pressure().unwrap().to_vec(),
                tank.state().liquid_fraction().to_vec(),
            )
        };
        let reader = RecordingReader::open(&path.0, Default::default()).unwrap();
        reader.verify().unwrap();
        let read =
            |i| RecordedVoxelMaterial::decode(reader.run(), &reader.select(i).unwrap()).unwrap();
        let end = read(1);
        assert_eq!(end.metadata.phase_transport, SCHEME);
        assert_eq!(
            end.metadata.momentum_transport,
            MomentumTransport::DonorCell
        );
        assert_eq!(end.metadata.pressure_backend, backend);
        assert_eq!(
            end.transport_substeps(),
            Some([1, report.transport.momentum_substeps as u8])
        );
        assert_eq!(end.liquid_fraction, fraction);
        assert_eq!(end.interval_pressure, Some((0., pressure)));
        assert_eq!(end.interval_solid_load, report.solid_load);
        assert_eq!(end.interval_solid_load.is_some(), cut);
        assert_eq!(end.cut_phase_masses_kg, cut.then_some(report.phase_masses));
        let exchange = end.interval_open_transport.unwrap().exchange;
        assert_eq!(exchange, report.transport.open_exchange);
        assert!((exchange[0][1].volume_out_m3[0] - 64. * 0.01 * H.powi(3)).abs() < 1e-12);
        let initial = read(0);
        assert_eq!(initial.transport_substeps(), None);
        assert!(initial.interval_open_transport.is_none() && initial.interval_pressure.is_none());
        if let Some(geometry) = initial.cut_cell_geometry {
            assert!((geometry.solid_volume_m3() - 0.12_f64.powi(3) / 6.).abs() < 1e-14);
        } else {
            assert!(!cut);
        }
    }
}

// Independent byte locations in the RVM15/RVM17 and RVM22/RVM23 envelopes.
fn stamp(run: &mut RecordingRun, offset: usize, bytes: &[u8]) {
    for (i, b) in bytes.iter().enumerate() {
        let start = 6 + 2 * (offset + i);
        run.configuration
            .replace_range(start..start + 2, &format!("{b:02x}"));
    }
}

fn transport(step: &mut RecordedStep) -> &mut [u8] {
    &mut step
        .fields
        .iter_mut()
        .find(|f| matches!(f.name.as_str(), "cut_transport" | "interface_transport"))
        .unwrap()
        .data
}

fn rejects_append(run: RecordingRun, step: &RecordedStep) {
    assert!(RecordedVoxelMaterial::decode(&run, step).is_err());
    let path = Archive::new();
    let mut writer = StepRecorder::create(&path.0, run, Default::default()).unwrap();
    assert!(writer.append(step).is_err());
    assert_eq!(writer.recorded_count(), 0);
    drop(writer);
    let reader = RecordingReader::open(&path.0, Default::default()).unwrap();
    assert_eq!(reader.count().unwrap(), 0);
}

#[test]
fn both_configuration_and_publication_distinguish_donor_from_plic() {
    for cut in [false, true] {
        let sim = outlet(cut, PressureBackend::Multigrid);
        let donor = header(&sim).unwrap();
        assert_eq!(
            voxel_material_metadata(&donor).unwrap().phase_transport,
            PhaseTransport::DonorCell
        );
        let donor_step = write_at_limit(&sim, 0);
        let tank = GeometricTank::with_interface_substeps(sim).unwrap();
        let plic = header(tank.simulation()).unwrap();
        let plic_step = write_at_limit(tank.simulation(), 0);
        assert_eq!(donor.configuration.len(), plic.configuration.len());
        for (source, target) in [(&donor, &plic), (&plic, &donor)] {
            let mut forgery = source.clone();
            forgery.solver.clone_from(&target.solver);
            forgery
                .configuration
                .replace_range(..6, &target.configuration[..6]);
            assert!(voxel_material_metadata(&forgery).is_err());
        }
        rejects_append(donor, &plic_step);
        rejects_append(plic.clone(), &donor_step);
        for tag in [0, 1, 2, 3, 5, 255] {
            let mut bad = plic.clone();
            stamp(&mut bad, 523, &[tag]);
            assert!(voxel_material_metadata(&bad).is_err());
        }
        for (offset, value) in [(479, 2), (488, 4)] {
            let mut bad = plic.clone();
            stamp(&mut bad, offset, &[value]);
            assert!(voxel_material_metadata(&bad).is_err());
        }
        let mut thermal = plic.clone();
        stamp(&mut thermal, 185, &1e3_f64.to_le_bytes().repeat(2));
        assert!(voxel_material_metadata(&thermal).is_err());
        if cut {
            for mode in 1..=7 {
                let mut bad = plic.clone();
                stamp(&mut bad, 557, &[mode]);
                assert!(voxel_material_metadata(&bad).is_err());
            }
        }
    }
}

#[test]
fn transport_field_binds_pressure_backend_and_valid_interval_counts() {
    for cut in [false, true] {
        let mut tank =
            GeometricTank::with_interface_substeps(outlet(cut, PressureBackend::Cpu)).unwrap();
        let run = header(tank.simulation()).unwrap();
        let mut initial = write_at_limit(tank.simulation(), 0);
        // Reading a constructor must not require the declared compute device.
        for (tag, backend) in [
            (0, PressureBackend::Cpu),
            (1, PressureBackend::Cuda),
            (2, PressureBackend::Multigrid),
            (3, PressureBackend::CudaMultigrid),
        ] {
            let mut declared = run.clone();
            stamp(&mut declared, 488, &[tag]);
            if tag != 0 {
                assert!(RecordedVoxelMaterial::decode(&declared, &initial).is_err());
            }
            transport(&mut initial)[0] = 0x80 | (tag << 3);
            let decoded = RecordedVoxelMaterial::decode(&declared, &initial).unwrap();
            assert_eq!(decoded.metadata.pressure_backend, backend);
        }
        transport(&mut initial).copy_from_slice(&[0x80, 1, 1]);
        rejects_append(run.clone(), &initial);
        tank.step(0.0625, |_| false).unwrap();
        let mut step = write_at_limit(tank.simulation(), 0);
        RecordedVoxelMaterial::decode(&run, &step).unwrap();
        transport(&mut step)[2] = 64;
        assert_eq!(
            RecordedVoxelMaterial::decode(&run, &step)
                .unwrap()
                .transport_substeps(),
            Some([1, 64])
        );
        for counts in [[0, 1], [1, 0], [2, 1], [1, 65], [1, 255]] {
            transport(&mut step)[1..].copy_from_slice(&counts);
            assert!(RecordedVoxelMaterial::decode(&run, &step).is_err());
        }
        transport(&mut step).copy_from_slice(&[0, 1, 1]);
        rejects_append(run.clone(), &step);
        step.fields
            .retain(|f| !matches!(f.name.as_str(), "cut_transport" | "interface_transport"));
        rejects_append(run, &step);
    }
}

fn masked() -> Sim {
    let g = grid();
    let mask = SolidMask::from_cells(&g, [[1, 1, 1], [1, 2, 1], [2, 1, 1]]).unwrap();
    let physics = VoxelMaterialPhysics {
        no_slip_walls: NoSlipWalls([[false; 2], [false, true], [false; 2]]),
        constituents: VoxelConstituents::ImmiscibleLiquids,
        surface_tension_n_m: 0.072,
        wall_contact_angles: WallContactAngles([[None; 2], [Some(60.), None], [None; 2]]),
        ..Default::default()
    };
    Sim::new_with_solid_mask(
        g,
        MaterialPair::water_air(),
        &[1., 1., 1., 1., 0., 0., 0., 0.].repeat(64),
        VoxelMaterialConfig {
            gravity: [0., -1., 0.],
            ..config()
        },
        physics,
        PressureBackend::Multigrid,
        &mask,
    )
    .unwrap()
}

fn boxed(motion: SolidMotion) -> Sim {
    let g = grid();
    let periodic_axes = [true, false, false];
    let solid = if motion == SolidMotion::Fixed {
        SolidBox::new_with_periodic_axes(&g, [0, 2, 2], [8, 4, 4], periodic_axes).unwrap()
    } else {
        SolidBox::new(&g, [2, 2, 2], [4, 4, 4]).unwrap()
    };
    Sim::new_with_physics(
        g,
        MaterialPair::water_air(),
        &[0.25; 512],
        config(),
        VoxelMaterialPhysics {
            periodic_axes,
            solid_box: Some(solid),
            solid_motion: motion,
            open_boundaries: if motion.uses_coupled_response() {
                openings(1)
            } else {
                OpenBoundaries::default()
            },
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn ordinary_mask_and_cut_payloads_charge_their_own_wall_storage() {
    for sim in [
        outlet(false, PressureBackend::Cpu),
        boxed(SolidMotion::Fixed),
        masked(),
        outlet(true, PressureBackend::Cpu),
    ] {
        let s = sim.state();
        let grid = s.geometry();
        let cut = s.cut_cell_geometry();
        let mask = s.solid_mask();
        let backend = sim.pressure_backend();
        let base = if let Some(g) = cut {
            Sim::minimum_payload_with_cut_cells(g, false, backend)
        } else if let Some(m) = mask {
            Sim::minimum_payload_with_solid_mask(
                m,
                sim.surface_tension(),
                false,
                SolidMotion::Fixed,
                backend,
            )
        } else {
            Sim::minimum_payload_with_backend(grid, 0., false, SolidMotion::Fixed, backend)
        }
        .unwrap();
        let extra = GeometricTank::interface_substeps_geometry_payload(
            grid,
            s.periodic_axes(),
            s.open_boundaries(),
            s.solid_box(),
            mask,
            cut,
        )
        .unwrap();
        assert_eq!(extra, GeometricTank::interface_substeps_payload(s).unwrap());
        assert!(extra > 0);
        let need = (base + extra) as u64;
        let tank = GeometricTank::with_interface_substeps(sim).unwrap();
        let mut run = header(tank.simulation()).unwrap();
        let step = write_at_limit(tank.simulation(), 0);
        stamp(&mut run, 88, &need.to_le_bytes());
        let frame = RecordedVoxelMaterial::decode(&run, &step).unwrap();
        if frame.metadata.solid_box.is_some() {
            let mut aliased = run.clone();
            stamp(&mut aliased, 268, &[8]);
            assert!(voxel_material_metadata(&aliased).is_err());
        }
        stamp(&mut run, 88, &(need - 1).to_le_bytes());
        assert!(RecordedVoxelMaterial::decode(&run, &step).is_err());
    }
}

#[test]
fn masked_immiscible_liquids_keep_the_multigrid_gauge() {
    let mut tank = GeometricTank::with_interface_substeps(masked()).unwrap();
    let run = header(tank.simulation()).unwrap();
    let report = tank.step(0.001, |_| false).unwrap();
    let mut step = write_at_limit(tank.simulation(), 1);
    let frame = RecordedVoxelMaterial::decode(&run, &step).unwrap();
    assert_eq!(
        frame.metadata.fraction_field(),
        "component_a_volume_fraction"
    );
    assert_eq!(
        frame.metadata.constituents,
        VoxelConstituents::ImmiscibleLiquids
    );
    assert!(frame.is_solid_cell([1, 2, 1]) && !frame.is_solid_cell([2, 2, 1]));
    assert!(frame.metadata.no_slip_walls.0[1][1]);
    assert_eq!(frame.metadata.surface_tension_n_m, 0.072);
    assert_eq!(frame.metadata.wall_contact_angles.0[1][0], Some(60.));
    assert_eq!(frame.interval_solid_load, report.solid_load);
    let reference = tank.simulation().pressure_reference_cell().unwrap();
    assert!(reference > 0);
    assert_eq!(frame.interval_pressure.unwrap().1[reference], 0.);
    let field = step
        .fields
        .iter_mut()
        .find(|f| f.name == "interval_pressure")
        .unwrap();
    field.data[8 * reference..8 * reference + 8].copy_from_slice(&1f64.to_le_bytes());
    assert!(matches!(
        RecordedVoxelMaterial::decode(&run, &step),
        Err(RecordingError::Invalid("voxel pressure gauge"))
    ));
}

#[test]
fn periodic_translation_keeps_endpoint_frame_and_accepted_impulse() {
    for motion in [
        SolidMotion::Prescribed {
            initial_velocity_m_s: [0.1, 0., 0.],
            acceleration_m_s2: [0.25, 0., 0.],
        },
        SolidMotion::FreeTranslation {
            axes: [true, false, false],
            mass_kg: 10.,
            initial_velocity_m_s: [0.1, 0., 0.],
            applied_force_n: [0.25, 0., 0.],
        },
    ] {
        let sim = boxed(motion);
        if motion.uses_coupled_response() {
            assert!(header(&sim).is_err()); // RVM8 lacks transverse opening slots.
        }
        let mut tank = GeometricTank::with_interface_substeps(sim).unwrap();
        let run = header(tank.simulation()).unwrap();
        let initial =
            RecordedVoxelMaterial::decode(&run, &write_at_limit(tank.simulation(), 0)).unwrap();
        let mut old = initial.solid_frame.unwrap();
        let mut expected = phase_volumes(&initial);
        for i in 1..=4 {
            let report = tank.step(0.001, |_| false).unwrap();
            let step = write_at_limit(tank.simulation(), i);
            let frame = RecordedVoxelMaterial::decode(&run, &step).unwrap();
            assert_eq!(frame.metadata.phase_transport, SCHEME);
            assert_eq!(frame.metadata.solid_motion, motion);
            assert_eq!(frame.solid_frame, tank.state().solid_frame());
            assert_eq!(frame.interval_solid_load, report.solid_load);
            assert_eq!(frame.interval_translation, report.translation);
            assert_eq!(frame.transport_substeps(), Some([1, 1]));
            let new = frame.solid_frame.unwrap();
            let dx = 0.5 * (old.velocity_m_s[0] + new.velocity_m_s[0]) * report.dt;
            assert!((new.translation_m[0] - old.translation_m[0] - dx).abs() < 1e-15);
            assert_eq!(
                frame.interval_solid_load.unwrap().center_m,
                [3. * H + new.translation_m[0], 3. * H, 3. * H]
            );
            if motion.uses_coupled_response() {
                assert_eq!(frame.metadata.open_boundaries, openings(1));
                let exchange = frame.interval_open_transport.as_ref().unwrap().exchange;
                assert_eq!(exchange, report.transport.open_exchange);
                // The Y inlet injects gas relative to the translating grid.
                // Its X momentum uses the initial lab-frame speed.
                let inflow = 0.25 * report.dt;
                assert!((exchange[1][0].volume_in_m3[1] - inflow).abs() < 1e-14);
                let px = inflow * frame.metadata.materials.gas().density() * old.velocity_m_s[0];
                assert!((exchange[1][0].momentum_in_kg_m_s[0] - px).abs() < 1e-14);
                for face in exchange.into_iter().flatten() {
                    for (p, v) in expected.iter_mut().enumerate() {
                        *v += face.volume_in_m3[p] - face.volume_out_m3[p];
                    }
                }
            }
            for (v, target) in phase_volumes(&frame).into_iter().zip(expected) {
                assert!((v - target).abs() < 1e-12);
            }
            old = new;
        }
    }
}

fn phase_volumes(frame: &RecordedVoxelMaterial) -> [f64; 2] {
    let mut volume = [0.; 2];
    for (i, &f) in frame.liquid_fraction.iter().enumerate() {
        if !frame.is_solid_cell([i % 8, i / 8 % 8, i / 64]) {
            volume[0] += f * H.powi(3);
            volume[1] += (1. - f) * H.powi(3);
        }
    }
    volume
}

fn unrecordable(tank: &GeometricTank) {
    assert!(matches!(
        header(tank.simulation()),
        Err(RecordingError::Unsupported(_))
    ));
    assert!(matches!(
        voxel_material_publication(tank.simulation(), 0, LIMIT),
        Err(RecordingError::Unsupported(_))
    ));
}

#[test]
fn legacy_geometric_transport_tags_and_unrepresented_operators_are_rejected() {
    let legacy = GeometricTank::new(outlet(false, PressureBackend::Cpu)).unwrap();
    assert_eq!(legacy.simulation().phase_transport(), PhaseTransport::Plic);
    unrecordable(&legacy);

    let mut tagged =
        GeometricTank::with_interface_substeps(outlet(false, PressureBackend::Cpu)).unwrap();
    tagged.enable_gas_tag(&[0.; 512], [[0.; 2]; 3]).unwrap();
    assert!(tagged.simulation().tracks_gas());
    unrecordable(&tagged);

    let mut ramp = outlet(false, PressureBackend::Cpu);
    ramp.enable_inlet_ramp(0.5).unwrap();
    unrecordable(&GeometricTank::with_interface_substeps(ramp).unwrap());

    let mut wall = outlet(true, PressureBackend::Cpu);
    wall.enable_averaged_wall_traction().unwrap();
    unrecordable(&GeometricTank::with_interface_substeps(wall).unwrap());

    let geometry = tetrahedron(&grid());
    let moving = Sim::new_with_cut_cells(
        grid(),
        MaterialPair::water_air(),
        &[0.25; 512],
        config(),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, false],
            solid_motion: SolidMotion::Prescribed {
                initial_velocity_m_s: [0.125, 0., 0.],
                acceleration_m_s2: [0.; 3],
            },
            ..Default::default()
        },
        PressureBackend::Cpu,
        &geometry,
    )
    .unwrap();
    unrecordable(&GeometricTank::with_interface_substeps(moving).unwrap());
}

#[test]
fn only_accepted_forcing_invalidates_the_recording_profile_permanently() {
    let sim = Sim::new(grid(), MaterialPair::water_air(), &[0.25; 512], config()).unwrap();
    let mut tank = GeometricTank::with_interface_substeps(sim).unwrap();
    let zero = [0.; 9 * 8 * 8];
    let force = [zero.as_slice(); 3];
    assert!(tank.step_forced(0.001, force, |_| true).is_err());
    assert!(!tank.simulation().has_external_forcing());
    let run = header(tank.simulation()).unwrap();
    RecordedVoxelMaterial::decode(&run, &write_at_limit(tank.simulation(), 0)).unwrap();

    tank.step_forced(0.001, force, |_| false).unwrap();
    assert!(tank.simulation().has_external_forcing());
    unrecordable(&tank);
    tank.step(0.001, |_| false).unwrap();
    unrecordable(&tank);
}
