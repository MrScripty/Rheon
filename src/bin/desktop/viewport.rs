//! Transparent pressure volumes and Blender-style navigation using egui's native
//! mesh renderer. Camera changes never modify simulation or timeline state.
use super::history::PreviewFrame;
use eframe::egui::{self, Color32, Rect, Stroke};
use rheon::{RotatingCylinderEmitter, WorkerVoxel};
use std::sync::Arc;

// Appearance payload policy, independent of physical sampling/history budget.
// At most 262144 surface faces: two face buffers plus two projected meshes
// (including the previous cached mesh) retain at most ~78 MiB of array payload.
// egui/GPU/allocator/other views are outside this bound.
const MAX_SURFACE_FACES: usize = 262_144;
const MAX_RENDER_VOXELS: usize = 512 * 512 * 512;
pub fn resource_estimate(edge: usize) -> String {
    let voxels = edge as u128 * edge as u128 * edge as u128;
    let bytes_per_face = 2 * std::mem::size_of::<Face>()
        + 8 * std::mem::size_of::<egui::epaint::Vertex>()
        + 12 * std::mem::size_of::<u32>();
    format!(
        "Appearance scan: {voxels} voxel visits; worst surface payload {:.1} MiB. Renderer refuses above {MAX_RENDER_VOXELS} visits or {MAX_SURFACE_FACES} exposed faces; preview is never silently reduced.",
        voxels as f64 * 6.0 * bytes_per_face as f64 / 1048576.0
    )
}
type V3 = [f32; 3];
fn add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|d| a[d] + b[d])
}
fn mul(a: V3, s: f32) -> V3 {
    a.map(|v| v * s)
}
fn dot(a: V3, b: V3) -> f32 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
<<<<<<< Updated upstream
pub use super::camera::OrbitCamera;
#[derive(Clone, Debug)]
=======
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(a: V3) -> V3 {
    mul(a, 1.0 / dot(a, a).sqrt().max(1e-8))
}
#[derive(Clone, Debug, PartialEq)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: V3,
    pub orthographic: bool,
}
impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: 0.72,
            pitch: 0.42,
            distance: 2.35,
            target: [0.5; 3],
            orthographic: false,
        }
    }
}
impl OrbitCamera {
    fn basis(&self) -> (V3, V3, V3, V3) {
        let eye = add(
            self.target,
            mul(
                [
                    self.yaw.sin() * self.pitch.cos(),
                    self.pitch.sin(),
                    self.yaw.cos() * self.pitch.cos(),
                ],
                self.distance,
            ),
        );
        let forward = normalize(sub(self.target, eye));
        let right = normalize(cross(forward, [0.0, 1.0, 0.0]));
        let up = cross(right, forward);
        (eye, forward, right, up)
    }
    pub fn orbit(&mut self, delta: Vec2) {
        self.yaw -= delta.x * 0.006;
        self.pitch = (self.pitch + delta.y * 0.006).clamp(-1.52, 1.52);
    }
    pub fn pan(&mut self, delta: Vec2, height: f32) {
        let (_, _, right, up) = self.basis();
        let scale = self.distance / height.max(1.0);
        self.target = add(
            self.target,
            add(mul(right, -delta.x * scale), mul(up, delta.y * scale)),
        )
        .map(|v| v.clamp(-3.0, 4.0));
    }
    pub fn zoom(&mut self, log_delta: f32) {
        self.distance = (self.distance * (-log_delta.clamp(-2.0, 2.0)).exp()).clamp(0.35, 12.0);
    }
    pub(super) fn project(&self, p: V3, rect: Rect) -> Option<(Pos2, f32)> {
        self.project_prepared(p, rect, self.basis())
    }
    fn project_prepared(&self, p: V3, rect: Rect, basis: (V3, V3, V3, V3)) -> Option<(Pos2, f32)> {
        let (eye, forward, right, up) = basis;
        let relative = sub(p, eye);
        let depth = dot(relative, forward);
        if depth <= 0.015 {
            return None;
        }
        let scale = rect.height() * 0.88
            / if self.orthographic {
                self.distance
            } else {
                depth
            };
        Some((
            rect.center() + egui::vec2(dot(relative, right) * scale, -dot(relative, up) * scale),
            depth,
        ))
    }
}
#[derive(Clone)]
struct VolumeVoxel {
    center: V3,
    color: Color32,
}
struct PressureVolume {
    voxels: Vec<VolumeVoxel>,
    edge: usize,
    range: Option<[f64; 2]>,
}
#[derive(Clone)]
>>>>>>> Stashed changes
struct Face {
    points: [V3; 4],
    color: Color32,
}
struct CachedScene {
    camera: OrbitCamera,
    rect: Rect,
    emitter: Option<RotatingCylinderEmitter>,
    time: f64,
    mesh: Arc<egui::Mesh>,
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ViewMode {
    #[default]
    Appearance,
    Particles,
    Obstacle,
    Transport,
}
pub struct Viewport {
    pub collision_mesh: Option<Arc<rheon::CollisionMesh>>,
    pub camera: OrbitCamera,
    engineering: Option<super::engineering::EngineeringView>,
    mode: ViewMode,
    particles: super::particle_view::ParticleView,
    transport: Option<Result<super::transport_view::TransportView, String>>,
    engineering_camera: OrbitCamera,
    pub touchpad_mode: bool,
    pub threshold: u8,
    pub domain_side: f64,
    pub opacity: f32,
    frame: Option<Arc<PreviewFrame>>,
<<<<<<< Updated upstream
    faces: Vec<Face>,
    surface_error: Option<String>,
=======
    volume: PressureVolume,
>>>>>>> Stashed changes
    cached_threshold: u8,
    cached_opacity: f32,
    scene: Option<CachedScene>,
}
impl Default for Viewport {
    fn default() -> Self {
        Self {
            camera: OrbitCamera::default(),
            engineering: None,
            mode: ViewMode::Appearance,
            particles: Default::default(),
            transport: None,
            engineering_camera: OrbitCamera {
                distance: 1.8,
                ..Default::default()
            },
            touchpad_mode: false,
            threshold: 7,
            domain_side: 1.0,
            collision_mesh: None,
            frame: None,
<<<<<<< Updated upstream
            faces: Vec::new(),
            surface_error: None,
=======
            volume: PressureVolume {
                voxels: Vec::new(),
                edge: 1,
                range: None,
            },
            opacity: 0.75,
>>>>>>> Stashed changes
            cached_threshold: 0,
            cached_opacity: 0.0,
            scene: None,
        }
    }
}
impl Viewport {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: Option<Arc<PreviewFrame>>,
        emitter: Option<RotatingCylinderEmitter>,
        workers: &[WorkerVoxel],
        grid_edge: usize,
        inspector: Option<&super::inspector::Inspector>,
    ) {
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (ViewMode::Appearance, "Appearance"),
                (ViewMode::Particles, "Particles"),
                (ViewMode::Obstacle, "Obstacle lab"),
                (ViewMode::Transport, "Transport session"),
            ] {
                ui.selectable_value(&mut self.mode, mode, label);
            }
            if self.mode != ViewMode::Appearance {
                ui.checkbox(&mut self.engineering_camera.orthographic, "Orthographic");
                if ui.button("Frame view").clicked() {
                    self.engineering_camera = OrbitCamera {
                        distance: 1.8,
                        ..Default::default()
                    };
                }
            }
        });
        match self.mode {
            ViewMode::Obstacle => self
                .engineering
                .get_or_insert_with(Default::default)
                .controls(ui),
            ViewMode::Particles => self.particles.controls(ui, inspector),
            ViewMode::Transport => match self
                .transport
                .get_or_insert_with(super::transport_view::TransportView::new)
            {
                Ok(view) => view.controls(ui),
                Err(error) => {
                    ui.colored_label(Color32::LIGHT_RED, error);
                }
            },
            ViewMode::Appearance => {}
        }
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1.0, 1.0)),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(14, 20, 29));
        if self.mode != ViewMode::Appearance {
            std::mem::swap(&mut self.camera, &mut self.engineering_camera);
            self.input(ui, &response, rect, 1.8);
            match self.mode {
                ViewMode::Obstacle => {
                    if let Some(lab) = &mut self.engineering {
                        lab.paint(ui, rect, &response, &self.camera);
                    }
                }
                ViewMode::Particles => self.particles.paint(
                    ui,
                    rect,
                    &response,
                    &self.camera,
                    self.domain_side,
                    inspector,
                ),
                ViewMode::Transport => {
                    if let Some(Ok(view)) = &mut self.transport {
                        view.view.paint(ui, rect, &response, &self.camera);
                    }
                }
                ViewMode::Appearance => {}
            }
            std::mem::swap(&mut self.camera, &mut self.engineering_camera);
            return;
        }
        self.input(ui, &response, rect, 2.35);
        let changed = match (&self.frame, &frame) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
<<<<<<< Updated upstream
        if changed || self.cached_threshold != self.threshold {
            match frame
                .as_ref()
                .map_or_else(|| Ok(Vec::new()), |f| surface_faces(f, self.threshold))
            {
                Ok(faces) => {
                    self.faces = faces;
                    self.surface_error = None;
                }
                Err(error) => {
                    self.faces.clear();
                    self.surface_error = Some(error);
                }
            }
=======
        if changed || self.cached_threshold != self.threshold || self.cached_opacity != self.opacity
        {
            self.volume = frame.as_ref().map_or_else(
                || PressureVolume {
                    voxels: Vec::new(),
                    edge: 1,
                    range: None,
                },
                |f| pressure_volume(f, self.threshold, self.opacity),
            );
>>>>>>> Stashed changes
            self.frame = frame.clone();
            self.cached_threshold = self.threshold;
            self.cached_opacity = self.opacity;
            self.scene = None;
        }
        if let Some(error) = &self.surface_error {
            painter.text(
                rect.left_top() + egui::vec2(12.0, 12.0),
                egui::Align2::LEFT_TOP,
                error,
                egui::FontId::proportional(13.0),
                Color32::LIGHT_RED,
            );
        }
        for i in 0..=10 {
            let p = i as f32 / 10.0;
            self.line(
                &painter,
                rect,
                [p, 0.0, 0.0],
                [p, 0.0, 1.0],
                Stroke::new(1.0, Color32::from_rgb(39, 50, 64)),
            );
            self.line(
                &painter,
                rect,
                [0.0, 0.0, p],
                [1.0, 0.0, p],
                Stroke::new(1.0, Color32::from_rgb(39, 50, 64)),
            );
        }
        let time = frame.as_ref().map_or(0.0, |f| f.time);
        if self.scene.as_ref().is_none_or(|c| {
            c.camera != self.camera || c.rect != rect || c.emitter != emitter || c.time != time
        }) {
<<<<<<< Updated upstream
            let emitter_faces = emitter.map_or_else(Vec::new, |e| cylinder_faces(e, time));
            let count = self.faces.len() + emitter_faces.len();
            let mut faces = Vec::new();
            let mut mesh = egui::Mesh::default();
            let reserved = faces
                .try_reserve_exact(count)
                .and_then(|()| mesh.vertices.try_reserve_exact(count * 4))
                .and_then(|()| mesh.indices.try_reserve_exact(count * 6));
            if let Err(error) = reserved {
                self.scene = None;
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("Cannot allocate appearance mesh: {error}"),
                    egui::FontId::proportional(13.0),
                    Color32::LIGHT_RED,
                );
                return;
            }
            faces.extend_from_slice(&self.faces);
            faces.extend(emitter_faces);
            let basis = self.camera.basis();
            let forward = basis.1;
            faces.sort_unstable_by(|a, b| {
                let center = |f: &Face| mul(f.points.into_iter().fold([0.0; 3], add), 0.25);
                dot(center(b), forward).total_cmp(&dot(center(a), forward))
            });
            for face in faces {
=======
            let basis = self.camera.basis();
            // Camera-facing splats include every occupied sample, including
            // enclosed voxels. Back-to-front blending exposes inner pressure.
            let radius = 0.48 / self.volume.edge as f32;
            let right = mul(basis.2, radius);
            let up = mul(basis.3, radius);
            let emitter_faces = emitter.map_or_else(Vec::new, |e| cylinder_faces(e, time));
            // Sort small depth/index pairs instead of allocating four corners
            // per volume sample. Expand only while building the cached mesh.
            let mut order: Vec<_> = self
                .volume
                .voxels
                .iter()
                .enumerate()
                .map(|(i, v)| (dot(v.center, basis.1), i))
                .collect();
            order.extend(emitter_faces.iter().enumerate().map(|(i, face)| {
                let center = mul(face.points.into_iter().fold([0.0; 3], add), 0.25);
                (dot(center, basis.1), self.volume.voxels.len() + i)
            }));
            order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            let mut mesh = egui::Mesh::default();
            for (_, index) in order {
                let face = if let Some(v) = self.volume.voxels.get(index) {
                    Face {
                        points: [
                            sub(sub(v.center, right), up),
                            add(sub(v.center, up), right),
                            add(add(v.center, right), up),
                            add(sub(v.center, right), up),
                        ],
                        color: v.color,
                    }
                } else {
                    emitter_faces[index - self.volume.voxels.len()].clone()
                };
>>>>>>> Stashed changes
                let projected = face
                    .points
                    .map(|p| self.camera.project_prepared(p, rect, basis));
                if let [Some((a, _)), Some((b, _)), Some((c, _)), Some((d, _))] = projected {
                    let first = mesh.vertices.len() as u32;
                    for pos in [a, b, c, d] {
                        mesh.colored_vertex(pos, face.color);
                    }
                    mesh.indices.extend_from_slice(&[
                        first,
                        first + 1,
                        first + 2,
                        first,
                        first + 2,
                        first + 3,
                    ]);
                }
            }
            self.scene = Some(CachedScene {
                camera: self.camera.clone(),
                rect,
                emitter,
                time,
                mesh: Arc::new(mesh),
            });
        }
        if let Some(scene) = &self.scene {
            painter.add(egui::Shape::mesh(Arc::clone(&scene.mesh)));
        }
        if let Some(e) = emitter
            && let (Ok(center), Ok(axis)) = (e.center_at(time), e.axis_at(time))
        {
            let center = center.map(|v| v as f32);
            for (direction, color, label) in [
                (
                    if emitter_strengths(e)[0] > 0.0 {
                        axis
                    } else {
                        [0.0; 3]
                    },
                    Color32::from_rgb(80, 220, 230),
                    "Jet +",
                ),
                (
                    e.motion_velocity,
                    Color32::from_rgb(245, 170, 80),
                    "Emitter motion",
                ),
            ] {
                let n = direction[0].hypot(direction[1]).hypot(direction[2]);
                if n > 0.0 && n.is_finite() {
                    let end = add(center, direction.map(|v| (0.18 * v / n) as f32));
                    if let (Some((a, _)), Some((b, _))) = (
                        self.camera.project(center, rect),
                        self.camera.project(end, rect),
                    ) {
                        painter.arrow(a, b - a, Stroke::new(2.0, color));
                        painter.text(
                            b,
                            egui::Align2::LEFT_BOTTOM,
                            label,
                            egui::FontId::proportional(11.0),
                            color,
                        );
                    }
                }
            }
        }
        if let Some(mesh) = &self.collision_mesh {
            const DISPLAY_TRIANGLES: usize = 12_000;
            let stride = mesh.triangles().len().div_ceil(DISPLAY_TRIANGLES).max(1);
            for triangle in mesh.triangles().iter().step_by(stride) {
                for edge in 0..3 {
                    let a = mesh.vertices()[triangle[edge]].map(|v| (v / self.domain_side) as f32);
                    let b = mesh.vertices()[triangle[(edge + 1) % 3]]
                        .map(|v| (v / self.domain_side) as f32);
                    self.line(
                        &painter,
                        rect,
                        a,
                        b,
                        Stroke::new(1.0, Color32::from_rgb(245, 180, 65)),
                    );
                }
            }
            painter.text(
                rect.left_top() + egui::vec2(14.0, 38.0),
                egui::Align2::LEFT_TOP,
                format!(
                    "Amber: collision wireframe (x-ray), {:?}; showing 1 / {} triangles",
                    mesh.policy(),
                    stride
                ),
                egui::FontId::proportional(12.0),
                Color32::from_rgb(245, 180, 65),
            );
        }
        self.wire_box(
            &painter,
            rect,
            [0.0; 3],
            [1.0; 3],
            Stroke::new(1.2, Color32::from_rgb(83, 106, 130)),
        );
        for (end, color, label) in [
            ([1.15, 0.0, 0.0], Color32::from_rgb(239, 93, 99), "X"),
            ([0.0, 1.15, 0.0], Color32::from_rgb(105, 208, 131), "Y"),
            ([0.0, 0.0, 1.15], Color32::from_rgb(97, 159, 249), "Z"),
        ] {
            self.line(&painter, rect, [0.0; 3], end, Stroke::new(2.0, color));
            if let Some((p, _)) = self.camera.project(end, rect) {
                painter.text(
                    p,
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(13.0),
                    color,
                );
            }
        }
        if let Some(worker) = workers.iter().find(|w| w.active) {
            painter.text(
                rect.right_top() + egui::vec2(-14.0, 12.0),
                egui::Align2::RIGHT_TOP,
                format!(
                    "{} workers calculating · {:?}",
                    workers.iter().filter(|w| w.active).count(),
                    worker.stage
                ),
                egui::FontId::monospace(12.0),
                Color32::from_rgb(255, 157, 65),
            );
        }
        for worker in workers {
            let h = 1.0 / grid_edge.max(1) as f32;
            let lower = worker.coordinate.map(|v| v as f32 * h);
            let upper = lower.map(|v| v + h);
            let color = if worker.active {
                Color32::from_rgb(255, 146, 35)
            } else {
                Color32::from_rgba_unmultiplied(208, 116, 34, 80)
            };
            self.wire_box(
                &painter,
                rect,
                lower,
                upper,
                Stroke::new(if worker.active { 2.3 } else { 1.0 }, color),
            );
            if let Some((pos, _)) = self.camera.project(upper, rect) {
                painter.text(
                    pos + egui::vec2(3.0, -3.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}", worker.worker + 1),
                    egui::FontId::monospace(11.0),
                    color,
                );
            }
        }
        painter.text(
            rect.left_top() + egui::vec2(14.0, 12.0),
            egui::Align2::LEFT_TOP,
            format!(
                "3D / ORBIT VIEW · domain {:.3} m · volume sample {:.3} mm",
                self.domain_side,
                self.domain_side * 1000.0
                    / frame.as_ref().map_or(grid_edge, |_| self.volume.edge) as f64
            ),
            egui::FontId::monospace(12.0),
            Color32::from_rgb(115, 144, 171),
        );
        self.pressure_legend(&painter, rect);
        painter.text(rect.left_bottom()+egui::vec2(14.0,-12.0),egui::Align2::LEFT_BOTTOM,
            "Drag orbit · Shift+drag pan · Ctrl+drag zoom · wheel/pinch zoom · 1/3/7 views · Home frame",egui::FontId::proportional(11.0),Color32::from_rgb(142,158,176));
    }
    fn pressure_legend(&self, painter: &egui::Painter, viewport: Rect) {
        let width = 300.0_f32.min(viewport.width() - 24.0);
        let rect = Rect::from_min_size(
            viewport.left_bottom() + egui::vec2(12.0, -130.0),
            egui::vec2(width, 94.0),
        );
        painter.rect_filled(rect, 5.0, Color32::from_rgba_unmultiplied(14, 20, 29, 235));
        let text_color = Color32::from_rgb(220, 230, 240);
        painter.text(
            rect.left_top() + egui::vec2(10.0, 8.0),
            egui::Align2::LEFT_TOP,
            "Pressure (Pa) · auto range",
            egui::FontId::proportional(13.0),
            text_color,
        );
        let Some([lo, hi]) = self.volume.range else {
            painter.text(
                rect.left_top() + egui::vec2(10.0, 37.0),
                egui::Align2::LEFT_TOP,
                "No visible voxels",
                egui::FontId::proportional(12.0),
                text_color,
            );
            return;
        };
        let bar = Rect::from_min_size(
            rect.left_top() + egui::vec2(10.0, 30.0),
            egui::vec2(width - 20.0, 13.0),
        );
        let mut mesh = egui::Mesh::default();
        for i in 0..=64 {
            let t = i as f32 / 64.0;
            let [r, g, b] = pressure_color(if lo == hi { 0.5 } else { t });
            let x = egui::lerp(bar.x_range(), t);
            mesh.colored_vertex(egui::pos2(x, bar.top()), Color32::from_rgb(r, g, b));
            mesh.colored_vertex(egui::pos2(x, bar.bottom()), Color32::from_rgb(r, g, b));
            if i < 64 {
                let first = (i * 2) as u32;
                mesh.indices.extend_from_slice(&[
                    first,
                    first + 1,
                    first + 2,
                    first + 1,
                    first + 3,
                    first + 2,
                ]);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        for (t, align) in [
            (0.0, egui::Align2::LEFT_TOP),
            (0.5, egui::Align2::CENTER_TOP),
            (1.0, egui::Align2::RIGHT_TOP),
        ] {
            painter.text(
                egui::pos2(egui::lerp(bar.x_range(), t), bar.bottom() + 5.0),
                align,
                format!("{:.3e}", lo + (hi - lo) * t as f64),
                egui::FontId::monospace(11.0),
                text_color,
            );
        }
        painter.text(
            rect.left_top() + egui::vec2(10.0, 72.0),
            egui::Align2::LEFT_TOP,
            if lo == hi {
                "Uniform pressure"
            } else {
                "Low → high · normalized for displayed voxels"
            },
            egui::FontId::proportional(11.0),
            text_color,
        );
    }
    fn input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect, frame_distance: f32) {
        if !(response.hovered() || response.dragged()) {
            return;
        }
        ui.input(|input| {
            let middle = input.pointer.button_down(egui::PointerButton::Middle);
            let primary = input.pointer.button_down(egui::PointerButton::Primary);
            if (middle || primary) && response.dragged() {
                let delta = input.pointer.delta();
                if input.modifiers.ctrl {
                    self.camera.zoom(-delta.y * 0.01);
                } else if input.modifiers.shift {
                    self.camera.pan(delta, rect.height());
                } else {
                    self.camera.orbit(delta);
                }
            }
            for event in &input.events {
                match event {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                    } => {
                        if modifiers.ctrl {
                            self.camera.zoom(delta.y * 0.012);
                        } else if *unit == egui::MouseWheelUnit::Point || self.touchpad_mode {
                            let delta = if *unit == egui::MouseWheelUnit::Line {
                                *delta * 18.0
                            } else {
                                *delta
                            };
                            if modifiers.shift {
                                self.camera.pan(delta, rect.height());
                            } else {
                                self.camera.orbit(delta);
                            }
                        } else {
                            self.camera.zoom(delta.y * 0.12);
                        }
                    }
                    egui::Event::Zoom(factor) if *factor > 0.0 => self.camera.zoom(factor.ln()),
                    egui::Event::Rotate(angle) => self.camera.yaw += *angle,
                    _ => {}
                }
            }
            if input.key_pressed(egui::Key::Home) || input.key_pressed(egui::Key::F) {
                self.camera = OrbitCamera {
                    distance: frame_distance,
                    ..Default::default()
                };
            }
            if input.key_pressed(egui::Key::Num1) {
                self.camera.yaw = 0.0;
                self.camera.pitch = 0.0;
            }
            if input.key_pressed(egui::Key::Num3) {
                self.camera.yaw = std::f32::consts::FRAC_PI_2;
                self.camera.pitch = 0.0;
            }
            if input.key_pressed(egui::Key::Num7) {
                self.camera.pitch = 1.52;
            }
            if input.key_pressed(egui::Key::Num5) {
                self.camera.orthographic = !self.camera.orthographic;
            }
        });
    }
    fn line(&self, painter: &egui::Painter, rect: Rect, a: V3, b: V3, stroke: Stroke) {
        if let (Some((a, _)), Some((b, _))) =
            (self.camera.project(a, rect), self.camera.project(b, rect))
        {
            painter.line_segment([a, b], stroke);
        }
    }
    fn wire_box(&self, painter: &egui::Painter, rect: Rect, lo: V3, hi: V3, stroke: Stroke) {
        let vertices: [V3; 8] = std::array::from_fn(|i| {
            std::array::from_fn(|d| if i & (1 << d) == 0 { lo[d] } else { hi[d] })
        });
        for i in 0..8 {
            for d in 0..3 {
                let j = i ^ (1 << d);
                if i < j {
                    self.line(painter, rect, vertices[i], vertices[j], stroke);
                }
            }
        }
    }
}
<<<<<<< Updated upstream
fn surface_faces(frame: &PreviewFrame, threshold: u8) -> Result<Vec<Face>, String> {
    let count = frame
        .edge
        .checked_pow(3)
        .ok_or("Appearance voxel count overflow")?;
    if count > MAX_RENDER_VOXELS || count != frame.density.len() || frame.edge == 0 {
        return Err("Appearance unavailable: voxel scan exceeds renderer policy or frame shape is invalid; numerical fields and stored preview retain their resolution".into());
    }
    let n = frame.edge;
    let h = 1.0 / n as f32;
    let mut faces = Vec::new();
    let threshold = threshold.max(1);
    for z in 0..n {
        for y in 0..n {
            for x in 0..n {
                let p = [x, y, z];
                let row = x + n * (y + n * z);
                let density = frame.density[row];
                if density < threshold {
                    continue;
                }
                let lo = p.map(|v| v as f32 * h);
                let hi = lo.map(|v| v + h);
                for d in 0..3 {
                    for positive in [false, true] {
                        let mut q = p;
                        let boundary = if positive { p[d] + 1 == n } else { p[d] == 0 };
                        if !boundary {
                            if positive {
                                q[d] += 1;
                            } else {
                                q[d] -= 1;
                            }
                            if frame.density[q[0] + n * (q[1] + n * q[2])] >= threshold {
                                continue;
                            }
                        }
                        let a = (d + 1) % 3;
                        let b = (d + 2) % 3;
                        let points = std::array::from_fn(|corner| {
                            let mut v = lo;
                            v[d] = if positive { hi[d] } else { lo[d] };
                            if corner == 1 || corner == 2 {
                                v[a] = hi[a];
                            }
                            if corner >= 2 {
                                v[b] = hi[b];
                            }
                            v
                        });
                        let shade = match (d, positive) {
                            (1, true) => 1.0,
                            (2, true) => 0.83,
                            (0, true) => 0.73,
                            _ => 0.55,
                        };
                        let t = density as f32 / 255.0;
                        let color = if let Some(base) = frame.material_color {
                            let brightness = (0.55 + 0.45 * t) * shade;
                            Color32::from_rgb(
                                (base[0] as f32 * brightness) as u8,
                                (base[1] as f32 * brightness) as u8,
                                (base[2] as f32 * brightness) as u8,
                            )
                        } else {
                            Color32::from_rgb(
                                ((24.0 + 85.0 * t) * shade) as u8,
                                ((136.0 + 90.0 * t) * shade) as u8,
                                ((210.0 + 44.0 * t) * shade) as u8,
                            )
                        };
                        if faces.len() >= MAX_SURFACE_FACES {
                            return Err(format!(
                                "Appearance unavailable: more than {MAX_SURFACE_FACES} exposed faces; lower preview density or raise the visibility threshold. Numerical resolution is unchanged"
                            ));
                        }
                        if faces.len() == faces.capacity() {
                            let additional = (MAX_SURFACE_FACES - faces.len()).min(1024);
                            faces
                                .try_reserve_exact(additional)
                                .map_err(|e| format!("Cannot allocate appearance faces: {e}"))?;
                        }
                        faces.push(Face { points, color });
                    }
                }
            }
        }
    }
    Ok(faces)
=======
// Render every stored voxel at its native position. The preview history owns
// the resolution budget; the viewport never pools it into a coarser grid.
fn pressure_volume(frame: &PreviewFrame, threshold: u8, opacity: f32) -> PressureVolume {
    let edge = frame.edge;
    let samples = || {
        frame
            .density
            .iter()
            .copied()
            .zip(frame.pressure.values.iter().copied())
    };
    let mut encoded_range: Option<[u8; 2]> = None;
    let mut occupied = 0;
    for (density, pressure) in samples() {
        if density >= threshold.max(1) {
            occupied += 1;
            encoded_range = Some(encoded_range.map_or([pressure; 2], |[lo, hi]| {
                [lo.min(pressure), hi.max(pressure)]
            }));
        }
    }
    let range = encoded_range.map(|r| r.map(|v| frame.pressure.decode(v)));
    let mut voxels = Vec::with_capacity(occupied);
    if let Some([lo, hi]) = encoded_range {
        // Scale extinction by estimated occupied depth. Sparse jets stay
        // visible, while resolution changes cannot create an opaque shell.
        let depth = (occupied as f32).cbrt().max(1.0);
        let alpha = ((1.0 - (1.0 - opacity.clamp(0.01, 0.99)).powf(1.0 / depth)) * 255.0)
            .round()
            .max(1.0) as u8;
        for (i, (density, pressure)) in samples().enumerate() {
            if density < threshold.max(1) {
                continue;
            }
            let t = if lo == hi {
                0.5
            } else {
                (pressure - lo) as f32 / (hi - lo) as f32
            };
            let [r, g, b] = pressure_color(t);
            voxels.push(VolumeVoxel {
                center: [i % edge, (i / edge) % edge, i / (edge * edge)]
                    .map(|v| (v as f32 + 0.5) / edge as f32),
                color: Color32::from_rgba_unmultiplied(r, g, b, alpha),
            });
        }
    }
    PressureVolume {
        voxels,
        edge,
        range,
    }
}
// Shared by volume samples and the legend. No lighting changes the color scale.
fn pressure_color(t: f32) -> [u8; 3] {
    const STOPS: [[u8; 3]; 5] = [
        [55, 100, 245],
        [30, 205, 230],
        [65, 220, 125],
        [250, 220, 55],
        [245, 65, 45],
    ];
    let position = t.clamp(0.0, 1.0) * 4.0;
    let index = (position.floor() as usize).min(3);
    let fraction = position - index as f32;
    std::array::from_fn(|d| {
        (STOPS[index][d] as f32 * (1.0 - fraction) + STOPS[index + 1][d] as f32 * fraction).round()
            as u8
    })
>>>>>>> Stashed changes
}
fn emitter_strengths(emitter: RotatingCylinderEmitter) -> [f64; 2] {
    emitter
        .emitted_velocity
        .map_or(emitter.pressure_heads, |v| {
            [v[0].hypot(v[1]).hypot(v[2]); 2]
        })
}

fn cylinder_faces(emitter: RotatingCylinderEmitter, time: f64) -> Vec<Face> {
    let (Ok(basis), Ok(center)) = (emitter.basis_at(time), emitter.center_at(time)) else {
        return Vec::new();
    };
    let [axis, up, across] = basis.map(|a| a.map(|v| v as f32));
    let center = center.map(|v| v as f32);
    let ring = |end: f32, index: usize, radius: f32| {
        let angle = index as f32 / 24.0 * std::f32::consts::TAU;
        add(
            add(center, mul(axis, end * emitter.half_length as f32)),
            add(
                mul(up, angle.cos() * radius),
                mul(across, angle.sin() * radius),
            ),
        )
    };
    let mut result = Vec::new();
    for i in 0..24 {
        result.push(Face {
            points: [
                ring(-1.0, i, emitter.radius as f32),
                ring(-1.0, i + 1, emitter.radius as f32),
                ring(1.0, i + 1, emitter.radius as f32),
                ring(1.0, i, emitter.radius as f32),
            ],
            color: Color32::from_rgb(105, 119, 144),
        });
        let strengths = emitter_strengths(emitter);
        for (end, head) in [(1.0, strengths[0]), (-1.0, strengths[1])] {
            let c = add(center, mul(axis, end * emitter.half_length as f32));
            for level in 0..3 {
                let inner = level as f32 / 3.0 * emitter.radius as f32;
                let outer = (level + 1) as f32 / 3.0 * emitter.radius as f32;
                let strength = ((head / strengths[0].max(strengths[1]).max(1e-12)) as f32)
                    * (1.0 - level as f32 * 0.22);
                let color = Color32::from_rgb(
                    (105.0 + 120.0 * strength) as u8,
                    (65.0 + 55.0 * strength) as u8,
                    (147.0 + 42.0 * strength) as u8,
                );
                result.push(Face {
                    points: [
                        if level == 0 { c } else { ring(end, i, inner) },
                        ring(end, i, outer),
                        ring(end, i + 1, outer),
                        if level == 0 {
                            c
                        } else {
                            ring(end, i + 1, inner)
                        },
                    ],
                    color,
                });
            }
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
<<<<<<< Updated upstream
    use eframe::egui::Pos2;
    #[test]
    fn excessive_surface_is_refused_without_downsampling() {
        let n = 64;
        let frame = PreviewFrame {
            method: rheon::PressureImplementation::default(),
            step: 0,
            time: 0.0,
            seconds: 0.0,
            edge: n,
            nonzero_tracer_cells: 0,
            density: (0..n * n * n)
                .map(|i| {
                    if (i % n + i / n % n + i / n / n) % 2 == 0 {
                        255
                    } else {
                        0
                    }
                })
                .collect(),
            report: None,
            particle_report: None,
            material_color: None,
        };
        assert!(
            surface_faces(&frame, 1)
                .unwrap_err()
                .contains("exposed faces")
        );
        assert_eq!(frame.edge, 64);
        assert!(resource_estimate(10000).contains("1000000000000 voxel visits"));
=======
    fn filled_frame(edge: usize) -> PreviewFrame {
        PreviewFrame {
            method: rheon::PressureImplementation::default(),
            step: 1,
            time: 0.02,
            seconds: 0.1,
            edge,
            nonzero_tracer_cells: edge.pow(3),
            density: vec![255; edge.pow(3)],
            pressure: super::super::history::PressurePreview {
                values: vec![128; edge.pow(3)],
                range: [-20.0, 80.0],
            },
            report: None,
            particle_report: None,
            material_color: None,
        }
    }
    #[test]
    fn pressure_volume_includes_enclosed_voxels_and_normalizes_visible_pressure() {
        let mut frame = filled_frame(3);
        frame.pressure.values[0] = 0;
        frame.pressure.values[13] = 255; // Fully enclosed high-pressure voxel.
        let volume = pressure_volume(&frame, 1, 0.75);
        assert_eq!(volume.voxels.len(), 27);
        assert_eq!(volume.range, Some([-20.0, 80.0]));
        let center = volume.voxels.iter().find(|v| v.center == [0.5; 3]).unwrap();
        let [r, g, b] = pressure_color(1.0);
        assert_eq!(
            center.color,
            Color32::from_rgba_unmultiplied(r, g, b, center.color.a())
        );
        assert!(
            volume
                .voxels
                .iter()
                .all(|v| v.color.a() > 0 && v.color.a() < 255)
        );
        frame.density[0] = 0;
        frame.density[13] = 0;
        let volume = pressure_volume(&frame, 1, 0.75);
        assert_eq!(volume.voxels.len(), 25);
        assert_eq!(volume.range, Some([frame.pressure.decode(128); 2]));
        let [r, g, b] = pressure_color(0.5);
        assert!(
            volume
                .voxels
                .iter()
                .all(|v| v.color == Color32::from_rgba_unmultiplied(r, g, b, v.color.a()))
        );
        frame.density.fill(0);
        assert_eq!(pressure_volume(&frame, 1, 0.75).range, None);
    }
    #[test]
    fn volume_opacity_is_adjustable_and_native_resolution_is_preserved() {
        let frame = filled_frame(4);
        let transparent = pressure_volume(&frame, 1, 0.1);
        let opaque = pressure_volume(&frame, 1, 0.95);
        assert!(transparent.voxels[0].color.a() < opaque.voxels[0].color.a());
        let large = pressure_volume(&filled_frame(65), 1, 0.75);
        assert_eq!(large.edge, 65);
        assert_eq!(large.voxels.len(), 65_usize.pow(3));
    }
    #[test]
    fn adjacent_high_resolution_voxels_reach_the_painted_mesh_without_pooling() {
        let edge = 256_usize;
        let mut frame = filled_frame(edge);
        frame.density.fill(0);
        let first = 128 + edge * (128 + edge * 128);
        frame.density[first] = 255;
        frame.density[first + 1] = 255;
        frame.pressure.values[first] = 0;
        frame.pressure.values[first + 1] = 255;
        let frame = Arc::new(frame);
        let ctx = egui::Context::default();
        let mut viewport = Viewport::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                viewport.show(ui, Some(Arc::clone(&frame)), None, &[], edge, None);
            });
        });
        assert_eq!(viewport.volume.edge, edge);
        assert_eq!(viewport.volume.voxels.len(), 2);
        let dx = viewport.volume.voxels[1].center[0] - viewport.volume.voxels[0].center[0];
        assert_eq!(dx, 1.0 / edge as f32);
        assert_ne!(
            viewport.volume.voxels[0].color,
            viewport.volume.voxels[1].color
        );
        assert_eq!(viewport.scene.as_ref().unwrap().mesh.vertices.len(), 8);
    }
    #[test]
    fn pressure_legend_tracks_the_selected_frame_and_updates_opacity_through_egui() {
        let ctx = egui::Context::default();
        let mut viewport = Viewport::default();
        let mut low = filled_frame(3);
        low.pressure.range = [10.0; 2];
        let low = Arc::new(low);
        let mut high = filled_frame(3);
        high.pressure.range = [90.0; 2];
        let high = Arc::new(high);
        let mut render = |frame: Arc<PreviewFrame>, opacity: f32, expected: &str| {
            viewport.opacity = opacity;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        viewport.show(ui, Some(Arc::clone(&frame)), None, &[], 3, None)
                    });
                },
            );
            assert!(output.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(text) if text.galley.job.text == expected)
            ));
            viewport.volume.voxels[0].color.a()
        };
        let alpha = render(Arc::clone(&low), 0.75, "1.000e1");
        render(high, 0.75, "9.000e1");
        assert!(render(low, 0.1, "1.000e1") < alpha);
>>>>>>> Stashed changes
    }
    #[test]
    fn emitter_visual_strengths_follow_selected_mode_and_zero_disables_jets() {
        let mut e = RotatingCylinderEmitter::default();
        assert_eq!(emitter_strengths(e), e.pressure_heads);
        e.emitted_velocity = Some([3.0, 4.0, 0.0]);
        assert_eq!(emitter_strengths(e), [5.0; 2]);
        e.emitted_velocity = Some([0.0; 3]);
        assert_eq!(emitter_strengths(e), [0.0; 2]);
        e.emitted_velocity = None;
        e.pressure_heads = [0.0; 2];
        assert_eq!(emitter_strengths(e), [0.0; 2]);
    }
    #[test]
    fn perspective_projection_and_camera_motion_are_finite_and_independent_of_history() {
        let mut c = OrbitCamera::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        assert!((c.project([0.5; 3], rect).unwrap().0 - rect.center()).length() < 0.01);
        let before = c.project([0.9, 0.4, 0.2], rect).unwrap().0;
        c.orbit(egui::vec2(50.0, 30.0));
        assert_ne!(c.project([0.9, 0.4, 0.2], rect).unwrap().0, before);
        let distance = c.distance;
        c.pan(egui::vec2(20.0, 0.0), 600.0);
        assert_eq!(c.distance, distance);
        for _ in 0..100 {
            c.zoom(1.0);
        }
        assert_eq!(c.distance, 0.35);
    }
    #[test]
    fn lab_navigation_preserves_the_live_camera_and_uses_its_own_framing() {
        let ctx = egui::Context::default();
        let mut viewport = Viewport {
            mode: ViewMode::Obstacle,
            ..Default::default()
        };
        viewport.camera.yaw = 1.2;
        viewport.engineering_camera.distance = 4.0;
        let live = viewport.camera.clone();
        // egui establishes hit regions on the first frame before accepting hover.
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                events: vec![egui::Event::PointerMoved(egui::pos2(400.0, 400.0))],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| viewport.show(ui, None, None, &[], 32, None));
            },
        );
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                events: vec![
                    egui::Event::PointerMoved(egui::pos2(400.0, 400.0)),
                    egui::Event::Key {
                        key: egui::Key::Home,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Default::default(),
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| viewport.show(ui, None, None, &[], 32, None));
            },
        );
        assert_eq!(viewport.camera, live);
        assert_eq!(viewport.engineering_camera.distance, 1.8);
    }
    #[test]
<<<<<<< Updated upstream
    fn voxel_surface_culls_internal_faces() {
        let frame = PreviewFrame {
            method: rheon::PressureImplementation::default(),
            step: 1,
            time: 0.02,
            seconds: 0.1,
            edge: 2,
            nonzero_tracer_cells: 8,
            density: vec![255; 8],
            report: None,
            particle_report: None,
            material_color: None,
        };
        assert_eq!(surface_faces(&frame, 1).unwrap().len(), 24);
    }
    #[test]
=======

>>>>>>> Stashed changes
    fn primary_drag_orbits_pans_and_zooms_without_alt() {
        let ctx = egui::Context::default();
        let mut viewport = Viewport::default();
        let draw = |viewport: &mut Viewport, events, modifiers| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                events,
                modifiers,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| viewport.show(ui, None, None, &[], 32, None));
            });
        };
        for (modifiers, mode) in [
            (egui::Modifiers::default(), 0),
            (
                egui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                1,
            ),
            (
                egui::Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
                2,
            ),
        ] {
            let start = egui::pos2(300.0, 300.0);
            draw(
                &mut viewport,
                vec![egui::Event::PointerMoved(start)],
                modifiers,
            );
            draw(
                &mut viewport,
                vec![egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                }],
                modifiers,
            );
            let before = viewport.camera.clone();
            let end = start + egui::vec2(35.0, 25.0);
            draw(
                &mut viewport,
                vec![egui::Event::PointerMoved(end)],
                modifiers,
            );
            match mode {
                0 => assert_ne!(before.yaw, viewport.camera.yaw),
                1 => {
                    assert_ne!(before.target, viewport.camera.target);
                    assert_eq!(before.yaw, viewport.camera.yaw);
                }
                _ => {
                    assert_ne!(before.distance, viewport.camera.distance);
                    assert_eq!(before.target, viewport.camera.target);
                }
            }
            draw(
                &mut viewport,
                vec![egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                }],
                modifiers,
            );
        }
    }
    #[test]
    fn native_touchpad_scroll_pans_orbits_and_pinches_through_the_viewport_input_path() {
        let ctx = egui::Context::default();
        let mut viewport = Viewport::default();
        let draw = |viewport: &mut Viewport, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| viewport.show(ui, None, None, &[], 32, None));
            });
        };
        draw(
            &mut viewport,
            vec![egui::Event::PointerMoved(egui::pos2(300.0, 300.0))],
        );
        let yaw = viewport.camera.yaw;
        draw(
            &mut viewport,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(25.0, 5.0),
                modifiers: Default::default(),
            }],
        );
        assert_ne!(yaw, viewport.camera.yaw);
        let target = viewport.camera.target;
        draw(
            &mut viewport,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(15.0, 0.0),
                modifiers: egui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }],
        );
        assert_ne!(target, viewport.camera.target);
        let distance = viewport.camera.distance;
        draw(&mut viewport, vec![egui::Event::Zoom(1.2)]);
        assert!(viewport.camera.distance < distance);
    }
}
