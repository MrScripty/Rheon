//! Bounded immutable preview history shared between a run and the desktop.
use rheon::{
    ParticleFluidSimulation, ParticleStepReport, PressureImplementation, Simulation, StepReport,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Volume occupied by the first material in the entire cell. Recorded
/// fractions describe the fluid volume alone, including in a cut cell.
pub fn voxel_density(state: &rheon::voxel_material::VoxelMaterialState, i: usize) -> u8 {
    let wet = state.cut_cell_geometry().map_or(1.0, |cut| {
        cut.fluid_volumes()[i] / state.geometry().cell_volume()
    });
    (state.liquid_fraction()[i] * wet * 255.).round() as u8
}
pub const HISTORY_BUDGET: usize = 96 * 1024 * 1024;
pub const MAX_PREVIEW_EDGE: usize = 10_000;
/// View configuration is independent of saved numerical geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "mode",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum PreviewResolution {
    #[default]
    Adaptive,
    CellsPerMetre(u32),
    Edge(usize),
}
impl PreviewResolution {
    pub fn edge(self, side_m: f64, fallback: usize) -> Result<usize, String> {
        let edge = match self {
            Self::Adaptive => return Ok(fallback),
            Self::CellsPerMetre(density) => edge_at_density(side_m, density)?,
            Self::Edge(edge) => {
                voxel_count(edge)?;
                edge
            }
        };
        // One representational ulp admits decimal SI extents such as 9 mm;
        // it does not admit another cell or alter a numerical acceptance gate.
        let actual = edge as f64 / side_m;
        if !side_m.is_finite()
            || side_m <= 0.0
            || actual > f64::from(rheon::MAX_CELLS_PER_METRE).next_up()
        {
            return Err(format!(
                "Exact preview {edge} cells across {side_m:.9} m resolves to {actual:.6} cells/m, above the 1000/m limit. Adjust extent/counts; preview is never silently reduced"
            ));
        }
        Ok(edge)
    }
    pub fn exact(self) -> bool {
        self != Self::Adaptive
    }
}
/// Convert physical density to a covering cubic preview. Rounding is explicit:
/// ceil(side * density), so the resolved density can exceed the request slightly.
pub fn edge_at_density(side_m: f64, cells_per_metre: u32) -> Result<usize, String> {
    if !side_m.is_finite()
        || side_m <= 0.0
        || !(1..=rheon::MAX_CELLS_PER_METRE).contains(&cells_per_metre)
    {
        return Err("Preview requires a positive domain and 1–1000 cells/m".into());
    }
    let edge = (side_m * f64::from(cells_per_metre)).ceil();
    if !edge.is_finite() || edge > MAX_PREVIEW_EDGE as f64 {
        return Err(
            "Requested preview exceeds 10000 cells per axis; reduce physical extent or density"
                .into(),
        );
    }
    Ok((edge as usize).max(1))
}
fn voxel_count(edge: usize) -> Result<usize, String> {
    if !(1..=MAX_PREVIEW_EDGE).contains(&edge) {
        return Err("Preview edge must be 1–10000".into());
    }
    edge.checked_pow(3)
        .ok_or_else(|| "Preview voxel count overflow".into())
}
#[derive(Debug)]
pub struct PreviewPlan {
    pub edge: usize,
    pub bytes: usize,
}
pub struct VoxelPreview {
    pub report: Option<rheon::voxel_material::VoxelMaterialStepReport>,
    pub solid_bounds: Option<[[f32; 3]; 2]>,
    pub solid_offset: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoadMetric {
    Force(usize),
    PeakShear,
    PeakYPlus,
}

fn body_window(pixel: usize, edge: usize, count: usize, shift: f64) -> std::ops::Range<usize> {
    if shift == 0.0 {
        return pixel * count / edge..((pixel + 1) * count).div_ceil(edge).min(count);
    }
    let start = (pixel * count) as f64 / edge as f64 - shift;
    let end = ((pixel + 1) * count) as f64 / edge as f64 - shift;
    let span = end.ceil() as isize - start.floor() as isize;
    let low = (start.floor() as isize).rem_euclid(count as isize) as usize;
    low..low + span as usize
}
pub struct PreviewFrame {
    pub method: PressureImplementation,
    pub step: usize,
    pub time: f64,
    pub seconds: f64,
    pub edge: usize,
    pub nonzero_tracer_cells: usize,
    pub density: Vec<u8>,
    pub report: Option<StepReport>,
    pub particle_report: Option<ParticleStepReport>,
    pub voxel: Option<VoxelPreview>,
    pub material_color: Option<[u8; 3]>,
}
impl PreviewFrame {
    pub fn capture(
        sim: &Simulation,
        edge: usize,
        step: usize,
        seconds: f64,
        report: Option<StepReport>,
    ) -> Result<Arc<Self>, String> {
        Self::capture_state(
            sim.grid(),
            sim.state(),
            sim.implementation(),
            edge,
            step,
            seconds,
            report,
        )
    }
    /// Borrow accepted carrier fields from either existing numerical owner.
    pub fn capture_state(
        grid: &rheon::GridGeometry,
        state: rheon::StateView<'_>,
        method: PressureImplementation,
        edge: usize,
        step: usize,
        seconds: f64,
        report: Option<StepReport>,
    ) -> Result<Arc<Self>, String> {
        let count = voxel_count(edge)?;
        let mut density = Vec::new();
        density
            .try_reserve_exact(count)
            .map_err(|e| format!("Cannot allocate preview: {e}"))?;
        density.resize(count, 0);
        let [nx, ny, nz] = grid.counts();
        let tracer = state.tracer;
        let mut nonzero_tracer_cells = 0;
        // Display-only conservative max resampling. Each target voxel covers
        // at least one source cell, including finer/nondivisible preview grids.
        // This replicates appearance; it never creates numerical samples.
        for z in 0..edge {
            for y in 0..edge {
                for x in 0..edge {
                    let p = [x, y, z];
                    let counts = [nx, ny, nz];
                    let lo = std::array::from_fn::<_, 3, _>(|d| {
                        (p[d] as u128 * counts[d] as u128 / edge as u128) as usize
                    });
                    let hi = std::array::from_fn::<_, 3, _>(|d| {
                        (((p[d] + 1) as u128 * counts[d] as u128).div_ceil(edge as u128) as usize)
                            .min(counts[d])
                    });
                    let mut value = 0_u8;
                    for sz in lo[2]..hi[2] {
                        for sy in lo[1]..hi[1] {
                            for sx in lo[0]..hi[0] {
                                let cell = sx + nx * (sy + ny * sz);
                                value =
                                    value.max((tracer[cell].clamp(0.0, 1.0) * 255.0).round() as u8);
                            }
                        }
                    }
                    density[x + edge * (y + edge * z)] = value;
                }
            }
        }
        nonzero_tracer_cells += tracer.iter().filter(|&&v| v != 0.0).count();
        Ok(Arc::new(Self {
            method,
            step,
            time: state.time,
            seconds,
            edge,
            nonzero_tracer_cells,
            density,
            report,
            particle_report: None,
            voxel: None,
            material_color: None,
        }))
    }
    /// Display-only max-resampled liquid fraction. Occupied gas is transparent;
    /// f64 fields in the typed archive remain authoritative for both phases.
    pub fn capture_voxel(
        sim: &rheon::voxel_material::VoxelMaterialSimulation,
        edge: usize,
        seconds: f64,
    ) -> Result<Arc<Self>, String> {
        let count = voxel_count(edge)?;
        let mut density = Vec::new();
        density
            .try_reserve_exact(count)
            .map_err(|e| format!("Cannot allocate voxel appearance: {e}"))?;
        density.resize(count, 0);
        let state = sim.state();
        let counts = state.geometry().counts();
        let spacing = state.geometry().spacing();
        let offset = state.solid_frame().map_or([0.0; 3], |frame| {
            std::array::from_fn(|d| {
                let length = counts[d] as f64 * spacing[d];
                frame.translation_m[d].rem_euclid(length) / length
            })
        });
        let shift_cell = std::array::from_fn::<_, 3, _>(|d| offset[d] * counts[d] as f64);
        let f = state.liquid_fraction();
        for z in 0..edge {
            let zz = body_window(z, edge, counts[2], shift_cell[2]);
            for y in 0..edge {
                let yy = body_window(y, edge, counts[1], shift_cell[1]);
                for x in 0..edge {
                    let xx = body_window(x, edge, counts[0], shift_cell[0]);
                    let mut value = 0_u8;
                    for k in zz.clone() {
                        let k = if k >= counts[2] { k - counts[2] } else { k };
                        for j in yy.clone() {
                            let j = if j >= counts[1] { j - counts[1] } else { j };
                            for i in xx.clone() {
                                let i = if i >= counts[0] { i - counts[0] } else { i };
                                value = value
                                    .max(voxel_density(state, i + counts[0] * (j + counts[1] * k)));
                            }
                        }
                    }
                    density[x + edge * (y + edge * z)] = value;
                }
            }
        }
        Ok(Arc::new(Self {
            method: PressureImplementation::JacobiPcgV1,
            step: usize::try_from(state.generation()).map_err(|_| "Voxel generation overflow")?,
            time: state.time(),
            seconds,
            edge,
            nonzero_tracer_cells: f.iter().filter(|&&v| v > 0.0).count(),
            density,
            report: None,
            particle_report: None,
            voxel: Some(VoxelPreview {
                report: sim.last_report(),
                solid_offset: offset.map(|fraction| fraction as f32),
                solid_bounds: state.solid_box().map(|solid| {
                    let (lo, hi) = solid.bounds();
                    [lo, hi]
                        .map(|planes| std::array::from_fn(|d| planes[d] as f32 / counts[d] as f32))
                }),
            }),
            material_color: Some([45, 125, 215]),
        }))
    }
    pub fn capture_particles(
        sim: &ParticleFluidSimulation,
        method: PressureImplementation,
        edge: usize,
        step: usize,
        seconds: f64,
        report: Option<ParticleStepReport>,
        color: [u8; 3],
    ) -> Result<Arc<Self>, String> {
        let count = voxel_count(edge)?;
        let mut density = Vec::new();
        density
            .try_reserve_exact(count)
            .map_err(|e| format!("Cannot allocate preview: {e}"))?;
        density.resize(count, 0_u8);
        let grid = sim.grid();
        let extent = std::array::from_fn::<_, 3, _>(|d| grid.upper()[d] - grid.origin()[d]);
        // Only the emitted material is highlighted. The initial surrounding
        // material still participates in every physical neighbor evaluation.
        for p in sim.particles().iter().filter(|p| p.material == 0) {
            let c = std::array::from_fn::<_, 3, _>(|d| {
                (p.position[d] - grid.origin()[d]) / extent[d] * edge as f64
            });
            let radius = std::array::from_fn::<_, 3, _>(|d| {
                // sqrt(3)/2 is the furthest nearest voxel center; retain a
                // visible sample even when a parcel lands on a voxel corner.
                (0.65 * sim.particle_spacing() / extent[d] * edge as f64).max(0.9)
            });
            let lo = std::array::from_fn::<_, 3, _>(|d| {
                ((c[d] - radius[d]).floor() as usize).min(edge - 1)
            });
            let hi = std::array::from_fn::<_, 3, _>(|d| {
                ((c[d] + radius[d]).ceil() as usize).min(edge - 1)
            });
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    for x in lo[0]..=hi[0] {
                        let distance = (0..3)
                            .map(|d| (([x, y, z][d] as f64 + 0.5 - c[d]) / radius[d]).powi(2))
                            .sum::<f64>();
                        if distance < 1.0 {
                            let value = ((1.0 - distance) * 255.0).round() as u8;
                            let i = x + edge * (y + edge * z);
                            density[i] = density[i].max(value);
                        }
                    }
                }
            }
        }
        let occupied = density.iter().filter(|v| **v != 0).count();
        Ok(Arc::new(Self {
            method,
            step,
            time: sim.time(),
            seconds,
            edge,
            nonzero_tracer_cells: occupied,
            density,
            report: None,
            particle_report: report,
            voxel: None,
            material_color: Some(color),
        }))
    }
}
pub struct LiveHistory {
    pub inspector: super::inspector::Inspector,
    pub carrier_inspectors: Vec<super::inspector::Inspector>,
    tracks: Mutex<Vec<Vec<Arc<PreviewFrame>>>>,
    pub active_track: AtomicUsize,
    pub preview_edge: usize,
    pub planned_bytes: usize,
    max_frames: usize,
    voxel_payload_limit: Option<usize>,
    pub voxel_pause: Option<super::voxel_material_execution::VoxelPause>,
    pub voxel_solid: Option<rheon::SolidMask>,
    timing: Mutex<Option<(usize, usize, Instant)>>,
}
impl LiveHistory {
    #[cfg(test)]
    pub fn new(grid_edge: usize, steps: usize, tracks: usize) -> Result<Arc<Self>, String> {
        Self::with_budget(grid_edge, steps, tracks, HISTORY_BUDGET)
    }
    #[cfg(test)]
    pub fn plan(
        grid_edge: usize,
        steps: usize,
        tracks: usize,
        budget: usize,
    ) -> Result<PreviewPlan, String> {
        Self::plan_resolution(grid_edge, steps, tracks, budget, false)
    }
    pub fn plan_resolution(
        requested_edge: usize,
        steps: usize,
        tracks: usize,
        budget: usize,
        exact: bool,
    ) -> Result<PreviewPlan, String> {
        let frame_count = steps
            .checked_add(1)
            .and_then(|n| n.checked_mul(tracks))
            .ok_or("Preview budget overflow")?;
        if requested_edge == 0 || frame_count == 0 {
            return Err("Invalid preview settings".into());
        }
        if exact && requested_edge > MAX_PREVIEW_EDGE {
            return Err("Preview edge exceeds 10000".into());
        }
        let overhead = std::mem::size_of::<PreviewFrame>()
            + 2 * std::mem::size_of::<usize>()
            + std::mem::size_of::<Arc<PreviewFrame>>();
        // Preserve the previous adaptive default's 512-axis ceiling. Explicit
        // physical density requests have their own larger checked ceiling.
        let mut edge = requested_edge.min(if exact { MAX_PREVIEW_EDGE } else { 512 });
        loop {
            let bytes = voxel_count(edge)?
                .checked_add(overhead)
                .and_then(|n| frame_count.checked_mul(n));
            if let Some(bytes) = bytes.filter(|&n| n <= budget) {
                return Ok(PreviewPlan { edge, bytes });
            }
            if exact {
                return Err(format!(
                    "Exact preview {edge}³ for {frame_count} frames needs {} bytes; timeline budget {budget} bytes. Reduce preview density, horizon or tracks, or raise the timeline budget",
                    bytes.map_or_else(|| "more than addressable".into(), |n| n.to_string())
                ));
            }
            if edge == 1 {
                return Err("Requested timeline exceeds the preview budget".into());
            }
            edge -= 1;
        }
    }
    #[cfg(test)]
    pub fn with_budget(
        grid_edge: usize,
        steps: usize,
        tracks: usize,
        budget: usize,
    ) -> Result<Arc<Self>, String> {
        Self::with_resolution(grid_edge, steps, tracks, budget, false)
    }
    pub fn with_resolution(
        grid_edge: usize,
        steps: usize,
        tracks: usize,
        budget: usize,
        exact: bool,
    ) -> Result<Arc<Self>, String> {
        let plan = Self::plan_resolution(grid_edge, steps, tracks, budget, exact)?;
        let mut storage = Vec::new();
        for _ in 0..tracks {
            let mut track = Vec::new();
            track
                .try_reserve_exact(steps + 1)
                .map_err(|e| format!("Cannot allocate timeline: {e}"))?;
            storage.push(track);
        }
        Ok(Arc::new(Self {
            inspector: super::inspector::Inspector::default(),
            carrier_inspectors: (0..tracks)
                .map(|_| super::inspector::Inspector::default())
                .collect(),
            tracks: Mutex::new(storage),
            active_track: AtomicUsize::new(0),
            preview_edge: plan.edge,
            planned_bytes: plan.bytes,
            max_frames: steps + 1,
            voxel_payload_limit: None,
            voxel_pause: None,
            voxel_solid: None,
            timing: Mutex::new(None),
        }))
    }
    pub fn with_voxel_resolution(
        edge: usize,
        steps: usize,
        budget: usize,
        exact: bool,
        solid: Option<rheon::SolidMask>,
    ) -> Result<Arc<Self>, String> {
        // Additional owner/default-Inspector metadata reserve, beyond the old
        // nominal frame plan. Dynamic selected fields have separate budgets.
        let geometry_bytes = solid.as_ref().map_or(0, rheon::SolidMask::allocated_bytes);
        let frame_budget = budget
            .checked_sub(8192 + geometry_bytes)
            .ok_or("Voxel history metadata budget")?;
        let mut owner = Self::with_resolution(edge, steps, 1, frame_budget, exact)?;
        let h = Arc::get_mut(&mut owner).ok_or("Voxel history owner shared before admission")?;
        let tracks = h.tracks.get_mut().map_err(|_| "Timeline owner failed")?;
        let base = Self::storage_capacity(tracks, h.carrier_inspectors.capacity())?;
        let future = (steps + 1)
            .checked_mul(
                voxel_count(h.preview_edge)?
                    + std::mem::size_of::<PreviewFrame>()
                    + 2 * std::mem::size_of::<usize>(),
            )
            .and_then(|n| n.checked_add(base + geometry_bytes))
            .ok_or("Voxel history capacity overflow")?;
        if future > budget {
            return Err("Voxel history actual slots exceed budget".into());
        }
        h.planned_bytes = future;
        h.voxel_payload_limit = Some(budget);
        h.voxel_pause = Some(Default::default());
        h.voxel_solid = solid;
        Ok(owner)
    }
    fn storage_capacity(
        tracks: &Vec<Vec<Arc<PreviewFrame>>>,
        inspectors: usize,
    ) -> Result<usize, String> {
        let base = tracks
            .capacity()
            .checked_mul(std::mem::size_of::<Vec<Arc<PreviewFrame>>>())
            .and_then(|n| {
                inspectors
                    .checked_mul(std::mem::size_of::<super::inspector::Inspector>())
                    .and_then(|i| n.checked_add(i))
            })
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>() + 4096))
            .ok_or("Voxel history capacity overflow")?;
        tracks.iter().try_fold(base, |n, frames| {
            let mut n = frames
                .capacity()
                .checked_mul(std::mem::size_of::<Arc<PreviewFrame>>())
                .and_then(|c| n.checked_add(c))
                .ok_or("Voxel history capacity overflow")?;
            for f in frames {
                n = n
                    .checked_add(f.density.capacity())
                    .and_then(|n| {
                        n.checked_add(
                            std::mem::size_of::<PreviewFrame>() + 2 * std::mem::size_of::<usize>(),
                        )
                    })
                    .ok_or("Voxel history capacity overflow")?;
            }
            Ok(n)
        })
    }
    /// Actual retained preview and selected numerical payload, independent of its original budget.
    pub fn retained_payload_bytes(&self) -> Result<usize, String> {
        let tracks = self.tracks.lock().map_err(|_| "Timeline owner failed")?;
        let mut bytes = Self::storage_capacity(&tracks, self.carrier_inspectors.capacity())?;
        bytes = bytes
            .checked_add(
                self.voxel_solid
                    .as_ref()
                    .map_or(0, rheon::SolidMask::allocated_bytes),
            )
            .ok_or("History solid occupancy capacity overflow")?;
        bytes = bytes
            .checked_add(self.inspector.retained_payload_bytes()?)
            .ok_or("History payload overflow")?;
        for inspector in &self.carrier_inspectors {
            bytes = bytes
                .checked_add(inspector.retained_payload_bytes()?)
                .ok_or("History payload overflow")?;
        }
        Ok(bytes)
    }
    pub fn publish(&self, track: usize, frame: Arc<PreviewFrame>) -> Result<(), String> {
        let mut tracks = self.tracks.lock().map_err(|_| "Timeline owner failed")?;
        if let Some(limit) = self.voxel_payload_limit {
            let expected = voxel_count(self.preview_edge)?;
            let bytes = Self::storage_capacity(&tracks, self.carrier_inspectors.capacity())?
                .checked_add(frame.density.capacity())
                .and_then(|n| {
                    n.checked_add(
                        self.voxel_solid
                            .as_ref()
                            .map_or(0, rheon::SolidMask::allocated_bytes),
                    )
                })
                .and_then(|n| {
                    n.checked_add(
                        std::mem::size_of::<PreviewFrame>() + 2 * std::mem::size_of::<usize>(),
                    )
                })
                .ok_or("Voxel history capacity overflow")?;
            if frame.voxel.is_none() || frame.density.len() != expected || bytes > limit {
                return Err("Voxel preview shape or actual-capacity budget mismatch".into());
            }
        }
        let frames = tracks.get_mut(track).ok_or("Unknown timeline track")?;
        if frame.edge != self.preview_edge
            || frame.step != frames.len()
            || frames.len() >= self.max_frames
        {
            return Err("Preview sequence or budget mismatch".into());
        }
        frames.push(frame);
        self.active_track.store(track, Ordering::Relaxed);
        Ok(())
    }
    pub fn begin_step(&self, track: usize, step: usize) -> Result<(), String> {
        *self.timing.lock().map_err(|_| "Step timing owner failed")? =
            Some((track, step, Instant::now()));
        Ok(())
    }
    pub fn end_step(&self) -> Result<(), String> {
        *self.timing.lock().map_err(|_| "Step timing owner failed")? = None;
        Ok(())
    }
    pub fn timing(&self) -> Option<(usize, usize, f64)> {
        self.timing.lock().ok().and_then(|t| {
            t.map(|(track, step, start)| (track, step, start.elapsed().as_secs_f64()))
        })
    }
    /// Copy only accepted endpoint times and one load per interval. The
    /// caller draws after the lock is released. Entry i belongs to step i+1.
    pub(super) fn load_history(&self, track: usize, metric: LoadMetric) -> Option<Vec<(f64, f64)>> {
        let tracks = self.tracks.lock().ok()?;
        let frames = tracks.get(track)?.get(1..)?;
        let mut samples = Vec::new();
        samples.try_reserve_exact(frames.len()).ok()?;
        for frame in frames {
            let report = frame.voxel.as_ref()?.report.as_ref()?;
            let value = match metric {
                LoadMetric::Force(axis) => {
                    let load = report.solid_load?;
                    load.pressure.force_n.get(axis)? + load.viscosity.force_n.get(axis)?
                }
                LoadMetric::PeakShear => report.viscosity.cut_wall_shear?.peak_magnitude_pa,
                LoadMetric::PeakYPlus => report.viscosity.cut_wall_shear?.y_plus?.peak,
            };
            if !value.is_finite() {
                return None;
            }
            samples.push((report.time, value));
        }
        Some(samples)
    }

    pub fn view(
        &self,
        track: usize,
        selected: usize,
        follow: bool,
    ) -> Result<(usize, Option<Arc<PreviewFrame>>), String> {
        let tracks = self.tracks.lock().map_err(|_| "Timeline owner failed")?;
        let frames = tracks.get(track).ok_or("Unknown timeline track")?;
        let index = if follow {
            frames.len().saturating_sub(1)
        } else {
            selected.min(frames.len().saturating_sub(1))
        };
        Ok((frames.len(), frames.get(index).cloned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voxel_material_preview_samples_periodic_motion_across_the_seam() {
        let indices = |x, shift| {
            body_window(x, 4, 4, shift)
                .map(|i| i % 4)
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(0, 0.0), [0]);
        assert_eq!(indices(0, 1.0), [3]);
        assert_eq!(indices(0, 0.5), [3, 0]);
        assert_eq!(indices(3, 3.5), [3, 0]);
    }
    #[test]
    fn explicit_preview_counts_density_and_serialization_are_independent() {
        let a = PreviewResolution::CellsPerMetre(1000);
        assert_eq!(a.edge(0.016, 32).unwrap(), 16);
        assert!(
            a.edge(0.0171, 32)
                .unwrap_err()
                .contains("above the 1000/m limit")
        );
        assert_eq!(
            PreviewResolution::CellsPerMetre(500)
                .edge(0.0171, 32)
                .unwrap(),
            9
        );
        assert_eq!(a.edge(0.032, 32).unwrap(), 32);
        for count in 1..=64 {
            assert_eq!(a.edge(count as f64 / 1000.0, 32).unwrap(), count);
        }
        assert!(PreviewResolution::Edge(17).edge(0.016, 32).is_err());
        assert!(
            PreviewResolution::CellsPerMetre(1001)
                .edge(0.016, 32)
                .is_err()
        );
        for value in [
            PreviewResolution::Adaptive,
            a,
            PreviewResolution::Edge(10000),
        ] {
            let bytes = serde_json::to_vec(&value).unwrap();
            assert_eq!(
                serde_json::from_slice::<PreviewResolution>(&bytes).unwrap(),
                value
            );
        }
        assert_eq!(
            PreviewResolution::Edge(10000).edge(10.0, 32).unwrap(),
            10000
        );
        assert!(PreviewResolution::Edge(10001).edge(0.016, 32).is_err());
        assert!(
            LiveHistory::plan_resolution(10000, 1, 1, HISTORY_BUDGET, true)
                .unwrap_err()
                .contains("Exact preview 10000³")
        );
        assert!(LiveHistory::plan_resolution(16, usize::MAX, 1, HISTORY_BUDGET, true).is_err());
        let exact = LiveHistory::plan_resolution(16, 2, 2, HISTORY_BUDGET, true).unwrap();
        assert_eq!(exact.edge, 16);
        assert!(LiveHistory::plan_resolution(16, 2, 2, exact.bytes - 1, true).is_err());
        assert_eq!(
            LiveHistory::plan_resolution(16, 2, 2, exact.bytes, true)
                .unwrap()
                .bytes,
            exact.bytes
        );
        assert!(LiveHistory::plan_resolution(usize::MAX, 1, 1, HISTORY_BUDGET, true).is_err());
    }
    #[test]
    fn finer_nondivisible_preview_has_no_holes_and_does_not_change_numerical_state() {
        let grid = rheon::GridGeometry::at_cell_density([8; 3], 1000, [0.0; 3]).unwrap();
        let mut sim = rheon::Simulation::new(
            grid,
            rheon::SimulationConfig {
                density: 1.0,
                memory_limit: 1024 * 1024,
                pressure: rheon::PressureSettings {
                    relative_residual: 1e-9,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-7,
                    max_iterations: 2000,
                },
                actual_divergence_limit: 1e-5,
                max_courant: 1.0,
            },
        )
        .unwrap();
        sim.step(
            0.001,
            Some(rheon::SmokeSource {
                lower: [0.0; 3],
                upper: [0.008; 3],
                tracer_rate: 2.0,
                vertical_acceleration: 0.0,
            }),
            |_| false,
        )
        .unwrap();
        let before = sim.state().tracer.to_vec();
        for edge in [5, 8, 11] {
            let frame = PreviewFrame::capture(&sim, edge, 1, 0.0, None).unwrap();
            assert_eq!(frame.density.len(), edge.pow(3));
            assert!(
                frame
                    .density
                    .iter()
                    .all(|&v| v == frame.density[0] && v > 0)
            );
            assert_eq!(frame.nonzero_tracer_cells, 512);
            assert_eq!(sim.state().tracer, before);
        }
        assert!(PreviewFrame::capture(&sim, usize::MAX, 1, 0.0, None).is_err());
    }
    #[test]
    fn previews_above_128_are_real_and_long_timelines_obey_the_selected_budget() {
        let short = LiveHistory::new(256, 1, 1).unwrap();
        assert_eq!(short.preview_edge, 256);
        assert!(short.planned_bytes <= HISTORY_BUDGET);
        let small = LiveHistory::plan(256, 1024, 1, HISTORY_BUDGET).unwrap();
        let large = LiveHistory::plan(256, 1024, 1, 3072 * 1024 * 1024).unwrap();
        assert!(small.edge < 128);
        assert!(large.edge >= 128 && large.edge > small.edge);
        assert!(large.bytes <= 3072 * 1024 * 1024);
        assert!(LiveHistory::plan(512, usize::MAX, 1, HISTORY_BUDGET).is_err());
    }
    #[test]
    fn occupancy_counts_numerical_cells_even_below_the_preview_threshold() {
        let grid = rheon::GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
        let mut sim = rheon::Simulation::new(
            grid,
            rheon::SimulationConfig {
                density: 1.0,
                memory_limit: 1024 * 1024,
                pressure: rheon::PressureSettings {
                    relative_residual: 1e-9,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-7,
                    max_iterations: 2000,
                },
                actual_divergence_limit: 1e-5,
                max_courant: 1.0,
            },
        )
        .unwrap();
        let report = sim
            .step(
                0.02,
                Some(rheon::SmokeSource {
                    lower: [0.25; 3],
                    upper: [0.75; 3],
                    tracer_rate: 1e-20,
                    vertical_acceleration: 0.0,
                }),
                |_| false,
            )
            .unwrap();
        let frame = PreviewFrame::capture(&sim, 4, 1, 0.01, Some(report)).unwrap();
        assert!(frame.density.iter().all(|v| *v == 0));
        assert_eq!(frame.nonzero_tracer_cells, 64);
    }
    #[test]
    fn long_comparisons_keep_every_step_with_a_bounded_preview_resolution() {
        let h = LiveHistory::new(128, 10000, 2).unwrap();
        assert!(h.preview_edge < 32);
        assert!(h.planned_bytes <= HISTORY_BUDGET);
    }
    #[test]
    fn scrubbing_does_not_follow_new_frames_and_rejects_out_of_order_publication() {
        let h = LiveHistory::new(4, 4, 1).unwrap();
        let make = |step| {
            Arc::new(PreviewFrame {
                method: PressureImplementation::default(),
                step,
                time: step as f64 * 0.02,
                seconds: 0.01,
                edge: 4,
                nonzero_tracer_cells: if step == 0 { 0 } else { 64 },
                density: vec![step as u8; 64],
                report: None,
                particle_report: None,
                voxel: None,
                material_color: None,
            })
        };
        h.publish(0, make(0)).unwrap();
        h.publish(0, make(1)).unwrap();
        let (_, selected) = h.view(0, 0, false).unwrap();
        h.publish(0, make(2)).unwrap();
        assert_eq!(selected.unwrap().step, 0);
        assert_eq!(h.view(0, 0, true).unwrap().1.unwrap().step, 2);
        assert!(h.publish(0, make(4)).is_err());
        assert_eq!(h.view(0, 1, false).unwrap().1.unwrap().step, 1);
    }
}
