//! Direct access to validated drafts, independent of the current directory.
use crate::{App, egui, scene_ui::SceneContext, voxel_material_authoring::DraftFileAction};
use egui::{Color32, RichText};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Example {
    DamBreak,
    Bracket,
    PeriodicBracket,
    Octahedron,
    Translation,
}
impl Example {
    pub(super) fn named(name: &str) -> Result<Self, String> {
        match name {
            "dam-break" => Ok(Self::DamBreak),
            "bracket" => Ok(Self::Bracket),
            "periodic-bracket" => Ok(Self::PeriodicBracket),
            "octahedron" => Ok(Self::Octahedron),
            "translation" => Ok(Self::Translation),
            _ => Err(
                "Choose --example dam-break, bracket, periodic-bracket, octahedron or translation"
                    .into(),
            ),
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DamBreak => "Dam break · sharp water surface",
            Self::Bracket => "Cut-cell bracket",
            Self::PeriodicBracket => "Periodic bracket · incremental pressure",
            Self::Octahedron => "Voxelized octahedron",
            Self::Translation => "Moving box",
        }
    }
    pub(super) fn bytes(self) -> &'static [u8] {
        match self {
            Self::DamBreak => include_bytes!("../../../examples/scenes/dam-break-plic.json"),
            Self::Bracket => include_bytes!("../../../examples/scenes/cut-bracket.json"),
            Self::PeriodicBracket => {
                include_bytes!("../../../examples/scenes/periodic-bracket.json")
            }
            Self::Octahedron => {
                include_bytes!("../../../examples/scenes/voxelized-octahedron.json")
            }
            Self::Translation => {
                include_bytes!("../../../examples/scenes/periodic-box-translation.json")
            }
        }
    }
}

#[derive(Default)]
pub(super) struct DraftBar {
    pub(super) title: Option<String>,
    pending: Option<DraftFileAction>,
    error: Option<String>,
    path: String,
    open: bool,
}
impl App {
    fn open_from_bar(&mut self, action: DraftFileAction, ctx: &egui::Context) {
        match self.draft_file_action(action) {
            Ok(message) => {
                self.scene.contents.drain_loaded_frame(ctx);
                self.status = message;
                self.draft_bar.error = None;
                self.draft_bar.open = false;
                self.viewport.camera = Default::default();
            }
            Err(message) => self.draft_bar.error = Some(message),
        }
        ctx.request_repaint();
    }

    pub(super) fn show_draft_bar(&mut self, ctx: &egui::Context) {
        let mut request = None;
        let mut focus_path = false;
        let idle = !self.closing
            && self.worker.is_none()
            && self.pending_voxel.is_none()
            && self.scene.context == SceneContext::Draft
            && !self.scene.editing()
            && !self.scene.contents.busy();
        let enabled = idle && self.draft_bar.pending.is_none();
        if enabled {
            ctx.input(|i| {
                if let [file] = i.raw.dropped_files.as_slice()
                    && let Some(path) = &file.path
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    request = Some(DraftFileAction::Load(path.clone()));
                }
            });
        }
        egui::TopBottomPanel::top("draft-quick-start").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_min_height(34.);
                ui.label(
                    RichText::new("RHEON")
                        .strong()
                        .color(Color32::from_rgb(109, 207, 239)),
                );
                ui.separator();
                if self.viewing_voxel_result() {
                    ui.strong("Simulation results");
                    ui.label("Select Edit draft to open another example.");
                    return;
                }
                ui.add_enabled_ui(enabled, |ui| {
                    if ui
                        .button("Open draft…")
                        .on_hover_text("Open a local JSON draft or drop one onto this window")
                        .clicked()
                    {
                        self.draft_bar.open = !self.draft_bar.open;
                        focus_path = self.draft_bar.open;
                        self.draft_bar.error = None;
                    }
                    ui.menu_button("Examples", |ui| {
                        for case in [
                            Example::DamBreak,
                            Example::Bracket,
                            Example::PeriodicBracket,
                            Example::Octahedron,
                            Example::Translation,
                        ] {
                            if ui.button(case.label()).clicked() {
                                request = Some(DraftFileAction::Example(case));
                                ui.close();
                            }
                        }
                    });
                });
                if let Some(title) = self
                    .draft_bar
                    .title
                    .as_deref()
                    .filter(|_| self.scene.contents_selected())
                {
                    ui.separator();
                    let name = Path::new(title)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    ui.label(RichText::new(name).strong()).on_hover_text(title);
                    ui.label(format!("{}³  ·  {} steps", self.size, self.steps));
                } else if enabled && self.scene.contents.editor.is_none() {
                    ui.separator();
                    ui.label("Try an example");
                    if ui
                        .button("Dam break")
                        .on_hover_text("Release water around a suspended baffle using PLIC.")
                        .clicked()
                    {
                        request = Some(DraftFileAction::Example(Example::DamBreak));
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Open bracket").strong())
                                .fill(Color32::from_rgb(16, 103, 132)),
                        )
                        .clicked()
                    {
                        request = Some(DraftFileAction::Example(Example::Bracket));
                    }
                }
            });
            if self.draft_bar.open && enabled {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label("Draft file");
                    let field = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.draft_bar.path)
                                .desired_width(380.)
                                .hint_text("Paste a .json path or drop the file here")
                                .char_limit(4096),
                        )
                        .labelled_by(label.id);
                    if focus_path {
                        field.request_focus();
                    }
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("Open").clicked() || enter) && !self.draft_bar.path.is_empty() {
                        request = Some(DraftFileAction::Load(self.draft_bar.path.clone().into()));
                    }
                    if ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        self.draft_bar.open = false;
                    }
                });
            }
            if let Some(message) = &self.draft_bar.error {
                ui.add(
                    egui::Label::new(RichText::new(message).color(Color32::LIGHT_RED)).truncate(),
                )
                .on_hover_text(message);
                if ui.button("Dismiss").clicked() {
                    self.draft_bar.error = None;
                }
            }
        });
        if let Some(action) = request {
            if self.scene.contents.editor.is_some() {
                self.draft_bar.pending = Some(action);
            } else {
                self.open_from_bar(action, ctx);
            }
        }
        if self.draft_bar.pending.is_some() {
            let modal = egui::Modal::new(egui::Id::new("replace-contents")).show(ctx, |ui| {
                ui.set_max_width(380.);
                ui.heading("Replace the current draft?");
                ui.label("Unsaved voxel edits and undo history will be lost.");
                ui.label("Saved files and simulation results stay on disk.");
                ui.horizontal(|ui| {
                    if ui.button("Keep editing").clicked() {
                        self.draft_bar.pending = None;
                    }
                    if ui
                        .add_enabled(idle, egui::Button::new("Replace draft"))
                        .clicked()
                        && let Some(action) = self.draft_bar.pending.take()
                    {
                        self.open_from_bar(action, ctx);
                    }
                });
            });
            if modal.should_close() {
                self.draft_bar.pending = None;
            }
        }
    }
}
