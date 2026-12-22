//! Argument/readiness/egui input checks for the actual-App entry transport.
//! These are source/component checks, not native-window or release-artifact evidence.
use super::*;
use crate::{SetupAction, SetupWorkflow, egui, history, voxel_material_integration_tests};
use rheon::GridGeometry;
use rheon::initial_contents::{BrushDepth, BrushOperation, ContentsBrush, ContentsMaterial};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

fn arguments(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn app() -> App {
    let mut app = App::default();
    app.size = 4;
    app.steps = 1;
    app.requested_dt = 0.001;
    app.history_budget_mib = 16;
    app.preview_resolution = history::PreviewResolution::Adaptive;
    app.recording_database_mib = 1;
    app.recording_record_mib = 1;
    app.recording_directory = voxel_material_integration_tests::root()
        .join("native-control-component")
        .to_string_lossy()
        .into();
    app.cylinder = false;
    app.materials.config.gravity = [0.0; 3];
    app.scene
        .create_contents(GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap())
        .unwrap();
    app.scene
        .contents
        .editor
        .as_mut()
        .unwrap()
        .fill_air()
        .unwrap();
    app
}

fn remove_cell(app: &mut App) {
    let editor = app.scene.contents.editor.as_mut().unwrap();
    editor
        .begin(ContentsBrush {
            operation: BrushOperation::Remove,
            material: ContentsMaterial::Water,
            radius: 0.1,
            axis: 2,
            layer: 1,
            depth: BrushDepth::Layer,
        })
        .unwrap();
    editor.segment([0.375; 3], [0.375; 3]).unwrap();
    assert!(editor.commit().unwrap());
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.style_mut(|style| style.animation_time = 0.0);
    ctx
}

fn frame(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    mut paint: impl FnMut(&egui::Context),
) -> egui::FullOutput {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 1400.0),
            )),
            events,
            ..Default::default()
        },
        |ctx| paint(ctx),
    )
}

fn button_center(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                shape.clip_rect.intersects(rect).then(|| rect.center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing visible button {label}"))
}

fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        },
    ]
}

fn global(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Option<SetupAction>) {
    let mut action = None;
    let output = frame(ctx, events, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| action = app.run_controls(ui));
    });
    (output, action)
}

fn panel(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    editable: bool,
) -> egui::FullOutput {
    let readiness = app.contents_run_readiness();
    frame(ctx, events, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            app.scene.contents.controls(ui, editable, readiness.clone());
        });
    })
}

#[test]
fn wetting_controls_enable_solid_faces_and_skip_periodic_faces() {
    let mut app = app();
    app.voxel_periodic_axes[0] = true;
    let ctx = context();
    let paint = |app: &mut App, events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.contents_setup_ui(ui));
        })
    };
    let click = |app: &mut App, output: &egui::FullOutput, label| {
        let position = button_center(output, label);
        paint(app, pointer(position, true));
        paint(app, pointer(position, false))
    };
    let output = paint(&mut app, vec![]);
    let output = click(&mut app, &output, "Water/Air tension preset");
    assert_eq!(app.voxel_surface_tension, 0.072);
    click(&mut app, &output, "Wall contact angles");
    let output = paint(&mut app, vec![]);
    let output = click(&mut app, &output, "X− wetting");
    assert!(app.voxel_wall_contact_angles.is_empty());
    let output = click(&mut app, &output, "Y− wetting");
    assert_eq!(app.voxel_wall_contact_angles.0[1], [Some(90.0), None]);
    let request = app.capture_contents_request().unwrap().voxel.unwrap();
    assert_eq!(
        request.revision.members[0].spec.wall_contact_angles(),
        app.voxel_wall_contact_angles
    );
    click(&mut app, &output, "Y− wetting");
    assert!(app.voxel_wall_contact_angles.is_empty());
}

#[test]
fn phase_switch_changes_the_frozen_method_independently_of_momentum() {
    let mut app = app();
    let ctx = context();
    let paint = |app: &mut App, events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.contents_setup_ui(ui));
        })
    };
    for (label, geometric) in [
        ("Sharp interface · PLIC", true),
        ("Donor cell · VOF", false),
    ] {
        let controls = paint(&mut app, vec![]);
        let button = button_center(&controls, label);
        paint(&mut app, pointer(button, true));
        paint(&mut app, pointer(button, false));
        assert_eq!(app.voxel_geometric_interface, geometric);
        let request = app.capture_contents_request().unwrap();
        let voxel = request.voxel.unwrap();
        assert_eq!(voxel.spec().geometric_interface(), geometric);
        assert_eq!(
            voxel.spec().momentum_transport(),
            rheon::voxel_material::MomentumTransport::DonorCell
        );
    }
}

#[test]
fn limited_momentum_can_be_selected_in_voxel_contents_setup() {
    use rheon::voxel_material::MomentumTransport;
    let mut app = app();
    let ctx = context();
    let paint = |app: &mut App, events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.contents_setup_ui(ui));
        })
    };
    for (from, to, expected) in [
        (
            "Donor cell",
            "Limited linear",
            MomentumTransport::LimitedLinear,
        ),
        (
            "Limited linear",
            "Centered SSPRK3",
            MomentumTransport::Centered,
        ),
        (
            "Centered SSPRK3",
            "SSPRK3 · incremental pressure",
            MomentumTransport::Incremental,
        ),
    ] {
        let controls = paint(&mut app, vec![]);
        let combo = button_center(&controls, from);
        paint(&mut app, pointer(combo, true));
        paint(&mut app, pointer(combo, false));
        let menu = paint(&mut app, vec![]);
        let item = button_center(&menu, to);
        paint(&mut app, pointer(item, true));
        paint(&mut app, pointer(item, false));
        assert_eq!(app.voxel_momentum_transport, expected);
        let request = app.capture_contents_request().unwrap();
        assert_eq!(request.voxel.unwrap().spec().momentum_transport(), expected);
    }
}

#[test]
fn solid_box_can_span_a_periodic_axis_from_contents_setup() {
    let mut app = app();
    app.voxel_periodic_axes[2] = true;
    app.voxel_solid.planes = Some([[1; 3], [3; 3]]);
    let ctx = context();
    let paint = |app: &mut App, events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.contents_setup_ui(ui));
        })
    };
    let controls = paint(&mut app, vec![]);
    let section = button_center(&controls, "Immersed solid");
    paint(&mut app, pointer(section, true));
    paint(&mut app, pointer(section, false));
    let panel = paint(&mut app, vec![]);
    let span = button_center(&panel, "Span periodic Z");
    paint(&mut app, pointer(span, true));
    paint(&mut app, pointer(span, false));
    let planes = Some([[1, 1, 0], [3, 3, 4]]);
    assert_eq!(app.voxel_solid.planes, planes);
    let request = app.capture_contents_request().unwrap();
    assert_eq!(request.voxel.unwrap().spec().solid_planes(), planes);

    app.voxel_periodic_axes[2] = false;
    assert!(app.contents_run_readiness().is_err());
    let panel = paint(&mut app, vec![]);
    let span = button_center(&panel, "Span periodic Z");
    paint(&mut app, pointer(span, true));
    paint(&mut app, pointer(span, false));
    assert_eq!(app.voxel_solid.planes, Some([[1; 3], [3; 3]]));
    app.contents_run_readiness().unwrap();
}

#[test]
fn ordinary_startup_does_not_seed_and_valid_contents_controls_route_voxel_intent() {
    let mut ordinary = App::default();
    assert!(!ordinary.configure_arguments(Vec::<String>::new()).unwrap());
    assert_eq!(
        (ordinary.size, ordinary.steps, ordinary.requested_dt),
        (32, 1024, 0.02)
    );
    assert!(ordinary.cylinder);
    assert!(ordinary.worker.is_none() && ordinary.scene.contents.editor.is_none());
    let mut app = app();
    app.contents_run_readiness().unwrap();
    let target = PathBuf::from(&app.recording_directory);
    let ctx = context();
    let _ = global(&mut app, &ctx, vec![]);
    let (output, _) = global(&mut app, &ctx, vec![]);
    let pos = button_center(&output, "Simulate contents");
    assert!(global(&mut app, &ctx, pointer(pos, true)).1.is_none());
    assert!(matches!(
        global(&mut app, &ctx, pointer(pos, false)).1,
        Some(SetupAction::RunContents)
    ));
    let ctx = context();
    let _ = panel(&mut app, &ctx, vec![], true);
    let output = panel(&mut app, &ctx, vec![], true);
    let pos = button_center(&output, "Simulate contents");
    panel(&mut app, &ctx, pointer(pos, true), true);
    panel(&mut app, &ctx, pointer(pos, false), true);
    assert!(app.scene.contents.run_requested);
    app.scene.contents.run_requested = false;
    remove_cell(&mut app);
    let ctx = context();
    let _ = global(&mut app, &ctx, vec![]);
    let (output, _) = global(&mut app, &ctx, vec![]);
    let pos = button_center(&output, "Simulate contents");
    global(&mut app, &ctx, pointer(pos, true));
    assert!(global(&mut app, &ctx, pointer(pos, false)).1.is_none());
    let ctx = context();
    let _ = panel(&mut app, &ctx, vec![], true);
    let output = panel(&mut app, &ctx, vec![], true);
    let pos = button_center(&output, "Simulate contents");
    panel(&mut app, &ctx, pointer(pos, true), true);
    panel(&mut app, &ctx, pointer(pos, false), true);
    assert!(!app.scene.contents.run_requested);
    assert!(app.worker.is_none() && app.history.is_none() && !target.exists());
}

#[test]
fn argument_refusals_precede_collision_import_autostart_and_output() {
    let root = voxel_material_integration_tests::root();
    let output = root
        .join("qualification-refusal-no-output")
        .to_string_lossy()
        .into_owned();
    let missing_mesh = root
        .join("must-not-be-imported.obj")
        .to_string_lossy()
        .into_owned();
    let cases = [
        arguments(&["--qualify-voxel-material"]),
        arguments(&["--qualify-voxel-material", &output]),
        arguments(&["--unknown-option"]),
        arguments(&["--collision-mesh"]),
        arguments(&["--collision-policy"]),
        arguments(&["--collision-policy", "invalid"]),
        arguments(&[
            "--collision-mesh",
            &missing_mesh,
            "--qualify-voxel-material",
            &output,
        ]),
    ];
    for values in cases {
        let mut app = App::default();
        let error = app.configure_arguments(values.clone()).unwrap_err();
        assert!(!error.is_empty(), "{values:?}");
        if values.iter().any(|v| v == "--qualify-voxel-material") {
            assert_eq!(error, "Unknown argument: --qualify-voxel-material");
        }
        assert!(
            app.worker.is_none()
                && app.history.is_none()
                && app.scene.contents.editor.is_none()
                && app.collision.mesh.is_none()
        );
        assert!(!PathBuf::from(&output).exists() && !PathBuf::from(&missing_mesh).exists());
    }
}

#[test]
fn legacy_collision_argument_assignment_remains_separate_from_import_and_start() {
    let mut app = App::default();
    assert!(
        app.configure_arguments(arguments(&[
            "--collision-policy",
            "solid",
            "--collision-policy",
            "surface",
            "--collision-mesh",
            "first-not-imported.obj",
            "--collision-mesh",
            "last-not-imported.obj",
            "--collision-run",
            "--collision-run",
        ]))
        .unwrap()
    );
    assert!(!app.collision.solid);
    assert_eq!(app.collision.path, "last-not-imported.obj");
    assert_eq!(app.steps, 180);
    assert!(app.worker.is_none() && app.collision.mesh.is_none());
}

#[test]
fn shared_capture_readiness_refuses_current_vacuum_active_unsupported_and_closing_state() {
    let mut app = app();
    let target = PathBuf::from(&app.recording_directory);
    app.contents_run_readiness().unwrap();
    app.cylinder = true;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("emitter")
    );
    assert!(
        app.capture_contents_request()
            .err()
            .unwrap()
            .contains("emitter")
    );
    app.cylinder = false;
    app.setup_workflow = SetupWorkflow::AcceptedSession;
    assert!(
        app.contents_run_readiness()
            .unwrap_err()
            .contains("configured")
    );
    app.setup_workflow = SetupWorkflow::Preview;
    remove_cell(&mut app);
    assert!(app.contents_run_readiness().unwrap_err().contains("Vacuum"));
    assert!(
        app.capture_contents_request()
            .err()
            .unwrap()
            .contains("Vacuum")
    );
    let editor = app.scene.contents.editor.as_mut().unwrap();
    editor.undo().unwrap();
    editor
        .begin(ContentsBrush {
            operation: BrushOperation::Replace,
            material: ContentsMaterial::Water,
            radius: 0.1,
            axis: 2,
            layer: 1,
            depth: BrushDepth::Layer,
        })
        .unwrap();
    assert!(app.contents_run_readiness().is_err());
    assert!(app.capture_contents_request().is_err());
    app.scene.contents.editor.as_mut().unwrap().cancel();
    app.contents_run_readiness().unwrap();
    app.closing = true;
    assert!(app.contents_run_readiness().is_err());
    assert!(app.capture_contents_request().is_err());
    assert!(app.worker.is_none() && !target.exists());
}

#[test]
fn enabled_global_button_dispatches_voxel_worker_and_panel_revalidates_queued_intent() {
    let mut app = app();
    app.contents_run_readiness().unwrap();
    let ctx = context();
    let _ = global(&mut app, &ctx, vec![]);
    let (output, _) = global(&mut app, &ctx, vec![]);
    let pos = button_center(&output, "Simulate contents");
    assert!(global(&mut app, &ctx, pointer(pos, true)).1.is_none());
    let action = global(&mut app, &ctx, pointer(pos, false)).1;
    assert!(matches!(action, Some(SetupAction::RunContents)));
    app.dispatch_setup_action(&ctx, action);
    let worker = app
        .worker
        .as_ref()
        .expect("same global action must start the existing Worker");
    assert!(app.pending_voxel.as_ref().unwrap().request.voxel.is_some());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !worker.handle.is_finished() {
        assert!(
            Instant::now() < deadline,
            "bounded 4³ one-interval dispatch did not finish"
        );
        std::thread::yield_now();
    }
    app.poll(&ctx);
    assert!(app.status.starts_with("Complete"), "{}", app.status);
    assert!(app.running_request.as_ref().unwrap().voxel.is_some());
    assert!(app.running_request.as_ref().unwrap().material.is_none());

    let mut panel_app = self::app();
    let target = PathBuf::from(&panel_app.recording_directory);
    let ctx = context();
    let _ = panel(&mut panel_app, &ctx, vec![], false);
    let output = panel(&mut panel_app, &ctx, vec![], false);
    let pos = button_center(&output, "Simulate contents");
    panel(&mut panel_app, &ctx, pointer(pos, true), false);
    panel(&mut panel_app, &ctx, pointer(pos, false), false);
    assert!(
        !panel_app.scene.contents.run_requested,
        "editable state must also gate the panel"
    );
    let output = panel(&mut panel_app, &ctx, vec![], true);
    let pos = button_center(&output, "Simulate contents");
    panel(&mut panel_app, &ctx, pointer(pos, true), true);
    panel(&mut panel_app, &ctx, pointer(pos, false), true);
    assert!(panel_app.scene.contents.run_requested);
    remove_cell(&mut panel_app);
    panel_app.service_initial_contents_commands(&ctx);
    assert!(!panel_app.scene.contents.run_requested);
    assert!(panel_app.status.contains("Vacuum"), "{}", panel_app.status);
    assert!(panel_app.worker.is_none() && panel_app.history.is_none() && !target.exists());
}

#[path = "voxel_material_native_audit.rs"]
mod audit;

#[path = "voxel_material_ordinary_audit.rs"]
mod ordinary_audit;

#[test]
fn cut_bracket_import_and_local_substeps_are_reachable_in_the_solid_panel() {
    let mut app = app();
    app.draft_file_action(crate::voxel_material_authoring::DraftFileAction::Load(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/voxelized-octahedron.json"),
    ))
    .unwrap();
    app.voxel_solid.path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/scenes/cut-bracket.obj")
        .to_string_lossy()
        .into_owned();
    let ctx = context();
    let paint = |app: &mut App, events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.contents_setup_ui(ui));
        })
    };
    let click = |app: &mut App, label: &str| {
        let point = button_center(&paint(app, vec![]), label);
        paint(app, pointer(point, true));
        paint(app, pointer(point, false));
    };
    click(&mut app, "Immersed solid");
    click(&mut app, "Import solid mesh");
    click(&mut app, "Import cut cells");
    assert!(app.voxel_solid.mask.is_none());
    assert!(!app.voxel_solid.cut.as_ref().unwrap().local_transport);
    click(&mut app, "Local transport substeps");
    let error = app.contents_run_readiness().unwrap_err();
    assert!(error.contains("heat transfer"), "{error}");
    assert!(app.voxel_thermal.is_some());
    click(&mut app, "Local transport substeps");
    let request = app.capture_contents_request().unwrap();
    assert!(!request.voxel.unwrap().spec().cut().unwrap().local_transport);
}

#[test]
fn embedded_examples_and_file_open_are_ready_without_starting_workers() {
    for name in ["bracket", "periodic-bracket", "translation", "octahedron"] {
        let mut app = App::default();
        assert!(
            !app.configure_arguments(arguments(&["--example", name]))
                .unwrap()
        );
        assert!(!app.cylinder && app.scene.open && app.scene.contents_selected());
        assert!(app.worker.is_none() && app.pending_voxel.is_none());
        app.contents_run_readiness().unwrap();
        if name == "bracket" {
            let cut = app.voxel_solid.cut.as_ref().unwrap();
            assert!((cut.geometry().solid_volume_m3() - 0.08778).abs() < 1e-12);
            assert!(app.scene.contents.inspect_cut);
            assert_eq!((app.size, app.steps), (8, 2));
        }
    }
    let mut file = App::default();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/scenes/cut-bracket.json"
    );
    assert!(
        !file
            .configure_arguments(arguments(&["--draft", path]))
            .unwrap()
    );
    file.contents_run_readiness().unwrap();
    assert!(file.scene.contents.inspect_cut);
}

#[test]
fn bracket_wall_spacing_follows_the_selected_interval_and_marker() {
    let mut app = App::default();
    // The periodic example starts from rest. The short bracket has an
    // imposed inlet and can already have shear on the first update.
    app.configure_arguments(arguments(&["--example", "periodic-bracket"]))
        .unwrap();
    let request = app.capture_contents_request().unwrap();
    let history = request.preview_history().unwrap();
    let mut sim = request.voxel.as_ref().unwrap().spec().construct().unwrap();
    for step in 0..=2 {
        if step > 0 {
            sim.step(request.requested_dt, |_| false).unwrap();
        }
        history
            .publish(
                0,
                history::PreviewFrame::capture_voxel(&sim, history.preview_edge, 0.).unwrap(),
            )
            .unwrap();
    }
    app.history = Some(history.clone());
    app.running_request = Some(request);
    let y = sim
        .last_report()
        .unwrap()
        .viscosity
        .cut_wall_shear
        .unwrap()
        .y_plus
        .unwrap();
    assert!(y.peak > y.mean && y.mean > 0.);
    let peak = crate::voxel_results::format_y_plus(y.peak);
    let ctx = context();
    ctx.style_mut(|style| style.spacing.item_spacing = egui::vec2(8., 7.));
    let paint = |app: &mut App, step, events| {
        let selected = history.view(0, step, false).unwrap().1;
        frame(&ctx, events, |ctx| {
            app.voxel_result_panel(ctx, selected.as_deref());
            egui::CentralPanel::default().show(ctx, |ui| {
                app.viewport.show_scene(
                    ui,
                    crate::viewport::ViewInputs {
                        frame: selected.clone(),
                        emitter: None,
                        workers: &[],
                        grid_edge: sim.state().geometry().counts()[0],
                        inspector: None,
                        scene: None,
                        editable_scene: false,
                        cut: sim.state().cut_cell_geometry(),
                    },
                );
            });
        })
    };
    let shows = |out: &egui::FullOutput, prefix: &str| {
        out.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Text(t)
            if t.galley.text().starts_with(prefix)
                && s.clip_rect.intersects(egui::Rect::from_min_size(t.pos, t.galley.size())))
        })
    };
    let initial = paint(&mut app, 0, vec![]);
    assert!(shows(&initial, "Initial state"));
    assert!(!shows(&initial, "Wall spacing"));
    let interval = paint(&mut app, 2, vec![]);
    assert!(shows(&interval, "Wall spacing · y+"));
    assert!(shows(&interval, &format!("Peak  {peak}")));
    assert!(shows(&interval, "Peak shear "));
    let chart = button_center(&interval, "Peak y+");
    paint(&mut app, 2, pointer(chart, true));
    let chart = paint(&mut app, 2, pointer(chart, false));
    assert!(shows(&chart, "y+  ·  0–"));
    let marker = button_center(&chart, "Mark peak y+");
    paint(&mut app, 2, pointer(marker, true));
    let marked = paint(&mut app, 2, pointer(marker, false));
    assert!(shows(&marked, &format!("Peak y+ {peak}")));
    assert!(!shows(&marked, "Peak shear "));
    let zero = paint(&mut app, 1, vec![]);
    assert!(shows(&zero, "Zero shear gives y+ = 0"));
    assert!(!shows(&zero, "Peak y+ "));
    paint(&mut app, 2, pointer(marker, true));
    let hidden = paint(&mut app, 2, pointer(marker, false));
    assert!(!shows(&hidden, "Peak y+ "));
}

#[test]
fn failed_or_mixed_open_keeps_startup_intact() {
    for args in [
        arguments(&["--example", "missing"]),
        arguments(&["--example", "bracket", "--collision-run"]),
        arguments(&["--draft"]),
        arguments(&["--draft", "--collision-mesh"]),
        arguments(&["--draft", "Cargo.toml"]),
    ] {
        let mut app = App::default();
        assert!(app.configure_arguments(args).is_err());
        assert!(app.cylinder && app.worker.is_none() && app.scene.contents.editor.is_none());
    }
}

#[test]
fn bracket_button_opens_and_dropped_file_requires_confirmation() {
    let ctx = context();
    let mut app = App::default();
    let out = frame(&ctx, vec![], |ctx| app.show_draft_bar(ctx));
    let pos = button_center(&out, "Open bracket");
    for pressed in [true, false] {
        frame(&ctx, pointer(pos, pressed), |ctx| app.show_draft_bar(ctx));
    }
    assert!(app.scene.contents_selected());
    app.contents_run_readiness().unwrap();
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/voxelized-octahedron.json");
    for replace in [false, true] {
        let _ = ctx.run(
            egui::RawInput {
                dropped_files: vec![egui::DroppedFile {
                    path: Some(path.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            },
            |ctx| app.show_draft_bar(ctx),
        );
        assert!(app.voxel_solid.cut.is_some());
        frame(&ctx, vec![], |ctx| app.show_draft_bar(ctx));
        let out = frame(&ctx, vec![], |ctx| app.show_draft_bar(ctx));
        let button = if replace {
            "Replace draft"
        } else {
            "Keep editing"
        };
        let pos = button_center(&out, button);
        for pressed in [true, false] {
            frame(&ctx, pointer(pos, pressed), |ctx| app.show_draft_bar(ctx));
        }
        assert_eq!(app.voxel_solid.cut.is_some(), !replace);
        assert_eq!(app.voxel_solid.mask.is_some(), replace);
        assert_eq!(app.scene.contents.inspect_cut, !replace);
        app.contents_run_readiness().unwrap();
    }
}

#[test]
fn creating_a_draft_switches_out_of_particle_setup_only_on_success() {
    let mut app = App::default();
    let ctx = context();
    app.setup_workflow = SetupWorkflow::AcceptedSession;
    app.scene.contents.new_grid_edge = Some(1);
    app.scene.contents.create_requested = true;
    app.service_initial_contents_commands(&ctx);
    assert!(app.scene.contents.editor.is_none() && app.cylinder);
    assert!(app.setup_workflow == SetupWorkflow::AcceptedSession);
    app.scene.contents.new_grid_edge = Some(8);
    app.scene.contents.create_requested = true;
    app.service_initial_contents_commands(&ctx);
    assert!(app.scene.contents_selected() && app.scene.open && !app.cylinder);
    assert!(app.setup_workflow == SetupWorkflow::Preview);
    app.scene
        .contents
        .editor
        .as_mut()
        .unwrap()
        .fill_air()
        .unwrap();
    app.steps = 2;
    app.contents_run_readiness().unwrap();
}
