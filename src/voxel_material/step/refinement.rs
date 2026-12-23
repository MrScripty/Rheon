//! A global MAC solve supplies normal fluxes to a finer wall grid.
//! Optionally feed fine momentum and pressure into that global solve.
//! Both candidates must pass their own gates and the interface audit.
mod energy;
pub use energy::{RefinedEnergy, RefinedEnergyStage};
mod feedback;
mod momentum;
mod stress;
pub use momentum::RefinedOpenMomentum;
mod open;
mod periodic;
mod pressure;
mod seed;
pub use pressure::{MatchedPressure, MomentTransfer, NormalPressure, SubfacePressure};
pub(super) use seed::sample_faces;
use seed::seed_periodic;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod pressure_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod reflux_tests;
mod transfer;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod viscous_edges;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod viscous_tests;
use super::{
    MAX_STEP_ATTEMPTS, TransportWorkspace, VoxelMaterialError as Error, VoxelMaterialPhysics,
    VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    VoxelMaterialState as State, VoxelMaterialStepReport as Report, check_limit, checked, divide,
    multiply, retry_timestep, roundoff,
};
use crate::voxel_material::transport::InterfaceAdvection;
use crate::voxel_material::{InterfaceViscosity, ViscosityReport, viscosity::InterfaceStrain};
use crate::{
    Axis, CutCellGeometry, GridGeometry,
    voxel_material::{OpenExchange, TransportReport, allocate, sum, supports_counts},
};

/// The refined region in parent cell coordinates, high end exclusive.
/// Fine cell spacing is exactly half the parent spacing on each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WallBlock {
    low: [usize; 3],
    high: [usize; 3],
}

impl WallBlock {
    /// Cover all wet cells incident to the body and a buffer of full cells.
    /// Touching a physical boundary brings both ends of that axis into the
    /// block, preserving wall conditions and paired periodic seams.
    pub fn around(cut: &CutCellGeometry, padding: usize) -> Result<Self, Error> {
        if !(2..=crate::voxel_material::MAX_VOXEL_AXIS_CELLS).contains(&padding) {
            return Err(Error::InvalidRefinementPadding);
        }
        Self::cover(cut, [padding; 3])
    }
    fn cover(cut: &CutCellGeometry, padding: [usize; 3]) -> Result<Self, Error> {
        let grid = cut.geometry();
        let n = grid.counts();
        let mut low = n;
        let mut high = [0; 3];
        for wall in cut.walls() {
            let q = super::coordinate(grid, wall.cell);
            for d in 0..3 {
                low[d] = low[d].min(q[d]);
                high[d] = high[d].max(q[d] + 1);
            }
        }
        for d in 0..3 {
            if low[d] <= padding[d] || n[d] - high[d] <= padding[d] {
                low[d] = 0;
                high[d] = n[d];
            } else {
                low[d] -= padding[d];
                high[d] += padding[d];
            }
        }
        let block = Self { low, high };
        block.grid(grid)?;
        Ok(block)
    }

    pub fn lower(&self) -> [usize; 3] {
        self.low
    }
    pub fn upper(&self) -> [usize; 3] {
        self.high
    }
    pub fn fine_counts(&self) -> [usize; 3] {
        std::array::from_fn(|d| 2 * (self.high[d] - self.low[d]))
    }

    fn grid(self, parent: &GridGeometry) -> Result<GridGeometry, Error> {
        let spacing = parent.spacing();
        let origin = std::array::from_fn(|d| parent.origin()[d] + self.low[d] as f64 * spacing[d]);
        let grid = GridGeometry::new(
            self.fine_counts().map(|n| n as u64),
            spacing.map(|h| 0.5 * h),
            origin,
        )
        .map_err(|_| Error::GeometryMismatch)?;
        if !supports_counts(&grid) {
            return Err(Error::UnsupportedCounts);
        }
        Ok(grid)
    }

    pub(in crate::voxel_material) fn contains(self, p: [usize; 3]) -> bool {
        (0..3).all(|d| (self.low[d]..self.high[d]).contains(&p[d]))
    }

    pub(in crate::voxel_material) fn children(self, axis: Axis, p: [usize; 3]) -> [[usize; 3]; 4] {
        let d = axis.index();
        std::array::from_fn(|k| {
            let mut q = std::array::from_fn(|c| 2 * (p[c] - self.low[c]));
            q[(d + 1) % 3] += k % 2;
            q[(d + 2) % 3] += k / 2;
            q
        })
    }

    // Each parent face maps to a disjoint group of four child faces.
    pub(in crate::voxel_material) fn visit(
        self,
        mut visit: impl FnMut(Axis, [usize; 3], [[usize; 3]; 4]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for axis in Axis::ALL {
            let d = axis.index();
            if self.low[d] == 0 {
                continue;
            }
            let a = (d + 1) % 3;
            let b = (d + 2) % 3;
            for plane in [self.low[d], self.high[d]] {
                for j in self.low[b]..self.high[b] {
                    for i in self.low[a]..self.high[a] {
                        let mut p = [0; 3];
                        p[d] = plane;
                        p[a] = i;
                        p[b] = j;
                        visit(axis, p, self.children(axis, p))?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Interface<'a> {
    block: WallBlock,
    parent: &'a State,
    flux: &'a TransportWorkspace,
}
impl Interface<'_> {
    fn open_area(state: &State, axis: Axis, face: usize) -> Result<f64, Error> {
        if let Some(cut) = state.cut_cell_geometry() {
            return Ok(cut.open_areas(axis)[face]);
        }
        let h = state.grid.spacing();
        let d = axis.index();
        multiply(h[(d + 1) % 3], h[(d + 2) % 3])
    }

    fn rate(&self, axis: Axis, p: [usize; 3]) -> f64 {
        self.flux
            .volume_rates(axis, self.parent.grid.face_unchecked(axis, p))
            .0
    }

    // Minmod transverse reconstruction in flux units. The four offsets
    // are +/- a quarter cell in each direction and average to zero.
    fn slope(&self, axis: Axis, p: [usize; 3], b: usize) -> f64 {
        let n = self.parent.grid.counts()[b];
        if !self.parent.periodic.0[b] && (p[b] == 0 || p[b] + 1 == n) {
            return 0.;
        }
        let mut lo = p;
        let mut hi = p;
        lo[b] = self.parent.periodic.previous(b, p[b], n);
        hi[b] = self.parent.periodic.next(b, p[b], n);
        let q = self.rate(axis, p);
        let backward = q - self.rate(axis, lo);
        let forward = self.rate(axis, hi) - q;
        if backward.signum() == forward.signum() {
            backward.abs().min(forward.abs()).copysign(backward)
        } else {
            0.
        }
    }

    fn split(&self, axis: Axis, p: [usize; 3]) -> Result<[f64; 4], Error> {
        let d = axis.index();
        let q = self.rate(axis, p);
        let a = 0.25 * self.slope(axis, p, (d + 1) % 3);
        let b = 0.25 * self.slope(axis, p, (d + 2) % 3);
        let mut rates = [0.; 4];
        for (rate, delta) in rates.iter_mut().zip([-a - b, a - b, b - a, a + b]) {
            *rate = multiply(0.25, checked(q + delta)?)?;
        }
        Ok(rates)
    }

    fn impose(self, state: &mut State) -> Result<(), Error> {
        self.impose_offsets(state, None, false).map(|_| ())
    }

    // Preserve the mean closed parent flux even when a tile carries
    // counterflow. All four artificial subfaces have identical wet area.
    fn impose_offsets(
        self,
        state: &mut State,
        offsets: Option<pressure::Offsets<'_>>,
        balanced: bool,
    ) -> Result<Option<f64>, Error> {
        let closed = state.open.is_empty();
        let correction = balanced
            .then(|| pressure::moments(self, state, offsets))
            .transpose()?;
        let mut peak = 0_f64;
        let mut total = 0_f64;
        let mut low = 0_f64;
        self.block.visit(|axis, p, children| {
            let d = axis.index();
            let sign = if p[d] == self.block.low[d] { -1. } else { 1. };
            let rates = if let Some(source) = offsets {
                let ids = children.map(|q| state.grid.face_unchecked(axis, q));
                let deviations = pressure::deviations(ids.map(|i| source.speeds[d][i]))?;
                let mean = multiply(0.25, self.rate(axis, p))?;
                let mut rates = [mean; 4];
                for k in 0..4 {
                    let area = Self::open_area(state, axis, ids[k])?;
                    rates[k] = checked(mean + multiply(area, deviations[k])?)?;
                }
                rates
            } else {
                self.split(axis, p)?
            };
            let changes = match &correction {
                Some(c) => c.change(self.block, axis, p, children[0])?,
                None => [0.; 4],
            };
            for ((child, rate), change) in children.into_iter().zip(rates).zip(changes) {
                let i = state.grid.face_unchecked(axis, child);
                let area = Self::open_area(state, axis, i)?;
                let speed = divide(rate, area)?;
                state.velocity[d][i] = if change == 0. {
                    speed
                } else {
                    checked(speed - change)?
                };
                peak = peak.max(change.abs());
                if closed {
                    // Sum the represented fluxes, including rounding in
                    // converting each split volume rate to a face speed.
                    let q = sign * multiply(area, state.velocity[d][i])?;
                    let next = checked(total + q)?;
                    let delta = if total.abs() >= q.abs() {
                        (total - next) + q
                    } else {
                        (q - next) + total
                    };
                    low = checked(low + delta)?;
                    total = next;
                }
            }
            Ok(())
        })?;
        let mut excess = checked(total + low)?;
        if excess == 0. {
            return Ok(correction.map(|_| peak));
        }
        // The pressure correction can be tiny compared with through-flow.
        // Round the prescribed speeds together, preserving each tile within
        // the existing flux audit. Never adjust a physical boundary or RHS.
        self.block.visit(|axis, p, children| {
            if excess == 0. {
                return Ok(());
            }
            let d = axis.index();
            let sign = if p[d] == self.block.low[d] { -1. } else { 1. };
            for child in children {
                let i = state.grid.face_unchecked(axis, child);
                let area = Self::open_area(state, axis, i)?;
                let u = &mut state.velocity[d][i];
                let limit = 8. * f64::EPSILON * u.abs();
                let delta = divide(excess, area)?.clamp(-limit, limit);
                let next = checked(*u - sign * delta)?;
                let residual =
                    checked(excess + sign * (multiply(area, next)? - multiply(area, *u)?))?;
                if residual.abs() < excess.abs() {
                    excess = residual;
                    *u = next;
                }
            }
            Ok(())
        })?;
        Ok(correction.map(|_| peak))
    }

    // All nested fluxes, including pressure openings adjusted on
    // expansion, use the same budget even in the presence of counterflow.
    fn tile_error(
        self,
        child: &State,
        axis: Axis,
        p: [usize; 3],
        children: [[usize; 3]; 4],
        stage: &'static str,
    ) -> Result<f64, Error> {
        Self::check_tile(child, axis, children, self.rate(axis, p), stage)
    }

    fn check_tile(
        child: &State,
        axis: Axis,
        children: [[usize; 3]; 4],
        expected: f64,
        stage: &'static str,
    ) -> Result<f64, Error> {
        let mut rates = [0.; 4];
        for (q, rate) in children.into_iter().zip(&mut rates) {
            let i = child.grid.face_unchecked(axis, q);
            *rate = multiply(Self::open_area(child, axis, i)?, child.velocity(axis)[i])?;
        }
        let actual = checked(sum(rates.into_iter())? - expected)?.abs();
        let budget = roundoff(32, expected.abs() + sum(rates.into_iter().map(f64::abs))?)?;
        if actual > budget {
            return Err(Error::Balance {
                stage,
                actual,
                budget,
            });
        }
        Ok(actual)
    }

    fn check(self, child: &State, two_way: bool) -> Result<(f64, [f64; 3]), Error> {
        let mut maximum = 0_f64;
        let mut mismatch = [0_f64; 3];
        self.block.visit(|axis, p, children| {
            let actual = self.tile_error(child, axis, p, children, "nested face volume flux")?;
            maximum = maximum.max(actual);

            // Sample one coarse cell inward. The artificial boundary
            // itself would always agree. Padding keeps these faces wet.
            let d = axis.index();
            let low = p[d] == self.block.low[d];
            let mut inner = p;
            inner[d] = if low { p[d] + 1 } else { p[d] - 1 };
            let coarse = self.parent.velocity(axis)[self.parent.grid.face_unchecked(axis, inner)];
            let samples = self.block.children(axis, inner).map(|q| {
                let i = child.grid.face_unchecked(axis, q);
                (child.velocity(axis)[i], i)
            });
            let mean = sum(samples.into_iter().map(|(u, _)| 0.25 * u))?;
            mismatch[d] = mismatch[d].max(checked(coarse - mean)?.abs());
            // With feedback the mean may agree by construction. Measure
            // unresolved transverse variation against the same limited
            // reconstruction used to supply the next boundary.
            if two_way {
                for ((u, i), q) in samples.into_iter().zip(self.split(axis, inner)?) {
                    let area = Self::open_area(child, axis, i)?;
                    mismatch[d] = mismatch[d].max(checked(u - divide(q, area)?)?.abs());
                }
            }
            Ok(())
        })?;
        Ok((maximum, mismatch))
    }
}

/// Independent reports at one common accepted time. Use the fine loads
/// for the resolved body. Never add the two overlapping grids' loads.
#[derive(Clone, Copy, Debug)]
pub struct RefinedStepReport {
    /// In shared viscosity mode on a partial grid the coarse viscous
    /// report covers the exterior only and its solid load is absent.
    pub coarse: Report,
    /// Joint viscous stage for a partial block with shared stress enabled.
    pub interface_viscosity: Option<InterfaceViscosity>,
    pub fine: Report,
    /// Physical opening transfers for this interval, indexed by axis
    /// and low/high side. Use the fine flux on the covered portion and
    /// the coarse flux elsewhere. Excludes all artificial interfaces.
    pub composite_open_exchange: [[OpenExchange; 2]; 3],
    /// Extra parent and child projection pairs on the accepted attempt.
    /// Zero after startup or when no initial exchange was needed.
    pub startup_passes: u8,
    /// Additional projection pairs after a step size or block change,
    /// or while the previous interval included an inlet ramp.
    /// Counted separately from the initial pressure exchanges.
    pub refresh_passes: u8,
    /// Additional pairs used to update the pressure force on shared faces.
    pub pressure_passes: u8,
    /// Largest remaining pressure correction on a shared normal velocity.
    /// Absent for one-way runs or a full-domain child.
    pub pressure_residual_max_m_s: Option<f64>,
    /// Area-weighted RMS of the same residual over parent interface faces.
    pub pressure_residual_rms_m_s: Option<f64>,
    /// Sum over tiles of the missing normal pressure impulse in N·s,
    /// oriented in world coordinates. Opposite errors can cancel.
    pub pressure_impulse_residual_ns: Option<[f64; 3]>,
    /// Target and applied mean pressure impulses and the work of their
    /// difference. Available under the same conditions as the residual.
    pub normal_pressure: Option<NormalPressure>,
    /// Redistribution between neighbouring coarse velocities. Present only
    /// with [RefinedCutCells::enable_matched_subface_pressure]. This impulse
    /// is recorded separately from the shared normal pressure impulse.
    pub matched_pressure: Option<MatchedPressure>,
    /// Adjacent pressure work minus that of the shared pressure impulse
    /// in J, using the final fine normal velocities. Includes within-tile
    /// pressure and velocity covariance. The moment method also removes
    /// the work of the tangential impulse on the coarse staggered masses.
    /// Matched pressure also subtracts the work of the redistribution.
    /// See [MomentTransfer::paired_residual_j] for the transformed metric.
    pub pressure_work_residual_j: Option<f64>,
    /// Fine normal pressure iteration and work, when explicitly enabled
    /// on a partial block. The work above includes the remaining trace
    /// and residual work after subtracting the actual applied impulses.
    pub subface_pressure: Option<SubfacePressure>,
    /// Largest change to a parent predictor speed in any feedback pass.
    /// None for one-way operation or when the fine grid spans the domain.
    pub feedback_max_m_s: Option<f64>,
    /// Maximum per parent face, compared with its closed transport flux.
    pub interface_flux_error_m3_s: f64,
    /// Maximum correction to the projected parent flux during flux closure.
    pub parent_flux_correction_m3_s: f64,
    /// Maximum normal speed discrepancy one coarse cell inside the
    /// interface. Two-way runs also compare each fine subface with
    /// the limited coarse reconstruction. Zero on whole axes.
    pub boundary_discrepancy_m_s: [f64; 3],
    /// Largest absolute divergence immediately after spatial transfer.
    /// None when the block did not change in this step.
    pub transfer_divergence_s_inv: Option<f64>,
    /// Composite fluid momentum immediately after minus immediately
    /// before spatial transfer, in N·s. None for a fixed extent.
    /// A component may retain a residual with no transverse interface
    /// or complete periodic line available in the new shell.
    pub transfer_momentum_change_ns: Option<[f64; 3]>,
    /// Requested tolerance still exceeded at the user-selected padding cap.
    pub padding_limited: [bool; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViscousCoupling {
    Local,
    Shared(InterfaceStrain),
}

enum StepAudit<'a, 'observer> {
    None,
    Open(&'a mut momentum::Audit),
    Periodic(&'a mut energy::Audit<'observer>),
}

#[derive(Clone, Copy)]
struct FeedbackPasses {
    startup: u8,
    refresh: u8,
    pressure: pressure::Iterations,
    shared_advection: bool,
    trace: InterfaceAdvection,
    viscosity: ViscousCoupling,
}

/// Stationary nesting with one-way boundary data by default.
pub struct RefinedCutCells {
    parent: Simulation,
    child: Simulation,
    block: WallBlock,
    device_bytes: usize,
    device_limit: usize,
    padding: [usize; 3],
    fixed_cut_slab: bool,
    growth: Option<Growth>,
    two_way: Option<FeedbackPasses>,
    last: Option<RefinedStepReport>,
}

#[derive(Clone, Copy)]
struct Growth {
    max_padding: usize,
    tolerance: f64,
}

impl RefinedCutCells {
    /// Consume a new pure-fluid cut simulation. All open reservoirs must
    /// supply the same phase, including pressure faces during backflow.
    /// A fine region reaching a velocity inlet also spans a pressure
    /// boundary axis. The parent configuration's
    /// memory limit covers both grids and construction scratch. The device
    /// limit covers both pressure and optional bulk workspaces together.
    pub fn new(parent: Simulation, padding: usize, device_limit: usize) -> Result<Self, Error> {
        Self::new_cut(parent, padding, device_limit, None)
    }

    fn new_cut(
        mut parent: Simulation,
        padding: usize,
        device_limit: usize,
        slab: Option<Axis>,
    ) -> Result<Self, Error> {
        let state = parent.state();
        let cut = state
            .cut_cell_geometry()
            .ok_or(Error::UnsupportedWallRefinement)?;
        let phase = state.liquid_fraction()[0];
        if state.generation() != 0
            || state.uses_wall_strips()
            || state.solid_frame().is_some()
            || parent.response.is_some()
            || state
                .open
                .0
                .iter()
                .flatten()
                .flatten()
                .any(|face| face.inflow().liquid_fraction != phase)
            || parent.thermal.is_some()
            || parent.transport.diffusion.is_some()
            || (phase != 0. && phase != 1.)
            || state
                .liquid_fraction()
                .iter()
                .zip(cut.fluid_volumes())
                .any(|(&f, &v)| v > 0. && f != phase)
            || (!state.open.has_velocity_inlet()
                && state.velocity.iter().flatten().any(|&u| u != 0.))
        {
            return Err(Error::UnsupportedWallRefinement);
        }
        let mut block = WallBlock::around(cut, padding)?.with_pressure_axis(state, None)?;
        if let Some(axis) = slab {
            block.span_transverse(state, axis)?;
        }
        let (mut child, device_bytes) =
            Self::make_child(&parent, block, parent.allocated_bytes(), device_limit)?;
        if let Some(axis) = slab {
            block.check_slab_clearance(parent.state(), child.state(), axis)?;
        }
        open::seed(&mut parent, &mut child, block)?;
        Ok(Self {
            parent,
            child,
            block,
            device_bytes,
            device_limit,
            padding: [padding; 3],
            fixed_cut_slab: slab.is_some(),
            growth: None,
            two_way: None,
            last: None,
        })
    }

    fn make_child(
        parent: &Simulation,
        block: WallBlock,
        used_host: usize,
        device_limit: usize,
    ) -> Result<(Simulation, usize), Error> {
        let state = parent.state();
        let cut = state
            .cut_cell_geometry()
            .ok_or(Error::UnsupportedWallRefinement)?;
        let phase = state.liquid_fraction()[0];
        let grid = block.grid(state.geometry())?;
        let backend = parent.pressure_backend();
        let device = |grid: &GridGeometry| -> Result<usize, Error> {
            let bulk = if parent.uses_cuda_viscosity() {
                Simulation::cuda_viscosity_device_bytes(grid)?
            } else {
                0
            };
            backend
                .device_array_bytes(grid)?
                .checked_add(bulk)
                .ok_or(Error::CapacityOverflow)
        };
        let fine_device = device(&grid)?;
        let device_bytes = device(state.geometry())?
            .checked_add(fine_device)
            .ok_or(Error::CapacityOverflow)?;
        check_limit(device_bytes, device_limit)?;
        let limit = parent.config.memory_limit - used_host;
        let geometry = match cut.spanning_axis() {
            Some(axis) => {
                CutCellGeometry::from_periodic_prism(&grid, cut.source_mesh(), axis, limit)
            }
            None => CutCellGeometry::from_closed_mesh(&grid, cut.source_mesh(), limit),
        }
        .map_err(Error::RefinementGeometry)?;
        let cells = grid.cell_len();
        let seed_bytes = cells * size_of::<f64>();
        let minimum = if parent.uses_local_transport() {
            Simulation::minimum_payload_with_subcycled_cut_cells(&geometry, backend)?
        } else {
            Simulation::minimum_payload_with_cut_cells(&geometry, false, backend)?
        };
        let sample_bytes = if parent.uses_integrated_inlet_ramp() {
            Simulation::integrated_inlet_payload(&grid)?
        } else {
            0
        };
        let required = minimum
            .checked_add(parent.momentum_transport().additional_payload(&grid)?)
            .and_then(|n| n.checked_add(sample_bytes))
            .and_then(|n| n.checked_add(seed_bytes))
            .ok_or(Error::CapacityOverflow)?;
        check_limit(required, limit)?;
        let mut seed = allocate(cells)?;
        seed.fill(phase);
        let mut walls = state.no_slip_walls();
        let mut periodic = state.periodic_axes();
        let mut interface_phase = [None; 3];
        for d in 0..3 {
            if block.low[d] != 0 {
                interface_phase[d] = Some(phase);
                periodic[d] = false;
                walls.0[d] = [false; 2];
            }
        }
        let constructor = if parent.uses_local_transport() {
            Simulation::new_with_subcycled_cut_cells
        } else {
            Simulation::new_with_cut_cells
        };
        let mut child = constructor(
            grid,
            state.materials(),
            &seed,
            super::VoxelMaterialConfig {
                memory_limit: limit
                    .checked_sub(seed.capacity() * size_of::<f64>())
                    .ok_or(Error::CapacityOverflow)?,
                ..parent.config
            },
            VoxelMaterialPhysics {
                periodic_axes: periodic,
                no_slip_walls: walls,
                open_boundaries: block.physical_faces(parent.target_open_boundaries()),
                constituents: parent.constituents(),
                momentum_transport: parent.momentum_transport(),
                ..Default::default()
            },
            backend,
            &geometry,
        )?;
        if parent.inlet_ramp_duration_s().is_some() {
            child.inherit_ramp(parent)?;
            // Growth can expose physical openings part way through a ramp.
            // Transfer uses the accepted speeds, not the final targets.
            child.state.open = block.open_boundaries(state);
            child.candidate.open = child.state.open;
        }
        if let Some(rule) = state.prism_traction {
            child.configure_prism_traction(rule)?;
        }
        if state.uses_averaged_wall_traction() {
            child.enable_averaged_wall_traction()?;
        } else if state.uses_planar_wall_traction() {
            child.enable_planar_wall_traction()?;
        }
        child.state.interface_phase = interface_phase;
        child.candidate.interface_phase = interface_phase;
        if parent.uses_cuda_momentum() {
            child.enable_cuda_bulk(fine_device)?;
        } else if parent.uses_cuda_viscosity() {
            child.enable_cuda_viscosity(fine_device)?;
        }
        Ok((child, device_bytes))
    }

    /// Feed fine velocity and pressure into the global projection.
    /// Two provisional pressure exchanges supply the missing history
    /// on the first interval and two refresh it after a time step
    /// or block change, and through the first interval at constant
    /// speed after an inlet ramp. This matches normal volume rates
    /// at the interface. Growth also transfers fine pressure history
    /// and balances momentum in the new shell where its boundary
    /// conditions allow. Each transport stage exchanges advective
    /// momentum across the shared faces. For shared viscous stresses,
    /// also call [`Self::enable_viscous_coupling`].
    pub fn enable_two_way(&mut self) {
        self.enable_two_way_with_startup(2);
    }

    /// Like [`Self::enable_two_way`], with a fixed count of extra projection
    /// pairs at startup. Zero reproduces the lagged first step. These passes
    /// apply only to a partially covered, forced domain at generation zero.
    /// They do not advance the clock or repeat transport and viscosity.
    pub fn enable_two_way_with_startup(&mut self, passes: u8) {
        self.enable_two_way_with_passes(passes, 2);
    }

    /// Choose the number of extra projection pairs for startup and for
    /// changes in step size, block extent or inlet forcing. Each defaults to two.
    /// Zero skips that exchange and retains the original predictor
    /// restriction. A simultaneous resize and time step change triggers
    /// only one refresh. No extra work is done on a full-domain child.
    pub fn enable_two_way_with_passes(&mut self, startup: u8, refresh: u8) {
        self.enable_two_way_with_pressure_passes(startup, refresh, 0);
    }

    /// Also iterate the pressure force on the shared normal velocities.
    /// Each extra pass projects both grids in scratch, then updates the
    /// parent predictor for the adjacent half cells' pressure difference.
    /// Zero (the default) measures the pressure residual without applying
    /// a correction. This experimental fixed iteration count does not
    /// guarantee convergence. Monitor the residual and integrated loads.
    pub fn enable_two_way_with_pressure_passes(&mut self, startup: u8, refresh: u8, pressure: u8) {
        self.two_way = Some(FeedbackPasses {
            startup,
            refresh,
            pressure: pressure::Iterations::mean(pressure),
            shared_advection: true,
            trace: InterfaceAdvection::Standard,
            viscosity: ViscousCoupling::Local,
        });
    }

    /// Reproduce the earlier two-way studies with independent advection
    /// and pressure restriction alone. This comparison mode can lose
    /// tangential momentum across an artificial interface.
    pub fn enable_two_way_with_independent_advection(&mut self, startup: u8, refresh: u8) {
        self.two_way = Some(FeedbackPasses {
            startup,
            refresh,
            pressure: pressure::Iterations::mean(0),
            shared_advection: false,
            trace: InterfaceAdvection::Standard,
            viscosity: ViscousCoupling::Local,
        });
    }

    /// Iterate the four fine normal speeds on each interface tile along
    /// with the mean pressure force. Requires shared two-way advection
    /// and at least one pressure pass. Choosing a two-way configuration
    /// again resets this experimental option. Check the reported residuals
    /// and loads for convergence with the number of iterations.
    /// This restores the reconstructed coarse pressure slopes after either
    /// experimental alternative.
    pub fn enable_subface_pressure(&mut self) -> Result<(), Error> {
        self.select_subface_pressure(pressure::SubfaceMethod::Reconstructed)
    }

    /// Experimental alternative to [`Self::enable_subface_pressure`] with
    /// the same prerequisites. Each fine normal deviation responds to its
    /// pressure relative to the fine tile mean over a quarter coarse cell.
    /// This keeps the mean impulse and makes the pressure trace work zero.
    /// It can disturb hydrostatic rest under transverse gravity.
    ///
    /// The selection also sets the relaxation weights for balanced inlets.
    /// It preserves any enabled subface viscosity and inlet constraint.
    /// Choosing a new two-way configuration resets these options.
    pub fn enable_mass_adjoint_subface_pressure(&mut self) -> Result<(), Error> {
        self.select_subface_pressure(pressure::SubfaceMethod::MassAdjoint)
    }

    /// Remove the transverse hydrostatic head before the mass-adjoint
    /// update of the fine normal deviations. This experimental option uses
    /// the parent's uniform gravity on nonperiodic axes. Periodic driving
    /// is unchanged.
    ///
    /// The shared mean impulse is unchanged. [`SubfacePressure::trace_work_j`]
    /// reports the work of the removed hydrostatic variation. The method
    /// has the same prerequisites, relaxation and balanced inlet weights
    /// as [`Self::enable_mass_adjoint_subface_pressure`]. A new two-way
    /// configuration resets the selection.
    pub fn enable_hydrostatic_subface_pressure(&mut self) -> Result<(), Error> {
        self.select_subface_pressure(pressure::SubfaceMethod::Hydrostatic)
    }

    /// Pair the fine normal pressure variation with tangential fluxes
    /// on uncovered coarse faces. Requires shared two-way advection and
    /// positive pressure passes. Like the other subface methods this
    /// affects the next trial only. The coarse velocity is the volume
    /// flux velocity. Its additional staggered impulse is reported in
    /// [SubfacePressure::moment_transfer].
    pub fn enable_moment_subface_pressure(&mut self) -> Result<(), Error> {
        self.select_subface_pressure(pressure::SubfaceMethod::Moment { zero_mean: false })
    }

    /// Use moment pressure on a fixed periodic fluid slab and remove the
    /// mean tangential transfer around each closed row. This leaves the
    /// pressure pairing and divergence unchanged while preventing a net
    /// tangential impulse from the transfer. The shared normal pressure
    /// residual still depends on convergence of the iteration.
    ///
    /// Requires [Self::new_periodic] or [Self::new_periodic_cut_slab],
    /// one refined axis, shared advection and positive pressure passes.
    /// Experimental.
    pub fn enable_zero_mean_subface_pressure(&mut self) -> Result<(), Error> {
        self.require_periodic_slab()?;
        self.select_subface_pressure(pressure::SubfaceMethod::Moment { zero_mean: true })
    }

    /// Use the full distance between coarse and fine cell centres for
    /// pressure differences on each fine normal face. The shared mean
    /// equation and zero-mean tangential return are unchanged. The paired
    /// energy now includes the coarse half mass for within-tile variation.
    /// Stored velocities retain their original mass and work definition.
    ///
    /// Experimental. Requires the same periodic slab and positive pass
    /// count as [Self::enable_zero_mean_subface_pressure].
    pub fn enable_full_span_subface_pressure(&mut self) -> Result<(), Error> {
        self.require_periodic_slab()?;
        self.select_subface_pressure(pressure::SubfaceMethod::FullSpan)
    }

    /// Use the full span with a non-diagonal pressure mass on the exterior
    /// coarse grid. Each pressure pass updates a conservative redistribution
    /// from the previous projected velocity change. Inspect
    /// [RefinedStepReport::matched_pressure] for the remaining correction.
    /// This also changes the paired kinetic energy and pressure work.
    ///
    /// Experimental. Requires centered momentum, a single periodic slab
    /// and the same coupling as [Self::enable_full_span_subface_pressure].
    /// Selecting a new coupling resets the option.
    pub fn enable_matched_subface_pressure(&mut self) -> Result<(), Error> {
        self.require_periodic_slab()?;
        if self.parent.momentum_transport() != crate::voxel_material::MomentumTransport::Centered {
            return Err(Error::UnsupportedPeriodicFlow);
        }
        self.select_subface_pressure(pressure::SubfaceMethod::Matched)
    }

    fn require_periodic_slab(&self) -> Result<(), Error> {
        let partial = self.fine().refinement_axes();
        if (self.coarse().solid().is_some() && !self.fixed_cut_slab)
            || self.coarse().periodic_axes() != [true; 3]
            || partial.into_iter().filter(|&v| v).count() != 1
        {
            return Err(Error::UnsupportedPeriodicFlow);
        }
        Ok(())
    }

    /// Use a tangential velocity reconstructed at the physical interface
    /// for shared advection on a periodic single-fluid slab. The normal
    /// flux and equal-and-opposite momentum impulses are unchanged in
    /// form. This experimental trace is not kinetic-energy neutral.
    pub fn enable_affine_interface_advection(&mut self) -> Result<(), Error> {
        self.select_interface_advection(InterfaceAdvection::Affine)
    }

    /// Correct the centered velocity on a periodic slab with a local
    /// skew-symmetric momentum exchange. The correction alone preserves
    /// instantaneous kinetic energy with frozen mass fluxes. This does
    /// not bound the energy of a finite step or change the normal update.
    /// Requires shared advection. Replaces any affine interface trace.
    pub fn enable_skew_interface_advection(&mut self) -> Result<(), Error> {
        self.select_interface_advection(InterfaceAdvection::Skew)
    }

    /// Add a three-cell skew-symmetric momentum exchange along the slab
    /// normal for each tangential velocity. This experimental option also
    /// changes transport in the coarse exterior. For constant normal flow
    /// it differentiates a linear shear profile exactly in space. The
    /// added terms have zero instantaneous power for frozen mass rates.
    /// This does not guarantee stability of the full time step.
    ///
    /// Requires a single periodic slab and shared advection. A stationary
    /// solid must use [Self::new_periodic_cut_slab]. Replaces earlier
    /// tangential advection choices. Reconfiguring two-way coupling
    /// restores the standard centered update.
    pub fn enable_cycle_interface_advection(&mut self) -> Result<(), Error> {
        self.select_interface_advection(InterfaceAdvection::Cycle)
    }

    fn select_interface_advection(&mut self, trace: InterfaceAdvection) -> Result<(), Error> {
        self.require_periodic_slab()?;
        if self.fixed_cut_slab && trace != InterfaceAdvection::Cycle {
            return Err(Error::UnsupportedWallRefinement);
        }
        self.two_way
            .as_mut()
            .filter(|p| p.shared_advection)
            .ok_or(Error::UnsupportedWallRefinement)?
            .trace = trace;
        Ok(())
    }

    /// Use wrapped cubic interpolation of the tangential component at
    /// hanging shear edges. Requires shared viscosity and a periodic
    /// single-fluid slab, optionally with a solid enclosed by
    /// [Self::new_periodic_cut_slab]. The transpose supplies the force.
    pub fn enable_cubic_interface_shear(&mut self) -> Result<(), Error> {
        self.require_periodic_slab()?;
        let Some(ViscousCoupling::Shared(strain)) = self.two_way.as_mut().map(|p| &mut p.viscosity)
        else {
            return Err(Error::UnsupportedWallRefinement);
        };
        strain.cubic = true;
        Ok(())
    }

    fn select_subface_pressure(&mut self, method: pressure::SubfaceMethod) -> Result<(), Error> {
        self.two_way
            .as_mut()
            .filter(|p| p.shared_advection && p.pressure.count > 0)
            .ok_or(Error::UnsupportedWallRefinement)?
            .pressure
            .subfaces = Some(method);
        Ok(())
    }

    /// Exchange viscous stress and check energy on the composite grid.
    /// Call after enabling two-way shared advection. Choosing a new
    /// two-way configuration resets this experimental option. The fine
    /// report owns all solid loads. Whole-domain children are independent.
    pub fn enable_viscous_coupling(&mut self) -> Result<(), Error> {
        let passes = self
            .two_way
            .as_mut()
            .filter(|p| p.shared_advection)
            .ok_or(Error::UnsupportedWallRefinement)?;
        if passes.viscosity == ViscousCoupling::Local {
            passes.viscosity = ViscousCoupling::Shared(InterfaceStrain::default());
        }
        Ok(())
    }

    /// Allow viscosity to damp the four normal speed deviations on each
    /// shared face. Requires both shared viscosity and subface pressure.
    /// The extra modes can shorten the common explicit timestep.
    pub fn enable_subface_viscosity(&mut self) -> Result<(), Error> {
        let passes = self
            .two_way
            .as_mut()
            .filter(|p| p.pressure.subfaces.is_some())
            .ok_or(Error::UnsupportedWallRefinement)?;
        let ViscousCoupling::Shared(strain) = &mut passes.viscosity else {
            return Err(Error::UnsupportedWallRefinement);
        };
        strain.free_offsets = true;
        Ok(())
    }

    /// Grow the refined region by two parent cells per affected side
    /// after a boundary discrepancy exceeds the given speed. The cap
    /// bounds nominal padding. Touching an outer plane spans that axis.
    /// Construction also charges the old grid until the step commits.
    pub fn enable_adaptive_growth(
        &mut self,
        max_padding: usize,
        tolerance_m_s: f64,
    ) -> Result<(), Error> {
        if self.fixed_cut_slab || self.coarse().cut_cell_geometry().is_none() {
            return Err(Error::UnsupportedWallRefinement);
        }
        if max_padding > crate::voxel_material::MAX_VOXEL_AXIS_CELLS
            || self.padding.iter().any(|&n| max_padding < n)
        {
            return Err(Error::InvalidRefinementPadding);
        }
        if !tolerance_m_s.is_normal() || tolerance_m_s <= 0. {
            return Err(Error::InvalidRefinementTolerance);
        }
        self.growth = Some(Growth {
            max_padding,
            tolerance: tolerance_m_s,
        });
        Ok(())
    }

    fn next_padding(&self) -> [usize; 3] {
        let mut padding = self.padding;
        if let (Some(last), Some(growth)) = (self.last, self.growth) {
            for (d, n) in padding.iter_mut().enumerate() {
                if last.boundary_discrepancy_m_s[d] > growth.tolerance {
                    *n = (*n + 2).min(growth.max_padding);
                }
            }
        }
        padding
    }

    pub fn coarse(&self) -> &State {
        self.parent.state()
    }
    pub fn fine(&self) -> &State {
        self.child.state()
    }
    pub fn block(&self) -> WallBlock {
        self.block
    }
    pub fn allocated_bytes(&self) -> usize {
        self.parent.allocated_bytes() + self.child.allocated_bytes()
    }
    pub fn device_array_bytes(&self) -> usize {
        self.device_bytes
    }
    pub fn last_report(&self) -> Option<RefinedStepReport> {
        self.last
    }

    /// Choose the smaller stability cap and advance both grids atomically.
    pub fn step(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<RefinedStepReport, Error> {
        self.step_internal(requested_dt, &mut cancelled, None)
    }

    fn step_internal(
        &mut self,
        requested_dt: f64,
        cancelled: impl FnMut(Stage) -> bool,
        audit: Option<&mut momentum::Audit>,
    ) -> Result<RefinedStepReport, Error> {
        self.step_audited(
            requested_dt,
            cancelled,
            audit.map_or(StepAudit::None, StepAudit::Open),
        )
    }

    fn step_audited(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
        mut audit: StepAudit<'_, '_>,
    ) -> Result<RefinedStepReport, Error> {
        let cap = self.parent.limited_dt(requested_dt)?;
        let padding = self.next_padding();
        let mut block = self.block;
        let mut device = self.device_bytes;
        let mut transfer = None;
        let mut replacement = None;
        if padding != self.padding {
            if cancelled(Stage::BeforeTransport) {
                return Err(Error::Cancelled);
            }
            block = WallBlock::cover(
                self.parent
                    .state
                    .cut_cell_geometry()
                    .ok_or(Error::UnsupportedWallRefinement)?,
                padding,
            )?
            .with_pressure_axis(&self.parent.state, Some(self.block))?;
            let old_device = self
                .child
                .pressure_backend()
                .device_array_bytes(self.child.state.geometry())?
                + if self.child.uses_cuda_viscosity() {
                    Simulation::cuda_viscosity_device_bytes(self.child.state.geometry())?
                } else {
                    0
                };
            let (mut next, bytes) = Self::make_child(
                &self.parent,
                block,
                self.allocated_bytes(),
                self.device_limit - old_device,
            )?;
            transfer = Some(transfer::extend(
                &mut self.parent,
                &self.child,
                self.block,
                &mut next,
                block,
                self.two_way.into(),
                &mut cancelled,
            )?);
            replacement = Some(next);
            device = bytes;
        }
        let child = replacement.as_mut().unwrap_or(&mut self.child);
        let mut dt = child.limited_dt(cap)?;
        if let (StepAudit::Open(tracker), Some(change)) = (&mut audit, transfer.as_ref()) {
            tracker.growth(
                &self.parent.state,
                &child.state,
                block,
                change.momentum_change,
                &mut cancelled,
            )?;
        }
        for attempt in 1..=MAX_STEP_ATTEMPTS {
            match Self::attempt(
                &mut self.parent,
                child,
                block,
                self.two_way,
                (dt, attempt),
                &mut cancelled,
                &mut audit,
            ) {
                Ok(mut report) => {
                    report.transfer_divergence_s_inv = transfer.map(|t| t.divergence);
                    report.transfer_momentum_change_ns = transfer.map(|t| t.momentum_change);
                    if let Some(growth) = self.growth {
                        report.padding_limited = std::array::from_fn(|d| {
                            padding[d] >= growth.max_padding
                                && report.boundary_discrepancy_m_s[d] > growth.tolerance
                        });
                    }
                    if let Some(next) = replacement {
                        self.child = next;
                        self.block = block;
                        self.padding = padding;
                        self.device_bytes = device;
                    }
                    self.last = Some(report);
                    return Ok(report);
                }
                Err(error) => {
                    let ratio = match error {
                        Error::Courant { actual, limit } => limit / actual,
                        Error::ViscousStability { number } => 1. / number,
                        _ => return Err(error),
                    };
                    if attempt == MAX_STEP_ATTEMPTS {
                        return Err(error);
                    }
                    dt = retry_timestep(dt, ratio, attempt)?;
                }
            }
        }
        Err(Error::InvalidTimeStep)
    }

    fn advect_pair(
        parent: &mut Simulation,
        child: &mut Simulation,
        block: WallBlock,
        trace: InterfaceAdvection,
        dt: f64,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(TransportReport, TransportReport), Error> {
        let outer = parent.prepare_transport(dt, None, cancelled)?;
        let inner = child.prepare_transport(dt, None, cancelled)?;
        outer.paired(inner, block, trace, || cancelled(Stage::Transport))
    }

    fn diffuse_pair(
        parent: &mut Simulation,
        child: &mut Simulation,
        block: WallBlock,
        strain: InterfaceStrain,
        dt: f64,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(ViscosityReport, ViscosityReport, InterfaceViscosity), Error> {
        parent.viscosity.apply_pair(
            &mut parent.candidate,
            (&mut child.viscosity, &mut child.candidate),
            block,
            strain,
            dt,
            || cancelled(Stage::Viscosity),
        )
    }

    fn predict_pair(
        parent: &mut Simulation,
        child: &mut Simulation,
        block: WallBlock,
        dt: f64,
        coupling: Option<FeedbackPasses>,
        cancelled: &mut impl FnMut(Stage) -> bool,
        audit: &mut StepAudit<'_, '_>,
    ) -> Result<
        (
            super::Prediction,
            super::Prediction,
            Option<InterfaceViscosity>,
        ),
        Error,
    > {
        let viscosity = coupling.map_or(ViscousCoupling::Local, |p| p.viscosity);
        let (outer, inner) = if let StepAudit::Open(tracker) = audit {
            tracker.advect(parent, child, block, dt, coupling.is_some(), cancelled)?
        } else {
            Self::advect_pair(
                parent,
                child,
                block,
                coupling.map_or(InterfaceAdvection::Standard, |p| p.trace),
                dt,
                cancelled,
            )?
        };
        // The paired stages copy the full normal velocity change,
        // including the old pressure term, onto the four subfaces.
        // They are prescribed on the child so its gravity update skips
        // them. Balance that term before evaluating the fine strain.
        if parent.momentum_transport() == crate::voxel_material::MomentumTransport::Incremental
            && parent.state.pressure().is_some()
        {
            block.visit(|axis, _, subfaces| {
                let d = axis.index();
                let change = multiply(dt, parent.config.gravity[d])?;
                for q in subfaces {
                    let i = child.candidate.grid.face_unchecked(axis, q);
                    let u = &mut child.candidate.velocity[d][i];
                    *u = checked(*u + change)?;
                }
                Ok(())
            })?;
        }
        let shared = viscosity != ViscousCoupling::Local;
        let outer = parent.begin_diffusion(outer, dt, None, cancelled, [0.; 3])?;
        let inner = child.begin_diffusion(inner, dt, None, cancelled, [0.; 3])?;
        if !shared && matches!(audit, StepAudit::None) {
            let outer = parent.finish_prediction(outer, None, cancelled, None)?;
            let inner = child.finish_prediction(inner, None, cancelled, None)?;
            return Ok((outer, inner, None));
        }
        match audit {
            StepAudit::Open(tracker) => {
                tracker.before_diffusion(parent, child, block, shared, dt, cancelled)?
            }
            StepAudit::Periodic(tracker) => tracker.transported(parent, child, cancelled)?,
            StepAudit::None => {}
        }
        let (c, f, report) = if let ViscousCoupling::Shared(strain) = viscosity {
            let (c, f, report) = Self::diffuse_pair(parent, child, block, strain, dt, cancelled)?;
            (c, f, Some(report))
        } else {
            let c = parent
                .viscosity
                .apply(&mut parent.candidate, dt, || cancelled(Stage::Viscosity))?;
            let f = child
                .viscosity
                .apply(&mut child.candidate, dt, || cancelled(Stage::Viscosity))?;
            (c, f, None)
        };
        match audit {
            StepAudit::Open(tracker) => tracker.after_diffusion(parent, child, block, cancelled)?,
            StepAudit::Periodic(tracker) => tracker.diffused(parent, child, cancelled)?,
            StepAudit::None => {}
        }
        let outer = parent.complete_prediction(outer, c, None, cancelled)?;
        let inner = child.complete_prediction(inner, f, None, cancelled)?;
        if shared {
            open::restrict_outlets(&mut parent.candidate, &child.candidate, block)?;
        }
        Ok((outer, inner, report))
    }

    fn attempt(
        parent: &mut Simulation,
        child: &mut Simulation,
        block: WallBlock,
        two_way: Option<FeedbackPasses>,
        (dt, attempt): (f64, usize),
        cancelled: &mut impl FnMut(Stage) -> bool,
        audit: &mut StepAudit<'_, '_>,
    ) -> Result<RefinedStepReport, Error> {
        let partial = child.state.refinement_axes().contains(&true);
        open::sample_pair(parent, child, block, two_way, dt, cancelled)?;
        parent.transport.exclude_open_cells(
            (partial && !child.state.open.is_empty())
                .then(|| std::array::from_fn(|d| block.low[d]..block.high[d])),
        );
        let mut startup_passes = 0;
        let mut refresh_passes = 0;
        let mut iterations = pressure::Iterations::mean(0);
        let coupling = two_way.filter(|p| partial && p.shared_advection);
        let mut interface_viscosity = None;
        // With full coverage the fine level is the physical domain.
        let mut whole = (!partial && matches!(audit, StepAudit::Open(_)))
            .then(|| child.open_audit())
            .transpose()?;
        // An audited independent pair also stops at the shared stage boundaries
        // so that all measurements precede the application of body forces.
        let predicted = if coupling.is_some() || (partial && matches!(audit, StepAudit::Open(_))) {
            let (outer, inner, stress) =
                Self::predict_pair(parent, child, block, dt, coupling, cancelled, audit)?;
            interface_viscosity = stress;
            Some((outer, inner))
        } else {
            None
        };
        let (mut coarse, predictor, feedback_max_m_s) =
            if let Some(passes) = two_way.filter(|_| partial) {
                let (outer, inner) = match predicted {
                    Some(pair) => pair,
                    None => (
                        parent.predict(dt, None, cancelled, None)?,
                        child.predict(dt, None, cancelled, None)?,
                    ),
                };
                if parent.state.generation() == 0
                    && (parent.config.gravity != [0.; 3] || !parent.state.open.is_empty())
                {
                    startup_passes = passes.startup;
                } else if let Some(previous) = parent.report
                // A replacement child inherits state but has no interval report.
                && (child.report.is_none()
                    // The accepted pressure includes the previous acceleration.
                    // Refresh through the first interval at constant speed.
                    || parent.inlet_ramp_duration_s().is_some_and(|t| previous.interval_start < t)
                    || (previous.dt - dt).abs() > 64. * f64::EPSILON * previous.dt.max(dt))
                {
                    refresh_passes = passes.refresh;
                }
                iterations = passes.pressure;
                if iterations.subfaces.is_some() {
                    pressure::prepare(
                        child,
                        block,
                        matches!(
                            passes.viscosity,
                            ViscousCoupling::Shared(InterfaceStrain {
                                free_offsets: true,
                                ..
                            })
                        ),
                    )?;
                }
                let passes = startup_passes.max(refresh_passes);
                let change =
                    feedback::restrict(parent, child, block, dt, passes, iterations, cancelled)?;
                (
                    parent.project_trial(outer, attempt, None, cancelled)?,
                    inner,
                    Some(change),
                )
            } else if let Some((outer, inner)) = predicted {
                (
                    parent.project_trial(outer, attempt, None, cancelled)?,
                    inner,
                    None,
                )
            } else {
                (
                    {
                        let predictor = parent.predict(dt, None, cancelled, None)?;
                        parent.project_trial(predictor, attempt, None, cancelled)?
                    },
                    child.predict(
                        dt,
                        None,
                        cancelled,
                        whole.as_mut().map(super::TrialObserver::Open).as_mut(),
                    )?,
                    None,
                )
            };
        let correction = if partial {
            parent
                .transport
                .close_flux(
                    &parent.candidate,
                    parent.config.pressure.divergence_limit,
                    || cancelled(Stage::Transport),
                )?
                .0
        } else {
            0.
        };
        let boundary = Interface {
            block,
            parent: &parent.candidate,
            flux: &parent.transport,
        };
        let adjustment = boundary.impose_offsets(
            &mut child.candidate,
            iterations.offsets(child.transport.pressure_scratch()),
            iterations.balanced,
        )?;
        let fine = child.project_trial(predictor, attempt, None, cancelled)?;
        let (mismatch, discrepancy) = boundary.check(&child.candidate, two_way.is_some())?;
        let residual = if feedback_max_m_s.is_some() {
            Some(pressure::residual(
                parent, child, block, dt, iterations, adjustment, cancelled,
            )?)
        } else {
            None
        };
        let composite_open_exchange = open::exchange(parent, child, &coarse.report, &fine.report)?;
        if let StepAudit::Open(tracker) = audit {
            if let Some(mut uniform) = whole {
                uniform.finish(
                    &child.state,
                    &child.candidate,
                    &fine.report,
                    child.config.gravity,
                )?;
                tracker.whole(uniform.result)?;
            } else {
                let applied = (iterations.count > 0).then(|| &*parent.transport.pressure_scratch());
                let control = momentum::Control {
                    block,
                    gravity: parent.config.gravity,
                    applied,
                    moment: residual
                        .and_then(|r| r.subfaces)
                        .and_then(|s| s.moment_transfer),
                    exchange: &composite_open_exchange,
                    step: &fine.report,
                };
                tracker.finish(
                    &parent.state,
                    &parent.candidate,
                    &child.candidate,
                    control,
                    cancelled,
                )?;
            }
        }
        if let StepAudit::Periodic(tracker) = audit {
            tracker.finish(parent, child, cancelled)?;
        }
        if cancelled(Stage::BeforeCommit) {
            return Err(Error::Cancelled);
        }
        if interface_viscosity.is_some() {
            coarse.report.solid_load = None;
        }
        let report = RefinedStepReport {
            interface_viscosity,
            composite_open_exchange,
            startup_passes,
            refresh_passes,
            pressure_passes: iterations.count,
            subface_pressure: residual.and_then(|r| r.subfaces),
            pressure_residual_max_m_s: residual.map(|r| r.maximum),
            pressure_residual_rms_m_s: residual.map(|r| r.rms),
            pressure_impulse_residual_ns: residual.map(|r| r.impulse),
            normal_pressure: residual.map(|r| r.normal),
            matched_pressure: residual.and_then(|r| r.matched),
            pressure_work_residual_j: residual.map(|r| r.work),
            feedback_max_m_s,
            coarse: parent.publish(coarse),
            fine: child.publish(fine),
            interface_flux_error_m3_s: mismatch,
            parent_flux_correction_m3_s: correction,
            boundary_discrepancy_m_s: discrepancy,
            transfer_divergence_s_inv: None,
            transfer_momentum_change_ns: None,
            padding_limited: [false; 3],
        };
        Ok(report)
    }
}
