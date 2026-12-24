//! Display loads from the selected track and its frozen boundary settings.
use crate::{
    App, egui,
    history::{LoadMetric, PreviewFrame},
    scene_ui::SceneContext,
    voxel_material_setup::WALL_NAMES,
};
use rheon::voxel_material::{CutWallYPlus, NoSlipWalls, VoxelMaterialStepReport};

impl App {
    pub(super) fn viewing_voxel_result(&self) -> bool {
        self.scene.context == SceneContext::Retained
            && self
                .running_request
                .as_ref()
                .is_some_and(|r| r.voxel.is_some())
    }

    pub(super) fn edit_voxel_draft(&mut self) {
        self.scene.contents.cancel();
        self.scene.context = SceneContext::Draft;
        self.scene.select(self.scene.contents.id());
        self.scene.open = true;
        self.playing = false;
        self.inspector_open = false;
        self.status = "Draft selected. The previous run remains available.".into();
    }

    pub(super) fn voxel_result_panel(
        &mut self,
        ctx: &egui::Context,
        selected: Option<&PreviewFrame>,
    ) {
        let Some(request) = self.running_request.as_ref() else {
            return;
        };
        let Some(source) = request.voxel.as_ref() else {
            return;
        };
        let mut selected_step = None;
        egui::SidePanel::right("voxel-results")
            .default_width(288.)
            .width_range(260.0..=380.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading("Results");
                    if ui.button("Hide").clicked() {
                        self.scene.open = false;
                    }
                });
                let Some(frame) = selected else {
                    ui.label("Waiting for the first frame");
                    return;
                };
                ui.label(format!("Step {}  ·  {:.6} s", frame.step, frame.time));
                let Some(report) = frame.voxel.as_ref().and_then(|v| v.report.as_ref()) else {
                    ui.label("Initial state");
                    ui.small("Select a completed step to see forces and flow measurements.");
                    return;
                };
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if report.solid_load.is_some()
                        && let Some(history) = &self.history
                    {
                        selected_step = load_plot(
                            ui,
                            history,
                            self.track,
                            frame.step,
                            report.viscosity.cut_wall_shear.is_some(),
                        );
                    }
                    interval_ui(
                        ui,
                        report,
                        source.spec().no_slip_walls(),
                        request.domain_side,
                    );
                });
            });
        if let Some(step) = selected_step {
            self.follow_live = false;
            self.playing = false;
            self.timeline_step = step;
            ctx.request_repaint();
        }
    }
}

fn interval_ui(ui: &mut egui::Ui, report: &VoxelMaterialStepReport, walls: NoSlipWalls, side: f64) {
    ui.small(format!(
        "Interval {:.6} – {:.6} s",
        report.interval_start, report.time
    ));
    if let Some(shear) = report.viscosity.cut_wall_shear {
        wall_spacing_ui(ui, shear.y_plus);
    }
    if let Some(load) = report.solid_load {
        ui.separator();
        ui.heading("Force on solid");
        ui.small("Signed components in newtons");
        egui::Grid::new("solid-force-components")
            .striped(true)
            .spacing([7., 5.])
            .show(ui, |ui| {
                for label in ["", "Pressure", "Shear", "Total"] {
                    ui.strong(label);
                }
                ui.end_row();
                for (d, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                    let p = load.pressure.force_n[d];
                    let s = load.viscosity.force_n[d];
                    ui.label(axis);
                    ui.monospace(format!("{p:.2e}"));
                    ui.monospace(format!("{s:.2e}"));
                    ui.strong(format!("{:.2e}", p + s));
                    ui.end_row();
                }
            });
        ui.small("Shear is the integrated tangential force. Drag is the component along the flow.");
    }
    if let Some(shear) = report.viscosity.cut_wall_shear {
        ui.separator();
        ui.heading("Cut surface shear");
        ui.label(format!("Area mean  {:.4e} Pa", shear.mean_magnitude_pa));
        ui.label(format!("Peak  {:.4e} Pa", shear.peak_magnitude_pa));
        if shear.peak_magnitude_pa > 0. {
            let [x, y, z] = shear.peak_centroid_m;
            ui.small(format!("Peak XYZ  ({x:.5}, {y:.5}, {z:.5}) m"));
        }
        ui.small("Stress magnitudes during the viscous update. Corner peaks can change with grid spacing.");
    }
    if walls.0.iter().flatten().any(|&v| v) {
        ui.separator();
        ui.heading("Mean wall shear");
        ui.small("Exterior wall reaction per area in Pa, averaged over the full face");
        for (d, sides) in walls.0.iter().enumerate() {
            for (i, &on) in sides.iter().enumerate() {
                if on {
                    let [x, y, z] =
                        report.viscosity.domain_wall_force_n[d][i].map(|v| v / side.powi(2));
                    ui.label(format!(
                        "{}    ({x:.3e}, {y:.3e}, {z:.3e})",
                        WALL_NAMES[d][i]
                    ));
                }
            }
        }
    }
    ui.separator();
    ui.heading("Flow");
    ui.label(format!(
        "Viscous dissipation  {:.4e} W",
        report.viscosity.dissipation
    ));
    ui.label(format!(
        "Max divergence  {:.3e} /s",
        report.projection.actual_divergence_max
    ));
    ui.label(format!(
        "Fluid mass  {:.6e} kg",
        report.phase_masses.iter().sum::<f64>()
    ));
    ui.small("Use the timeline to inspect another step.");
}

pub(super) fn format_y_plus(value: f64) -> String {
    if value == 0. {
        "0".into()
    } else if (0.001..10000.).contains(&value) {
        format!("{value:.4}")
    } else {
        format!("{value:.3e}")
    }
}

fn wall_spacing_ui(ui: &mut egui::Ui, spacing: Option<CutWallYPlus>) {
    ui.separator();
    ui.heading("Wall spacing · y+");
    let Some(y) = spacing else {
        ui.label("y+ unavailable");
        ui.small("Wall units need positive viscosity and values within numerical range.");
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Area mean  {}", format_y_plus(y.mean)));
        ui.strong(format!("Peak  {}", format_y_plus(y.peak)));
    });
    if y.peak > 0. {
        let [x, y0, z] = y.peak_centroid_m;
        ui.small(format!("Peak XYZ  ({x:.5}, {y0:.5}, {z:.5}) m"));
        ui.small(format!(
            "Normal spacing at peak  {:.3e} m",
            y.peak_normal_distance_m
        ));
        ui.small(format!(
            "Friction velocity at peak  {:.3e} m/s",
            y.peak_friction_velocity_m_s
        ));
    } else {
        ui.small("Zero shear gives y+ = 0 on any grid.");
    }
    if y.defined_area_m2 < y.total_area_m2 {
        ui.label(format!(
            "Defined area  {:.3e} of {:.3e} m²",
            y.defined_area_m2, y.total_area_m2
        ));
        ui.small("Patches with zero viscosity are excluded.");
    }
    ui.small("Dimensionless spacing at the viscous update. The wall CSV samples the end of the step.")
        .on_hover_text("Mixed cells use effective density and viscosity. Check y+ as the flow develops and compare loads across grid sizes.");
}

// Report values describe intervals. A step plot shows their actual time
// widths, including shortened steps, without inventing intermediate loads.
fn load_plot(
    ui: &mut egui::Ui,
    history: &crate::history::LiveHistory,
    track: usize,
    step: usize,
    has_shear: bool,
) -> Option<usize> {
    use egui::{Align2, FontId, Stroke, pos2, vec2};
    let id = ui.id().with("load-component");
    use LoadMetric::{Force, PeakShear, PeakYPlus};
    let mut metric = ui
        .data(|d| d.get_temp::<LoadMetric>(id))
        .unwrap_or(Force(0));
    if !has_shear && matches!(metric, PeakShear | PeakYPlus) {
        metric = Force(0);
    }
    ui.separator();
    ui.heading("Load history");
    ui.horizontal_wrapped(|ui| {
        for (i, name) in ["Fx", "Fy", "Fz"].into_iter().enumerate() {
            ui.selectable_value(&mut metric, Force(i), name);
        }
        if has_shear {
            ui.selectable_value(&mut metric, PeakShear, "Peak shear");
            ui.selectable_value(&mut metric, PeakYPlus, "Peak y+");
        }
    });
    ui.data_mut(|d| d.insert_temp(id, metric));
    let units = match metric {
        Force(_) => "N",
        PeakShear => "Pa",
        PeakYPlus => "y+",
    };
    let Some(series) = history.load_history(track, metric) else {
        ui.small(if metric == PeakYPlus {
            "Peak y+ history unavailable. The plot needs a defined value at every step."
        } else {
            "Load history unavailable"
        });
        return None;
    };
    let &(end, _) = series.last()?;
    let (min, max) = series.iter().fold((0.0_f64, 0.0_f64), |(lo, hi), &(_, v)| {
        (lo.min(v), hi.max(v))
    });
    let (outer, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 97.), egui::Sense::click());
    let mut chart = outer.shrink2(vec2(4., 8.));
    chart.min.x += 64.;
    let painter = ui.painter_at(outer);
    let muted = ui.visuals().weak_text_color();
    let accent = ui.visuals().hyperlink_color;
    let x = |time: f64| chart.left() + chart.width() * (time / end) as f32;
    let scale = max.abs().max(min.abs());
    let y = |v: f64| {
        if scale == 0. {
            chart.center().y
        } else {
            chart.bottom()
                - chart.height()
                    * (((v / scale) - (min / scale)) / ((max / scale) - (min / scale))) as f32
        }
    };
    painter.rect_filled(outer, 4., ui.visuals().extreme_bg_color);
    let label = |v| {
        painter.text(
            pos2(chart.left() - 5., y(v)),
            Align2::RIGHT_CENTER,
            format!("{v:.2e}"),
            FontId::monospace(10.),
            muted,
        );
    };
    label(max);
    if min != max {
        label(min);
    }
    painter.line_segment(
        [pos2(chart.left(), y(0.)), pos2(chart.right(), y(0.))],
        Stroke::new(1_f32, muted),
    );
    let mut left = chart.left();
    let mut path = Vec::with_capacity(2 * series.len());
    for (i, &(time, value)) in series.iter().enumerate() {
        let right = x(time);
        if i + 1 == step {
            painter.rect_filled(
                egui::Rect::from_x_y_ranges(left..=right, chart.y_range()),
                0.,
                accent.linear_multiply(0.18),
            );
            painter.circle_filled(pos2(right, y(value)), 3.5, accent);
        }
        path.extend([pos2(left, y(value)), pos2(right, y(value))]);
        left = right;
    }
    painter.add(egui::Shape::line(path, Stroke::new(1.8_f32, accent)));
    ui.small(format!(
        "{units}  ·  0–{end:.5e} s  ·  Click to select a step"
    ));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let pos = response.hover_pos()?;
    let t = ((pos.x - chart.left()) / chart.width()).clamp(0., 1.) as f64 * end;
    let index = load_index(&series, t);
    let (time, value) = series[index];
    let clicked = response.clicked();
    response.on_hover_text(format!(
        "Step {}  ·  {time:.6e} s\n{value:.6e} {units}",
        index + 1
    ));
    clicked.then_some(index + 1)
}

fn load_index(series: &[(f64, f64)], t: f64) -> usize {
    series
        .partition_point(|&(end, _)| end < t)
        .min(series.len() - 1)
}

#[test]
fn load_cursor_tracks_shortened_intervals() {
    let samples = [(0.05, -1.), (0.051, 3.), (0.2, 1.)];
    for (time, index) in [(0., 0), (0.05, 0), (0.0505, 1), (0.052, 2), (0.2, 2)] {
        assert_eq!(load_index(&samples, time), index);
    }
}
