//! Native draft file actions. Durable bytes stay owned by the existing versioned
//! draft module; Scene owns identity, App adopts presentation geometry atomically.
use crate::{
    App,
    run_sets::{
        RunSetError,
        voxel_material::{DraftRevision, DraftSettings},
    },
    scene_ui::SceneContext,
};
use rheon::voxel_material::{MomentumTransport, WallContactAngles};
use rheon::{GridGeometry, initial_contents::MAX_CONTENTS_EDGE};
use std::path::PathBuf;
#[derive(Debug)]
pub(crate) enum DraftFileAction {
    Save(PathBuf),
    Load(PathBuf),
    Example(crate::draft_bar::Example),
}
pub(super) fn native_authoring_geometry(grid: &GridGeometry) -> Result<(u64, f64), String> {
    let n = grid.counts();
    let h = grid.spacing();
    let side = h[0] * n[0] as f64;
    if !(4..=MAX_CONTENTS_EDGE).contains(&n[0])
        || n != [n[0]; 3]
        || h.map(f64::to_bits) != [h[0].to_bits(); 3]
        || grid.origin().iter().any(|&v| v != 0.0)
        || !(0.001..=100.0).contains(&side)
        || n[0] as f64 / side > f64::from(rheon::MAX_CELLS_PER_METRE).next_up()
    {
        return Err(format!(
            "Native draft editing requires a 4–{MAX_CONTENTS_EDGE} cubic equal-spacing zero-origin domain, side 0.001–100 m and at most 1000 cells/m. Geometry is unchanged and no resampling was performed."
        ));
    }
    Ok((n[0] as u64, side))
}
impl App {
    pub(super) fn draft_file_action(&mut self, action: DraftFileAction) -> Result<String, String> {
        if self.closing
            || self.pending_voxel.is_some()
            || self.worker.is_some()
            || self.scene.context != SceneContext::Draft
            || self.scene.editing()
            || self.scene.contents.busy()
            || self
                .scene
                .contents
                .editor
                .as_ref()
                .is_some_and(|e| e.active())
        {
            return Err("Finish or cancel editing and stop the simulation before saving/loading initial contents".into());
        }
        if let DraftFileAction::Save(path) | DraftFileAction::Load(path) = &action
            && (path.as_os_str().is_empty() || path.as_os_str().len() > 4096)
        {
            return Err("Choose a nonempty local draft path of at most 4096 bytes".into());
        }
        match action {
            DraftFileAction::Save(path) => {
                if let Some(target) = &self.scene.contents.uncertain_save {
                    return Err(format!(
                        "Save publication remains uncertain at {}; further session saves are paused. Reconcile this exact file read-only before another publication",
                        target.display()
                    ));
                }
                let e = self
                    .scene
                    .contents
                    .editor
                    .as_ref()
                    .ok_or("No initial contents draft to save")?;
                let settings = DraftSettings {
                    periodic_axes: self.voxel_periodic_axes,
                    surface_tension_n_m: self.voxel_surface_tension,
                    wall_contact_angles_deg: self.voxel_wall_contact_angles.0,
                    no_slip_walls: (!self.voxel_no_slip_walls.is_empty())
                        .then_some(self.voxel_no_slip_walls),
                    momentum_transport: (self.voxel_momentum_transport
                        != MomentumTransport::DonorCell)
                        .then_some(self.voxel_momentum_transport),
                    geometric_interface: self.voxel_geometric_interface.then_some(true),
                    thermal: self.voxel_thermal,
                    solid_box_planes: self.voxel_solid.planes,
                    cut: None,
                    solid_motion: self.voxel_solid.motion,
                    open_boundaries: self.voxel_open,
                    gravity_m_s2: self.materials.config.gravity,
                    requested_dt_s: self.requested_dt,
                    requested_steps: self.steps,
                    liquid_pair: self.scene.contents.liquid_pair,
                    solid_mask_base64: self
                        .voxel_solid
                        .mask
                        .as_ref()
                        .map(crate::run_sets::voxel_material::encode_solid_mask)
                        .transpose()
                        .map_err(|e| e.to_string())?,
                };
                if self
                    .voxel_solid
                    .mask
                    .as_ref()
                    .is_some_and(|mask| mask.geometry() != e.document().geometry())
                {
                    return Err(
                        "Voxelize the mesh again for the current grid before saving the draft"
                            .into(),
                    );
                }
                let revision = DraftRevision::capture_with_settings(
                    e,
                    Some(settings),
                    self.voxel_solid.cut.clone(),
                )
                .map_err(|e| e.to_string())?;
                if let Err(error) = revision.publish(&path) {
                    if matches!(error, RunSetError::PublicationUncertain(_)) {
                        self.scene.contents.uncertain_save = Some(path.clone());
                    }
                    return Err(format!(
                        "Save draft {}: {error}; existing files are never replaced",
                        path.display()
                    ));
                }
                Ok(format!(
                    "Saved draft {}. Use a new file name for another revision",
                    path.display()
                ))
            }
            DraftFileAction::Load(path) => {
                self.adopt_draft(path.display().to_string(), DraftRevision::open(&path))
            }
            DraftFileAction::Example(case) => {
                self.adopt_draft(case.label().to_owned(), DraftRevision::decode(case.bytes()))
            }
        }
    }

    fn adopt_draft(
        &mut self,
        name: String,
        revision: Result<DraftRevision, RunSetError>,
    ) -> Result<String, String> {
        let (loaded, settings, cut) = revision
            .and_then(|revision| {
                Ok((
                    revision.restore()?,
                    revision.settings().cloned(),
                    revision.cut().cloned(),
                ))
            })
            .map_err(|e| format!("Load draft {name}: {e}; previous draft retained"))?;
        let (size, side) = native_authoring_geometry(loaded.document().geometry())?;
        let solid_mask = settings
            .as_ref()
            .map(|s| s.solid_mask(loaded.document().geometry()))
            .transpose()
            .map_err(|e| e.to_string())?
            .flatten();
        let id = loaded.document().id();
        if self.running_request.as_ref().is_some_and(|r| {
            r.force_fields
                .iter()
                .flatten()
                .any(|f| f.scene().objects.iter().any(|o| o.id == id))
        }) {
            return Err(
                "Loaded contents ID conflicts with a retained run's force; previous draft retained"
                    .into(),
            );
        }
        self.scene.adopt_loaded_contents(loaded)?;
        self.voxel_solid.clear_interface_estimate();
        // No fallible operation after Scene admission. Retained Request,
        // history, rows, textures and selection stay owned separately.
        self.size = size;
        self.domain_side = side;
        self.numerical_cells_per_metre = None;
        if let Some(settings) = settings {
            self.scene.contents.liquid_pair = settings.liquid_pair;
            self.voxel_periodic_axes = settings.periodic_axes;
            self.voxel_surface_tension = settings.surface_tension_n_m;
            self.voxel_wall_contact_angles = WallContactAngles(settings.wall_contact_angles_deg);
            self.voxel_no_slip_walls = settings.no_slip_walls.unwrap_or_default();
            self.voxel_momentum_transport = settings.momentum_transport.unwrap_or_default();
            self.voxel_geometric_interface = settings.geometric_interface.unwrap_or_default();
            self.voxel_thermal = settings.thermal;
            self.voxel_solid = Default::default();
            self.voxel_solid.planes = settings.solid_box_planes;
            self.voxel_solid.mask = solid_mask;
            self.voxel_solid.cut = cut;
            self.voxel_solid.motion = settings.solid_motion;
            self.voxel_open = settings.open_boundaries;
            self.materials.config.gravity = settings.gravity_m_s2;
            self.requested_dt = settings.requested_dt_s;
            self.steps = settings.requested_steps;
        } else {
            self.voxel_solid.mask = None;
            self.voxel_solid.cut = None;
            self.voxel_no_slip_walls = Default::default();
            self.voxel_momentum_transport = Default::default();
            self.voxel_geometric_interface = false;
        }
        self.enter_voxel_draft(name.clone());
        Ok(format!("Loaded draft {name}. Contents undo history reset."))
    }

    // Select the same workflow after a successful create, file load or
    // embedded example. Failed admission must leave particle setup intact.
    pub(super) fn enter_voxel_draft(&mut self, name: String) {
        self.scene.contents.inspect_cut = self.voxel_solid.cut.is_some();
        self.cylinder = false;
        self.setup_workflow = crate::SetupWorkflow::Preview;
        self.inspector_open = false;
        self.scene.open = true;
        self.draft_bar.title = Some(name);
    }

    pub(super) fn service_draft_file_action(&mut self, ctx: &eframe::egui::Context) {
        if let Some(action) = self.scene.contents.draft_action.take() {
            let loading = !matches!(&action, DraftFileAction::Save(_));
            let result = self.draft_file_action(action);
            if loading && result.is_ok() {
                self.scene.contents.drain_loaded_frame(ctx);
            }
            let feedback = result.unwrap_or_else(|s| s);
            self.scene.contents.io_feedback = feedback.clone();
            self.status = feedback;
        }
    }
}
#[cfg(test)]
#[path = "voxel_material_authoring_tests.rs"]
mod tests;
