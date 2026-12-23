//! Read-only interior slices and probes derived from accepted voxel fields.
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use rheon::{Axis, SolidBox, recording::RecordedVoxelMaterial, voxel_material::VoxelConstituents};
const SOLID_COLOR: Color32 = Color32::from_rgb(196, 133, 62);
const UNAVAILABLE_COLOR: Color32 = Color32::from_gray(62);

fn scientific_components<const N: usize>(values: [f64; N]) -> String {
    values.map(|value| format!("{value:.6e}")).join(", ")
}
#[derive(Default)]
pub(super) struct Slice {
    axis: usize,
    layer: usize,
    probe: [usize; 3],
    field: SliceField,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SliceField {
    #[default]
    Fraction,
    FluidVolumeFraction,
    Temperature,
    Speed,
    Pressure,
    Vorticity,
}

impl SliceField {
    fn label(self, two_liquids: bool) -> &'static str {
        match self {
            Self::Fraction if two_liquids => "Liquid A fraction",
            Self::Fraction => "Liquid fraction",
            Self::FluidVolumeFraction => "Fluid volume fraction",
            Self::Temperature => "Temperature",
            Self::Speed => "Speed",
            Self::Pressure => "Interval pressure",
            Self::Vorticity => "Vorticity magnitude",
        }
    }

    fn raw_name(self, record: &RecordedVoxelMaterial) -> Option<&'static str> {
        match self {
            Self::Fraction => Some(record.metadata.fraction_field()),
            Self::Temperature => Some("temperature"),
            Self::Pressure => Some("interval_pressure"),
            Self::FluidVolumeFraction | Self::Speed | Self::Vorticity => None,
        }
    }
}

fn fluid_color(fraction: f64) -> Color32 {
    let f = fraction.clamp(0., 1.);
    Color32::from_rgb(42, (53. + 159. * f) as u8, (102. + 123. * f) as u8)
}

fn scalar_color(value: f64, low: f64, high: f64) -> Color32 {
    let f = if high > low {
        let scale = low.abs().max(high.abs());
        (value / scale - low / scale) / (high / scale - low / scale)
    } else {
        0.5
    };
    Color32::from_rgb(
        (35.0 + 210.0 * f) as u8,
        (100.0 + 35.0 * f) as u8,
        (210.0 - 168.0 * f) as u8,
    )
}

fn cell_velocity(record: &RecordedVoxelMaterial, cell: [usize; 3]) -> [f64; 3] {
    std::array::from_fn(|d| {
        let axis = [Axis::X, Axis::Y, Axis::Z][d];
        let mut hi = cell;
        hi[d] += 1;
        let field = &record.velocity[d];
        0.5 * field[record.grid.face_index(axis, cell).unwrap()]
            + 0.5 * field[record.grid.face_index(axis, hi).unwrap()]
    })
}

fn world_velocity(record: &RecordedVoxelMaterial, cell: [usize; 3]) -> [f64; 3] {
    let mut velocity = cell_velocity(record, cell);
    if let Some(frame) = record.solid_frame {
        for (value, relative) in velocity.iter_mut().zip(frame.velocity_m_s) {
            *value += relative;
        }
    }
    velocity
}

fn cell_vorticity(record: &RecordedVoxelMaterial, cell: [usize; 3]) -> Option<[f64; 3]> {
    let n = record.grid.counts();
    let h = record.grid.spacing();
    // A centered interpolation through a cut cell is not a wall gradient.
    // Use the existing one-sided rule only where full cells are available.
    let full = |q| {
        record.cut_cell_geometry.as_ref().is_none_or(|cut| {
            cut.fluid_volumes()[record.grid.cell_index(q).unwrap()] == record.grid.cell_volume()
        })
    };
    if !full(cell) {
        return None;
    }
    let neighbor = |d: usize, offset: isize| {
        let mut q = cell;
        let next = q[d] as isize + offset;
        q[d] = if record.metadata.periodic_axes[d] {
            next.rem_euclid(n[d] as isize) as usize
        } else {
            usize::try_from(next).ok().filter(|&i| i < n[d])?
        };
        (full(q) && !record.is_solid_cell(q)).then(|| cell_velocity(record, q))
    };
    let center = cell_velocity(record, cell);
    let mut derivative = [[0.0; 3]; 3];
    for d in 0..3 {
        let (a, b, distance) = match (neighbor(d, -1), neighbor(d, 1)) {
            (Some(a), Some(b)) => (a, b, 2.0 * h[d]),
            (Some(a), None) => (a, center, h[d]),
            (None, Some(b)) => (center, b, h[d]),
            (None, None) => return None,
        };
        derivative[d] = std::array::from_fn(|c| (b[c] - a[c]) / distance);
    }
    let curl: [f64; 3] = std::array::from_fn(|d| {
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        derivative[a][b] - derivative[b][a]
    });
    curl.into_iter().all(f64::is_finite).then_some(curl)
}

fn magnitude([x, y, z]: [f64; 3]) -> f64 {
    x.hypot(y).hypot(z)
}
fn color(f: f64) -> Color32 {
    let liquid = [45.0, 125.0, 215.0];
    let gas = [135.0, 103.0, 49.0];
    let c = std::array::from_fn::<_, 3, _>(|d| (f * liquid[d] + (1.0 - f) * gas[d]).round() as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

fn slice_size(width: f32, extent: [f64; 2]) -> Vec2 {
    let side = width.clamp(1.0, 280.0);
    let longest = extent[0].max(extent[1]);
    let [w, h] = extent.map(|x| (side * (x / longest) as f32).max(1.0));
    Vec2::new(w, h)
}

// Separate antialiased rectangles leave dark seams through fine grids.
// Give adjacent cells exactly coincident edges in a single triangle mesh.
fn slice_mesh(
    rect: Rect,
    [nx, ny]: [usize; 2],
    fill: impl Fn(usize, usize) -> Color32,
) -> egui::Mesh {
    let at = |x: usize, y: usize| {
        Pos2::new(
            rect.left() + x as f32 / nx as f32 * rect.width(),
            rect.bottom() - y as f32 / ny as f32 * rect.height(),
        )
    };
    let mut mesh = egui::Mesh::default();
    mesh.reserve_vertices(4 * nx * ny);
    mesh.reserve_triangles(2 * nx * ny);
    for j in 0..ny {
        for i in 0..nx {
            mesh.add_colored_rect(Rect::from_two_pos(at(i, j), at(i + 1, j + 1)), fill(i, j));
        }
    }
    mesh
}

fn phase_totals(record: &RecordedVoxelMaterial) -> ([f64; 2], [f64; 2]) {
    let materials = record.metadata.materials;
    let densities = [materials.liquid().density(), materials.gas().density()];
    if let Some(masses) = record.cut_phase_masses_kg {
        // The reader integrates the two fractions against the exact fluid
        // volumes and verifies the stored masses once per selection.
        return (std::array::from_fn(|d| masses[d] / densities[d]), masses);
    }
    let grid = &record.grid;
    let n = grid.counts();
    let volume = grid.cell_volume();
    let liquid = record.liquid_fraction.iter().sum::<f64>() * volume;
    let gas = record
        .liquid_fraction
        .iter()
        .enumerate()
        .filter(|(i, _)| !record.is_solid_cell([i % n[0], i / n[0] % n[1], i / (n[0] * n[1])]))
        .map(|(_, f)| 1. - f)
        .sum::<f64>()
        * volume;
    ([liquid, gas], [liquid * densities[0], gas * densities[1]])
}

pub(super) fn show(
    ui: &mut egui::Ui,
    record: &RecordedVoxelMaterial,
    slice: &mut Slice,
) -> Option<(&'static str, usize)> {
    let grid = &record.grid;
    let n = grid.counts();
    let pair = record.metadata.materials;
    let constituents = record.metadata.constituents;
    let two_liquids = constituents != VoxelConstituents::LiquidGas;
    let [first, second] = if two_liquids {
        ["Liquid A", "Liquid B"]
    } else {
        ["Liquid", "Occupied gas"]
    };
    let solid = record.metadata.solid_box;
    let dry = |i: usize| record.is_solid_cell([i % n[0], i / n[0] % n[1], i / (n[0] * n[1])]);
    ui.heading("Voxel materials");
    if let Some(axis) = solid.and_then(SolidBox::spanning_axis) {
        ui.small(format!("Solid spans periodic {axis:?}"));
    }
    ui.small(crate::run_sets::voxel_material::pressure_backend_label(
        record.metadata.pressure_backend,
    ));
    if record.metadata.momentum_transport == rheon::voxel_material::MomentumTransport::LimitedLinear
    {
        ui.small("Limited linear momentum transport");
    } else if record.metadata.momentum_transport
        == rheon::voxel_material::MomentumTransport::Centered
    {
        ui.small("Centered SSPRK3 momentum transport");
    } else if record.metadata.momentum_transport
        == rheon::voxel_material::MomentumTransport::Incremental
    {
        ui.small("Centered SSPRK3 · incremental pressure");
    }
    if let VoxelConstituents::MiscibleLiquids { diffusivity_m2_s } = constituents {
        ui.small(format!(
            "Miscible liquids · diffusivity {:.6e} m²/s",
            diffusivity_m2_s
        ));
    } else if two_liquids {
        ui.small(format!(
            "Immiscible liquids · surface tension {:.4} N/m",
            record.metadata.surface_tension_n_m
        ));
    } else if record.metadata.surface_tension_n_m > 0.0 {
        ui.small(format!(
            "Filled incompressible Water/Air · surface tension {:.4} N/m",
            record.metadata.surface_tension_n_m
        ));
    } else {
        ui.small("Filled incompressible liquid/gas · mixed cells retain both fractions · color is display only");
    }
    crate::voxel_material_setup::show_wetting(ui, record.metadata.wall_contact_angles);
    crate::voxel_material_setup::show_no_slip(ui, record.metadata.no_slip_walls);
    let volume = grid.cell_volume();
    let cut = record.cut_cell_geometry.as_ref();
    if let Some(cut) = cut {
        ui.small(format!(
            "Cut cells · displaced volume {:.9e} m³ · {} dry cells",
            cut.solid_volume_m3(),
            cut.occupied_count()
        ));
        if record.metadata.local_transport {
            ui.small("Local transport substeps enabled");
        }
        if let Some([phase, momentum]) = record.cut_transport_substeps {
            ui.small(format!(
                "Phase substeps {phase} · momentum substeps {momentum}"
            ));
        }
        if record.metadata.cuda_viscosity {
            ui.small("GPU viscosity");
        }
        if record.metadata.cuda_momentum {
            ui.small("GPU momentum transport");
        }
        ui.small("Material fractions refer to the fluid in each cell. Face averages approximate velocity near the surface.");
    }
    let ([liquid, gas], masses) = phase_totals(record);
    if [liquid, gas, masses[0], masses[1]]
        .iter()
        .all(|v| v.is_finite())
    {
        ui.label(format!("{first}: {liquid:.9e} m³ · {:.9e} kg", masses[0]));
        ui.label(format!("{second}: {gas:.9e} m³ · {:.9e} kg", masses[1]));
    } else {
        ui.label("Volume/mass display unavailable at this scale");
    }
    ui.small(format!(
        "Captured ρ {first} {:.9e}, {second} {:.9e} kg/m³ · μ {first} {:.9e}, {second} {:.9e} Pa·s",
        pair.liquid().density(),
        pair.gas().density(),
        pair.liquid().viscosity(),
        pair.gas().viscosity()
    ));
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(color(1.0), first);
        ui.colored_label(color(0.0), second);
        ui.small("Mixed cells blend display color");
        if solid.is_some() {
            ui.colored_label(SOLID_COLOR, "Solid box");
        } else if record.solid_mask.is_some() {
            ui.colored_label(SOLID_COLOR, "Voxelized solid");
        } else if cut.is_some() {
            ui.colored_label(SOLID_COLOR, "Solid");
        }
    });
    if let Some(load) = record.interval_solid_load {
        ui.collapsing("Solid loads", |ui| {
            ui.small(format!("Torque about {:?} m", load.center_m));
            for (name, value) in [
                ("Pressure", load.pressure),
                ("Viscous shear", load.viscosity),
            ] {
                ui.label(format!(
                    "{name} force {:.6?} N · torque {:.6?} N·m",
                    value.force_n, value.torque_n_m
                ));
            }
        });
    }
    if let Some(frame) = record.solid_frame {
        ui.label(format!(
            "Box displacement ({}) m · velocity ({}) m/s",
            scientific_components(frame.translation_m),
            scientific_components(frame.velocity_m_s),
        ));
    }
    if let Some(report) = record.interval_translation {
        ui.label(format!(
            "Fluid impulse on box ({}) N·s",
            scientific_components(report.fluid_impulse_on_solid_n_s),
        ));
        ui.small(format!(
            "Combined momentum residual ({}) kg·m/s",
            scientific_components(report.combined_momentum_residual_kg_m_s),
        ));
    }
    if let Some(transport) = &record.interval_open_transport {
        ui.collapsing("Open face exchange", |ui| {
            ui.small(format!("Volume order · {first}, {second}"));
            for (d, names) in crate::voxel_material_setup::WALL_NAMES
                .into_iter()
                .enumerate()
            {
                for (side, name) in names.into_iter().enumerate() {
                    if record.metadata.open_boundaries.0[d][side].is_none() {
                        continue;
                    }
                    let exchange = transport.exchange[d][side];
                    ui.label(format!(
                        "{name} volume in ({}) m³ · out ({}) m³",
                        scientific_components(exchange.volume_in_m3),
                        scientific_components(exchange.volume_out_m3)
                    ));
                    ui.label(format!(
                        "{name} momentum in ({}) kg·m/s · out ({}) kg·m/s",
                        scientific_components(exchange.momentum_in_kg_m_s),
                        scientific_components(exchange.momentum_out_kg_m_s)
                    ));
                    if let Some(heat) = transport.heat {
                        let heat = heat[d][side];
                        ui.label(format!(
                            "{name} sensible energy in {:.6e} J · out {:.6e} J",
                            heat.incoming_j, heat.outgoing_j
                        ));
                    }
                }
            }
        });
    }
    let temperature = record.temperature_kelvin.as_deref();
    let pressure = record.interval_pressure.as_ref();
    if (slice.field == SliceField::Temperature && temperature.is_none())
        || (slice.field == SliceField::Pressure && pressure.is_none())
        || (slice.field == SliceField::FluidVolumeFraction && cut.is_none())
    {
        slice.field = SliceField::Fraction;
    }
    let previous_field = slice.field;
    egui::ComboBox::from_label("Slice field")
        .selected_text(slice.field.label(two_liquids))
        .show_ui(ui, |ui| {
            for (field, available) in [
                (SliceField::Fraction, true),
                (SliceField::FluidVolumeFraction, cut.is_some()),
                (SliceField::Temperature, temperature.is_some()),
                (SliceField::Speed, true),
                (SliceField::Pressure, pressure.is_some()),
                (SliceField::Vorticity, true),
            ] {
                ui.add_enabled_ui(available, |ui| {
                    ui.selectable_value(&mut slice.field, field, field.label(two_liquids));
                });
            }
        });
    let previous = (slice.axis, slice.layer);
    ui.horizontal(|ui| {
        ui.label("Slice axis");
        for (d, label) in ["X", "Y", "Z"].into_iter().enumerate() {
            ui.selectable_value(&mut slice.axis, d, label);
        }
    });
    slice.layer = slice.layer.min(n[slice.axis] - 1);
    ui.add(egui::Slider::new(&mut slice.layer, 0..=n[slice.axis] - 1).text("Recorded layer"));
    let moved_layer = previous != (slice.axis, slice.layer);
    let mut changed = moved_layer || previous_field != slice.field;
    if moved_layer {
        slice.probe[slice.axis] = slice.layer;
    }
    if record.solid_frame.is_some() {
        ui.small("Slices follow the box. The probe reports wrapped world coordinates and world velocity.");
    } else {
        ui.small("The probe reports physical cell coordinates.");
    }
    let axes = match slice.axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    };
    let layer = slice.layer;
    let normal = slice.axis;
    let field = slice.field;
    let cell_at = |i, j| {
        let mut cell = [0; 3];
        cell[normal] = layer;
        cell[axes[0]] = i;
        cell[axes[1]] = j;
        cell
    };
    let cell_value = |cell, index| {
        let value = match field {
            SliceField::Fraction => record.liquid_fraction[index],
            SliceField::FluidVolumeFraction => cut?.fluid_volumes()[index] / volume,
            SliceField::Temperature => temperature?[index],
            SliceField::Pressure => pressure?.1[index],
            SliceField::Speed => magnitude(world_velocity(record, cell)),
            SliceField::Vorticity => magnitude(cell_vorticity(record, cell)?),
        };
        value.is_finite().then_some(value)
    };
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    if field == SliceField::FluidVolumeFraction {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(SOLID_COLOR, "Dry");
            ui.colored_label(fluid_color(0.), "0% fluid");
            ui.colored_label(fluid_color(1.), "100% fluid");
        });
    } else if field != SliceField::Fraction {
        for j in 0..n[axes[1]] {
            for i in 0..n[axes[0]] {
                let cell = cell_at(i, j);
                let index = grid.cell_index(cell).unwrap();
                if !dry(index)
                    && let Some(value) = cell_value(cell, index)
                {
                    low = low.min(value);
                    high = high.max(value);
                }
            }
        }
        let units = match field {
            SliceField::Temperature => "K",
            SliceField::Pressure => "Pa",
            SliceField::Speed => "m/s",
            SliceField::Vorticity => "1/s",
            SliceField::Fraction | SliceField::FluidVolumeFraction => "",
        };
        if low.is_finite() {
            ui.horizontal(|ui| {
                ui.colored_label(scalar_color(low, low, high), format!("{low:.5e} {units}"));
                ui.colored_label(scalar_color(high, low, high), format!("{high:.5e} {units}"));
            });
        }
    }
    let extent = axes.map(|d| n[d] as f64 * grid.spacing()[d]);
    let visible_width = ui
        .available_width()
        .min(ui.clip_rect().right() - ui.cursor().left() - 8.);
    let size = slice_size(visible_width, extent);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let mesh = slice_mesh(rect, axes.map(|d| n[d]), |i, j| {
        let cell = cell_at(i, j);
        let index = grid.cell_index(cell).unwrap();
        if dry(index) {
            SOLID_COLOR
        } else if field == SliceField::Fraction {
            color(record.liquid_fraction[index])
        } else if field == SliceField::FluidVolumeFraction {
            cell_value(cell, index).map_or(UNAVAILABLE_COLOR, fluid_color)
        } else {
            cell_value(cell, index)
                .map_or(UNAVAILABLE_COLOR, |value| scalar_color(value, low, high))
        }
    });
    ui.painter_at(rect).add(egui::Shape::mesh(mesh));
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        slice.probe[slice.axis] = slice.layer;
        slice.probe[axes[0]] = (((p.x - rect.left()) / rect.width() * n[axes[0]] as f32).floor()
            as usize)
            .min(n[axes[0]] - 1);
        slice.probe[axes[1]] = (((rect.bottom() - p.y) / rect.height() * n[axes[1]] as f32).floor()
            as usize)
            .min(n[axes[1]] - 1);
        changed = true;
    }
    ui.horizontal_wrapped(|ui| {
        for (d, label) in ["Cell i", "Cell j", "Cell k"].into_iter().enumerate() {
            slice.probe[d] = slice.probe[d].min(n[d] - 1);
            let label = ui.label(label);
            changed |= ui
                .add(egui::DragValue::new(&mut slice.probe[d]).range(0..=n[d] - 1))
                .labelled_by(label.id)
                .changed();
        }
    });
    let cell = grid.cell_index(slice.probe).unwrap();
    let f = record.liquid_fraction[cell];
    let mut center = grid.cell_position(slice.probe).unwrap();
    if let Some(frame) = record.solid_frame {
        for (d, position) in center.iter_mut().enumerate() {
            if frame.translation_m[d] != 0.0 {
                let length = n[d] as f64 * grid.spacing()[d];
                let offset = frame.translation_m[d].rem_euclid(length);
                *position =
                    grid.origin()[d] + ((*position - grid.origin()[d]) + offset).rem_euclid(length);
            }
        }
    }
    ui.add(egui::Label::new(format!("Cell {:?} · center {:?} m", slice.probe, center)).wrap());
    if let Some(cut) = cut {
        let wet = cut.fluid_volumes()[cell];
        ui.label(format!("Fluid volume {wet:.9e} m³"));
        ui.label(format!(
            "{:.6}% fluid · {:.6}% solid",
            100. * wet / volume,
            100. * (1. - wet / volume)
        ));
    }
    if dry(cell) {
        ui.label("Solid cell");
        return None;
    }
    if let Some(values) = temperature {
        ui.label(format!("Cell temperature {:.9} K", values[cell]));
    }
    let velocity = world_velocity(record, slice.probe);
    ui.add(
        egui::Label::new(format!(
            "Cell velocity (m/s)\n{}",
            scientific_components(velocity)
        ))
        .wrap(),
    );
    if let Some(curl) = cell_vorticity(record, slice.probe) {
        ui.add(
            egui::Label::new(format!(
                "Cell vorticity (1/s)\n{}",
                scientific_components(curl)
            ))
            .wrap(),
        );
    } else {
        ui.small("Vorticity requires a full fluid cell and full fluid neighbors along each axis.");
    }
    if let Some((at, pressure)) = pressure {
        ui.label(format!(
            "Interval pressure {:.6e} Pa\nTime {at:.6e} s",
            pressure[cell]
        ));
    }
    ui.label(format!("{first} F={f:.17e}\n{second} F={:.17e}", 1.0 - f));
    ui.small("Velocity uses interpolated face speeds.\nVorticity uses fluid-cell differences.");
    field
        .raw_name(record)
        .filter(|_| changed)
        .map(|name| (name, cell))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rheon::{
        GridGeometry, PressureSettings, SessionIdentity, SolidBox,
        recording::{voxel_material_publication, voxel_material_run},
        voxel_material::{
            MaterialPair, VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
        },
    };

    #[test]
    fn dense_slices_preserve_physical_aspect_and_have_no_cell_seams() {
        assert_eq!(slice_size(600.0, [2.0, 1.0]), Vec2::new(280.0, 140.0));
        assert_eq!(slice_size(231.0, [1.0, 2.0]), Vec2::new(115.5, 231.0));
        let rect = Rect::from_min_size(Pos2::new(7.0, 3.0), slice_size(259.0, [1.0; 2]));
        let mesh = slice_mesh(rect, [128, 128], |i, j| {
            Color32::from_rgb(i as u8, j as u8, 0)
        });
        assert_eq!(mesh.vertices.len(), 4 * 128 * 128);
        assert_eq!(mesh.indices.len(), 6 * 128 * 128);
        let cell = |i: usize, j: usize| &mesh.vertices[(j * 128 + i) * 4..][..4];
        assert_eq!(cell(0, 0)[2].pos, rect.left_bottom());
        assert_eq!(cell(127, 127)[1].pos, rect.right_top());
        for j in 0..128 {
            for i in 0..128 {
                let vertices = cell(i, j);
                let expected = Color32::from_rgb(i as u8, j as u8, 0);
                assert!(vertices.iter().all(|v| v.color == expected));
                if i > 0 {
                    assert_eq!(vertices[0].pos, cell(i - 1, j)[1].pos);
                }
                if j > 0 {
                    assert_eq!(vertices[2].pos, cell(i, j - 1)[0].pos);
                }
            }
        }
    }

    #[test]
    fn cut_bracket_slice_reports_partial_volume_and_integrated_phase_mass() {
        use rheon::{
            CollisionMesh, CutCellGeometry, MeshPolicy,
            mesh_import::{MeshPlacement, import_mesh},
            voxel_material::PressureBackend,
        };
        let grid = GridGeometry::new([16; 3], [0.0625; 3], [0.; 3]).unwrap();
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/scenes/cut-bracket.obj");
        let raw = import_mesh(
            &source,
            MeshPlacement {
                scale: 1.,
                translation: [0.; 3],
            },
        )
        .unwrap();
        let mesh =
            CollisionMesh::new(raw.vertices, raw.triangles, MeshPolicy::TwoSidedSurface).unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, 16 << 20).unwrap();
        let sim = VoxelMaterialSimulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::water_air(),
            &vec![0.25; grid.cell_len()],
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-11,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 2000,
                },
                memory_limit: 16 << 20,
            },
            VoxelMaterialPhysics::default(),
            PressureBackend::Cpu,
            &cut,
        )
        .unwrap();
        let run = voxel_material_run(
            SessionIdentity {
                run_id: 21,
                source_revision: "cut-slice".into(),
            },
            &sim,
            [0; 32],
            "view fixture",
        )
        .unwrap();
        let step = voxel_material_publication(&sim, 0, 1 << 20).unwrap();
        let record = RecordedVoxelMaterial::decode(&run, &step).unwrap();
        let ([a, b], _) = phase_totals(&record);
        let fluid = 1. - cut.solid_volume_m3();
        assert!((a - 0.25 * fluid).abs() < 1e-12 && (b - 0.75 * fluid).abs() < 1e-12);
        let probe = [3, 4, 8];
        let index = grid.cell_index(probe).unwrap();
        let wet = cut.fluid_volumes()[index] / grid.cell_volume();
        assert!(wet > 0. && wet < 1.);
        assert_eq!(
            crate::history::voxel_density(sim.state(), index),
            (0.25 * wet * 255.).round() as u8
        );
        assert_eq!(cell_vorticity(&record, probe), None);
        let mut slice = Slice {
            axis: 2,
            layer: 8,
            probe,
            field: SliceField::FluidVolumeFraction,
        };
        let output = egui::Context::default().run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(show(ui, &record, &mut slice).is_none());
            });
        });
        let expected = format!("{:.6}% fluid", 100. * wet);
        assert!(output.shapes.iter().any(
            |item| matches!(&item.shape,egui::Shape::Text(t) if t.galley.text().contains(&expected))
        ));
    }

    #[test]
    fn vorticity_uses_periodic_and_one_sided_fluid_neighbors() {
        let grid = GridGeometry::new([8, 6, 4], [0.125, 0.25, 0.5], [0.0; 3]).unwrap();
        let solid = SolidBox::new(&grid, [2, 1, 1], [4, 3, 3]).unwrap();
        let sim = VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            MaterialPair::water_air(),
            &vec![0.0; grid.cell_len()],
            VoxelMaterialConfig {
                gravity: [0.0; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-11,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 2000,
                },
                memory_limit: 16 << 20,
            },
            VoxelMaterialPhysics {
                periodic_axes: [true, false, false],
                solid_box: Some(solid),
                ..Default::default()
            },
        )
        .unwrap();
        let identity = SessionIdentity {
            run_id: 11,
            source_revision: "inspector-curl-test".into(),
        };
        let run = voxel_material_run(identity, &sim, [0; 32], "view fixture").unwrap();
        let step = voxel_material_publication(&sim, 0, 128 << 10).unwrap();
        let mut record = RecordedVoxelMaterial::decode(&run, &step).unwrap();
        // Synthetic face samples of u_y = f(x). Their exact finite-difference
        // curl isolates the display reconstruction from time integration.
        let profile = [0.0, 1.0, 2.0, 3.0, 2.0, 1.0, 0.0, -1.0];
        for (i, value) in record.velocity[1].iter_mut().enumerate() {
            *value = profile[i % 8];
        }
        assert_eq!(cell_vorticity(&record, [0, 0, 0]), Some([0.0, 0.0, 8.0]));
        assert_eq!(cell_vorticity(&record, [1, 1, 1]), Some([0.0, 0.0, 8.0]));
        assert!(cell_vorticity(&record, [2, 0, 1]).is_none());
    }
}
