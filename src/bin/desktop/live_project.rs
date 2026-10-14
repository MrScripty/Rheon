//! Read-only observation of atomically published external experiment frames.
//! Preview publications never admit pressure or replace the simulation worker.
use super::viewport::OrbitCamera;
use eframe::egui;
use serde_json::Value;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: u64 = 2 * 1024 * 1024;
const RETAIN: usize = 64;

#[derive(Clone)]
struct Preview {
    sequence: u64,
    session: String,
    phase: String,
    state: String,
    label: String,
    frame: usize,
    time: f64,
    counts: [usize; 3],
    extents: [f64; 3],
    tracer: Vec<f32>,
    pressure: Option<Vec<f64>>,
    pressure_label: String,
}
fn text(value: &Value, name: &str) -> Result<String, String> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .ok_or_else(|| format!("Invalid {name}"))
}
fn decode(raw: &[u8]) -> Result<Preview, String> {
    let value: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    if value["schema_version"] != 1 {
        return Err("Unsupported experiment preview".into());
    }
    if !["idle", "running", "completed", "failed", "cancelled"]
        .contains(&value["state"].as_str().unwrap_or(""))
        || value["counts_xyz"].as_array().map(Vec::len) != Some(3)
        || value["extents_m"].as_array().map(Vec::len) != Some(3)
    {
        return Err("Invalid preview state or geometry".into());
    }
    let mut counts = [0; 3];
    let mut extents = [0.0; 3];
    for d in 0..3 {
        counts[d] = value["counts_xyz"][d]
            .as_u64()
            .filter(|n| (2..=128).contains(n))
            .ok_or("Invalid counts")? as usize;
        extents[d] = value["extents_m"][d]
            .as_f64()
            .filter(|n| n.is_finite() && *n > 0.0 && *n <= 100.0)
            .ok_or("Invalid extents")?;
    }
    let cells = counts.iter().product::<usize>();
    if cells > 65_536 {
        return Err("Preview cell budget exceeded".into());
    }
    let numbers = |name: &str| -> Result<Vec<f64>, String> {
        let array = value[name]
            .as_array()
            .filter(|a| a.len() == cells)
            .ok_or("Invalid field shape")?;
        array
            .iter()
            .map(|n| {
                n.as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| "Nonfinite field".into())
            })
            .collect()
    };
    let tracer = numbers("tracer")?
        .into_iter()
        .map(|n| n as f32)
        .collect::<Vec<_>>();
    if tracer.iter().any(|n| !n.is_finite()) {
        return Err("Nonfinite tracer".into());
    }
    let pressure = if value["pressure"].is_null() {
        None
    } else {
        Some(numbers("pressure")?)
    };
    let pressure_label = if pressure.is_some() {
        text(&value, "pressure_label")?
    } else {
        String::new()
    };
    Ok(Preview {
        sequence: value["sequence"].as_u64().ok_or("Invalid sequence")?,
        session: text(&value, "session")?,
        phase: text(&value, "phase")?,
        state: text(&value, "state")?,
        label: text(&value, "label")?,
        frame: value["frame"].as_u64().ok_or("Invalid frame")? as usize,
        time: value["time_s"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or("Invalid time")?,
        counts,
        extents,
        tracer,
        pressure,
        pressure_label,
    })
}
fn read(path: &Path) -> Result<Preview, String> {
    let before = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > LIMIT {
        return Err("Preview must be a bounded regular file".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > LIMIT {
        return Err("Preview exceeds bound".into());
    }
    decode(&raw)
}
pub struct LiveProject {
    path: PathBuf,
    frames: VecDeque<Preview>,
    selected: usize,
    follow: bool,
    camera: OrbitCamera,
    next_poll: Instant,
    changed: Instant,
    feedback: String,
    pressure: bool,
    slice: usize,
}
impl LiveProject {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            frames: VecDeque::new(),
            selected: 0,
            follow: true,
            camera: OrbitCamera::default(),
            next_poll: Instant::now(),
            changed: Instant::now(),
            feedback: "Waiting for the first published frame".into(),
            pressure: false,
            slice: 0,
        }
    }
    fn accept(&mut self, preview: Preview) {
        if let Some(last) = self.frames.back() {
            if last.session == preview.session && last.sequence >= preview.sequence {
                return;
            }
            if last.session != preview.session {
                self.frames.clear();
                self.selected = 0;
            }
        }
        if self.frames.len() == RETAIN {
            self.frames.pop_front();
            self.selected = self.selected.saturating_sub(1);
        }
        self.frames.push_back(preview);
        self.changed = Instant::now();
        self.feedback.clear();
        if self.follow {
            self.selected = self.frames.len() - 1;
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        if Instant::now() >= self.next_poll {
            match read(&self.path) {
                Ok(frame) => {
                    self.feedback.clear();
                    self.accept(frame);
                }
                Err(e) => self.feedback = e,
            }
            self.next_poll = Instant::now() + Duration::from_millis(250);
        }
        let mut stay = true;
        egui::TopBottomPanel::top("external-project-status").show(ctx, |ui| {
            ui.horizontal(|ui| { ui.heading("Live experiment"); if ui.button("Back to simulation").clicked() { stay = false; } });
            ui.small(self.path.display().to_string());
            if !self.feedback.is_empty() { ui.colored_label(egui::Color32::YELLOW, &self.feedback); }
            if let Some(last) = self.frames.back() {
                ui.label(format!("{} · {} · {}", last.phase, last.state, last.label));
                if self.changed.elapsed() > Duration::from_secs(5) && last.state == "running" { ui.label("No new frames for 5 seconds; producer may be between frames or disconnected."); }
            }
        });
        egui::TopBottomPanel::bottom("external-project-timeline").show(ctx, |ui| {
            ui.checkbox(&mut self.follow, "Follow published frames");
            if !self.frames.is_empty() {
                if self.follow { self.selected = self.frames.len() - 1; }
                if ui.add(egui::Slider::new(&mut self.selected, 0..=self.frames.len()-1).text("Retained frame")).changed() { self.follow = false; }
                ui.small("Display keeps the latest 64 publications. Full scientific data remains in the project.");
            }
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            let Some(frame) = self.frames.get(self.selected) else { ui.label("Capture or evaluate through the project's live runner to publish frames here."); return; };
            ui.label(format!("{} · frame {} · {:.6} simulated s · {:?} cells · {:?} m", frame.label, frame.frame, frame.time, frame.counts, frame.extents));
            ui.checkbox(&mut self.pressure, "Pressure slice");
            if self.pressure {
                if let Some(values) = &frame.pressure {
                    ui.label(&frame.pressure_label);
                    ui.add(egui::Slider::new(&mut self.slice, 0..=frame.counts[2]-1).text("Z cell index"));
                    self.slice = self.slice.min(frame.counts[2]-1);
                    let maximum = values.iter().fold(0.0_f64, |m,v| m.max(v.abs())).max(1e-30);
                    ui.label(format!("Pressure scale: ±{maximum:.3e} Pa"));
                    let (response,painter) = ui.allocate_painter(egui::vec2(ui.available_width(),ui.available_height()),egui::Sense::hover());
                    let scale = (response.rect.width() as f64 / frame.extents[0]).min(response.rect.height() as f64 / frame.extents[1]);
                    let cell = egui::vec2((scale*frame.extents[0]/frame.counts[0] as f64) as f32,(scale*frame.extents[1]/frame.counts[1] as f64) as f32);
                    for y in 0..frame.counts[1] { for x in 0..frame.counts[0] {
                        let index = x + frame.counts[0]*(y+frame.counts[1]*self.slice);
                        let value = values[index]/maximum;
                        let color = if value >= 0.0 { egui::Color32::from_rgb((255.0*value) as u8,50,70) } else { egui::Color32::from_rgb(50,70,(-255.0*value) as u8) };
                        let pos = response.rect.min + egui::vec2(x as f32*cell.x,y as f32*cell.y);
                        painter.rect_filled(egui::Rect::from_min_size(pos,cell),0.0,color);
                    }}
                    return;
                }
                ui.label("No pressure field in this publication");
            }
            ui.small("Tracer at physical cell centres · drag to orbit · Shift-drag to pan · wheel to zoom");
            let (response,painter) = ui.allocate_painter(ui.available_size(),egui::Sense::drag());
            if response.dragged() { if ui.input(|i| i.modifiers.shift) { self.camera.pan(response.drag_delta(),response.rect.height()); } else { self.camera.orbit(response.drag_delta()); } }
            if response.hovered() { self.camera.zoom(ui.input(|i| i.smooth_scroll_delta.y)*0.003); }
            let scale = frame.extents.iter().copied().fold(0.0_f64,f64::max);
            let position = |xyz:[f64;3]| std::array::from_fn(|d| (0.5+(xyz[d]-0.5)*frame.extents[d]/scale) as f32);
            let maximum = frame.tracer.iter().copied().fold(0.0_f32,f32::max).max(1e-30);
            let mut points = Vec::new();
            for (index,&value) in frame.tracer.iter().enumerate() {
                if value <= maximum*0.01 { continue; }
                let x = index%frame.counts[0]; let y = index/frame.counts[0]%frame.counts[1]; let z = index/(frame.counts[0]*frame.counts[1]);
                let xyz = [x,y,z].map(|n| n as f64+0.5);
                let point = position(std::array::from_fn(|d| xyz[d]/frame.counts[d] as f64));
                if let Some((pos,depth)) = self.camera.project(point,response.rect) { points.push((depth,pos,value)); }
            }
            points.sort_by(|a,b| b.0.total_cmp(&a.0));
            for (_,pos,value) in points { painter.circle_filled(pos,3.0,egui::Color32::from_rgba_unmultiplied(100,200,250,(200.0*value/maximum) as u8)); }
            for corner in 0..8 { for d in 0..3 { if corner&(1<<d)==0 {
                let a = position(std::array::from_fn(|axis| f64::from((corner>>axis)&1)));
                let b = position(std::array::from_fn(|axis| f64::from(((corner|(1<<d))>>axis)&1)));
                if let (Some((a,_)),Some((b,_))) = (self.camera.project(a,response.rect),self.camera.project(b,response.rect)) { painter.line_segment([a,b],egui::Stroke::new(1.0,egui::Color32::GRAY)); }
            }}}
        });
        ctx.request_repaint_after(Duration::from_millis(250));
        stay
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(sequence: u64) -> Value {
        serde_json::json!({"schema_version":1,"sequence":sequence,"session":"fixture","phase":"generation","state":"running","label":"native fixture","frame":0,"time_s":0.0,"counts_xyz":[2,2,2],"extents_m":[1.5,1.0,0.75],"tracer":[0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0]})
    }
    #[test]
    fn shape_nonfinite_and_bounds_are_rejected() {
        let mut value = fixture(1);
        value["tracer"] = serde_json::json!([1.0]);
        assert!(decode(&serde_json::to_vec(&value).unwrap()).is_err());
        value = fixture(1);
        value["counts_xyz"] = serde_json::json!([128, 128, 128]);
        assert!(decode(&serde_json::to_vec(&value).unwrap()).is_err());
        value = fixture(1);
        value["extents_m"][1] = (-1).into();
        assert!(decode(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    #[test]
    fn cubic_cells_in_a_rectangular_count_grid_are_supported() {
        let mut value = fixture(1);
        value["counts_xyz"] = serde_json::json!([48, 32, 24]);
        value["tracer"] = serde_json::json!(vec![0.0; 48 * 32 * 24]);
        value["pressure"] = serde_json::json!(vec![1.0; 48 * 32 * 24]);
        value["pressure_label"] = "Fixture pressure (Pa)".into();
        let frame = decode(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(frame.counts, [48, 32, 24]);
        for d in 0..3 {
            assert_eq!(frame.extents[d] / frame.counts[d] as f64, 0.03125);
        }
        let mut view = LiveProject::new(PathBuf::from("missing-fixture"));
        view.accept(frame);
        view.pressure = true;
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            assert!(view.show(ctx));
        });
    }
    #[test]
    fn real_egui_paint_retention_and_session_reset() {
        let mut view = LiveProject::new(PathBuf::from("missing-fixture"));
        for sequence in 0..70 {
            view.accept(decode(&serde_json::to_vec(&fixture(sequence)).unwrap()).unwrap());
        }
        assert_eq!(view.frames.len(), 64);
        assert_eq!(view.selected, 63);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            assert!(view.show(ctx));
        });
        let mut value = fixture(1);
        value["session"] = "new-session".into();
        view.accept(decode(&serde_json::to_vec(&value).unwrap()).unwrap());
        assert_eq!(view.frames.len(), 1);
    }
}
