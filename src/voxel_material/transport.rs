//! One shared volume/phase/mass-flux generation for a disposable candidate.
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
mod cuda;
pub(super) mod gas_tag;
pub(super) use gas_tag::GasTag;
pub use gas_tag::GasTagReport;
mod geometric;
pub(super) use geometric::{PressureLayer, WallPlanes, partition_fraction, partition_plane};
mod interface_momentum;
pub(super) use interface_momentum::InterfaceFaces;
use interface_momentum::Schedule;
mod impulse;
pub(super) mod phase;
mod reflux;
pub(super) use reflux::InterfaceAdvection;
mod stages;
mod sweep;
pub(super) use impulse::{CompositeImpulse, DualImpulse};
pub(super) use stages::TransportStep;
pub(super) use sweep::Sweep;
pub(super) use sweep::fragment_plane;
pub(super) mod subcycle;
use super::OpenFace;
use super::boundary::{Donor, adjacent_cell, donor, face_side};
use super::flux_tree::FluxTree;
use super::{
    VoxelMaterialError, VoxelMaterialState, allocate, capacity, check_limit, checked, coordinate,
    divide, face_mass, faces, multiply, payload, roundoff, sum, upper,
};
use crate::periodic::{PeriodicAxes, lower_plane};
use crate::{Axis, GridGeometry};
use phase::{phase_sum, scalar};

const COURANT_LIMIT: f64 = 0.5;

#[derive(Clone, Copy)]
pub(crate) struct BinaryDiffusion {
    pub timestep_limit: f64,
    diffusivity: f64,
    rates: [f64; 3],
    conductances: [f64; 3],
}

impl BinaryDiffusion {
    pub(crate) fn new(
        grid: &GridGeometry,
        diffusivity: f64,
        surface_tension: f64,
    ) -> Result<Self, VoxelMaterialError> {
        if !diffusivity.is_normal() || diffusivity <= 0.0 || surface_tension != 0.0 {
            return Err(VoxelMaterialError::InvalidMiscibleDiffusion);
        }
        let mut rates = [0.0; 3];
        let mut conductances = [0.0; 3];
        for (d, h) in grid.spacing().into_iter().enumerate() {
            rates[d] = divide(divide(diffusivity, h)?, h)?;
            conductances[d] = multiply(rates[d], grid.cell_volume())?;
        }
        // Six diffusive neighbors together carry at most 1/4 of the update
        // weight, leaving headroom for the existing advective limit of 1/2.
        let limit = divide(0.125, sum(rates.into_iter())?)?.next_down();
        if !limit.is_normal() {
            return Err(VoxelMaterialError::InvalidMiscibleDiffusion);
        }
        Ok(Self {
            timestep_limit: limit,
            diffusivity,
            rates,
            conductances,
        })
    }

    pub(super) fn limit_for_cut_cells(
        &mut self,
        cut: &crate::CutCellGeometry,
    ) -> Result<(), VoxelMaterialError> {
        let rate = multiply(self.diffusivity, super::cut_diffusion_rate(cut)?)?;
        self.timestep_limit = divide(0.25, rate)?.next_down();
        if !self.timestep_limit.is_normal() {
            return Err(VoxelMaterialError::InvalidMiscibleDiffusion);
        }
        Ok(())
    }

    fn conductance(
        self,
        state: &VoxelMaterialState,
        axis: Axis,
        pos: [usize; 3],
    ) -> Result<f64, VoxelMaterialError> {
        if let Some(cut) = state.cut_cell_geometry() {
            let area = cut.open_areas(axis)[state.grid.face_unchecked(axis, pos)];
            return divide(
                multiply(self.diffusivity, area)?,
                state.grid.spacing()[axis.index()],
            );
        }
        Ok(self.conductances[axis.index()])
    }

    fn volume_flux(
        self,
        state: &VoxelMaterialState,
        axis: Axis,
        pos: [usize; 3],
    ) -> Result<f64, VoxelMaterialError> {
        if !state.interior_face(axis, pos) {
            return Ok(0.0);
        }
        let grid = &state.grid;
        let d = axis.index();
        let mut lo = pos;
        lo[d] = state.periodic.previous(d, pos[d], grid.counts()[d]);
        let left = state.liquid_fraction[grid.cell_unchecked(lo)];
        let right = state.liquid_fraction[grid.cell_unchecked(pos)];
        multiply(self.conductance(state, axis, pos)?, checked(left - right)?)
    }

    fn neighbor_weight(
        self,
        state: &VoxelMaterialState,
        axis: Axis,
        mut face: [usize; 3],
        lower: bool,
        dt: f64,
    ) -> Result<Option<(f64, f64)>, VoxelMaterialError> {
        let d = axis.index();
        let count = state.grid.counts()[d];
        face[d] = state.periodic.canonical_face(d, face[d], count);
        if !state.interior_face(axis, face) {
            return Ok(None);
        }
        let mut left = face;
        left[d] = state.periodic.previous(d, face[d], count);
        let (cell, neighbor) = if lower { (face, left) } else { (left, face) };
        let fraction = state.liquid_fraction[state.grid.cell_unchecked(neighbor)];
        let rate = if let Some(cut) = state.cut_cell_geometry() {
            let volume = cut.fluid_volumes()[state.grid.cell_unchecked(cell)];
            divide(self.conductance(state, axis, face)?, volume)?
        } else {
            self.rates[d]
        };
        Ok(Some((multiply(dt, rate)?, fraction)))
    }
}

fn momentum_product(a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
    let value = a * b;
    if value.is_subnormal() {
        // Do not amplify relative error in an unresolvable momentum product.
        // For a shared donor flux this discards the same amount on both sides.
        Ok(0.0)
    } else {
        checked(value)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TransportReport {
    pub phase_volumes: [f64; 2],
    pub phase_budgets: [f64; 2],
    pub correction_max: f64,
    pub correction_sum: f64,
    pub residual_sum: f64,
    /// Number of simultaneous donor updates in the small-cell region.
    /// Ordinary cells always take one update.
    pub phase_substeps: usize,
    /// Largest number of momentum updates on an individual staggered face.
    pub momentum_substeps: usize,
    /// Largest Courant number per update, including ordinary cells.
    pub volume_courant: f64,
    pub mass_courant: f64,
    pub cell_continuity_max: f64,
    pub dual_continuity_max: f64,
    /// Open-face transfer indexed by `[axis][low/high]` for this interval.
    pub open_exchange: [[OpenExchange; 2]; 3],
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct OpenExchange {
    pub volume_in_m3: [f64; 2],
    pub volume_out_m3: [f64; 2],
    /// Convective momentum, in world XYZ and kg·m/s. A translating grid
    /// uses relative mass flux and the inertial speed at interval start.
    /// Pressure and traction impulses are separate from this transport.
    pub momentum_in_kg_m_s: [f64; 3],
    pub momentum_out_kg_m_s: [f64; 3],
}

/// Reconstruction used for the convective momentum flux through a staggered face.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "desktop",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum MomentumTransport {
    /// Piecewise constant upwind velocity.
    #[default]
    DonorCell,
    /// Monotonized central reconstruction with a two-stage momentum update.
    LimitedLinear,
    /// Centered momentum flux with upwind bias at mass jumps, advanced
    /// in three SSPRK stages with the shared mass transfer held fixed.
    Centered,
    /// Three centered stages with the previous interval pressure gradient,
    /// followed by a pressure increment solve. Fixed, sealed Cartesian grids.
    Incremental,
}

impl MomentumTransport {
    pub(super) fn is_centered(self) -> bool {
        matches!(self, Self::Centered | Self::Incremental)
    }

    /// Additional host array payload beyond the donor-cell workspace.
    pub fn additional_payload(self, grid: &GridGeometry) -> Result<usize, VoxelMaterialError> {
        match self {
            Self::DonorCell => Ok(0),
            Self::LimitedLinear | Self::Centered | Self::Incremental => payload(0, 1, grid),
        }
    }
}

pub(crate) fn net_open_volume(
    exchange: &[[OpenExchange; 2]; 3],
    phase: usize,
) -> Result<(f64, f64), VoxelMaterialError> {
    let incoming = phase_sum(exchange.iter().flatten().map(|f| f.volume_in_m3[phase]))?;
    let outgoing = phase_sum(exchange.iter().flatten().map(|f| f.volume_out_m3[phase]))?;
    Ok((scalar(incoming - outgoing)?, scalar(incoming + outgoing)?))
}

enum MomentumWork {
    Donor,
    Limited([Vec<f64>; 3]),
    Centered([Vec<f64>; 3], MomentumTransport),
}

// The region covered by a nested grid can cut across physical openings.
// Capture the rest of those openings before local substeps, GPU momentum
// or projection reuse the volume and liquid rate arrays.
struct UncoveredOpenFaces {
    covered: [std::ops::Range<usize>; 3],
    exchange: [[OpenExchange; 2]; 3],
}

// Borrowed after centered transport. The pressure iteration runs only
// after the final momentum stage. Flux closure still owns q until the
// final interface check, after which q may hold the returned moments.
pub(super) struct MatchedScratch<'a> {
    pub start: &'a mut [Vec<f64>; 3],
    pub direct: &'a mut [Vec<f64>; 3],
    pub redistribution: &'a mut [Vec<f64>; 3],
    pub flux: &'a mut [Vec<f64>; 3],
}

/// Method used to transport the liquid volume fraction. The momentum
/// reconstruction is reported separately by [MomentumTransport].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseTransport {
    /// Transport the upstream cell mean.
    DonorCell,
    /// Limited linear reconstruction along an oscillating duct.
    LimitedLinear(Axis),
    /// Geometric volume of fluid with an explicit half-discharge limit.
    Plic,
    /// Geometric volume of fluid with local momentum updates at thin layers.
    PlicWithInterfaceSubsteps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PhaseScheme {
    Donor,
    Limited(Axis),
    Plic,
}

#[derive(Clone, Copy)]
struct PhaseDonors<'a> {
    cells: &'a [f64],
    traces: Option<&'a [Vec<f64>; 3]>,
}

impl<'a> From<&'a [f64]> for PhaseDonors<'a> {
    fn from(cells: &'a [f64]) -> Self {
        Self {
            cells,
            traces: None,
        }
    }
}

impl PhaseDonors<'_> {
    fn trace(
        &self,
        grid: &GridGeometry,
        scheme: PhaseScheme,
        axis: Axis,
        face: [usize; 3],
        q: f64,
        upstream: Donor,
    ) -> f64 {
        // Reconstruction writes only traces leaving wet cells. For a
        // prescribed inlet or pressure backflow the reservoir owns this
        // face, even when flow reversed since the previous interval.
        if let Some(traces) = self.traces
            && matches!(upstream, Donor::Cell(_))
        {
            return traces[axis.index()][grid.face_unchecked(axis, face)];
        }
        let fraction = upstream.liquid_fraction(self.cells);
        if scheme == PhaseScheme::Limited(axis) {
            return phase::limited_trace(grid, self.cells, axis, face, q, fraction);
        }
        fraction
    }
}

pub(crate) struct TransportWorkspace {
    grid: GridGeometry,
    q: [Vec<f64>; 3],
    h: [Vec<f64>; 3],
    j: [Vec<f64>; 3],
    residual: Vec<f64>,
    mass_defect: Vec<f64>,
    momentum_work: MomentumWork,
    allocated_bytes: usize,
    pub(crate) diffusion: Option<BinaryDiffusion>,
    pub(super) phase_scheme: PhaseScheme,
    pub(super) wall_planes: WallPlanes,
    pub(super) interface_faces: Option<InterfaceFaces>,
    pub(super) gas_tag: Option<GasTag>,
    pub(super) flux_tree: Option<FluxTree>,
    /// Correct the donor speeds of the sweep of a moving cut.
    pub(super) limited_sweep: bool,
    /// Send every face of a moving sweep through the general transport.
    #[cfg(test)]
    pub(super) general_rows: bool,
    pub(super) local: Option<subcycle::LocalTransport>,
    uncovered: Option<UncoveredOpenFaces>,
}

// Both the solver and RVM17 must evaluate the same geometric sum, including
// scalar tails whose individual volume contribution is subnormal.
pub(crate) fn cut_phase_volumes(
    cut: &crate::CutCellGeometry,
    f: &[f64],
) -> Result<[f64; 2], VoxelMaterialError> {
    if cut.fluid_volumes().len() != f.len() {
        return Err(VoxelMaterialError::GeometryMismatch);
    }
    let terms = || cut.fluid_volumes().iter().zip(f);
    let total = |phase: fn(f64) -> f64| {
        let volume = checked(phase_sum(
            terms().map(|(&v, &fraction)| v * phase(fraction)),
        )?)?;
        if volume == 0. && terms().any(|(&v, &f)| v > 0. && phase(f) > 0.) {
            return Err(VoxelMaterialError::ArithmeticFailure);
        }
        Ok(volume)
    };
    Ok([total(|f| f)?, total(|f| 1. - f)?])
}

pub(crate) fn phase_volumes(
    state: &VoxelMaterialState,
    f: &[f64],
) -> Result<[f64; 2], VoxelMaterialError> {
    let grid = &state.grid;
    if let Some(cut) = state.cut_cell_geometry() {
        return cut_phase_volumes(cut, f);
    }
    let fluid = || {
        f.iter()
            .copied()
            .enumerate()
            .filter(|(cell, _)| !state.solid_index(*cell))
            .map(|(_, fraction)| fraction)
    };
    Ok([
        multiply(phase_sum(fluid())?, grid.cell_volume())?,
        multiply(sum(fluid().map(|f| 1.0 - f))?, grid.cell_volume())?,
    ])
}

fn close_flux_edge(
    grid: &GridGeometry,
    flux: &mut [Vec<f64>; 3],
    residual: &mut [f64],
    cell: [usize; 3],
    axis: Axis,
    parent_high: bool,
) -> Result<f64, VoxelMaterialError> {
    let d = axis.index();
    let mut face = cell;
    face[d] += usize::from(parent_high);
    let index = grid.face_unchecked(axis, face);
    let old = flux[d][index];
    let sign = if parent_high { -1.0 } else { 1.0 };
    let new = checked(old + sign * residual[grid.cell_unchecked(cell)])?;
    let correction = checked(new - old)?;
    flux[d][index] = new;
    let mut parent = cell;
    parent[d] = if parent_high {
        cell[d] + 1
    } else {
        cell[d] - 1
    };
    let parent = grid.cell_unchecked(parent);
    residual[parent] = checked(residual[parent] + sign * correction)?;
    Ok(correction.abs())
}

impl TransportWorkspace {
    pub(crate) fn new(
        grid: &GridGeometry,
        limit: usize,
        diffusion: Option<BinaryDiffusion>,
        momentum_transport: MomentumTransport,
    ) -> Result<Self, VoxelMaterialError> {
        let minimum = payload(2, 3, grid)?
            .checked_add(momentum_transport.additional_payload(grid)?)
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        check_limit(minimum, limit)?;
        let q = faces(grid)?;
        let h = faces(grid)?;
        let j = faces(grid)?;
        let residual = allocate(grid.cell_len())?;
        let mass_defect = allocate(grid.cell_len())?;
        let momentum_predictor = match momentum_transport {
            MomentumTransport::DonorCell => None,
            MomentumTransport::LimitedLinear
            | MomentumTransport::Centered
            | MomentumTransport::Incremental => Some(faces(grid)?),
        };
        let allocated_bytes = capacity(
            q.iter()
                .chain(h.iter())
                .chain(j.iter())
                .chain(momentum_predictor.iter().flatten())
                .chain([&residual, &mass_defect]),
        )?;
        check_limit(allocated_bytes, limit)?;
        Ok(Self {
            grid: grid.clone(),
            q,
            h,
            j,
            residual,
            mass_defect,
            momentum_work: match momentum_predictor {
                None => MomentumWork::Donor,
                Some(v) if momentum_transport.is_centered() => {
                    MomentumWork::Centered(v, momentum_transport)
                }
                Some(v) => MomentumWork::Limited(v),
            },
            allocated_bytes,
            diffusion,
            phase_scheme: PhaseScheme::Donor,
            wall_planes: WallPlanes::default(),
            interface_faces: None,
            gas_tag: None,
            flux_tree: None,
            limited_sweep: false,
            #[cfg(test)]
            general_rows: false,
            local: None,
            uncovered: None,
        })
    }
    pub(crate) fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }
    pub(super) fn momentum_transport(&self) -> MomentumTransport {
        match self.momentum_work {
            MomentumWork::Donor => MomentumTransport::DonorCell,
            MomentumWork::Limited(_) => MomentumTransport::LimitedLinear,
            MomentumWork::Centered(_, method) => method,
        }
    }
    pub(super) fn matched_scratch(&mut self) -> Result<MatchedScratch<'_>, VoxelMaterialError> {
        let MomentumWork::Centered(work, _) = &mut self.momentum_work else {
            return Err(VoxelMaterialError::UnsupportedPeriodicFlow);
        };
        Ok(MatchedScratch {
            start: &mut self.h,
            direct: &mut self.j,
            redistribution: work,
            flux: &mut self.q,
        })
    }

    // Nested pressure iterations follow the last momentum stage. Flux
    // closure uses q alone and the next attempt rebuilds every mass rate.
    pub(super) fn pressure_scratch(&mut self) -> &mut [Vec<f64>; 3] {
        &mut self.j
    }

    // After transport the parent needs q alone for flux closure. The
    // moment pressure iteration uses h and j on exterior tangential
    // links for the predictor baseline and net applied change.
    // After both transport stages the child has no further flux reads.
    // Keep the initial normal predictor in h and its current iterate in
    // j until the final audit. The next transport rebuilds both fields.
    pub(super) fn subface_scratch(&mut self) -> (&mut [Vec<f64>; 3], &mut [Vec<f64>; 3]) {
        (&mut self.h, &mut self.j)
    }

    /// Shared signed total and liquid volume rates, in m³/s, for this attempt.
    pub(crate) fn volume_rates(&self, axis: Axis, face: usize) -> (f64, f64) {
        let d = axis.index();
        (self.q[d][face], self.h[d][face])
    }
    fn cell_flux(
        &self,
        field: &[Vec<f64>; 3],
        p: [usize; 3],
    ) -> Result<(f64, f64), VoxelMaterialError> {
        let mut value = 0.0;
        let mut magnitude = 0.0;
        for axis in Axis::ALL {
            let d = axis.index();
            let mut hi = p;
            hi[d] += 1;
            let a = field[d][self.grid.face_unchecked(axis, p)];
            let b = field[d][self.grid.face_unchecked(axis, hi)];
            value = checked(value + checked(b - a)?)?;
            magnitude = checked(magnitude + a.abs() + b.abs())?;
        }
        Ok((value, magnitude))
    }
    pub(super) fn close_flux(
        &mut self,
        state: &VoxelMaterialState,
        divergence_limit: f64,
        cancel: impl FnMut() -> bool,
    ) -> Result<(f64, f64, f64), VoxelMaterialError> {
        self.close_flux_from(
            state,
            state.velocity.each_ref().map(Vec::as_slice),
            divergence_limit,
            cancel,
        )
    }

    pub(super) fn close_flux_from(
        &mut self,
        state: &VoxelMaterialState,
        velocities: [&[f64]; 3],
        divergence_limit: f64,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(f64, f64, f64), VoxelMaterialError> {
        let n = self.grid.counts();
        let h = self.grid.spacing();
        let area = [h[1] * h[2], h[0] * h[2], h[0] * h[1]];
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = self.grid.face_counts(axis);
            super::ordered::in_order(
                self,
                dims.into_iter().product(),
                &mut cancel,
                |this, index| {
                    let p = [
                        index % dims[0],
                        index / dims[0] % dims[1],
                        index / (dims[0] * dims[1]),
                    ];
                    let velocity = velocities[d][index];
                    checked(velocity)?;
                    if state.periodic.0[d] && p[d] == n[d] {
                        let mut lower = p;
                        lower[d] = 0;
                        let lower = this.grid.face_unchecked(axis, lower);
                        if velocity != velocities[d][lower] {
                            return Err(crate::OperatorError::MismatchedPeriodicVelocity {
                                axis,
                                index,
                            }
                            .into());
                        }
                        return Ok(FaceRate::Seam(lower));
                    }
                    if let Some(side) = face_side(p[d], n[d])
                        && let Some(target) = state.prescribed_normal(axis, side, p)
                    {
                        if velocity != target {
                            return Err(crate::OperatorError::InvalidPrescribedFaceVelocity {
                                axis,
                                index,
                            }
                            .into());
                        }
                    } else if velocity != 0.0
                        && !state.face_active(axis, p)
                        && !(state.interface_phase[d].is_some() && face_side(p[d], n[d]).is_some())
                    {
                        return Err(
                            crate::OperatorError::NonZeroWallVelocity { axis, index }.into()
                        );
                    }
                    let aperture = state
                        .cut_cell_geometry()
                        .map_or(area[d], |g| g.open_areas(axis)[index]);
                    Ok(FaceRate::Open(multiply(aperture, velocity)?))
                },
                |this, index, rate| {
                    this.q[d][index] = match rate {
                        FaceRate::Open(rate) => rate,
                        FaceRate::Seam(lower) => this.q[d][lower],
                    };
                    Ok(())
                },
            )?;
        }
        let cells = self.grid.cell_len();
        let store = |this: &mut Self, cell: usize, residual: f64| {
            this.residual[cell] = residual;
            Ok(())
        };
        super::ordered::in_order(
            self,
            cells,
            &mut || false,
            |this, cell| {
                let (d, scale) = this.cell_flux(&this.q, coordinate(&this.grid, cell))?;
                let volume = state.wet_volume(cell);
                if volume == 0.0 {
                    return Ok(0.0);
                }
                let original_div = divide(d.abs(), volume)?;
                let budget = roundoff(16, divide(scale, volume)?)?;
                if original_div > divergence_limit + budget {
                    return Err(VoxelMaterialError::Divergence {
                        actual: original_div,
                        limit: divergence_limit + budget,
                    });
                }
                Ok(d)
            },
            store,
        )?;
        let original = sum(self.residual.iter().map(|v| v.abs()))?;
        let flux_scale = sum(self.q.iter().flat_map(|v| v.iter()).map(|v| v.abs()))?;
        let mut correction_max = 0.0_f64;
        let mut correction_sum = 0.0;
        let sink = state.open.pressure_anchor();
        // A single outlet root would push a small residual between
        // otherwise identical planes. Close each plane at its own outlet.
        let span = match &self.flux_tree {
            Some(tree) => tree.outlet_span,
            None => state.planar_span(velocities),
        };
        let roots = span.map_or(1, |s| n[s]);
        // In a closed tank each identical plane is already compatible.
        // Routing roundoff into one common root would invent normal flow.
        let independent = if self.phase_scheme == PhaseScheme::Plic && sink.is_none() {
            state.tank_spans(velocities)
        } else {
            std::array::from_fn(|d| span == Some(d))
        };
        let reversed = sink
            .filter(|&(_, side)| side == 1)
            .map(|(axis, _)| axis.index());
        let orient = |mut p: [usize; 3]| {
            if let Some(d) = reversed {
                p[d] = n[d] - 1 - p[d];
            }
            p
        };
        let mut close_edge = |cell, axis, toward_high| {
            let correction = close_flux_edge(
                &self.grid,
                &mut self.q,
                &mut self.residual,
                cell,
                axis,
                toward_high,
            )?;
            correction_max = correction_max.max(correction);
            correction_sum = checked(correction_sum + correction)?;
            Ok::<_, VoxelMaterialError>(())
        };
        let (root, depth) = if let Some(tree) = &self.flux_tree {
            for node in tree.cells[roots..].iter().rev() {
                if cancel() {
                    return Err(VoxelMaterialError::Cancelled);
                }
                close_edge(
                    coordinate(&self.grid, node.index as usize),
                    node.axis,
                    node.parent_high,
                )?;
            }
            (tree.root, tree.depth)
        } else {
            // Preserve the Cartesian tree used by empty and rectangular domains.
            for ordered in (1..self.grid.cell_len()).rev() {
                if cancel() {
                    return Err(VoxelMaterialError::Cancelled);
                }
                let q = coordinate(&self.grid, ordered);
                let p = orient(q);
                if state.solid_cell(p) {
                    continue;
                }
                if (0..3).all(|d| independent[d] || q[d] == 0) {
                    continue;
                }
                let d = (0..3)
                    .find(|&d| {
                        !independent[d]
                            && q[d] > 0
                            && state.solid().is_none_or(|solid| {
                                let mut face = p;
                                face[d] += usize::from(reversed == Some(d));
                                !solid.blocks_face(Axis::ALL[d], face)
                            })
                    })
                    .ok_or(VoxelMaterialError::InvalidSolidBounds)?;
                close_edge(p, Axis::ALL[d], reversed == Some(d))?;
            }
            (orient([0; 3]), n.iter().sum::<usize>() - 3)
        };
        if let Some((axis, side)) = sink {
            let d = axis.index();
            for k in 0..roots {
                let mut cell = root;
                if let Some(s) = span {
                    cell[s] = k;
                }
                let mut face = cell;
                face[d] += side;
                let index = self.grid.face_unchecked(axis, face);
                let old = self.q[d][index];
                let residual = self.residual[self.grid.cell_unchecked(cell)];
                let new = checked(if side == 0 {
                    old + residual
                } else {
                    old - residual
                })?;
                let correction = (new - old).abs();
                self.q[d][index] = new;
                correction_max = correction_max.max(correction);
                correction_sum = checked(correction_sum + correction)?;
            }
        }
        let length = (depth + usize::from(sink.is_some())) as f64;
        let arithmetic = roundoff(16 * self.grid.cell_len(), flux_scale + original)?;
        if correction_max > original + arithmetic || correction_sum > length * original + arithmetic
        {
            return Err(VoxelMaterialError::Balance {
                stage: "flux closure correction",
                actual: correction_sum,
                budget: length * original + arithmetic,
            });
        }
        super::ordered::in_order(
            self,
            cells,
            &mut || false,
            |this, cell| Ok(this.cell_flux(&this.q, coordinate(&this.grid, cell))?.0),
            store,
        )?;
        let root_sum = sum(self.residual.iter().copied())?.abs();
        if root_sum > arithmetic {
            return Err(VoxelMaterialError::Balance {
                stage: "boundary flux closure",
                actual: root_sum,
                budget: arithmetic,
            });
        }
        Ok((
            correction_max,
            correction_sum,
            sum(self.residual.iter().map(|v| v.abs()))?,
        ))
    }
    fn build_phase_mass_flux(
        &mut self,
        state: &VoxelMaterialState,
        donors: PhaseDonors<'_>,
    ) -> Result<(), VoxelMaterialError> {
        let counts = self.grid.counts();
        let contrast = state.materials.liquid().density() - state.materials.gas().density();
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = self.grid.face_counts(axis);
            super::ordered::in_order(
                self,
                dims.into_iter().product(),
                &mut || false,
                |this, face| {
                    let p = [
                        face % dims[0],
                        face / dims[0] % dims[1],
                        face / (dims[0] * dims[1]),
                    ];
                    if state.periodic.0[d] && p[d] == counts[d] {
                        return Ok(None);
                    }
                    let q = this.q[d][face];
                    let diffusive = this
                        .diffusion
                        .map_or(Ok(0.0), |mix| mix.volume_flux(state, axis, p))?;
                    if q == 0.0 && diffusive == 0.0 {
                        return Ok(Some((0.0, 0.0)));
                    }
                    let advected = if q == 0.0 {
                        0.0
                    } else {
                        let upstream = donor(state, axis, p, q)?;
                        let fraction =
                            donors.trace(&this.grid, this.phase_scheme, axis, p, q, upstream);
                        scalar(q * fraction)?
                    };
                    let phase = if diffusive == 0.0 {
                        advected
                    } else {
                        checked(advected + diffusive)?
                    };
                    let gas = multiply(state.materials.gas().density(), q)?;
                    let mass = checked(gas + scalar(contrast * phase)?)?;
                    if diffusive == 0.0
                        && (mass == 0.0 || mass.is_sign_positive() != q.is_sign_positive())
                    {
                        return Err(VoxelMaterialError::ArithmeticFailure);
                    }
                    Ok(Some((phase, mass)))
                },
                |this, face, rates| {
                    if let Some((phase, mass)) = rates {
                        this.h[d][face] = phase;
                        this.j[d][face] = mass;
                    }
                    Ok(())
                },
            )?;
            state.periodic.copy_seam(&self.grid, axis, &mut self.h[d]);
            state.periodic.copy_seam(&self.grid, axis, &mut self.j[d]);
        }
        Ok(())
    }
    fn advect_phase(
        &mut self,
        state: &VoxelMaterialState,
        dt: f64,
        out: &mut [f64],
        exchange: &[[OpenExchange; 2]; 3],
        donors: PhaseDonors<'_>,
        substeps: usize,
    ) -> Result<([f64; 2], [f64; 2], f64, f64), VoxelMaterialError> {
        let before = phase_volumes(state, &state.liquid_fraction)?;
        if let Some(faces) = &mut self.interface_faces {
            faces.reset(state);
        }
        let mut totals = PhaseTotals::default();
        let mut max_courant = 0.0_f64;
        let mut continuity = 0.0_f64;
        let find = |this: &Self, out: &[f64], cell: usize| {
            let p = coordinate(&this.grid, cell);
            if state.solid_cell(p) {
                return Ok(None);
            }
            let v = state.wet_volume(cell);
            let f = state.liquid_fraction[cell];
            let local = substeps > 1 && subcycle::small(v, this.grid.cell_volume());
            let trace = donors.cells[cell];
            let mut increment = 0.0;
            let mut incoming = 0.0;
            let mut outgoing = 0.0;
            let mut local_scale = f;
            for axis in Axis::ALL {
                let d = axis.index();
                let mut hi = p;
                hi[d] += 1;
                for (face, lower) in [(p, true), (hi, false)] {
                    let q = this.q[d][this.grid.face_unchecked(axis, face)];
                    let c = divide(multiply(dt, q.abs())?, v)?;
                    let enters = if lower { q > 0.0 } else { q < 0.0 };
                    if enters {
                        incoming = checked(incoming + c)?;
                        let donor = donor(state, axis, face, q)?;
                        let donor =
                            donors.trace(&this.grid, this.phase_scheme, axis, face, q, donor);
                        increment = scalar(increment + c * (donor - trace))?;
                        local_scale = phase::scale(local_scale, c, donor.abs() + trace.abs())?;
                    } else {
                        outgoing = checked(outgoing + c)?;
                        if q != 0.
                            && (donors.traces.is_some()
                                || this.phase_scheme == PhaseScheme::Limited(axis))
                        {
                            let out = donors.trace(
                                &this.grid,
                                this.phase_scheme,
                                axis,
                                face,
                                q,
                                Donor::Cell(cell),
                            );
                            increment = scalar(increment - c * (out - trace))?;
                            local_scale = phase::scale(local_scale, c, out.abs() + trace.abs())?;
                        }
                    }
                    if let Some(diffusion) = this.diffusion
                        && let Some((weight, neighbor)) =
                            diffusion.neighbor_weight(state, axis, face, lower, dt)?
                    {
                        increment = checked(increment + multiply(weight, checked(neighbor - f)?)?)?;
                        local_scale = upper(local_scale + weight * (neighbor + f))?;
                    }
                }
            }
            let courant = incoming.max(outgoing) / if local { substeps as f64 } else { 1.0 };
            if courant > COURANT_LIMIT {
                return Err(VoxelMaterialError::Courant {
                    actual: courant,
                    limit: COURANT_LIMIT,
                });
            }
            let integrated = scalar(f + increment)?;
            let value = if local {
                // The substep endpoint must reproduce the update from the
                // same averaged donors that the slow neighbours consumed.
                let error = (out[cell] - integrated).abs();
                let budget = phase::local_roundoff(local_scale)?;
                if error > budget {
                    return Err(VoxelMaterialError::Balance {
                        stage: "local phase flux",
                        actual: error,
                        budget,
                    });
                }
                out[cell]
            } else {
                integrated
            };
            if !(0.0..=1.0).contains(&value) {
                return Err(VoxelMaterialError::InvalidFraction { cell });
            }
            // The sums accept this value before the mass is compared.
            let mass = || {
                let rho_old = state.materials.density(f);
                let rho_new = state.materials.density(value);
                let old_mass = multiply(v, rho_old)?;
                let new_mass = multiply(v, rho_new)?;
                let (mass_flux, flux_scale) = this.cell_flux(&this.j, p)?;
                let thin = {
                    // Net plus absolute flux gives twice the outward rate.
                    // Include a margin for cancellation in a heavy inflow.
                    let twice_out = mass_flux + flux_scale + (64. * f64::EPSILON) * flux_scale;
                    dt * twice_out >= old_mass
                };
                let defect = checked(checked(new_mass - old_mass)? + multiply(dt, mass_flux)?)?;
                let expected = multiply(
                    multiply(dt, state.materials.density(trace))?,
                    this.residual[cell],
                )?;
                let q_scale = this.cell_flux(&this.q, p)?.1;
                let bound = roundoff(
                    128,
                    old_mass + new_mass + dt * flux_scale + dt * rho_old * q_scale,
                )?;
                if (defect - expected).abs() > bound {
                    return Err(VoxelMaterialError::Balance {
                        stage: "cell mass continuity",
                        actual: (defect - expected).abs(),
                        budget: bound,
                    });
                }
                Ok((defect, thin))
            };
            Ok(Some(PhaseUpdate {
                terms: [v, local_scale, value, trace],
                courant,
                mass: mass(),
            }))
        };
        super::ordered::in_order(
            &mut (&mut *self, &mut *out),
            state.geometry().cell_len(),
            &mut || false,
            |(this, out), cell| find(this, out, cell),
            |(this, out), cell, update| {
                let Some(update) = update else {
                    out[cell] = 0.0;
                    this.mass_defect[cell] = 0.0;
                    return Ok(());
                };
                max_courant = max_courant.max(update.courant);
                out[cell] = update.terms[2];
                totals.accumulate(update.terms, dt, this.residual[cell])?;
                let (defect, thin) = update.mass?;
                if thin && let Some(faces) = &mut this.interface_faces {
                    faces.mark_cell(state, coordinate(&this.grid, cell));
                }
                this.mass_defect[cell] = defect;
                continuity = continuity.max(defect.abs());
                Ok(())
            },
        )?;
        let (after, bounds) = totals.finish(state, out, before, exchange)?;
        Ok((after, bounds, max_courant, continuity))
    }

    pub(super) fn exclude_open_cells(&mut self, covered: Option<[std::ops::Range<usize>; 3]>) {
        self.uncovered = covered.map(|covered| UncoveredOpenFaces {
            covered,
            exchange: [[OpenExchange::default(); 2]; 3],
        });
    }

    pub(super) fn uncovered_exchange(&self) -> Option<[[OpenExchange; 2]; 3]> {
        self.uncovered.as_ref().map(|part| part.exchange)
    }

    fn open_exchange(
        &self,
        state: &VoxelMaterialState,
        dt: f64,
    ) -> Result<[[OpenExchange; 2]; 3], VoxelMaterialError> {
        self.exchange_on(state, dt, |_| true)
    }

    fn exchange_on(
        &self,
        state: &VoxelMaterialState,
        dt: f64,
        include: impl Fn([usize; 3]) -> bool,
    ) -> Result<[[OpenExchange; 2]; 3], VoxelMaterialError> {
        self.exchange_from(state, &state.velocity, dt, include)
    }

    fn exchange_from(
        &self,
        state: &VoxelMaterialState,
        velocity: &[Vec<f64>; 3],
        dt: f64,
        include: impl Fn([usize; 3]) -> bool,
    ) -> Result<[[OpenExchange; 2]; 3], VoxelMaterialError> {
        let mut exchange = [[OpenExchange::default(); 2]; 3];
        self.transfer(state, velocity, dt, include, &mut exchange, true)?;
        Ok(exchange)
    }

    fn transfer(
        &self,
        state: &VoxelMaterialState,
        velocity: &[Vec<f64>; 3],
        dt: f64,
        include: impl Fn([usize; 3]) -> bool,
        exchange: &mut [[OpenExchange; 2]; 3],
        include_volume: bool,
    ) -> Result<(), VoxelMaterialError> {
        for axis in Axis::ALL {
            let d = axis.index();
            for (side, boundary) in state.open.0[d].into_iter().enumerate() {
                if boundary.is_none() && state.interface_phase[d].is_none() {
                    continue;
                }
                for mut p in lower_plane(&self.grid, d) {
                    p[d] = side * self.grid.counts()[d];
                    if !include(adjacent_cell(&self.grid, axis, p)) {
                        continue;
                    }
                    let index = self.grid.face_unchecked(axis, p);
                    // Both phase rates have already been consumed when
                    // replacing open momentum with a time-averaged value.
                    // The mass rate has the same direction as the volume.
                    let q = if include_volume {
                        self.q[d][index]
                    } else {
                        self.j[d][index]
                    };
                    if q == 0.0 {
                        continue;
                    }
                    let incoming = if side == 0 { q > 0.0 } else { q < 0.0 };
                    let face = &mut exchange[d][side];
                    let (volume, momentum) = if incoming {
                        (&mut face.volume_in_m3, &mut face.momentum_in_kg_m_s)
                    } else {
                        (&mut face.volume_out_m3, &mut face.momentum_out_kg_m_s)
                    };
                    if include_volume {
                        let h = self.h[d][index];
                        volume[0] = scalar(volume[0] + dt * h.abs())?;
                        volume[1] = checked(volume[1] + multiply(dt, (q - h).abs())?)?;
                    }
                    let mass = multiply(dt, self.j[d][index].abs())?;
                    for component in Axis::ALL {
                        let a = component.index();
                        let relative = if a == d {
                            velocity[d][index]
                        } else if incoming
                            && matches!(boundary, Some(OpenFace::VelocityInlet { .. }))
                        {
                            // The transport DOFs straddle this incoming panel.
                            let mut hi = p;
                            hi[a] += 1;
                            0.5 * state.inlet_tangent(axis, side, component, p)
                                + 0.5 * state.inlet_tangent(axis, side, component, hi)
                        } else {
                            let cell = adjacent_cell(&self.grid, axis, p);
                            let mut hi = cell;
                            hi[a] += 1;
                            0.5 * velocity[a][self.grid.face_unchecked(component, cell)]
                                + 0.5 * velocity[a][self.grid.face_unchecked(component, hi)]
                        };
                        let velocity = match state.solid_frame() {
                            Some(frame) => checked(relative + frame.velocity_m_s[a])?,
                            None => relative,
                        };
                        momentum[a] = checked(momentum[a] + momentum_product(mass, velocity)?)?;
                    }
                }
            }
        }
        Ok(())
    }
}

// Keep the outward-rounded global budgets on the host, in cell order,
// regardless of which backend evaluated the individual transport updates.
/// Volume rate through a face.
enum FaceRate {
    Open(f64),
    /// Equal to that of this lower face across a periodic seam.
    Seam(usize),
}

/// What one cell adds to the totals of the phase transport.
struct PhaseUpdate {
    /// Fluid volume, rounding scale, new fraction and donor mean.
    terms: [f64; 4],
    courant: f64,
    /// Mass defect, and whether the cell could lose all of its mass.
    mass: Result<(f64, bool), VoxelMaterialError>,
}
#[derive(Default)]
struct PhaseTotals {
    bounds: [f64; 2],
    induced: [f64; 2],
}
impl PhaseTotals {
    fn accumulate(
        &mut self,
        [v, local_scale, value, trace]: [f64; 4],
        dt: f64,
        residual: f64,
    ) -> Result<(), VoxelMaterialError> {
        let fraction_bound = phase::volume_roundoff(v, local_scale)?;
        for phase in 0..2 {
            // Gas is computed as 1-F, so it inherits F's absolute update
            // error even when the gas fraction itself is arbitrarily small.
            let bound = if phase == 0 {
                fraction_bound
            } else {
                upper(fraction_bound + roundoff(2, v * (1.0 + value.abs()))?)?
            };
            self.bounds[phase] = upper(self.bounds[phase] + bound)?;
            let old = if phase == 0 { trace } else { 1.0 - trace };
            self.induced[phase] =
                upper(self.induced[phase] + phase::residual_volume(dt, old, residual.abs())?)?;
        }
        Ok(())
    }

    fn finish(
        self,
        state: &VoxelMaterialState,
        out: &[f64],
        before: [f64; 2],
        exchange: &[[OpenExchange; 2]; 3],
    ) -> Result<([f64; 2], [f64; 2]), VoxelMaterialError> {
        let after = phase_volumes(state, out)?;
        let mut bounds = [0.0; 2];
        for phase in 0..2 {
            let (net, moved) = net_open_volume(exchange, phase)?;
            let reduction = roundoff(
                state.geometry().cell_len() + 4,
                before[phase] + after[phase] + moved,
            )?;
            let face_reduction = phase::transfer_roundoff(16 * state.geometry().cell_len(), moved)?;
            let arithmetic = upper(self.bounds[phase] + reduction)?;
            if self.induced[phase] > arithmetic {
                return Err(VoxelMaterialError::Balance {
                    stage: "phase residual volume",
                    actual: self.induced[phase],
                    budget: arithmetic,
                });
            }
            bounds[phase] = upper(arithmetic + self.induced[phase] + face_reduction)?;
            let change = (after[phase] - before[phase] - net).abs();
            if change > bounds[phase] {
                return Err(VoxelMaterialError::Balance {
                    stage: "phase volume",
                    actual: change,
                    budget: bounds[phase],
                });
            }
        }
        Ok((after, bounds))
    }
}

#[derive(Clone, Copy)]
enum MomentumStage<'a> {
    Donor,
    LimitedFirst,
    LimitedFinal(&'a [Vec<f64>; 3]),
    CenteredFirst,
    CenteredSecond(&'a [Vec<f64>; 3]),
    CenteredFinal(&'a [Vec<f64>; 3]),
}

struct CenteredSamples<'a> {
    velocity: &'a [f64],
    // The uniform case needs no neighboring mass reconstruction.
    new_fraction: Option<&'a [f64]>,
    old_mass: f64,
    new_mass: f64,
}

#[derive(Clone, Copy)]
struct MomentumFluxes<'a> {
    uniform_velocity: [bool; 3],
    previous_pressure: Option<&'a [f64]>,
    centered_interior: bool,
    grid: &'a GridGeometry,
    j: &'a [Vec<f64>; 3],
    mass_defect: &'a [f64],
    interior: Option<&'a [Vec<f64>; 3]>,
    local_donors: Option<(&'a [Vec<f64>; 3], Schedule<'a>)>,
}

type MomentumBounds = Result<(f64, f64), VoxelMaterialError>;

// Each job owns complete rows of a disposable velocity component. Read
// stage inputs only. Join in spatial order so simultaneous failures report
// the same first face as serial traversal. No partial seam is ever read.
fn momentum_rows(
    width: usize,
    first_row: usize,
    output: &mut [f64],
    update: &(impl Fn(usize, &mut [f64]) -> MomentumBounds + Sync),
) -> MomentumBounds {
    debug_assert_eq!(output.len() % width, 0);
    #[cfg(feature = "parallel")]
    // One face costs a fraction of a microsecond.
    if output.len() >= (4 * 1024).max(2 * width) && rayon::current_num_threads() > 1 {
        let rows = output.len() / width / 2;
        let (lo, hi) = output.split_at_mut(rows * width);
        let (left, right) = rayon::join(
            || momentum_rows(width, first_row, lo, update),
            || momentum_rows(width, first_row + rows, hi, update),
        );
        let (courant, defect) = left?;
        let (other_courant, other_defect) = right?;
        return Ok((courant.max(other_courant), defect.max(other_defect)));
    }
    update(first_row, output)
}

impl MomentumFluxes<'_> {
    fn dual_flux(
        &self,
        periodic: PeriodicAxes,
        axis: Axis,
        p: [usize; 3],
        normal: Axis,
        upper: bool,
    ) -> Result<f64, VoxelMaterialError> {
        let a = axis.index();
        let b = normal.index();
        let counts = self.grid.counts();
        if !periodic.0[a]
            && let Some(side) = face_side(p[a], counts[a])
        {
            if a == b && usize::from(upper) == side {
                return Ok(self.j[b][self.grid.face_unchecked(normal, p)]);
            }
            if a != b {
                // Only one adjacent half-cell contributes to the staggered
                // control volume at a pressure face.
                let mut face = adjacent_cell(self.grid, axis, p);
                face[b] += usize::from(upper);
                return checked(0.5 * self.j[b][self.grid.face_unchecked(normal, face)]);
            }
        }
        let mut first = p;
        let mut second = p;
        if a == b {
            if upper {
                second[b] += 1;
            } else {
                first[b] = periodic.previous(b, first[b], counts[b]);
            }
        } else {
            first[a] = periodic.previous(a, first[a], counts[a]);
            if upper {
                first[b] += 1;
                second[b] += 1;
            }
        }
        checked(
            0.5 * self.j[b][self.grid.face_unchecked(normal, first)]
                + 0.5 * self.j[b][self.grid.face_unchecked(normal, second)],
        )
    }
    // Independent coverage check for the CUDA centered kernel. Both
    // half-cells and every neighboring dual mass need full fluid volume.
    fn full_halo(&self, state: &VoxelMaterialState, a: usize, p: [usize; 3]) -> bool {
        let counts = self.grid.counts();
        if p[a] < 2 || (0..3).any(|d| p[d] == 0 || p[d] + 1 >= counts[d]) {
            return false;
        }
        let strides = [1, counts[0], counts[0] * counts[1]];
        let high = self.grid.cell_unchecked(p);
        let full = |i| state.wet_volume(i) == self.grid.cell_volume();
        [high, high - strides[a]].into_iter().all(|cell| {
            full(cell)
                && strides
                    .into_iter()
                    .all(|stride| full(cell - stride) && full(cell + stride))
        })
    }

    fn advect_stage(
        &self,
        state: &VoxelMaterialState,
        f: &[f64],
        dt: f64,
        stage: MomentumStage<'_>,
        out: &mut [Vec<f64>; 3],
    ) -> Result<(f64, f64), VoxelMaterialError> {
        let mut courant = 0.0_f64;
        let mut continuity = 0.0_f64;
        let counts = self.grid.counts();
        let periodic = state.periodic;
        use MomentumStage::*;
        let velocity = match stage {
            LimitedFinal(v) | CenteredSecond(v) | CenteredFinal(v) => v,
            _ => &state.velocity,
        };
        let uniform = state.materials.liquid().density() == state.materials.gas().density()
            && state.cut_cell_geometry().is_none()
            && state.open.is_empty();
        for axis in Axis::ALL {
            let a = axis.index();
            let dims = self.grid.face_counts(axis);
            let update = |first_row: usize, output: &mut [f64]| {
                let mut courant = 0.0_f64;
                let mut continuity = 0.0_f64;
                for (offset, row) in output.chunks_exact_mut(dims[0]).enumerate() {
                    let line = first_row + offset;
                    let j = line % dims[1];
                    let k = line / dims[1];
                    for (i, target) in row.iter_mut().enumerate() {
                        let p = [i, j, k];
                        let index = line * dims[0] + i;
                        if !state.face_active(axis, p) {
                            if state.interface_phase[a].is_some()
                                && face_side(p[a], counts[a]).is_some()
                            {
                                *target = state.velocity[a][index];
                                continue;
                            }
                            *target = face_side(p[a], counts[a])
                                .and_then(|side| state.prescribed_normal(axis, side, p))
                                .unwrap_or(0.0);
                            continue;
                        }
                        if self.centered_interior && self.full_halo(state, a, p) {
                            checked(*target)?;
                            continue;
                        }
                        if let Some(interior) = self.interior
                            && (0..3).all(|d| p[d] > 0 && p[d] + 1 < counts[d])
                            && state.wet_volume(self.grid.cell_unchecked(p))
                                == self.grid.cell_volume()
                        {
                            let mut low = p;
                            low[a] -= 1;
                            if state.wet_volume(self.grid.cell_unchecked(low))
                                == self.grid.cell_volume()
                            {
                                *target = checked(interior[a][index])?;
                                continue;
                            }
                        }
                        let old_mass = face_mass(state, &state.liquid_fraction, axis, p)?;
                        let new_mass = face_mass(state, f, axis, p)?;
                        let mut momentum_flux = 0.0;
                        let mut momentum_scale = 0.0;
                        let mut mass_flux = 0.0;
                        let mut mass_out = 0.0;
                        let mut scale = 0.0;
                        for normal in Axis::ALL {
                            for upper_side in [false, true] {
                                let flux = self.dual_flux(periodic, axis, p, normal, upper_side)?;
                                let signed = if upper_side { flux } else { -flux };
                                mass_flux = checked(mass_flux + signed)?;
                                mass_out = checked(mass_out + signed.max(0.0))?;
                                scale = checked(scale + flux.abs())?;
                                if flux == 0.0 {
                                    continue;
                                }
                                let speed = self.face_speed(
                                    state,
                                    axis,
                                    p,
                                    (normal, upper_side, flux),
                                    stage,
                                    CenteredSamples {
                                        velocity: &velocity[a],
                                        new_fraction: (!uniform).then_some(f),
                                        old_mass,
                                        new_mass,
                                    },
                                )?;
                                let transfer = momentum_product(signed, speed)?;
                                // Normal transfers can cancel down to a
                                // subnormal flux. Only the final impulse is
                                // scaled by dt through momentum_product.
                                momentum_flux = super::finite(momentum_flux + transfer)?;
                                if self.local_donors.is_some() {
                                    momentum_scale = checked(momentum_scale + transfer.abs())?;
                                }
                            }
                        }
                        // The shared phase flux changes the dual mass linearly.
                        // SSPRK3 evaluates at times 0, 1 and 1/2 of the step.
                        let half_mass = 0.5 * old_mass + 0.5 * new_mass;
                        let stage_mass = match stage {
                            LimitedFinal(_) | CenteredSecond(_) => new_mass,
                            CenteredFinal(_) => half_mass,
                            _ => old_mass,
                        };
                        let discharged = multiply(dt, mass_out)?;
                        let raw = divide(discharged, stage_mass)?;
                        let (steps, number) = match self.local_donors.map(|(_, plan)| plan) {
                            Some(Schedule::Cut(n)) if subcycle::local_face(state, axis, p) => {
                                (n, raw / n as f64)
                            }
                            Some(Schedule::Interface(faces)) if faces.contains(a, index) => {
                                (faces.steps[a], faces.peak[a])
                            }
                            _ => (1, raw),
                        };
                        courant = courant.max(number);
                        if number > COURANT_LIMIT {
                            return Err(VoxelMaterialError::Courant {
                                actual: number,
                                limit: COURANT_LIMIT,
                            });
                        }
                        let defect =
                            checked(checked(new_mass - old_mass)? + multiply(dt, mass_flux)?)?;
                        let expected = if state.open_face(axis, p).is_some() {
                            0.5 * self.mass_defect
                                [self.grid.cell_unchecked(adjacent_cell(self.grid, axis, p))]
                        } else {
                            let mut lo = p;
                            lo[a] = periodic.previous(a, lo[a], counts[a]);
                            0.5 * self.mass_defect[self.grid.cell_unchecked(lo)]
                                + 0.5 * self.mass_defect[self.grid.cell_unchecked(p)]
                        };
                        let bound = roundoff(64, old_mass + new_mass + dt * scale)?;
                        if (defect - expected).abs() > bound {
                            return Err(VoxelMaterialError::Balance {
                                stage: "dual mass continuity",
                                actual: (defect - expected).abs(),
                                budget: bound,
                            });
                        }
                        continuity = continuity.max(defect.abs());
                        if let Some(pressure) = self.previous_pressure {
                            // The pressure force is shared by all three stages.
                            // At a periodic seam the lower cell wraps. Blocked
                            // faces have already returned above.
                            let mut low = p;
                            low[a] = periodic.previous(a, low[a], counts[a]);
                            let jump = checked(
                                pressure[self.grid.cell_unchecked(p)]
                                    - pressure[self.grid.cell_unchecked(low)],
                            )?;
                            // Match the pressure correction on this same MAC
                            // mass. Flux uses the aperture, but acceleration
                            // uses the centre distance and arithmetic density.
                            // Hold the endpoint coefficient fixed in all stages.
                            let h = self.grid.spacing()[a];
                            let volume = self.grid.cell_volume();
                            let left = self.grid.cell_unchecked(low);
                            let right = self.grid.cell_unchecked(p);
                            let weight = if state.cut_cell_geometry().is_some()
                                && (state.wet_volume(left) != volume
                                    || state.wet_volume(right) != volume)
                            {
                                let rho = 0.5 * state.materials.density(f[left])
                                    + 0.5 * state.materials.density(f[right]);
                                divide(new_mass, multiply(rho, h)?)?
                            } else {
                                divide(volume, h)?
                            };
                            momentum_flux = checked(momentum_flux + multiply(weight, jump)?)?;
                        }
                        let momentum = checked(
                            multiply(stage_mass, velocity[a][index])?
                                - momentum_product(dt, momentum_flux)?,
                        )?;
                        // Combine momenta, never unweighted velocities. The
                        // second SSPRK3 stage represents the half-step mass.
                        let original = || multiply(old_mass, state.velocity[a][index]);
                        let (momentum, denominator) = match stage {
                            LimitedFinal(_) => {
                                (checked(0.5 * original()? + 0.5 * momentum)?, new_mass)
                            }
                            CenteredSecond(_) => {
                                (checked(0.75 * original()? + 0.25 * momentum)?, half_mass)
                            }
                            CenteredFinal(_) => {
                                (checked(original()? / 3. + (2. / 3.) * momentum)?, new_mass)
                            }
                            _ => (momentum, new_mass),
                        };
                        if steps > 1 {
                            // Check the locally integrated endpoint against the shared
                            // macrostep flux before publishing the conservative quotient.
                            let endpoint = multiply(*target, new_mass)?;
                            let error = (endpoint - momentum).abs();
                            // A resolved, very small transverse impulse may
                            // have a subnormal allowance. Round the budget
                            // outward without changing the transfer itself.
                            let budget = phase::transfer_roundoff(
                                128,
                                old_mass * velocity[a][index].abs()
                                    + endpoint.abs()
                                    + dt * momentum_scale,
                            )?;
                            if error > budget {
                                return Err(VoxelMaterialError::Balance {
                                    stage: "local momentum flux",
                                    actual: error,
                                    budget,
                                });
                            }
                        }
                        // For constant U every dual transfer is U times the
                        // same mass transfer. When continuity closes within
                        // roundoff, evaluate the quotient after
                        // cancelling that factor, verifying the integrated
                        // momentum independently at the original scale.
                        *target = if self.uniform_velocity[a] && defect.abs() <= bound {
                            let u = velocity[a][index];
                            let error = (multiply(denominator, u)? - momentum).abs();
                            let budget = phase::transfer_roundoff(
                                128,
                                (old_mass + denominator + dt * scale) * u.abs(),
                            )?;
                            if error > budget {
                                return Err(VoxelMaterialError::Balance {
                                    stage: "uniform momentum flux",
                                    actual: error,
                                    budget,
                                });
                            }
                            u
                        } else {
                            divide(momentum, denominator)?
                        };
                    }
                }
                Ok((courant, continuity))
            };
            let (number, defect) = momentum_rows(dims[0], 0, &mut out[a], &update)?;
            courant = courant.max(number);
            continuity = continuity.max(defect);
            periodic.copy_seam(self.grid, axis, &mut out[a]);
        }
        Ok((courant, continuity))
    }

    // Shared by the ordinary update and the interface replacement.
    fn face_speed(
        &self,
        state: &VoxelMaterialState,
        component: Axis,
        p: [usize; 3],
        (normal, upper, flux): (Axis, bool, f64),
        stage: MomentumStage<'_>,
        samples: CenteredSamples<'_>,
    ) -> Result<f64, VoxelMaterialError> {
        use MomentumStage::*;
        let a = component.index();
        Ok(match stage {
            Donor => self.momentum_donor(
                state,
                component,
                p,
                (normal, upper),
                flux,
                &self.local_donors.map_or(&state.velocity, |(mean, _)| mean)[a],
            ),
            LimitedFirst | LimitedFinal(_) => self.limited_momentum_speed(
                state,
                component,
                p,
                (normal, upper),
                flux,
                samples.velocity,
            )?,
            CenteredFirst | CenteredSecond(_) | CenteredFinal(_) => {
                self.centered_speed(state, component, p, (normal, upper), flux, samples)?
            }
        })
    }

    fn momentum_neighbor(
        &self,
        state: &VoxelMaterialState,
        component: Axis,
        mut p: [usize; 3],
        normal: Axis,
        upper: bool,
    ) -> Option<[usize; 3]> {
        let b = normal.index();
        if !state.periodic.0[b] {
            let extent = self.grid.face_counts(component)[b];
            if (upper && p[b] + 1 == extent) || (!upper && p[b] == 0) {
                return None;
            }
        }
        let count = self.grid.counts()[b];
        p[b] = if upper {
            state.periodic.next(b, p[b], count)
        } else {
            state.periodic.previous(b, p[b], count)
        };
        Some(p)
    }

    // With constant mass this is the arithmetic midpoint, so shared
    // transfers telescope in the semi-discrete kinetic energy balance.
    // Use the same attenuation from both sides of a density or cut-volume
    // jump. The donor fraction approaches one for very unequal masses.
    fn centered_speed(
        &self,
        state: &VoxelMaterialState,
        component: Axis,
        p: [usize; 3],
        (normal, upper): (Axis, bool),
        flux: f64,
        samples: CenteredSamples<'_>,
    ) -> Result<f64, VoxelMaterialError> {
        let Some(other) = self.momentum_neighbor(state, component, p, normal, upper) else {
            return Ok(self.momentum_donor(
                state,
                component,
                p,
                (normal, upper),
                flux,
                &state.velocity[component.index()],
            ));
        };
        let (up, down) = if upper == (flux > 0.) {
            (p, other)
        } else {
            (other, p)
        };
        let speed = |q| samples.velocity[self.grid.face_unchecked(component, q)];
        let donor = speed(up);
        if !state.face_active(component, other) {
            return Ok(donor);
        }
        let blend = if let Some(f) = samples.new_fraction {
            let neighbor_old = face_mass(state, &state.liquid_fraction, component, other)?;
            let neighbor_new = face_mass(state, f, component, other)?;
            let lo = samples
                .old_mass
                .min(samples.new_mass)
                .min(neighbor_old)
                .min(neighbor_new);
            let hi = samples
                .old_mass
                .max(samples.new_mass)
                .max(neighbor_old)
                .max(neighbor_new);
            0.5 * divide(lo, hi)?
        } else {
            0.5
        };
        checked((1. - blend) * donor + blend * speed(down))
    }

    fn limited_momentum_speed(
        &self,
        state: &VoxelMaterialState,
        component: Axis,
        p: [usize; 3],
        (normal, upper): (Axis, bool),
        flux: f64,
        velocity: &[f64],
    ) -> Result<f64, VoxelMaterialError> {
        let Some(other) = self.momentum_neighbor(state, component, p, normal, upper) else {
            // Hold the exterior trace used by the open exchange ledger for
            // both stages of the interval.
            return Ok(self.momentum_donor(
                state,
                component,
                p,
                (normal, upper),
                flux,
                &state.velocity[component.index()],
            ));
        };
        let (lower, higher) = if upper { (p, other) } else { (other, p) };
        let positive = flux > 0.0;
        let (upwind, downwind) = if positive {
            (lower, higher)
        } else {
            (higher, lower)
        };
        let speed = |q| velocity[self.grid.face_unchecked(component, q)];
        let donor = speed(upwind);
        if !state.face_active(component, upwind) || !state.face_active(component, downwind) {
            return Ok(donor);
        }
        let Some(upstream) = self
            .momentum_neighbor(state, component, upwind, normal, !positive)
            .filter(|&q| state.face_active(component, q))
        else {
            return Ok(donor);
        };
        let backward = checked(donor - speed(upstream))?;
        let forward = checked(speed(downwind) - donor)?;
        if !((backward > 0.0 && forward > 0.0) || (backward < 0.0 && forward < 0.0)) {
            return Ok(donor);
        }
        // Half of the monotonized central slope, evaluated in flow direction.
        let centered = checked(0.25 * backward + 0.25 * forward)?;
        let increment = centered.abs().min(backward.abs()).min(forward.abs());
        checked(donor + increment.copysign(forward))
    }

    fn momentum_donor(
        &self,
        state: &VoxelMaterialState,
        component: Axis,
        mut p: [usize; 3],
        (normal, upper): (Axis, bool),
        flux: f64,
        velocity: &[f64],
    ) -> f64 {
        let a = component.index();
        let b = normal.index();
        if (upper && flux < 0.0) || (!upper && flux > 0.0) {
            let counts = self.grid.counts();
            let side = usize::from(upper);
            let outside = if upper {
                p[b] + 1 == self.grid.face_counts(component)[b]
            } else {
                p[b] == 0
            };
            if outside && !state.periodic.0[b] {
                if a != b && matches!(state.open.0[b][side], Some(OpenFace::VelocityInlet { .. })) {
                    return state.inlet_tangent(normal, side, component, p);
                }
                // Pressure boundaries extrapolate tangential speed. An
                // outer normal DOF supplies its own outward transport speed.
            } else if upper {
                p[b] = state.periodic.next(b, p[b], counts[b]);
            } else {
                p[b] = state.periodic.previous(b, p[b], counts[b]);
            }
        }
        velocity[self.grid.face_unchecked(component, p)]
    }
}

pub(super) struct TransportTarget<'a> {
    pub fraction: &'a mut [f64],
    pub velocity: &'a mut [Vec<f64>; 3],
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub gpu: Option<&'a mut rheon_cuda::CutWorkspace>,
}

impl TransportWorkspace {
    #[cfg(test)]
    fn advect(
        &mut self,
        state: &VoxelMaterialState,
        dt: f64,
        divergence_limit: f64,
        fraction: &mut [f64],
        velocity: &mut [Vec<f64>; 3],
        mut cancel: impl FnMut() -> bool,
    ) -> Result<TransportReport, VoxelMaterialError> {
        self.prepare(
            state,
            dt,
            divergence_limit,
            TransportTarget {
                fraction,
                velocity,
                #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                gpu: None,
            },
            &mut cancel,
        )?
        .finish(cancel, None)
    }

    pub(super) fn prepare<'a>(
        &'a mut self,
        state: &'a VoxelMaterialState,
        dt: f64,
        divergence_limit: f64,
        target: TransportTarget<'a>,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<TransportStep<'a>, VoxelMaterialError> {
        let f = target.fraction;
        let velocity = target.velocity;
        if !dt.is_finite() || dt <= 0.0 {
            return Err(VoxelMaterialError::InvalidTimeStep);
        }
        if state.geometry() != &self.grid
            || f.len() != self.grid.cell_len()
            || Axis::ALL
                .iter()
                .any(|&a| velocity[a.index()].len() != self.grid.face_len(a))
        {
            return Err(VoxelMaterialError::LengthMismatch);
        }
        let (correction_max, correction_sum, residual_sum) =
            self.close_flux(state, divergence_limit, &mut cancel)?;
        // PLIC stores a trace for each flowing face in the disposable
        // velocity arrays. Momentum overwrites them after phase transport.
        if self.phase_scheme == PhaseScheme::Plic {
            geometric::reconstruct(
                state,
                &self.q,
                dt,
                velocity,
                &mut self.wall_planes,
                self.interface_faces.is_some(),
                &mut cancel,
            )?;
        }
        // The disposable X velocity field has at least one entry per
        // cell. It can hold the phase means until momentum starts.
        let [mean, _scale, _] = velocity;
        let mean = &mut mean[..self.grid.cell_len()];
        let phase_substeps = if let Some(local) = &mut self.local {
            local.phase(state, &self.q, dt, f, mean, &mut cancel)?
        } else {
            1
        };
        let donors = if phase_substeps > 1 {
            &*mean
        } else {
            state.liquid_fraction()
        };
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        let mut device = target.gpu;
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        // Relative diffusion is assembled by the host from neighboring
        // concentrations. The centered kernel consumes its matched mass flux.
        let accelerated = device
            .as_deref_mut()
            .filter(|_| self.diffusion.is_none() && self.phase_scheme != PhaseScheme::Plic)
            .map(|workspace| {
                self.cuda_phase(
                    workspace,
                    state,
                    dt,
                    phase_substeps,
                    donors,
                    [f, &mut _scale[..self.grid.cell_len()]],
                )
            })
            .transpose()?;
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        let accelerated = None;
        let (
            mut open_exchange,
            (phase_volumes, phase_budgets, volume_courant, cell_continuity_max),
        ) = if let Some(result) = accelerated {
            result
        } else {
            let donors = if self.phase_scheme == PhaseScheme::Plic {
                PhaseDonors {
                    cells: state.liquid_fraction(),
                    traces: Some(velocity),
                }
            } else {
                donors.into()
            };
            self.build_phase_mass_flux(state, donors)?;
            if cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let exchange = self.open_exchange(state, dt)?;
            let report = self.advect_phase(state, dt, f, &exchange, donors, phase_substeps)?;
            (exchange, report)
        };
        // These rates already include PLIC limiting, flux closure and
        // reservoir reversal. Momentum can reuse the liquid-rate storage.
        if let Some(tag) = &mut self.gas_tag {
            tag.advance(
                state,
                f,
                gas_tag::Transfers {
                    dt,
                    rates: [&self.q, &self.h],
                    residual: &self.residual,
                },
                &mut cancel,
            )?;
        }
        if let Some(mut exterior) = self.uncovered.take() {
            exterior.exchange = self.exchange_on(state, dt, |cell| {
                (0..3).any(|d| !exterior.covered[d].contains(&cell[d]))
            })?;
            self.uncovered = Some(exterior);
        }
        if cancel() {
            return Err(VoxelMaterialError::Cancelled);
        }
        // Advection of a spatially constant velocity component must keep
        // it constant, including across a density jump. Test the supplied
        // field exactly. Open faces can introduce a different velocity.
        let uniform_velocity = if self.phase_scheme == PhaseScheme::Plic
            && state.open.is_empty()
            && state.interface_phase.iter().all(Option::is_none)
        {
            state
                .velocity
                .each_ref()
                .map(|u| u[0] != 0. && u[1..].iter().all(|&v| v == u[0]))
        } else {
            [false; 3]
        };
        let momentum = MomentumFluxes {
            uniform_velocity,
            previous_pressure: if self.momentum_transport() == MomentumTransport::Incremental {
                state.pressure()
            } else {
                None
            },
            grid: &self.grid,
            j: &self.j,
            mass_defect: &self.mass_defect,
            interior: None,
            centered_interior: false,
            local_donors: None,
        };
        // Q is dead after phase transport for the isothermal local
        // integrator. Heat transport is explicitly excluded at admission.
        let (momentum_substeps, local_bound) = if let Some(local) = &mut self.local {
            momentum.local_momentum(local, state, f, dt, [velocity, &mut self.q], &mut cancel)?
        } else if let Some(faces) = &mut self.interface_faces {
            let steps = momentum.interface_momentum(
                faces,
                state,
                f,
                dt,
                [velocity, &mut self.q, &mut self.h],
                &mut cancel,
            )?;
            if steps > 1 && !state.open.is_empty() {
                for side in open_exchange.iter_mut().flatten() {
                    side.momentum_in_kg_m_s = [0.; 3];
                    side.momentum_out_kg_m_s = [0.; 3];
                }
                self.transfer(state, &self.q, dt, |_| true, &mut open_exchange, false)?;
            }
            (steps, 0.)
        } else {
            (1, 0.)
        };
        let schedule = self
            .interface_faces
            .as_ref()
            .map_or(Schedule::Cut(momentum_substeps), Schedule::Interface);
        let momentum = MomentumFluxes {
            local_donors: (momentum_substeps > 1).then_some((&self.q, schedule)),
            ..momentum
        };
        // The integrated phase flux is no longer consumed by this
        // isothermal integrator. Use that scratch for the regular interior.
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        let bulk = if let Some(device) = device.as_deref_mut()
            && matches!(self.momentum_work, MomentumWork::Donor)
        {
            let result = momentum.cuda_interior(
                device,
                state,
                f,
                dt,
                (MomentumStage::Donor, None),
                &mut self.h,
            )?;
            if cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            Some(result)
        } else {
            None
        };
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        let bulk: Option<(f64, f64)> = None;
        let momentum = MomentumFluxes {
            interior: bulk.map(|_| &self.h),
            ..momentum
        };
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        let full_pressure = if device.is_some()
            && let Some(pressure) = momentum.previous_pressure
            && let Some(cut) = state.cut_cell_geometry()
        {
            // Phase balance has consumed the residual scratch. Encode
            // the full-cell mask and pressure in one reusable field.
            for ((out, &volume), &p) in self
                .residual
                .iter_mut()
                .zip(cut.fluid_volumes())
                .zip(pressure)
            {
                *out = if volume == self.grid.cell_volume() {
                    checked(p)?
                } else {
                    f64::NAN
                };
            }
            Some(self.residual.as_slice())
        } else {
            None
        };
        let report = TransportReport {
            phase_volumes,
            phase_budgets,
            correction_max,
            correction_sum,
            residual_sum,
            phase_substeps,
            momentum_substeps,
            volume_courant,
            cell_continuity_max,
            mass_courant: local_bound.max(bulk.map_or(0., |b| b.0)),
            dual_continuity_max: bulk.map_or(0., |b| b.1),
            open_exchange,
        };
        Ok(TransportStep {
            state,
            fraction: f,
            dt,
            fluxes: momentum,
            velocity,
            work: &mut self.momentum_work,
            report,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            gpu: device,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            full_pressure,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Inflow, MaterialPair, MaterialProperties};
    use super::*;
    const LIMIT: usize = 64 * 1024 * 1024;
    fn materials(ratio: f64) -> MaterialPair {
        MaterialPair::new(
            MaterialProperties::new(ratio, 0.001).unwrap(),
            MaterialProperties::new(1.0, 0.000018).unwrap(),
        )
    }
    fn state(n: usize, pair: MaterialPair) -> VoxelMaterialState {
        let g = GridGeometry::new([n as u64; 3], [1.0; 3], [0.0; 3]).unwrap();
        let f = (0..g.cell_len())
            .map(|i| [0.0, 0.25, 0.75, 1.0][i % 4])
            .collect::<Vec<_>>();
        VoxelMaterialState::new(g, pair, &f, LIMIT).unwrap()
    }
    fn circulation(s: &mut VoxelMaterialState) {
        for (a, p, u) in [
            (Axis::X, [2, 1, 1], 0.125),
            (Axis::Y, [2, 2, 1], 0.125),
            (Axis::X, [2, 2, 1], -0.125),
            (Axis::Y, [1, 2, 1], -0.125),
        ] {
            s.velocity[a.index()][s.grid.face_unchecked(a, p)] = u;
        }
    }

    #[test]
    fn straining_flow_stretches_a_corner_wedge_to_the_outgoing_face() {
        // Prescribe the divergence-free field u=x, v=-y. The west
        // and south faces are walls. Supply the carrier fluid at the
        // north edge so numerical recirculation cannot refill the wedge.
        // A triangular wedge x+y<=1/2 in the corner has area 1/8.
        // At t>ln(2), integrate y <= exp(-t)/2 - x exp(-2t) over 0..1.
        let t = 1.25_f64;
        let exact = 0.5 * ((-t).exp() - (-2. * t).exp());
        for (steps, gas) in [(40, false), (160, false), (40, true), (160, true)] {
            let phase = |v: f64| if gas { 1. - v } else { v };
            let mut s = state(4, materials(1.));
            s.liquid_fraction.fill(phase(0.));
            for d in 0..2 {
                s.open.0[d][1] = Some(OpenFace::Pressure {
                    pressure_pa: 0.,
                    inflow: Inflow {
                        liquid_fraction: phase(0.),
                        temperature_kelvin: 293.15,
                    },
                });
            }
            for z in 0..4 {
                s.liquid_fraction[16 * z] = phase(0.125);
                for i in 0..=4 {
                    for j in 0..4 {
                        s.velocity[0][s.grid.face_unchecked(Axis::X, [i, j, z])] = i as f64;
                        s.velocity[1][s.grid.face_unchecked(Axis::Y, [j, i, z])] = -(i as f64);
                    }
                }
            }
            let mut w = TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell)
                .unwrap();
            w.phase_scheme = PhaseScheme::Plic;
            w.wall_planes = WallPlanes::new(&s, 0, LIMIT).unwrap();
            let mut f = vec![0.; s.grid.cell_len()];
            let mut u = faces(&s.grid).unwrap();
            let mut discharged = 0.;
            for i in 1..=steps {
                let report = w
                    .advect(&s, t / f64::from(steps), 1e-8, &mut f, &mut u, || false)
                    .unwrap();
                discharged += report.open_exchange[0][1].volume_out_m3[usize::from(gas)];
                w.wall_planes.commit();
                std::mem::swap(&mut s.liquid_fraction, &mut f);
                if t * f64::from(i) / f64::from(steps) <= 0.65 {
                    assert_eq!(s.liquid_fraction[0], phase(0.125));
                }
            }
            let observed = phase(s.liquid_fraction[0]);
            eprintln!("gas={gas} steps={steps} wedge={observed} exact={exact}");
            assert!(
                (observed - exact).abs() < 0.02 / f64::from(steps),
                "steps {steps}: {observed}, expected {exact}"
            );
            assert!(
                (s.liquid_fraction.iter().copied().map(phase).sum::<f64>() + discharged - 0.5)
                    .abs()
                    < 1e-13
            );
            for plane in s.liquid_fraction.as_chunks::<16>().0 {
                assert_eq!(plane, &s.liquid_fraction[..16]);
            }
        }
    }

    #[cfg(feature = "parallel")]
    #[test]
    fn momentum_rows_preserve_serial_fields_and_first_error() {
        let run = |workers| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            pool.install(|| {
                // A non-power-of-two count crosses row split boundaries.
                let n = 33;
                let grid = GridGeometry::new([n; 3], [1.; 3], [0.; 3]).unwrap();
                let phase = (0..grid.cell_len())
                    .map(|i| (i % 11) as f64 / 10.)
                    .collect::<Vec<_>>();
                let mut s = VoxelMaterialState::new_with_periodic_axes(
                    grid.clone(),
                    materials(50.),
                    &phase,
                    [true; 3],
                    LIMIT,
                )
                .unwrap();
                s.velocity[0].fill(0.25);
                for (i, v) in s.velocity[1].iter_mut().enumerate() {
                    *v = (i % n as usize) as f64 / 256. - 0.0625;
                }
                let outputs = [
                    MomentumTransport::DonorCell,
                    MomentumTransport::LimitedLinear,
                    MomentumTransport::Centered,
                ]
                .map(|method| {
                    let mut workspace =
                        TransportWorkspace::new(&grid, LIMIT, None, method).unwrap();
                    let mut f = vec![0.; grid.cell_len()];
                    let mut v = faces(&grid).unwrap();
                    let report = workspace
                        .advect(&s, 0.01, 1e-10, &mut f, &mut v, || false)
                        .unwrap();
                    let bits = |a: Vec<f64>| a.into_iter().map(f64::to_bits).collect::<Vec<_>>();
                    (
                        bits(f),
                        v.map(bits),
                        report.mass_courant.to_bits(),
                        report.dual_continuity_max.to_bits(),
                    )
                });
                let err = momentum_rows(33, 0, &mut vec![0.; 33 * 33 * 33], &|row, _| {
                    Err(VoxelMaterialError::Courant {
                        actual: row as f64 + 1.,
                        limit: 0.5,
                    })
                });
                assert!(matches!(
                    err,
                    Err(VoxelMaterialError::Courant { actual: 1., .. })
                ));
                outputs
            })
        };
        let serial = run(1);
        let parallel = run(4);
        assert!(serial == parallel);
    }

    #[test]
    fn limited_momentum_resolves_advected_transverse_velocity_across_periodic_seams() {
        use std::f64::consts::TAU;
        let material = MaterialProperties::new(1.0, 0.001).unwrap();
        let speed = |x: f64| 0.5 * (TAU * x).sin();
        let mut previous = None;
        for n in [16, 32, 64] {
            let h = 1.0 / n as f64;
            let grid = GridGeometry::new([n, 4, 4], [h, 0.25, 0.25], [0.0; 3]).unwrap();
            let phase = vec![1.0; grid.cell_len()];
            let trial = |method| {
                let mut state = VoxelMaterialState::new_with_periodic_axes(
                    grid.clone(),
                    MaterialPair::new(material, material),
                    &phase,
                    [true; 3],
                    LIMIT,
                )
                .unwrap();
                state.velocity[0].fill(1.0);
                for (i, velocity) in state.velocity[1].iter_mut().enumerate() {
                    *velocity = speed((i as u64 % n) as f64 * h + 0.5 * h);
                }
                let mut workspace = TransportWorkspace::new(&grid, LIMIT, None, method).unwrap();
                let mut f = vec![0.0; grid.cell_len()];
                let mut out = faces(&grid).unwrap();
                let dt = 0.2 * h;
                for _ in 0..5 * n / 2 {
                    workspace
                        .advect(&state, dt, 1e-10, &mut f, &mut out, || false)
                        .unwrap();
                    assert_eq!(f, phase);
                    assert!(out[0].iter().all(|u| (u - 1.0).abs() < 1e-13));
                    assert!(out[1].iter().all(|v| v.abs() <= 0.5 + 1e-13));
                    std::mem::swap(&mut state.velocity, &mut out);
                }
                // The transverse momentum over the complete periodic grid
                // is zero. Omit the duplicated upper Y seam.
                let transverse_momentum =
                    state.velocity[1][..grid.cell_len()].iter().sum::<f64>() * grid.cell_volume();
                assert!(transverse_momentum.abs() < 1e-14);
                let squared_error = (0..n as usize)
                    .map(|i| {
                        let x = (i as f64 + 0.5) * h;
                        (state.velocity[1][i] - speed(x - 0.5)).powi(2)
                    })
                    .sum::<f64>();
                (squared_error * h).sqrt()
            };
            let donor = trial(MomentumTransport::DonorCell);
            let limited = trial(MomentumTransport::LimitedLinear);
            eprintln!("{n} cells: donor RMS {donor:e} m/s, limited RMS {limited:e} m/s");
            assert!(limited < 0.3 * donor);
            if let Some(coarse) = previous {
                assert!(limited < 0.4 * coarse);
            }
            previous = Some(limited);
        }
    }

    #[test]
    fn centered_transport_matches_the_discrete_fourier_solution() {
        use std::f64::consts::TAU;
        const N: usize = 16;
        let h = 1. / N as f64;
        let grid = GridGeometry::new([N as u64, 4, 4], [h, 0.25, 0.25], [0.; 3]).unwrap();
        let phase = vec![1.; grid.cell_len()];
        let mut workspace =
            TransportWorkspace::new(&grid, LIMIT, None, MomentumTransport::Centered).unwrap();
        let mut out = faces(&grid).unwrap();
        let mut f = vec![0.; grid.cell_len()];
        for speed in [-1., 1.] {
            let mut s = VoxelMaterialState::new_with_periodic_axes(
                grid.clone(),
                materials(1.),
                &phase,
                [true; 3],
                LIMIT,
            )
            .unwrap();
            s.velocity[0].fill(speed);
            let theta = 3. * TAU / N as f64;
            for (i, u) in s.velocity[1].iter_mut().enumerate() {
                *u = 0.25 * (theta * (i % N) as f64).sin();
            }
            let dt = 0.4 * h;
            workspace
                .advect(&s, dt, 1e-10, &mut f, &mut out, || false)
                .unwrap();
            // On this mode the centered derivative is i*sin(theta)/h.
            // Evaluate the cubic RK polynomial instead of a reference step.
            let a = speed * dt * theta.sin() / h;
            for (i, u) in out[1].iter().enumerate() {
                let (sin, cos) = (theta * (i % N) as f64).sin_cos();
                let exact = 0.25 * ((1. - a * a / 2.) * sin - (a - a.powi(3) / 6.) * cos);
                assert!((u - exact).abs() < 2e-14);
            }
            let energy = |v: &[f64]| v[..grid.cell_len()].iter().map(|u| u * u).sum::<f64>();
            let ratio = energy(&out[1]) / energy(&s.velocity[1]);
            assert!((ratio - (1. - a.powi(4) / 12. + a.powi(6) / 36.)).abs() < 1e-13);
            assert_eq!(phase, f);
        }
    }
    #[test]
    fn nearly_equal_transverse_momentum_fluxes_cancel_on_periodic_rows() {
        let grid = GridGeometry::new([4; 3], [1.; 3], [0.; 3]).unwrap();
        let mut state = VoxelMaterialState::new_with_periodic_axes(
            grid.clone(),
            materials(1.),
            &[1.; 64],
            [true; 3],
            LIMIT,
        )
        .unwrap();
        state.velocity[0].fill(1.);
        let speed = 1e-300_f64;
        for (i, y) in state.velocity[1].iter_mut().enumerate() {
            *y = if i % 4 == 1 {
                speed.next_up().next_up()
            } else {
                speed
            };
        }
        for scheme in [MomentumTransport::Centered, MomentumTransport::DonorCell] {
            let mut workspace = TransportWorkspace::new(&grid, LIMIT, None, scheme).unwrap();
            let mut fraction = [0.; 64];
            let mut velocity = faces(&grid).unwrap();
            workspace
                .advect(&state, 0.125, 1e-10, &mut fraction, &mut velocity, || false)
                .unwrap();
            assert_eq!(fraction, [1.; 64]);
            assert!(velocity[1].iter().all(|&v| (v / speed - 1.).abs() < 1e-14));
        }
    }

    #[test]
    fn multistage_momentum_preserves_the_mass_weighted_periodic_sum() {
        for method in [
            MomentumTransport::LimitedLinear,
            MomentumTransport::Centered,
        ] {
            let grid = GridGeometry::new([8, 4, 4], [0.125, 0.25, 0.25], [0.0; 3]).unwrap();
            let fractions = (0..grid.cell_len())
                .map(|i| [0.2, 0.35, 0.8, 0.9][i % 4])
                .collect::<Vec<_>>();
            let mut state = VoxelMaterialState::new_with_periodic_axes(
                grid.clone(),
                materials(50.0),
                &fractions,
                [true; 3],
                LIMIT,
            )
            .unwrap();
            state.velocity[0].fill(-0.5);
            for (i, speed) in state.velocity[1].iter_mut().enumerate() {
                *speed = [0.45, 0.06, -0.28, -0.04, 0.35, 0.22, -0.05, 0.14][i % 8];
            }
            let momentum = |s: &VoxelMaterialState| {
                let mut sum = [0.0; 3];
                for (i, &fraction) in s.liquid_fraction.iter().enumerate() {
                    let cell = [i % 8, i / 8 % 4, i / 32];
                    let mass = (1.0 + 49.0 * fraction) * grid.cell_volume();
                    for d in 0..3 {
                        let axis = Axis::ALL[d];
                        let mut upper = cell;
                        upper[d] += 1;
                        let [low, high] =
                            [cell, upper].map(|q| s.velocity[d][grid.face_unchecked(axis, q)]);
                        sum[d] += 0.5 * mass * (low + high);
                    }
                }
                sum
            };
            let initial = momentum(&state);
            let mut workspace = TransportWorkspace::new(
                &grid,
                LIMIT,
                Some(BinaryDiffusion::new(&grid, 0.01, 0.0).unwrap()),
                method,
            )
            .unwrap();
            let mut fraction = vec![0.0; grid.cell_len()];
            let mut velocity = faces(&grid).unwrap();
            for _ in 0..12 {
                workspace
                    .advect(&state, 0.01, 1e-10, &mut fraction, &mut velocity, || false)
                    .unwrap();
                std::mem::swap(&mut state.liquid_fraction, &mut fraction);
                std::mem::swap(&mut state.velocity, &mut velocity);
                for (actual, expected) in momentum(&state).into_iter().zip(initial) {
                    assert!((actual - expected).abs() < 2e-13);
                }
            }
            assert!(initial[1].abs() > 0.01);
            assert_ne!(state.liquid_fraction, fractions);
        }
    }
    #[test]
    fn gradual_underflow_in_residual_allowance_rounds_outward() {
        let mut totals = PhaseTotals::default();
        let trace = 1e-282;
        let residual = 4e-23;
        let dt = 1.25e-4;
        let tiny: f64 = dt * trace * residual;
        assert!(tiny.is_subnormal());
        totals
            .accumulate([1. / 2097152., trace, trace, trace], dt, residual)
            .unwrap();
        assert!(totals.induced[0] >= tiny && totals.induced[0].is_normal());
        assert!(totals.induced[0] <= f64::MIN_POSITIVE.next_up());
    }

    #[test]
    fn gradual_underflow_preserves_representable_donor_tails() {
        let mut s = state(4, materials(2.));
        circulation(&mut s);
        let donor = s.grid.cell_unchecked([1, 1, 1]);
        let receiver = s.grid.cell_unchecked([2, 1, 1]);
        s.liquid_fraction.fill(0.);
        s.liquid_fraction[0] = 1.;
        let mut w =
            TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell).unwrap();
        let mut f = vec![0.; s.grid.cell_len()];
        let mut u = faces(&s.grid).unwrap();
        for bits in [1, 8, 1024] {
            s.liquid_fraction[donor] = f64::from_bits(bits);
            let report = w.advect(&s, 1., 1e-8, &mut f, &mut u, || false).unwrap();
            assert_eq!(f[receiver].to_bits(), bits / 8);
            assert_eq!(f[donor].to_bits(), bits - bits / 8);
            assert_eq!(report.phase_volumes, [1., 63.]);
            assert!(report.phase_budgets.iter().all(|&b| b < 1e-10));
        }
        assert_eq!(
            phase::scale(0., 0.125, f64::from_bits(1))
                .unwrap()
                .to_bits(),
            1
        );
        assert!(matches!(
            scalar(f64::NAN),
            Err(VoxelMaterialError::ArithmeticFailure)
        ));
        assert!(matches!(
            multiply(f64::MIN_POSITIVE, 0.5),
            Err(VoxelMaterialError::ArithmeticFailure)
        ));
    }

    #[test]
    fn dyadic_conservative_donors_and_matched_mass_momentum() {
        for pair in [
            materials(1.0),
            materials(2.0),
            materials(10.0),
            materials(100.0),
            materials(1000.0),
            MaterialPair::water_air(),
        ] {
            let mut s = state(4, pair);
            circulation(&mut s);
            let mut w = TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell)
                .unwrap();
            let mut f = vec![0.0; s.grid.cell_len()];
            let mut u = faces(&s.grid).unwrap();
            let dt = 0.25;
            let report = w.advect(&s, dt, 1e-8, &mut f, &mut u, || false).unwrap();
            for k in 0..4 {
                for j in 0..4 {
                    for i in 0..4 {
                        let p = [i, j, k];
                        let row = i + 4 * (j + 4 * k);
                        let mut flux = 0.0;
                        for d in 0..3 {
                            for hi in [false, true] {
                                let mut q = p;
                                if hi {
                                    q[d] += 1;
                                }
                                let dims = s.grid.face_counts(Axis::ALL[d]);
                                let face = q[0] + dims[0] * (q[1] + dims[1] * q[2]);
                                let speed = s.velocity[d][face];
                                if speed == 0.0 {
                                    continue;
                                }
                                let mut donor = q;
                                if speed > 0.0 {
                                    donor[d] -= 1;
                                }
                                let fc =
                                    s.liquid_fraction[donor[0] + 4 * (donor[1] + 4 * donor[2])];
                                flux += if hi { speed * fc } else { -speed * fc };
                            }
                        }
                        assert_eq!(f[row], s.liquid_fraction[row] - dt * flux);
                    }
                }
            }
            assert_eq!(report.correction_max, 0.0);
            assert_eq!(
                report.phase_volumes,
                phase_volumes(&s, &s.liquid_fraction).unwrap()
            );
            assert!(report.volume_courant <= 0.5 && report.mass_courant <= 0.5);
            assert!(report.cell_continuity_max < 1e-10 && report.dual_continuity_max < 1e-10);
            assert!(f.iter().all(|f| (0.0..=1.0).contains(f)));
        }
    }
    fn closed_patch(s: &mut VoxelMaterialState) {
        let n = s.grid.counts()[0];
        let h = s.grid.spacing()[0];
        let window = |i: usize| {
            let x = i as f64 / n as f64;
            (4.0 * x).min(4.0 * (1.0 - x)).min(1.0)
        };
        let psi = |i: usize, j: usize| 0.25 * (j as f64 * h) * window(i) * window(j);
        for k in 0..n {
            for j in 0..n {
                for i in 0..=n {
                    s.velocity[0][s.grid.face_unchecked(Axis::X, [i, j, k])] =
                        (psi(i, j + 1) - psi(i, j)) / h;
                }
            }
        }
        for k in 0..n {
            for j in 0..=n {
                for i in 0..n {
                    s.velocity[1][s.grid.face_unchecked(Axis::Y, [i, j, k])] =
                        -(psi(i + 1, j) - psi(i, j)) / h;
                }
            }
        }
    }

    #[test]
    fn pressure_reversal_uses_reservoir_inflow_and_the_swept_outlet_slab() {
        let mut s = state(4, materials(1000.));
        let mut w =
            TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell).unwrap();
        w.phase_scheme = PhaseScheme::Plic;
        let mut f = vec![f64::NAN; s.grid.cell_len()];
        let mut u = faces(&s.grid).unwrap();
        for v in &mut u {
            v.fill(f64::NAN);
        }
        // Each end cell is half water on the exterior side. The outlet
        // exports pure water, regardless of its configured backflow value.
        let reservoirs = [0.25, 0.875];
        s.open.0[0] = reservoirs.map(|liquid_fraction| {
            Some(OpenFace::Pressure {
                pressure_pa: 0.,
                inflow: Inflow {
                    liquid_fraction,
                    temperature_kelvin: 293.15,
                },
            })
        });
        for (i, value) in s.liquid_fraction.iter_mut().enumerate() {
            *value = [0.5, 0., 0., 0.5][i % 4];
        }
        let swept = 1. / 16.;
        for (entry, speed) in [swept, -swept].into_iter().enumerate() {
            s.velocity[0].fill(speed);
            let report = w.advect(&s, 1., 1e-8, &mut f, &mut u, || false).unwrap();
            for (side, inflow) in reservoirs.into_iter().enumerate() {
                let trace = if side == entry { inflow } else { 1. };
                let panel = s.grid.face_unchecked(Axis::X, [side * 4, 1, 1]);
                assert_eq!(w.h[0][panel], speed * trace);
                assert_eq!(w.j[0][panel], speed * (1. + 999. * trace));
                let exchange = report.open_exchange[0][side];
                let water = trace;
                if side == entry {
                    assert_eq!(exchange.volume_in_m3, [water, 1. - water]);
                    assert_eq!(exchange.volume_out_m3, [0.; 2]);
                } else {
                    assert_eq!(exchange.volume_out_m3, [water, 1. - water]);
                    assert_eq!(exchange.volume_in_m3, [0.; 2]);
                }
                let cell = s.grid.cell_unchecked([side * 3, 1, 1]);
                assert_eq!(
                    f[cell],
                    if side == entry {
                        0.5 + swept * inflow
                    } else {
                        0.5 - swept
                    }
                );
            }
            assert!(u[0].iter().all(|&v| v == speed));
        }
    }

    #[test]
    fn geometric_traces_share_available_water_and_gas_with_momentum() {
        // A closed four-face circulation moves 1/8 of a voxel through
        // each face. Water lies to the left. An outgoing right slab at
        // x=2 contains only air, subject to the half-mass export bound.
        for (interface, expected_trace) in [(0.75, 0.), (0.9375, 0.75)] {
            for swap in [false, true] {
                let mut s = state(4, materials(1000.));
                let phase = |f: f64| if swap { 1. - f } else { f };
                for (i, f) in s.liquid_fraction.iter_mut().enumerate() {
                    *f = phase([1., interface, 0., 0.][i % 4]);
                }
                circulation(&mut s);
                let mut w =
                    TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell)
                        .unwrap();
                w.phase_scheme = PhaseScheme::Plic;
                let mut f = vec![f64::NAN; s.grid.cell_len()];
                let mut u = faces(&s.grid).unwrap();
                for v in &mut u {
                    v.fill(f64::NAN);
                }
                let report = w.advect(&s, 1., 1e-8, &mut f, &mut u, || false).unwrap();
                let face = s.grid.face_unchecked(Axis::X, [2, 1, 1]);
                let trace = phase(expected_trace);
                assert!((w.h[0][face] - 0.125 * trace).abs() < 1e-14);
                assert!((w.j[0][face] - 0.125 * s.materials.density(trace)).abs() < 1e-11);
                let source = s.grid.cell_unchecked([1, 1, 1]);
                let destination = s.grid.cell_unchecked([2, 1, 1]);
                assert!(
                    (f[source] - phase(interface + 0.125 * (interface - expected_trace))).abs()
                        < 1e-14
                );
                assert!((f[destination] - phase(0.125 * expected_trace)).abs() < 1e-14);
                assert!(
                    (f.iter().sum::<f64>() - s.liquid_fraction.iter().sum::<f64>()).abs() < 1e-13
                );
                assert!(report.mass_courant <= 0.5 && report.volume_courant <= 0.5);
                assert!(u.iter().flatten().all(|v| v.is_finite()));
            }
        }
    }

    #[test]
    fn local_uniform_velocity_survives_material_mass_transport() {
        for ratio in [1.0, 10.0, 1000.0] {
            let mut s = state(8, materials(ratio));
            closed_patch(&mut s);
            let mut w = TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell)
                .unwrap();
            let mut f = vec![0.0; s.grid.cell_len()];
            let mut u = faces(&s.grid).unwrap();
            w.advect(&s, 0.01, 1e-8, &mut f, &mut u, || false).unwrap();
            let face = s.grid.face_unchecked(Axis::X, [4, 4, 3]);
            assert!((u[0][face] - 0.25).abs() < 1e-12);
        }
    }
    #[test]
    fn manufactured_nonzero_dual_defect_has_the_conditional_uniform_velocity_error() {
        let n = 8usize;
        let mut state = state(n, materials(1000.0));
        closed_patch(&mut state);
        let dt = 0.01;
        let mut workspace =
            TransportWorkspace::new(&state.grid, LIMIT, None, MomentumTransport::DonorCell)
                .unwrap();
        workspace.close_flux(&state, 1e-8, || false).unwrap();
        workspace
            .build_phase_mass_flux(&state, state.liquid_fraction().into())
            .unwrap();
        let mut fraction = vec![0.0; n * n * n];
        workspace
            .advect_phase(
                &state,
                dt,
                &mut fraction,
                &Default::default(),
                state.liquid_fraction().into(),
                1,
            )
            .unwrap();
        let cell = |p: [usize; 3]| p[0] + n * (p[1] + n * p[2]);
        let face = |d: usize, p: [usize; 3]| {
            let mut dims = [n; 3];
            dims[d] += 1;
            p[0] + dims[0] * (p[1] + dims[1] * p[2])
        };
        let target = [4usize, 4, 3];
        let lower = [3usize, 4, 3];
        assert_eq!(state.liquid_fraction[cell(target)], 0.0);
        let delta = 0.0001;
        assert!(fraction[cell(target)] + delta < 1.0);
        fraction[cell(target)] += delta;
        assert!(fraction.iter().all(|f| (0.0..=1.0).contains(f)));
        // Isolated algebraic kernel oracle: this deliberate candidate defect
        // is not an accepted phase update or a new physical mass source.
        let rho = |f: f64| f * 1000.0 + (1.0 - f) * 1.0;
        let volume = state.grid.spacing().into_iter().product::<f64>();
        let old_mass = state
            .liquid_fraction
            .iter()
            .map(|&f| volume * rho(f))
            .collect::<Vec<_>>();
        let new_mass = fraction
            .iter()
            .map(|&f| volume * rho(f))
            .collect::<Vec<_>>();
        let mut defects = vec![0.0; n * n * n];
        for k in 0..n {
            for j in 0..n {
                for i in 0..n {
                    let p = [i, j, k];
                    let mut outward = 0.0;
                    for d in 0..3 {
                        let mut hi = p;
                        hi[d] += 1;
                        outward += workspace.j[d][face(d, hi)] - workspace.j[d][face(d, p)];
                    }
                    let c = cell(p);
                    defects[c] = new_mass[c] - old_mass[c] + dt * outward;
                }
            }
        }
        workspace.mass_defect.copy_from_slice(&defects);
        let old_dual_mass = 0.5 * (old_mass[cell(lower)] + old_mass[cell(target)]);
        let new_dual_mass = 0.5 * (new_mass[cell(lower)] + new_mass[cell(target)]);
        let uniform = state.velocity[0][face(0, target)];
        assert_eq!(uniform, 0.25);
        // Independently assemble the six dual faces from Cartesian primary J.
        let mut outward_mass = 0.0;
        let mut outward_momentum = 0.0;
        let mut absolute_mass_flux = 0.0;
        let mut absolute_momentum_flux = 0.0;
        for normal in 0..3 {
            for upper_side in [false, true] {
                let (first, second) = if normal == 0 {
                    let mut neighbor = target;
                    if upper_side {
                        neighbor[0] += 1;
                    } else {
                        neighbor[0] -= 1;
                    }
                    (target, neighbor)
                } else {
                    let mut first = lower;
                    let mut second = target;
                    if upper_side {
                        first[normal] += 1;
                        second[normal] += 1;
                    }
                    (first, second)
                };
                let flux = 0.5
                    * (workspace.j[normal][face(normal, first)]
                        + workspace.j[normal][face(normal, second)]);
                let signed = if upper_side { flux } else { -flux };
                let mut donor = target;
                if upper_side && flux < 0.0 {
                    donor[normal] += 1;
                }
                if !upper_side && flux > 0.0 {
                    donor[normal] -= 1;
                }
                let velocity = state.velocity[0][face(0, donor)];
                if flux != 0.0 {
                    assert_eq!(velocity, uniform);
                }
                outward_mass += signed;
                outward_momentum += signed * velocity;
                absolute_mass_flux += flux.abs();
                absolute_momentum_flux += (signed * velocity).abs();
            }
        }
        let residual = new_dual_mass - old_dual_mass + dt * outward_mass;
        let half_cell_residual = 0.5 * (defects[cell(lower)] + defects[cell(target)]);
        let epsilon = 256.0 * f64::EPSILON;
        let mass_scale = old_dual_mass + new_dual_mass + dt * absolute_mass_flux;
        assert!((residual - half_cell_residual).abs() <= epsilon * mass_scale);
        assert!(
            residual.abs() > 0.001,
            "nonzero dual-defect case must be reached"
        );
        let mut output = faces(&state.grid).unwrap();
        MomentumFluxes {
            uniform_velocity: [false; 3],
            previous_pressure: None,
            grid: &workspace.grid,
            j: &workspace.j,
            mass_defect: &workspace.mass_defect,
            interior: None,
            centered_interior: false,
            local_donors: None,
        }
        .advect_stage(&state, &fraction, dt, MomentumStage::Donor, &mut output)
        .unwrap();
        let actual_error = output[0][face(0, target)] - uniform;
        let expected_error = -uniform * residual / new_dual_mass;
        // Absolute product/evaluation scales cover old/new momentum, flux,
        // residual cancellation and the final division/subtraction, rather
        // than scaling only by the small final signed error.
        let momentum_scale = (old_dual_mass * uniform).abs()
            + (new_dual_mass * uniform).abs()
            + dt * absolute_momentum_flux
            + uniform.abs() * mass_scale
            + (uniform * residual).abs();
        let allowance =
            epsilon * (momentum_scale / new_dual_mass + uniform.abs() + expected_error.abs());
        assert!(expected_error.abs() > 1e-6 && actual_error.abs() > 1e-6);
        assert!(
            (actual_error - expected_error).abs() <= allowance,
            "actual velocity error {actual_error}, expected {expected_error}, allowance {allowance}"
        );
        let direct_momentum = (old_dual_mass * uniform - dt * outward_momentum) / new_dual_mass;
        assert!((output[0][face(0, target)] - direct_momentum).abs() <= allowance);
    }

    #[test]
    fn finite_residual_correction_keeps_pure_phase_bounded() {
        let mut s = state(4, MaterialPair::water_air());
        s.liquid_fraction.fill(1.0);
        circulation(&mut s);
        let index = s.grid.face_unchecked(Axis::X, [2, 1, 1]);
        s.velocity[0][index] += 1e-12;
        let mut w =
            TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell).unwrap();
        let mut f = vec![0.0; s.grid.cell_len()];
        let mut u = faces(&s.grid).unwrap();
        let r = w.advect(&s, 0.01, 1e-8, &mut f, &mut u, || false).unwrap();
        assert!(r.correction_max > 0.0);
        assert!(r.residual_sum < 1e-16);
        assert!(f.iter().all(|f| *f == 1.0));
        s.velocity[0][index] += 0.01;
        assert!(matches!(
            w.advect(&s, 0.01, 1e-8, &mut f, &mut u, || false),
            Err(VoxelMaterialError::Divergence { .. })
        ));
    }
    #[test]
    fn translated_box_reference_refines_in_uniform_interior() {
        let mut errors = Vec::new();
        for n in [8usize, 16, 32] {
            let h = 1.0 / n as f64;
            let grid = GridGeometry::new([n as u64; 3], [h; 3], [0.0; 3]).unwrap();
            let original = |p: [usize; 3]| {
                let x = p.map(|i| (i as f64 + 0.5) * h);
                if x[0] >= 0.375
                    && x[0] < 0.5
                    && x[1] >= 0.375
                    && x[1] < 0.5
                    && x[2] >= 0.375
                    && x[2] < 0.625
                {
                    1.0
                } else {
                    0.0
                }
            };
            let f = (0..grid.cell_len())
                .map(|i| original(coordinate(&grid, i)))
                .collect::<Vec<_>>();
            let mut s =
                VoxelMaterialState::new(grid, MaterialPair::water_air(), &f, LIMIT).unwrap();
            closed_patch(&mut s);
            for field in &mut s.velocity {
                for u in field {
                    *u *= 16.0;
                }
            }
            let mut w = TransportWorkspace::new(&s.grid, LIMIT, None, MomentumTransport::DonorCell)
                .unwrap();
            let mut next = vec![0.0; s.grid.cell_len()];
            let time = 0.0625;
            let steps = (time / (0.02 * h)).ceil() as usize;
            let dt = time / steps as f64;
            for _ in 0..steps {
                w.close_flux(&s, 1e-8, || false).unwrap();
                w.build_phase_mass_flux(&s, s.liquid_fraction().into())
                    .unwrap();
                w.advect_phase(
                    &s,
                    dt,
                    &mut next,
                    &Default::default(),
                    s.liquid_fraction().into(),
                    1,
                )
                .unwrap();
                s.liquid_fraction.copy_from_slice(&next);
            }
            let shift = 4.0 * time;
            let lower = [0.375 + shift, 0.375, 0.375];
            let upper = [0.5 + shift, 0.5, 0.625];
            let mut error = 0.0;
            for (i, &f) in s.liquid_fraction.iter().enumerate() {
                let p = coordinate(&s.grid, i);
                let mut exact = 1.0;
                for d in 0..3 {
                    let lo = p[d] as f64 * h;
                    let hi = lo + h;
                    exact *= (hi.min(upper[d]) - lo.max(lower[d])).max(0.0) / h;
                }
                error += (f - exact).abs() * h * h * h;
            }
            errors.push(error);
        }
        assert!(errors[1] < errors[0] && errors[2] < errors[1], "{errors:?}");
    }
}
