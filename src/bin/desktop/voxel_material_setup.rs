//! Ordinary immutable native entry recipes; these are not restart adapters.
use crate::{
    App, Request, run_sets, scene_ui,
    voxel_material_execution::{self, MIB, VoxelRecordingPlan},
};
use rheon::voxel_material::{
    Inflow, MomentumTransport, NoSlipWalls, OpenBoundaries, OpenFace, PressureBackend, SolidMotion,
    WallContactAngles,
};
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, SolidBox, SolidMask, SurfaceSettings, SurfaceStamp,
    TriangleSurface,
};
use run_sets::voxel_material::{
    CapturePhysics, CutModel, ExecutionPolicy, FrozenInput, LiquidPairSetup, PressurePolicy,
    ThermalSetup, pressure_backend_label,
    run_set::{VoxelRunSetMember, VoxelRunSetRevision, VoxelSetKind},
};
use std::path::Path;

pub(crate) const PRESSURE_BACKENDS: [PressureBackend; 4] = [
    PressureBackend::Cpu,
    PressureBackend::Multigrid,
    PressureBackend::Cuda,
    PressureBackend::CudaMultigrid,
];

struct VoxelEstimate {
    selected_minimum: usize,
    device_arrays: usize,
    numerical_limit: usize,
    recording: VoxelRecordingPlan,
}

pub(super) const WALL_NAMES: [[&str; 2]; 3] = [["X−", "X+"], ["Y−", "Y+"], ["Z−", "Z+"]];

#[derive(Clone, Copy, PartialEq, Eq)]
enum FaceChoice {
    Wall,
    Velocity,
    Pressure,
}

impl FaceChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Wall => "Solid wall",
            Self::Velocity => "Velocity inlet",
            Self::Pressure => "Prescribed pressure",
        }
    }
}

fn edit_open_boundaries(
    ui: &mut crate::egui::Ui,
    boundaries: &mut OpenBoundaries,
    periodic: [bool; 3],
    primary: &str,
) {
    use crate::{egui, settings};
    ui.collapsing("Open faces", |ui| {
        ui.small("Open domains require at least one prescribed pressure face.");
        for (d, labels) in WALL_NAMES.into_iter().enumerate() {
            for (side, name) in labels.into_iter().enumerate() {
                let current = &mut boundaries.0[d][side];
                if periodic[d] && current.is_none() {
                    ui.label(format!("{name} periodic"));
                    continue;
                }
                let original = match current {
                    None => FaceChoice::Wall,
                    Some(OpenFace::VelocityInlet { .. }) => FaceChoice::Velocity,
                    Some(OpenFace::Pressure { .. }) => FaceChoice::Pressure,
                };
                let mut choice = original;
                ui.horizontal_wrapped(|ui| {
                    ui.label(name);
                    egui::ComboBox::from_id_salt(name)
                        .selected_text(choice.label())
                        .show_ui(ui, |ui| {
                            for item in
                                [FaceChoice::Wall, FaceChoice::Velocity, FaceChoice::Pressure]
                            {
                                if !periodic[d] || item == FaceChoice::Wall {
                                    ui.selectable_value(&mut choice, item, item.label());
                                }
                            }
                        });
                });
                if choice != original {
                    let inflow = current.map_or(
                        Inflow {
                            liquid_fraction: 0.0,
                            temperature_kelvin: 293.15,
                        },
                        OpenFace::inflow,
                    );
                    *current = match choice {
                        FaceChoice::Wall => None,
                        FaceChoice::Velocity => Some(OpenFace::VelocityInlet {
                            speed_m_s: 0.1,
                            inflow,
                        }),
                        FaceChoice::Pressure => Some(OpenFace::Pressure {
                            pressure_pa: 0.0,
                            inflow,
                        }),
                    };
                }
                let inflow = match current {
                    None => continue,
                    Some(OpenFace::VelocityInlet { speed_m_s, inflow }) => {
                        settings::quantity(
                            ui,
                            "Inward speed",
                            speed_m_s,
                            "m/s",
                            0.01,
                            0.0001..=100.0,
                        );
                        inflow
                    }
                    Some(OpenFace::Pressure {
                        pressure_pa,
                        inflow,
                    }) => {
                        settings::quantity(
                            ui,
                            "Face pressure",
                            pressure_pa,
                            "Pa",
                            0.1,
                            -1.0e6..=1.0e6,
                        );
                        inflow
                    }
                };
                settings::quantity(
                    ui,
                    &format!("Incoming {primary} fraction"),
                    &mut inflow.liquid_fraction,
                    "",
                    0.01,
                    0.0..=1.0,
                );
                settings::quantity(
                    ui,
                    "Incoming temperature",
                    &mut inflow.temperature_kelvin,
                    "K",
                    1.0,
                    1.0..=2000.0,
                );
            }
        }
    });
}

fn edit_material_pair(ui: &mut crate::egui::Ui, pair: &mut Option<LiquidPairSetup>) {
    use crate::{egui, settings};
    let models = ["Water/Air", "Immiscible liquids", "Miscible liquids"];
    let current = match pair {
        Some(setup) if setup.diffusivity_m2_s.is_some() => 2,
        Some(_) => 1,
        None => 0,
    };
    let mut selected = current;
    egui::ComboBox::from_label("Fluid model")
        .selected_text(models[current])
        .show_ui(ui, |ui| {
            for (i, name) in models.into_iter().enumerate() {
                ui.selectable_value(&mut selected, i, name);
            }
        });
    if selected != current {
        let mut setup = pair.unwrap_or_default();
        setup.diffusivity_m2_s = (selected == 2).then_some(1e-9);
        *pair = (selected != 0).then_some(setup);
    }
    let Some(setup) = pair else { return };
    for (d, name) in ["Liquid A", "Liquid B"].into_iter().enumerate() {
        settings::quantity(
            ui,
            &format!("{name} density"),
            &mut setup.density_kg_m3[d],
            "kg/m³",
            1.0,
            1e-6..=1e6,
        );
        settings::quantity(
            ui,
            &format!("{name} viscosity"),
            &mut setup.viscosity_pa_s[d],
            "Pa·s",
            0.001,
            0.0..=1e5,
        );
    }
    if let Some(diffusivity) = &mut setup.diffusivity_m2_s {
        let mut mm2_s = *diffusivity * 1e6;
        if settings::quantity(
            ui,
            "Binary diffusivity",
            &mut mm2_s,
            "mm²/s",
            0.001,
            1e-8..=1e8,
        )
        .changed()
        {
            *diffusivity = mm2_s * 1e-6;
        }
    }
}

pub(super) struct VoxelSolidControls {
    pub planes: Option<[[usize; 3]; 2]>,
    pub mask: Option<SolidMask>,
    pub cut: Option<CutModel>,
    pub motion: SolidMotion,
    path: String,
    scale: f64,
    translation: [f64; 3],
    status: Option<String>,
    interface_estimate: std::cell::RefCell<Option<InterfaceEstimate>>,
}

// The setup panel asks for the same exact storage estimate several times
// per frame. Masks and cut solids are immutable. Keep shared handles only
// while the corresponding geometry is selected. Frozen inputs and workers
// compute their own budgets independently.
struct InterfaceEstimate {
    mask: Option<SolidMask>,
    cut: Option<rheon::CutCellGeometry>,
    periodic: [bool; 3],
    open: OpenBoundaries,
    bytes: usize,
}

impl Default for VoxelSolidControls {
    fn default() -> Self {
        Self {
            planes: None,
            mask: None,
            cut: None,
            motion: SolidMotion::Fixed,
            path: String::new(),
            scale: 1.0,
            translation: [0.0; 3],
            status: None,
            interface_estimate: Default::default(),
        }
    }
}

impl VoxelSolidControls {
    pub(super) fn clear_interface_estimate(&mut self) {
        self.interface_estimate.get_mut().take();
    }

    fn interface_bytes(
        &self,
        grid: &GridGeometry,
        periodic: [bool; 3],
        open: OpenBoundaries,
    ) -> Result<usize, String> {
        let planes = self.solid(grid, periodic)?;
        let mask = self.mask.as_ref();
        let cut = self.cut.as_ref().map(CutModel::geometry);
        let mut estimate = self.interface_estimate.borrow_mut();
        if let Some(saved) = estimate.as_ref()
            && planes.is_none()
            && saved.periodic == periodic
            && saved.open == open
            && mask == saved.mask.as_ref()
            && mask.is_none_or(|m| m.geometry() == grid)
            && match (cut, &saved.cut) {
                (Some(c), Some(old)) => {
                    // The grid lives in the same Arc as the immutable cut arrays.
                    std::ptr::eq(c.geometry(), old.geometry()) && c.geometry() == grid
                }
                (None, None) => true,
                _ => false,
            }
        {
            return Ok(saved.bytes);
        }
        let bytes = run_sets::voxel_material::with_interface_payload(
            0,
            grid,
            periodic,
            open,
            planes,
            mask,
            self.cut.as_ref(),
        )
        .map_err(|e| e.to_string())?;
        // Plain tanks and boxes already have constant-time estimates.
        *estimate = (mask.is_some() || cut.is_some()).then(|| InterfaceEstimate {
            mask: mask.cloned(),
            cut: cut.cloned(),
            periodic,
            open,
            bytes,
        });
        Ok(bytes)
    }

    pub(super) fn solid(
        &self,
        grid: &GridGeometry,
        periodic: [bool; 3],
    ) -> Result<Option<SolidBox>, String> {
        self.planes.map(|[lo, hi]| SolidBox::new_with_periodic_axes(grid, lo, hi, periodic).map_err(|_| {
            "A solid box can span one periodic axis. On the other axes, keep both planes in the grid interior.".into()
        })).transpose()
    }

    fn read_mesh(&self) -> Result<rheon::mesh_import::ImportedMesh, String> {
        rheon::mesh_import::import_mesh(
            Path::new(&self.path),
            rheon::mesh_import::MeshPlacement {
                scale: self.scale,
                translation: self.translation,
            },
        )
        .map_err(|e| e.to_string())
    }

    fn import(&mut self, grid: &GridGeometry) -> Result<(), String> {
        let mesh = self.read_mesh()?;
        let surface = TriangleSurface::new(
            SurfaceStamp { id: 1, version: 1 },
            mesh.vertices,
            mesh.triangles,
            SurfaceSettings::default(),
        )
        .map_err(|e| e.to_string())?;
        let solid = SolidBox::from_surface(grid, &surface).map_err(|_| {
            "Use a closed axis-aligned box mesh with all six faces on interior grid planes"
                .to_owned()
        })?;
        let (lo, hi) = solid.bounds();
        self.clear_interface_estimate();
        self.planes = Some([lo, hi]);
        self.mask = None;
        self.cut = None;
        Ok(())
    }

    fn import_convex(&mut self, grid: &GridGeometry) -> Result<(), String> {
        let mesh = self.read_mesh()?;
        let solid = CollisionMesh::new(mesh.vertices, mesh.triangles, MeshPolicy::ConvexSolid)
            .map_err(|e| e.to_string())?;
        let mask = SolidMask::from_convex_mesh(grid, &solid).map_err(|e| e.to_string())?;
        self.clear_interface_estimate();
        self.mask = Some(mask);
        self.cut = None;
        self.planes = None;
        Ok(())
    }

    fn import_cut(&mut self, grid: &GridGeometry) -> Result<(), String> {
        if self.motion != SolidMotion::Fixed {
            return Err("Set solid motion to Fixed before importing cut cells.".into());
        }
        let mesh = self.read_mesh()?;
        let surface =
            CollisionMesh::new(mesh.vertices, mesh.triangles, MeshPolicy::TwoSidedSurface)
                .map_err(|e| e.to_string())?;
        let cut = CutModel::new(grid, &surface)?;
        self.clear_interface_estimate();
        self.cut = Some(cut);
        self.planes = None;
        self.mask = None;
        Ok(())
    }

    fn show(&mut self, ui: &mut crate::egui::Ui, grid: &GridGeometry, periodic: [bool; 3]) {
        use crate::{egui, settings};
        ui.collapsing("Immersed solid", |ui| {
            if self.planes.is_none() && self.mask.is_none() && self.cut.is_none() {
                if ui.button("Add solid box").clicked() {
                    let counts = grid.counts();
                    self.planes = Some([counts.map(|n| n / 3), counts.map(|n| n - n / 3)]);
                }
            } else if ui.button("Remove solid").clicked() {
                self.clear_interface_estimate();
                self.planes = None;
                self.mask = None;
                self.cut=None;
                self.motion = SolidMotion::Fixed;
                self.status = None;
            }
            if let Some([lo, hi]) = &mut self.planes {
                let counts = grid.counts();
                for (d, labels) in WALL_NAMES.into_iter().enumerate() {
                    let mut spans = lo[d] == 0 && hi[d] == counts[d];
                    let other_span = (0..3).any(|a| a != d && lo[a] == 0 && hi[a] == counts[a]);
                    if spans || periodic[d] {
                        let axis = ["X", "Y", "Z"][d];
                        if ui
                            .add_enabled(
                                spans || !other_span,
                                egui::Checkbox::new(&mut spans, format!("Span periodic {axis}")),
                            )
                            .changed()
                        {
                            (lo[d], hi[d]) = if spans {
                                (0, counts[d])
                            } else {
                                (counts[d] / 3, counts[d] - counts[d] / 3)
                            };
                        }
                    }
                    ui.horizontal(|ui| {
                        for (name, index) in [(labels[0], &mut lo[d]), (labels[1], &mut hi[d])] {
                            let label = ui.label(name);
                            let range = if spans {
                                0..=counts[d]
                            } else {
                                1..=counts[d] - 1
                            };
                            ui.add_enabled(!spans, egui::DragValue::new(index).range(range))
                                .labelled_by(label.id);
                        }
                    });
                }
                ui.small("Bounds are grid plane indices.");
            }
            if let Some(mask) = &self.mask {
                ui.label(format!(
                    "Voxelized solid · {} occupied cells",
                    mask.occupied_count()
                ));
            }
            if let Some(cut)=&mut self.cut{
                let geo=cut.geometry();
                ui.label(format!("Fixed cut cells · {:.6e} m³ displaced", geo.solid_volume_m3()));
                ui.small(format!("{} dry cells · {} wall patches",geo.occupied_count(),geo.walls().len()));
                if geo.source_mesh().triangles().len()>crate::viewport::MAX_SOLID_OUTLINE_FACES{
                    ui.small("The preview shows a sample of the surface triangles.");
                }
                ui.small("Preview intensity shows the cell volume occupied by the first material.");
                ui.checkbox(&mut cut.local_transport,"Local transport substeps");
                if cut.local_transport {
                    ui.small("Use donor momentum without heat transfer or relative diffusion. CUDA pressure also accelerates interior momentum and viscosity.");
                }
            }
            if self.planes.is_some() || self.mask.is_some() {
                edit_solid_motion(ui, &mut self.motion, periodic);
            }
            ui.collapsing("Import solid mesh", |ui| {
                let label = ui.label("Local model path");
                ui.text_edit_singleline(&mut self.path)
                    .labelled_by(label.id);
                settings::quantity(
                    ui,
                    "Metres per source unit",
                    &mut self.scale,
                    "m",
                    0.01,
                    0.000001..=1000000.0,
                );
                for (axis, label) in ["Translation X", "Translation Y", "Translation Z"]
                    .into_iter()
                    .enumerate()
                {
                    settings::quantity(
                        ui,
                        label,
                        &mut self.translation[axis],
                        "m",
                        0.01,
                        -1000.0..=1000.0,
                    );
                }
                if ui
                    .add_enabled(
                        !self.path.is_empty(),
                        egui::Button::new("Import aligned solid"),
                    )
                    .clicked()
                {
                    self.status = Some(match self.import(grid) {
                        Ok(()) => "Mesh mapped to solid box".to_owned(),
                        Err(error) => error,
                    });
                }
                if ui
                    .add_enabled(
                        !self.path.is_empty(),
                        egui::Button::new("Voxelize convex mesh"),
                    )
                    .clicked()
                {
                    self.status = Some(match self.import_convex(grid) {
                        Ok(()) => "Mesh mapped to occupied cells".to_owned(),
                        Err(error) => error,
                    });
                }
                ui.small("For cut cells, use one closed OBJ, glTF or GLB surface. Leave a full cell between the mesh and every domain wall.");
                if ui.add_enabled(!self.path.is_empty(),egui::Button::new("Import cut cells")).clicked(){
                    self.status=Some(match self.import_cut(grid){
                        Ok(())=>"Fixed cut mesh imported. The placed mesh is included in drafts and recordings.".into(),
                        Err(error)=>format!("Cut mesh rejected. {error}"),
                    });
                }
                if let Some(status) = &self.status {
                    ui.label(status);
                }
            });
        });
    }
}

fn edit_solid_motion(ui: &mut crate::egui::Ui, motion: &mut SolidMotion, periodic: [bool; 3]) {
    use crate::{egui, settings};
    let current = match motion {
        SolidMotion::Fixed => 0,
        SolidMotion::Prescribed { .. } => 1,
        SolidMotion::FreeTranslation { .. } => 2,
    };
    let mut choice = current;
    ui.horizontal_wrapped(|ui| {
        ui.label("Solid motion");
        for (mode, label) in ["Fixed", "Prescribed translation", "Free translation"]
            .into_iter()
            .enumerate()
        {
            ui.selectable_value(&mut choice, mode, label);
        }
    });
    if choice != current {
        let initial_velocity_m_s = motion.initial_velocity();
        *motion = match choice {
            1 => SolidMotion::Prescribed {
                initial_velocity_m_s,
                acceleration_m_s2: [0.0; 3],
            },
            2 => SolidMotion::FreeTranslation {
                axes: periodic,
                mass_kg: 1.0,
                initial_velocity_m_s,
                applied_force_n: [0.0; 3],
            },
            _ => SolidMotion::Fixed,
        };
    }
    let (mut axes, speed, driver, label, units) = match motion {
        SolidMotion::Fixed => return,
        SolidMotion::Prescribed {
            initial_velocity_m_s,
            acceleration_m_s2,
        } => (
            None,
            initial_velocity_m_s,
            acceleration_m_s2,
            "Acceleration",
            "m/s²",
        ),
        SolidMotion::FreeTranslation {
            axes,
            mass_kg,
            initial_velocity_m_s,
            applied_force_n,
        } => {
            settings::quantity(ui, "Box mass", mass_kg, "kg", 0.01, 1e-9..=1e9);
            (
                Some(axes),
                initial_velocity_m_s,
                applied_force_n,
                "Applied force",
                "N",
            )
        }
    };
    ui.small("Translation follows periodic axes. Choose PLIC to open faces on the other axes. Inflow velocities use the moving frame.");
    for (d, (axis, wraps)) in ["X", "Y", "Z"].into_iter().zip(periodic).enumerate() {
        let active = if let Some(axes) = axes.as_deref_mut() {
            let enabled = axes[d];
            if ui
                .add_enabled(
                    wraps || enabled,
                    egui::Checkbox::new(&mut axes[d], format!("Free {axis}")),
                )
                .changed()
                && !axes[d]
            {
                speed[d] = 0.0;
                driver[d] = 0.0;
            }
            axes[d]
        } else {
            wraps || speed[d] != 0.0 || driver[d] != 0.0
        };
        if active {
            settings::quantity(
                ui,
                &format!("Initial {axis} velocity"),
                &mut speed[d],
                "m/s",
                0.01,
                -1e6..=1e6,
            );
            settings::quantity(
                ui,
                &format!("{label} {axis}"),
                &mut driver[d],
                units,
                0.01,
                -1e9..=1e9,
            );
        }
    }
}

pub(super) fn show_wetting(ui: &mut crate::egui::Ui, angles: WallContactAngles) {
    if !angles.is_empty() {
        ui.collapsing("Wall contact angles", |ui| {
            for (name, angle) in WALL_NAMES
                .into_iter()
                .flatten()
                .zip(angles.0.into_iter().flatten())
            {
                if let Some(angle) = angle {
                    ui.label(format!("{name}  {angle}°"));
                }
            }
        });
    }
}

pub(super) fn show_no_slip(ui: &mut crate::egui::Ui, walls: NoSlipWalls) {
    if !walls.is_empty() {
        let faces = WALL_NAMES
            .into_iter()
            .flatten()
            .zip(walls.0.into_iter().flatten())
            .filter_map(|(name, enabled)| enabled.then_some(name))
            .collect::<Vec<_>>();
        ui.small(format!("No-slip walls {}", faces.join(", ")));
    }
}

fn edit_heat_transfer(
    ui: &mut crate::egui::Ui,
    thermal: &mut Option<ThermalSetup>,
    periodic: [bool; 3],
    names: [&str; 2],
) {
    use crate::{egui, settings};
    ui.collapsing("Heat transfer", |ui| {
        let mut enabled = thermal.is_some();
        if ui.checkbox(&mut enabled, "Solve temperature").changed() {
            *thermal = enabled.then(ThermalSetup::default);
        }
        let Some(thermal) = thermal else {
            return;
        };
        for (phase, name) in names.into_iter().enumerate() {
            settings::quantity(
                ui,
                &format!("{name} initial temperature"),
                &mut thermal.initial_kelvin[phase],
                "K",
                1.0,
                1.0..=2000.0,
            );
            settings::quantity(
                ui,
                &format!("{name} specific heat"),
                &mut thermal.specific_heat_j_kg_k[phase],
                "J/(kg·K)",
                10.0,
                1.0..=100000.0,
            );
            settings::quantity(
                ui,
                &format!("{name} thermal conductivity"),
                &mut thermal.conductivity_w_m_k[phase],
                "W/(m·K)",
                0.001,
                0.0..=10000.0,
            );
        }
        ui.collapsing("Wall temperatures", |ui| {
            ui.small("Solid walls without a fixed temperature are insulated.");
            for (axis, names) in WALL_NAMES.into_iter().enumerate() {
                for (side, name) in names.into_iter().enumerate() {
                    let temperature = &mut thermal.wall_temperature_kelvin[axis][side];
                    let mut fixed = temperature.is_some();
                    if ui
                        .add_enabled(
                            !periodic[axis] || fixed,
                            egui::Checkbox::new(&mut fixed, format!("{name} fixed temperature")),
                        )
                        .changed()
                    {
                        *temperature = fixed.then_some(293.15);
                    }
                    if let Some(kelvin) = temperature {
                        settings::quantity(ui, name, kelvin, "K", 1.0, 1.0..=2000.0);
                    }
                }
            }
        });
    });
}

pub(super) fn boundary_label(periodic_axes: [bool; 3]) -> String {
    let axes = ["X", "Y", "Z"]
        .into_iter()
        .zip(periodic_axes)
        .filter_map(|(axis, enabled)| enabled.then_some(axis))
        .collect::<Vec<_>>();
    match axes.len() {
        0 => "Closed walls".into(),
        3 => "Fully periodic".into(),
        _ => format!("Periodic {} · solid walls on other axes", axes.join(", ")),
    }
}

pub(super) fn open_boundary_label(open: OpenBoundaries) -> String {
    let labels = WALL_NAMES
        .into_iter()
        .flatten()
        .zip(open.0.into_iter().flatten())
        .filter_map(|(name, face)| face.map(|_| name))
        .collect::<Vec<_>>();
    format!("Open faces {}", labels.join(", "))
}

impl App {
    /// Parse before the existing import/autostart side effects.
    pub(super) fn configure_arguments(
        &mut self,
        arguments: impl IntoIterator<Item = String>,
    ) -> Result<bool, String> {
        let mut args = arguments.into_iter().peekable();
        if args
            .peek()
            .is_some_and(|first| matches!(first.as_str(), "--draft" | "--example"))
        {
            use crate::voxel_material_authoring::DraftFileAction;
            let flag = args.next().unwrap();
            let value = args
                .next()
                .filter(|p| !p.is_empty() && !p.starts_with("--"))
                .ok_or_else(|| format!("{flag} requires a value"))?;
            if args.next().is_some() {
                return Err("Open one draft at a time without collision options".into());
            }
            let action = if flag == "--draft" {
                DraftFileAction::Load(value.into())
            } else {
                DraftFileAction::Example(crate::draft_bar::Example::named(&value)?)
            };
            self.status = self.draft_file_action(action)?;
            return Ok(false);
        }
        let mut run = false;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--collision-mesh" => {
                    self.collision.path = args
                        .next()
                        .filter(|p| !p.is_empty() && !p.starts_with("--"))
                        .ok_or("--collision-mesh requires a local path")?;
                }
                "--collision-policy" => {
                    self.collision.solid = match args.next().as_deref() {
                        Some("solid") => true,
                        Some("surface") => false,
                        _ => return Err("--collision-policy requires solid or surface".into()),
                    };
                }
                "--collision-run" => {
                    run = true;
                    self.steps = 180;
                }
                _ => return Err(format!("Unknown argument: {arg}")),
            }
        }
        Ok(run)
    }
    pub(super) fn geometric_interface_admission(&self) -> Result<(), &'static str> {
        run_sets::voxel_material::validate_geometric_interface(
            self.voxel_momentum_transport,
            self.voxel_thermal.is_some(),
            self.scene
                .contents
                .liquid_pair
                .is_some_and(|p| p.diffusivity_m2_s.is_some()),
            self.voxel_solid
                .cut
                .as_ref()
                .is_some_and(|c| c.local_transport),
        )
    }

    fn phase_transport_ui(&mut self, ui: &mut crate::egui::Ui) {
        ui.label("Phase transport");
        ui.horizontal_wrapped(|ui|{
            ui.radio_value(&mut self.voxel_geometric_interface,true,"Sharp interface · PLIC")
                .on_hover_text("Reconstruct a plane in each surface cell and move water through the open part of each face.");
            ui.radio_value(&mut self.voxel_geometric_interface,false,"Donor cell · VOF")
                .on_hover_text("Each outgoing flow carries the cell's average composition.");
        });
        if self.voxel_geometric_interface {
            match self.geometric_interface_admission() {
                Ok(()) => {
                    ui.small("Reconstructs the surface in partially filled cells. Momentum uses donor cells with local updates near thin layers.");
                }
                Err(message) => {
                    ui.colored_label(ui.visuals().warn_fg_color, message);
                    if self.voxel_momentum_transport != MomentumTransport::DonorCell
                        && ui.button("Use donor-cell momentum").clicked()
                    {
                        self.voxel_momentum_transport = MomentumTransport::DonorCell;
                    }
                    if let Some(cut) = self.voxel_solid.cut.as_mut().filter(|c| c.local_transport)
                        && ui.button("Turn off cut-cell substeps").clicked()
                    {
                        cut.local_transport = false;
                    }
                }
            }
        } else if self.geometric_interface_admission().is_ok() {
            ui.small("Donor cells can spread a moving surface across many cells. Choose PLIC for a sharper waterline.");
        }
    }

    fn voxel_estimate(&self, grid: &GridGeometry) -> Result<VoxelEstimate, String> {
        let mask = self.voxel_solid.mask.as_ref();
        let thermal = self.voxel_thermal.is_some();
        let motion = self.voxel_solid.motion;
        let cut = self.voxel_solid.cut.as_ref();
        let interface = if self.voxel_geometric_interface {
            self.geometric_interface_admission()?;
            self.voxel_solid
                .interface_bytes(grid, self.voxel_periodic_axes, self.voxel_open)?
        } else {
            0
        };
        if self.voxel_momentum_transport == MomentumTransport::Incremental
            && (motion != SolidMotion::Fixed || !self.voxel_open.is_empty())
        {
            return Err("Incremental pressure needs closed or periodic faces and fixed solids. Choose Centered SSPRK3 for open faces or moving solids.".into());
        }
        if let Some(c) = cut {
            if c.geometry().geometry() != grid {
                return Err("Import the cut mesh again for this grid.".into());
            }
            if self.voxel_solid.planes.is_some() || mask.is_some() {
                return Err("Choose a single immersed solid.".into());
            }
            c.validate_physics(
                motion,
                self.voxel_surface_tension,
                thermal,
                self.scene
                    .contents
                    .liquid_pair
                    .is_some_and(|p| p.diffusivity_m2_s.is_some()),
                self.voxel_momentum_transport,
            )?;
        }
        let base = |backend| {
            if let Some(c) = cut {
                return c
                    .numerical_bytes(grid, thermal, self.voxel_momentum_transport, backend)
                    .map_err(|e| e.to_string());
            }
            run_sets::voxel_material::numerical_payload(
                grid,
                mask,
                self.voxel_surface_tension,
                thermal,
                motion,
                self.voxel_momentum_transport,
                backend,
            )
            .map_err(|e| e.to_string())
        };
        let minimum = |backend| {
            base(backend)?
                .checked_add(interface)
                .ok_or_else(|| "Voxel numerical budget overflow".to_owned())
        };
        // New manifests reserve headroom for a pressure-only rerun. This keeps
        // the captured memory policy identical when comparing backends.
        let mut numerical_limit = 128 * MIB;
        for backend in PRESSURE_BACKENDS {
            let bytes = minimum(backend)?;
            let rounded = bytes
                .div_ceil(MIB)
                .checked_add(4)
                .and_then(|n| n.checked_mul(MIB))
                .ok_or("Voxel numerical budget overflow")?;
            numerical_limit = numerical_limit.max(rounded);
        }
        if numerical_limit > rheon::recording::VoxelMaterialMetadata::MAX_NUMERICAL_BYTES {
            return Err("Solver arrays exceed the recording limit. Reduce the grid size or mesh complexity.".into());
        }
        Ok(VoxelEstimate {
            selected_minimum: minimum(self.voxel_pressure_backend)?,
            device_arrays: match cut {
                Some(c) => c
                    .device_bytes(
                        self.voxel_pressure_backend,
                        c.cuda_bulk(self.voxel_pressure_backend, self.voxel_momentum_transport),
                    )
                    .map_err(|e| e.to_string())?,
                None => self
                    .voxel_pressure_backend
                    .device_array_bytes(grid)
                    .map_err(|e| e.to_string())?,
            },
            numerical_limit,
            recording: VoxelRecordingPlan::new(
                grid,
                thermal,
                mask.is_some(),
                self.voxel_solid.planes.is_some(),
                cut.map(CutModel::geometry),
                !self.voxel_open.is_empty(),
                motion,
            )?,
        })
    }

    fn show_voxel_estimate(&mut self, ui: &mut crate::egui::Ui) -> Result<(), String> {
        let Some(editor) = &self.scene.contents.editor else {
            return Ok(());
        };
        let estimate = self.voxel_estimate(editor.document().geometry())?;
        let limits = self.selected_recording_limits()?;
        let record_mib = estimate.recording.publication.div_ceil(MIB);
        let minimum_mib = estimate
            .recording
            .minimum_database(self.steps)?
            .div_ceil(MIB as u64);
        let fits = estimate
            .recording
            .recommended_intervals(limits.max_database_bytes)?;
        ui.small(format!(
            "Host solver arrays ≥ {} MiB · cap {} MiB",
            estimate.selected_minimum.div_ceil(MIB),
            estimate.numerical_limit / MIB
        ));
        if estimate.device_arrays != 0 {
            ui.small(format!(
                "GPU arrays ≈ {} MiB plus runtime memory",
                estimate.device_arrays.div_ceil(MIB),
            ));
        }
        ui.small(format!(
            "Full fields ≥ {minimum_mib} MiB · database cap {} MiB",
            self.recording_database_mib
        ));
        if fits == 0 {
            ui.small(
                "Increase the database cap to allow room for an interval and SQLite overhead.",
            );
        } else if fits < self.steps || self.recording_record_mib < record_mib {
            let count = self.steps.min(fits);
            let per_record = self.recording_record_mib.max(record_mib);
            let unit = if count == 1 { "interval" } else { "intervals" };
            ui.small("Budget estimate includes the initial state and space for SQLite pages.");
            if ui
                .button(format!("Use {count} {unit} · {per_record} MiB/record"))
                .clicked()
            {
                self.steps = count;
                self.recording_record_mib = per_record;
            }
        }
        Ok(())
    }

    pub(super) fn contents_setup_ui(&mut self, ui: &mut crate::egui::Ui) {
        use crate::{egui, history::PreviewResolution, settings};
        ui.heading("Voxel materials");
        ui.small(if self.voxel_open.has_velocity_inlet() {
            "Incompressible · projected inlet flow at startup"
        } else if self
            .voxel_solid
            .motion
            .initial_velocity()
            .into_iter()
            .any(|v| v != 0.0)
        {
            "Incompressible · projected relative flow at startup"
        } else {
            "Incompressible · starts at rest"
        });
        if let Some(editor) = &self.scene.contents.editor {
            let g = editor.document().geometry();
            let n = g.counts();
            let h = g.spacing();
            ui.label(format!("{} × {} × {} cells", n[0], n[1], n[2]));
            ui.small(format!("Spacing {:.9}, {:.9}, {:.9} m", h[0], h[1], h[2]));
        }
        let mut estimate_error = None;
        ui.add_enabled_ui(self.worker.is_none() && !self.closing,|ui| {
            let pressure_label = ui.label("Pressure solver");
            egui::ComboBox::from_id_salt("voxel_pressure_backend")
                .width(ui.available_width())
                .selected_text(pressure_backend_label(self.voxel_pressure_backend))
                .show_ui(ui, |ui| {
                    for backend in PRESSURE_BACKENDS {
                        ui.add_enabled_ui(backend.is_compiled(), |ui| {
                            ui.selectable_value(&mut self.voxel_pressure_backend, backend, pressure_backend_label(backend));
                        });
                    }
                    if !PressureBackend::Cuda.is_compiled() {
                        ui.small("Both CUDA solvers require the cuda build feature on x86-64 Linux.");
                    }
                }).response.labelled_by(pressure_label.id);
            if !self.voxel_pressure_backend.is_multigrid()
                && self.scene.contents.editor.as_ref().is_some_and(|e| e.document().geometry().counts()[0] >= 64)
            {
                let suggested = if self.voxel_pressure_backend.is_cuda() {
                    PressureBackend::CudaMultigrid
                } else {
                    PressureBackend::Multigrid
                };
                ui.small(format!("For large grids with strong density contrasts, try {}.", pressure_backend_label(suggested)));
            }
            self.phase_transport_ui(ui);
            let momentum_label = |mode| match mode {
                MomentumTransport::DonorCell => "Donor cell",
                MomentumTransport::LimitedLinear => "Limited linear",
                MomentumTransport::Centered => "Centered SSPRK3",
                MomentumTransport::Incremental => "SSPRK3 · incremental pressure",
            };
            let transport_label = ui.label("Momentum transport");
            egui::ComboBox::from_id_salt("voxel_momentum_transport")
                .width(ui.available_width())
                .selected_text(momentum_label(self.voxel_momentum_transport))
                .show_ui(ui, |ui| {
                    for mode in [MomentumTransport::DonorCell, MomentumTransport::LimitedLinear, MomentumTransport::Centered] {
                        ui.selectable_value(&mut self.voxel_momentum_transport, mode, momentum_label(mode));
                    }
                    let supported = self.voxel_open.is_empty()
                        && self.voxel_solid.motion == SolidMotion::Fixed;
                    ui.add_enabled_ui(supported, |ui| {
                        let mode=MomentumTransport::Incremental;
                        ui.selectable_value(&mut self.voxel_momentum_transport, mode, momentum_label(mode))
                            .on_disabled_hover_text("Use closed or periodic faces and a fixed solid. Choose the periodic bracket in Examples to try this mode.");
                    });
                }).response.labelled_by(transport_label.id);
            if self.voxel_momentum_transport != MomentumTransport::DonorCell
                && let Some(cut)=self.voxel_solid.cut.as_mut().filter(|c|c.local_transport) {
                ui.colored_label(ui.visuals().warn_fg_color, "Local substeps require donor cell momentum.");
                if ui.button("Turn off local substeps").clicked() {
                    cut.local_transport=false;
                }
            }
            if self.voxel_momentum_transport == MomentumTransport::Incremental {
                ui.small("Experimental · reuses pressure across steps. Use fixed solids and closed or periodic faces.");
            } else if self.voxel_momentum_transport == MomentumTransport::Centered {
                ui.small("Experimental · less damping in smooth flow. Check for oscillations near sharp changes.");
            }
            if matches!(self.voxel_momentum_transport, MomentumTransport::Centered | MomentumTransport::Incremental)
                && self.voxel_pressure_backend.is_cuda()
                && self.voxel_solid.cut.as_ref().is_some_and(|cut| !cut.local_transport)
            {
                ui.small("GPU momentum and viscosity in full cells · CPU near cut surfaces and boundaries.");
            }
            edit_material_pair(ui, &mut self.scene.contents.liquid_pair);
            let names = self.scene.contents.component_names();
            ui.horizontal_wrapped(|ui| {
                ui.label("Periodic face pairs");
                for (d, label) in ["X", "Y", "Z"].into_iter().enumerate() {
                    ui.checkbox(&mut self.voxel_periodic_axes[d], label);
                }
            });
            if self.voxel_open.is_empty() {
                ui.small(boundary_label(self.voxel_periodic_axes));
            } else {
                ui.small(open_boundary_label(self.voxel_open));
            }
            edit_open_boundaries(ui, &mut self.voxel_open, self.voxel_periodic_axes, names[0]);
            ui.collapsing("No-slip walls", |ui| {
                for (d, names) in WALL_NAMES.into_iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        for (side, name) in names.into_iter().enumerate() {
                            let enabled = &mut self.voxel_no_slip_walls.0[d][side];
                            let solid = !self.voxel_periodic_axes[d] && self.voxel_open.0[d][side].is_none();
                            ui.add_enabled(*enabled || solid, egui::Checkbox::new(enabled, name));
                        }
                    });
                }
            });
            settings::quantity(ui, "Surface tension", &mut self.voxel_surface_tension, "N/m", 0.001, 0.0..=10.0);
            if self.scene.contents.liquid_pair.is_none() && ui.button("Water/Air tension preset").clicked() {
                self.voxel_surface_tension = 0.072;
            }
            if self.voxel_surface_tension > 0.0 || !self.voxel_wall_contact_angles.is_empty() {
                ui.collapsing("Wall contact angles", |ui| {
                    ui.small(format!("Measured through {}", names[0]));
                    for (d, names) in WALL_NAMES.into_iter().enumerate() {
                        for (side, name) in names.into_iter().enumerate() {
                            let angle = &mut self.voxel_wall_contact_angles.0[d][side];
                            let mut enabled = angle.is_some();
                            let can_toggle = enabled || (self.voxel_surface_tension > 0.0
                                && !self.voxel_periodic_axes[d]);
                            let checkbox = egui::Checkbox::new(&mut enabled, format!("{name} wetting"));
                            if ui.add_enabled(can_toggle, checkbox).changed() {
                                *angle = enabled.then_some(90.0);
                            }
                            if let Some(degrees) = angle {
                                settings::quantity(ui, name, degrees, "°", 1.0, 0.1..=179.9);
                            }
                        }
                    }
                });
            }
            edit_heat_transfer(ui, &mut self.voxel_thermal, self.voxel_periodic_axes, names);
            if let Some(editor) = &self.scene.contents.editor {
                self.voxel_solid.show(ui, editor.document().geometry(), self.voxel_periodic_axes);
            }
            settings::quantity(ui,"Maximum step",&mut self.requested_dt,"s",0.0001,0.000001..=1.0);
            ui.horizontal_wrapped(|ui|{ui.label("Intervals");ui.add(egui::DragValue::new(&mut self.steps).range(1..=10000));});
            ui.small("Accepted intervals can be shorter than this maximum.");
            ui.label("Gravity · m/s²");
            for d in 0..3 { settings::quantity(ui,["X","Y","Z"][d],&mut self.materials.config.gravity[d],"m/s²",0.1,-100.0..=100.0); }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Earth").clicked() {self.materials.config.gravity=[0.0,-9.80665,0.0];}
                if ui.button("Zero gravity").clicked() {self.materials.config.gravity=[0.0;3];}
            });
            if self.cylinder && ui.button("Disable emitter for contents").clicked() {self.cylinder=false;}
            estimate_error=self.show_voxel_estimate(ui).err();
            ui.collapsing("Recording and preview",|ui| {
                ui.label("Local recording directory");
                ui.add(egui::TextEdit::singleline(&mut self.recording_directory).char_limit(4096).desired_width(ui.available_width()));
                ui.add(egui::DragValue::new(&mut self.recording_database_mib).range(1..=16384).suffix(" MiB database cap"));
                ui.add(egui::DragValue::new(&mut self.recording_record_mib).range(1..=rheon::recording::RecordingLimits::MAX_RECORD_BYTES / MIB).suffix(" MiB per publication"));
                ui.add(egui::DragValue::new(&mut self.history_budget_mib).range(16..=96).suffix(" MiB preview budget"));
                let preview = match self.preview_resolution { PreviewResolution::Adaptive => "Adaptive within timeline budget".into(), PreviewResolution::CellsPerMetre(n) => format!("{n} cells/m"), PreviewResolution::Edge(n) => format!("{n} cells across") };
                ui.small(format!("Preview: {preview}"));
                if ui.button("Use adaptive preview").clicked() {self.preview_resolution=PreviewResolution::Adaptive;}
                ui.small("Recording keeps full fields at the initial state and every accepted interval. Retained results count toward memory admission.");
            });
        });
        if let Some(error) = self.contents_run_readiness().err().or(estimate_error) {
            ui.colored_label(egui::Color32::YELLOW, error);
        }
    }
    fn voxel_request(&self, revision: VoxelRunSetRevision) -> Result<Request, String> {
        revision.validate().map_err(|e| e.to_string())?;
        let spec = &revision.members[0].spec;
        let initial = spec.initial_editor().map_err(|e| e.to_string())?;
        let grid = initial.document().geometry();
        let policy = spec.execution();
        Ok(Request {
            force_fields: Vec::new(),
            collision_mesh: None,
            size: grid.counts()[0] as u64,
            steps: policy.requested_steps,
            tight: false,
            threads: 1,
            methods: vec![rheon::PressureImplementation::JacobiPcgV1],
            emitter: None,
            observe: false,
            history_budget_mib: self.history_budget_mib,
            preview_resolution: self.preview_resolution,
            domain_side: grid.spacing()[0] * grid.counts()[0] as f64,
            requested_dt: policy.requested_dt_s,
            material: None,
            material_color: [45, 125, 215],
            recording_limits: policy.recording.limits(),
            recording_directory: self.recording_directory.clone(),
            saved_set: None,
            configured_set: None,
            prior_run_ids: revision
                .members
                .iter()
                .filter_map(|m| m.attempt.as_ref().map(|a| a.expected_run_id))
                .collect(),
            voxel: Some(voxel_material_execution::VoxelRequest::new(revision)),
            manifest_receipt: None,
            #[cfg(test)]
            progress_gate: None,
            #[cfg(test)]
            failure_gate: None,
        })
    }
    /// One read-only structural admission shared by displayed readiness and freeze.
    pub(super) fn contents_run_readiness(&self) -> Result<(), String> {
        if self.closing
            || self.worker.is_some()
            || self.pending_voxel.is_some()
            || self.scene.context != scene_ui::SceneContext::Draft
            || !self.scene.contents_selected()
            || self.scene.editing()
            || self.scene.contents.busy()
        {
            return Err("Select idle Draft Initial contents and finish or cancel editing before freezing a voxel run".into());
        }
        if self.setup_workflow != crate::SetupWorkflow::Preview {
            return Err("Switch to Preview setup; voxel contents do not use the configured Session/provider workflow".into());
        }
        if self.cylinder || self.collision.mesh.is_some() || !self.scene.draft().objects.is_empty()
        {
            return Err("Disable the cylinder emitter and clear particle collision meshes or authored forces before running the voxel scene. Import the mesh under Immersed solid".into());
        }
        let editor = self
            .scene
            .contents
            .editor
            .as_ref()
            .ok_or("No initial contents document")?;
        crate::voxel_material_authoring::native_authoring_geometry(editor.document().geometry())?;
        if editor.active() {
            return Err(
                "Finish or cancel the active contents stroke before freezing a voxel run".into(),
            );
        }
        self.voxel_wall_contact_angles
            .validate(self.voxel_periodic_axes, self.voxel_surface_tension)
            .map_err(|e| e.to_string())?;
        self.voxel_no_slip_walls
            .validate(self.voxel_periodic_axes, self.voxel_open)
            .map_err(|e| e.to_string())?;
        if let Some(setup) = self.scene.contents.liquid_pair {
            setup
                .validate(self.voxel_surface_tension)
                .map_err(|e| e.to_string())?;
        }
        if let Some(thermal) = self.voxel_thermal {
            thermal.validate(self.voxel_periodic_axes)?;
        }
        self.voxel_open
            .validate(self.voxel_periodic_axes)
            .and_then(|()| {
                self.voxel_open.validate_wall_settings(
                    self.voxel_wall_contact_angles,
                    self.voxel_thermal.map(ThermalSetup::config),
                )
            })
            .map_err(|e| e.to_string())?;
        let solid = self
            .voxel_solid
            .solid(editor.document().geometry(), self.voxel_periodic_axes)?;
        let mask = self.voxel_solid.mask.as_ref();
        if mask.is_some_and(|m| m.geometry() != editor.document().geometry() || solid.is_some()) {
            return Err(
                "Set a single solid. Voxelize the mesh again when the simulation grid changes."
                    .into(),
            );
        }
        let has_body = solid.is_some() || mask.is_some();
        let motion = self.voxel_solid.motion;
        if self.voxel_geometric_interface {
            motion.validate_in_frame(has_body, self.voxel_periodic_axes)
        } else {
            motion.validate(
                has_body,
                self.voxel_periodic_axes,
                !self.voxel_open.is_empty(),
            )
        }
        .map_err(|e| e.to_string())?;
        editor.document().validate().map_err(|e| e.to_string())?;
        self.voxel_estimate(editor.document().geometry())?
            .recording
            .check_limits(self.steps, self.selected_recording_limits()?)
    }
    /// No publication or numerical construction; a failed freeze preserves all owners.
    pub(super) fn capture_contents_request(&self) -> Result<Request, String> {
        self.contents_run_readiness()?;
        let editor = self
            .scene
            .contents
            .editor
            .as_ref()
            .ok_or("No initial contents document")?;
        let limits = self.selected_recording_limits()?;
        let spec = FrozenInput::capture_with_physics(
            editor,
            ExecutionPolicy {
                requested_dt_s: self.requested_dt,
                requested_steps: self.steps,
                gravity_m_s2: self.materials.config.gravity,
                pressure: PressurePolicy {
                    relative_residual: 1e-11,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 2000,
                },
                numerical_memory_limit_bytes: self
                    .voxel_estimate(editor.document().geometry())?
                    .numerical_limit,
                recording: run_sets::ArchiveBudget {
                    max_database_bytes: limits.max_database_bytes,
                    max_record_bytes: limits.max_record_bytes,
                    max_records: limits.max_records,
                },
                executor: voxel_material_execution::executor(),
            },
            CapturePhysics {
                periodic_axes: self.voxel_periodic_axes,
                surface_tension_n_m: self.voxel_surface_tension,
                wall_contact_angles: self.voxel_wall_contact_angles,
                no_slip_walls: self.voxel_no_slip_walls,
                momentum_transport: self.voxel_momentum_transport,
                geometric_interface: self.voxel_geometric_interface,
                thermal: self.voxel_thermal,
                solid_box: self
                    .voxel_solid
                    .solid(editor.document().geometry(), self.voxel_periodic_axes)?,
                solid_mask: self.voxel_solid.mask.clone(),
                cut: self.voxel_solid.cut.clone(),
                open_boundaries: self.voxel_open,
                solid_motion: self.voxel_solid.motion,
                liquid_pair: self.scene.contents.liquid_pair,
                pressure_backend: self.voxel_pressure_backend,
            },
        )
        .map_err(|e| format!("Cannot freeze initial contents: {e}"))?;
        let revision = VoxelRunSetRevision {
            schema_version: 3,
            kind: VoxelSetKind::VoxelMaterialSet,
            set_id: format!(
                "contents-{}-revision-{}",
                editor.document().id().0,
                editor.document().revision()
            ),
            parent_sha256: None,
            baseline_member: "voxel".into(),
            members: vec![VoxelRunSetMember {
                member_id: "voxel".into(),
                spec,
                attempt: None,
            }],
        };
        self.voxel_request(revision)
    }
    pub(super) fn start_contents(&mut self) -> Result<(), String> {
        let request = self.capture_contents_request()?;
        self.launch_request(request)
    }
    /// Original recipe alone supplies constructor zero, regardless of whether
    /// an old accepted archive remains available. Never consume its final fields.
    pub(super) fn rerun_voxel(&mut self, original: VoxelRunSetRevision) -> Result<(), String> {
        let request = self.voxel_request(original)?;
        self.launch_request(request)
    }

    pub(super) fn rerun_voxel_on(
        &mut self,
        original: VoxelRunSetRevision,
        backend: PressureBackend,
    ) -> Result<(), String> {
        let mut request = self.voxel_request(original)?;
        let voxel = request.voxel.as_mut().ok_or("Voxel request required")?;
        voxel.switch_pressure(backend).map_err(|e| e.to_string())?;
        self.launch_request(request)
    }
}
#[cfg(test)]
#[path = "voxel_material_setup_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "voxel_material_native_tests.rs"]
mod native_tests;
