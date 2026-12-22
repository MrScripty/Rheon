//! Persisted phase method, host transport dispatch and archive identity.
use super::super::{MemberState, RunAttempt, voxel_fixture_directory};
use super::*;
use rheon::{
    SessionIdentity,
    recording::{
        RecordedVoxelMaterial, StepRecorder, VOXEL_MATERIAL_PLIC_CUT_SOLVER,
        VOXEL_MATERIAL_PLIC_SOLVER, voxel_material_publication,
    },
    voxel_material::{GeometricTank, Inflow},
};
use run_set::{VoxelRunSetMember, bound_run, open_member, pin_closed};
use std::fs;

fn scene(name: &str) -> DraftRevision {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes");
    DraftRevision::open(&root.join(name)).unwrap()
}

fn policy() -> ExecutionPolicy {
    ExecutionPolicy {
        requested_dt_s: 0.001,
        requested_steps: 1,
        gravity_m_s2: [0.; 3],
        pressure: PressurePolicy {
            relative_residual: 1e-12,
            absolute_residual: 1e-14,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        numerical_memory_limit_bytes: 64 << 20,
        recording: ArchiveBudget {
            max_database_bytes: 4 << 20,
            max_record_bytes: 512 << 10,
            max_records: 2,
        },
        executor: ExecutorDeclaration {
            id: "test-voxel-serial".into(),
            source_revision: "test-plic-source".into(),
            build_provenance: None,
        },
    }
}

fn editor() -> ContentsEditor {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let cells = (0..512)
        .map(|i| if i % 8 < 3 { 1 } else { 2 })
        .collect::<Vec<_>>();
    ContentsEditor::new(
        InitialContents::restore(
            SceneObjectId(29),
            1,
            grid,
            MaterialPair::water_air(),
            &cells,
        )
        .unwrap(),
    )
}

fn channel(geometric_interface: bool) -> CapturePhysics {
    let inlet = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.25,
            inflow: inlet,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 0.,
                ..inlet
            },
        }),
    ];
    CapturePhysics {
        geometric_interface,
        periodic_axes: [false, true, false],
        open_boundaries: open,
        ..Default::default()
    }
}

#[test]
fn drafts_preserve_the_old_digest_and_distinguish_both_new_profiles() {
    let old = scene("cut-bracket.json");
    assert_eq!(old.version(), 7);
    assert_eq!(old.settings().unwrap().geometric_interface, None);
    let root = voxel_fixture_directory("plic-draft");
    let save = |draft: &DraftRevision, name: &str| {
        let path = root.join(name);
        draft.publish(&path).unwrap();
        assert_eq!(DraftRevision::open(&path).unwrap(), *draft);
        serde_json::from_slice::<DraftEnvelope>(&fs::read(path).unwrap()).unwrap()
    };
    let donor = save(&old, "donor.json");
    assert!(
        !serde_json::to_string(&donor)
            .unwrap()
            .contains("geometric_interface")
    );
    assert_eq!(donor.sha256, old.digest());

    let dam = scene("dam-break-plic.json");
    assert_eq!(dam.settings().unwrap().geometric_interface, Some(true));
    let mut plain = save(&dam, "ordinary.json");
    assert_eq!(plain.schema_version, 11);
    plain.schema_version = 2;
    assert!(matches!(
        DraftRevision::decode(&serde_json::to_vec(&plain).unwrap()),
        Err(RunSetError::Unsupported(_))
    ));

    let mut settings = old.settings().unwrap().clone();
    settings.geometric_interface = Some(true);
    settings.thermal = None;
    let cut = DraftRevision::capture_with_settings(
        &old.restore().unwrap(),
        Some(settings),
        old.cut().cloned(),
    )
    .unwrap();
    let mut data = save(&cut, "cut.json");
    assert_eq!(data.schema_version, 12);
    data.schema_version = 11;
    assert!(DraftRevision::decode(&serde_json::to_vec(&data).unwrap()).is_err());
    data.schema_version = 7;
    data.settings.as_mut().unwrap().geometric_interface = Some(false);
    data.sha256 = digest(&(&data.document, data.settings.as_ref().unwrap())).unwrap();
    assert!(matches!(
        DraftRevision::decode(&serde_json::to_vec(&data).unwrap()),
        Err(RunSetError::Invalid("voxel geometric interface encoding"))
    ));
    let mut invalid = serde_json::to_value(donor).unwrap();
    invalid["settings"]["geometric_interface"] = serde_json::Value::Null;
    assert!(DraftRevision::decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
}

#[test]
fn reopened_run_advects_a_planar_water_front_without_the_donor_tail() {
    let doc = editor();
    let mut plan = policy();
    plan.requested_dt_s = 0.0625;
    plan.requested_steps = 4;
    plan.recording.max_records = 5;
    let make =
        |sharp| FrozenInput::capture_with_physics(&doc, plan.clone(), channel(sharp)).unwrap();
    let donor = make(false);
    let plic = make(true);
    assert_eq!(donor.version(), 9);
    assert_eq!(plic.version(), 24);
    assert_ne!(donor.digest(), plic.digest());
    assert_eq!(
        serde_json::to_value(plic.envelope()).unwrap()["input"]["method"],
        "plic_interface_substeps_v1"
    );
    let path = voxel_fixture_directory("plic-front").join("run.json");
    plic.publish(&path).unwrap();
    let loaded = FrozenInput::open(&path).unwrap();
    assert_eq!(loaded, plic);
    let mut sim = loaded.construct().unwrap();
    let mut control = donor.construct().unwrap();
    assert_eq!(
        sim.phase_transport(),
        PhaseTransport::PlicWithInterfaceSubsteps
    );
    assert_eq!(control.phase_transport(), PhaseTransport::DonorCell);
    assert!(matches!(
        sim.step(plan.requested_dt_s, |_| true),
        Err(VoxelMaterialError::Cancelled)
    ));
    assert_eq!(sim.state().generation(), 0);
    for k in 1..=4 {
        let step = sim.step(plan.requested_dt_s, |_| false).unwrap();
        control.step(plan.requested_dt_s, |_| false).unwrap();
        assert_eq!(step.dt, plan.requested_dt_s);
        // The inlet advances exactly one eighth of a cell per interval.
        let front = 3. + k as f64 / 8.;
        for (i, &f) in sim.state().liquid_fraction().iter().enumerate() {
            let want = (front - (i % 8) as f64).clamp(0., 1.);
            assert!((f - want).abs() < 1e-9, "step {k}, cell {i}, {f} vs {want}");
        }
    }
    assert!(control.state().liquid_fraction()[4] > 0.05);
}

#[test]
fn plic_refuses_incompatible_physics_without_reinterpreting_the_method() {
    let doc = editor();
    let reject = |p: CapturePhysics| {
        let input = CapturePhysics {
            geometric_interface: true,
            ..p
        };
        assert!(matches!(
            FrozenInput::capture_with_physics(&doc, policy(), input),
            Err(RunSetError::Unsupported(_))
        ));
    };
    for momentum_transport in [
        MomentumTransport::LimitedLinear,
        MomentumTransport::Centered,
        MomentumTransport::Incremental,
    ] {
        reject(CapturePhysics {
            momentum_transport,
            ..Default::default()
        });
    }
    reject(CapturePhysics {
        thermal: Some(ThermalSetup::default()),
        ..Default::default()
    });
    reject(CapturePhysics {
        liquid_pair: Some(LiquidPairSetup {
            diffusivity_m2_s: Some(0.001),
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut cut = scene("cut-bracket.json").cut().unwrap().clone();
    cut.local_transport = true;
    reject(CapturePhysics {
        cut: Some(cut),
        ..Default::default()
    });
    let spec = FrozenInput::capture_with_physics(&doc, policy(), channel(true)).unwrap();
    let mut invalid = spec.envelope();
    invalid.input.thermal = Some(ThermalSetup::default());
    invalid.sha256 = digest(&invalid.input).unwrap();
    assert!(matches!(
        FrozenInput::from_envelope(invalid),
        Err(RunSetError::Unsupported(_))
    ));
    let mut wrong = spec.envelope();
    wrong.schema_version = 9;
    assert!(matches!(
        FrozenInput::from_envelope(wrong),
        Err(RunSetError::Unsupported(_))
    ));
}

#[test]
fn rebind_retains_plic_and_charges_the_geometry_specific_payload() {
    let doc = editor();
    let grid = doc.document().geometry();
    let mask = SolidMask::from_cells(grid, [[2, 3, 4], [2, 4, 4]]).unwrap();
    let solid = SolidBox::new(grid, [2; 3], [5; 3]).unwrap();
    for physics in [
        channel(true),
        CapturePhysics {
            geometric_interface: true,
            solid_mask: Some(mask),
            liquid_pair: Some(LiquidPairSetup::default()),
            surface_tension_n_m: 0.05,
            ..Default::default()
        },
        CapturePhysics {
            geometric_interface: true,
            periodic_axes: [true, false, false],
            solid_box: Some(solid),
            solid_motion: SolidMotion::Prescribed {
                initial_velocity_m_s: [0.01, 0., 0.],
                acceleration_m_s2: [0.; 3],
            },
            ..Default::default()
        },
        CapturePhysics {
            geometric_interface: true,
            cut: scene("cut-bracket.json").cut().cloned(),
            ..Default::default()
        },
    ] {
        let version = if physics.cut.is_some() { 25 } else { 24 };
        let spec = FrozenInput::capture_with_physics(&doc, policy(), physics).unwrap();
        assert_eq!(spec.version(), version);
        let mut sim = spec.construct().unwrap();
        let extra = GeometricTank::interface_substeps_payload(sim.state()).unwrap();
        assert!(extra > 0);
        let actual = sim.allocated_bytes();
        let mut bounded = spec.envelope();
        bounded.input.execution.numerical_memory_limit_bytes = actual - 1;
        bounded.sha256 = digest(&bounded.input).unwrap();
        assert!(matches!(
            FrozenInput::from_envelope(bounded.clone()),
            Err(RunSetError::Invalid("voxel numerical payload budget"))
        ));
        bounded.input.execution.numerical_memory_limit_bytes = actual;
        bounded.sha256 = digest(&bounded.input).unwrap();
        let exact = FrozenInput::from_envelope(bounded).unwrap();
        assert_eq!(exact.construct().unwrap().allocated_bytes(), actual);
        sim.step(policy().requested_dt_s, |_| false).unwrap();
        for backend in [
            PressureBackend::Multigrid,
            PressureBackend::Cuda,
            PressureBackend::CudaMultigrid,
        ] {
            let rebound = spec
                .with_pressure_backend(backend, policy().executor)
                .unwrap();
            assert_eq!(rebound.version(), version);
            assert_ne!(spec.digest(), rebound.digest());
            assert!(rebound.geometric_interface() && !rebound.cuda_bulk());
            assert_eq!(rebound.momentum_transport(), MomentumTransport::DonorCell);
            assert_eq!(
                rebound
                    .with_pressure_backend(PressureBackend::Cpu, policy().executor)
                    .unwrap(),
                spec
            );
        }
        let label = method_label(
            spec.constituents(),
            spec.momentum_transport(),
            spec.geometric_interface(),
        );
        assert!(label.contains("PLIC"));
        assert!(label.contains(if spec.input.liquid_pair.is_some() {
            "immiscible liquids"
        } else {
            "Water/Air"
        }));
    }
}

#[test]
fn rebinding_rechecks_the_combined_pressure_and_interface_budget() {
    let doc = editor();
    let grid = doc.document().geometry();
    let multigrid = VoxelMaterialSimulation::minimum_payload_with_backend(
        grid,
        0.,
        false,
        SolidMotion::Fixed,
        PressureBackend::Multigrid,
    )
    .unwrap();
    let plic = FrozenInput::capture_with_physics(&doc, policy(), channel(true)).unwrap();
    let extra =
        GeometricTank::interface_substeps_payload(plic.construct().unwrap().state()).unwrap();
    let mut constrained = policy();
    // Multigrid alone fits. Adding the PLIC wall and face arrays would
    // exceed the limit by exactly one byte.
    constrained.numerical_memory_limit_bytes = multigrid + extra - 1;
    for sharp in [false, true] {
        let spec =
            FrozenInput::capture_with_physics(&doc, constrained.clone(), channel(sharp)).unwrap();
        let rebound = spec.with_pressure_backend(PressureBackend::Multigrid, policy().executor);
        if sharp {
            assert!(matches!(
                rebound,
                Err(RunSetError::Invalid("voxel numerical payload budget"))
            ));
        } else {
            rebound.unwrap();
        }
    }
}

#[test]
fn a_translating_box_can_share_a_plic_record_with_transverse_openings() {
    let doc = editor();
    let solid = SolidBox::new(doc.document().geometry(), [2; 3], [5; 3]).unwrap();
    let moving = |sharp, initial_velocity_m_s| {
        FrozenInput::capture_with_physics(
            &doc,
            policy(),
            CapturePhysics {
                solid_box: Some(solid),
                solid_motion: SolidMotion::Prescribed {
                    initial_velocity_m_s,
                    acceleration_m_s2: [0.; 3],
                },
                ..channel(sharp)
            },
        )
    };
    let y = [0., 0.01, 0.];
    // The duct is open in X and periodic in Y. Older donor profiles
    // cannot record both the frame and the openings.
    assert!(matches!(
        moving(false, y),
        Err(RunSetError::Invalid("voxel solid motion"))
    ));
    assert!(matches!(
        moving(true, [0.01, 0., 0.]),
        Err(RunSetError::Invalid("voxel solid motion"))
    ));
    let spec = moving(true, y).unwrap();
    let mut sim = spec.construct().unwrap();
    let run = bound_run(
        &spec,
        &sim,
        SessionIdentity {
            run_id: 54,
            source_revision: spec.execution().executor.source_revision.clone(),
        },
    )
    .unwrap();
    assert_eq!(run.solver, VOXEL_MATERIAL_PLIC_SOLVER);
    let step = sim
        .step(spec.execution().requested_dt_s, |_| false)
        .unwrap();
    let publication =
        voxel_material_publication(&sim, 1, policy().recording.max_record_bytes).unwrap();
    let saved = RecordedVoxelMaterial::decode(&run, &publication).unwrap();
    let frame = saved.solid_frame.unwrap();
    assert_eq!(frame.velocity_m_s, y);
    assert!((frame.translation_m[1] - step.dt * y[1]).abs() < 1e-14);
    let inlet = saved.interval_open_transport.unwrap().exchange[0][0];
    assert!((inlet.volume_in_m3[0] - 0.25 * step.dt).abs() < 1e-12);
}

#[test]
fn sealed_archives_bind_the_selected_method_on_open_and_cut_grids() {
    let doc = editor();
    for cut in [None, scene("cut-bracket.json").cut().cloned()] {
        let spec = |sharp| {
            FrozenInput::capture_with_physics(
                &doc,
                policy(),
                CapturePhysics {
                    cut: cut.clone(),
                    ..channel(sharp)
                },
            )
            .unwrap()
        };
        let root = voxel_fixture_directory("plic-archive");
        let recipe = root.join("input.json");
        let selected = spec(true);
        selected.publish(&recipe).unwrap();
        let selected = FrozenInput::open(&recipe).unwrap();
        let mut sim = selected.construct().unwrap();
        let identity = SessionIdentity {
            run_id: 53,
            source_revision: selected.execution().executor.source_revision.clone(),
        };
        let donor = spec(false).construct().unwrap();
        assert!(matches!(
            bound_run(&selected, &donor, identity.clone()),
            Err(RunSetError::Integrity(_))
        ));
        let run = bound_run(&selected, &sim, identity.clone()).unwrap();
        let mut attempt = RunAttempt {
            attempt_id: "plic".into(),
            archive_relative_path: "run.sqlite".into(),
            expected_run_id: identity.run_id,
            expected_source_revision: identity.source_revision.clone(),
            finalized: None,
        };
        // A valid donor archive with the PLIC intent and digest still
        // describes a different numerical method. Reject it before pinning.
        let wrong = rheon::recording::voxel_material_run(
            identity,
            &donor,
            selected.digest(),
            &run.provenance,
        )
        .unwrap();
        let limits = selected.execution().recording.limits();
        let mut bad = attempt.clone();
        bad.archive_relative_path = "donor.sqlite".into();
        let mut writer =
            StepRecorder::create(&root.join(&bad.archive_relative_path), wrong, limits).unwrap();
        writer
            .append(&voxel_material_publication(&donor, 0, limits.max_record_bytes).unwrap())
            .unwrap();
        writer
            .finish("cancelled", "constructor only", Some(0))
            .unwrap();
        drop(writer);
        assert!(matches!(
            pin_closed(&mut bad, &root, &selected),
            Err(RunSetError::Integrity(
                "voxel archive captured configuration"
            ))
        ));
        assert!(bad.finalized.is_none());

        let mut writer =
            StepRecorder::create(&root.join(&attempt.archive_relative_path), run, limits).unwrap();
        writer
            .append(&voxel_material_publication(&sim, 0, limits.max_record_bytes).unwrap())
            .unwrap();
        let step = sim
            .step(selected.execution().requested_dt_s, |_| false)
            .unwrap();
        writer
            .append(&voxel_material_publication(&sim, 1, limits.max_record_bytes).unwrap())
            .unwrap();
        writer.finish("completed", "one interval", Some(1)).unwrap();
        drop(writer);
        pin_closed(&mut attempt, &root, &selected).unwrap();
        let member = VoxelRunSetMember {
            member_id: "plic".into(),
            spec: selected,
            attempt: Some(attempt),
        };
        let MemberState::Ready(reader) = open_member(&root, &member) else {
            panic!("pinned PLIC archive could not be reopened")
        };
        let solver = if cut.is_some() {
            VOXEL_MATERIAL_PLIC_CUT_SOLVER
        } else {
            VOXEL_MATERIAL_PLIC_SOLVER
        };
        assert_eq!(reader.run().solver, solver);
        let end = RecordedVoxelMaterial::decode(reader.run(), &reader.select(1).unwrap()).unwrap();
        assert_eq!(
            end.metadata.phase_transport,
            PhaseTransport::PlicWithInterfaceSubsteps
        );
        assert_eq!(end.liquid_fraction, sim.state().liquid_fraction());
        assert_eq!(
            end.transport_substeps(),
            Some([
                step.transport.phase_substeps as u8,
                step.transport.momentum_substeps as u8
            ])
        );
    }
}
