//! Positive weighted viscous rows on the transported dual masses.
mod channel_end;
mod channel_sst;
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
mod cuda;
pub use channel_sst::{
    ChannelSstBalance, ChannelSstReport, SstBoundaries, SstInflow, SstProduction,
};
mod cut;
use cut::Marks;
pub(super) use cut::{Profiles, WallStripAudit, WallStrips};
pub use cut::{WallSourceResponse, WallStripFootprint, WallStripRegion};
mod developed;
mod eddy;
mod wall_law;
pub use eddy::ChannelEddyViscosity;
mod interface;
mod outer;
mod regular;
pub mod sst;
mod wale;
use super::ordered::in_order;
use super::regular::even_density;
use super::{
    ForceTorque, VoxelMaterialError, VoxelMaterialState, capacity, check_limit, checked, divide,
    face_mass, faces, gamma, multiply, payload, upper,
};
use crate::periodic::lower_plane;
use crate::{Axis, GridGeometry};
pub use cut::{CubicWallShear, CutWallCubicEstimate, CutWallEstimate, CutWallShear, CutWallYPlus};
pub use interface::InterfaceViscosity;
pub(super) use interface::{InterfaceStrain, Region};

// A tiny strain or force can still give a normal velocity increment
// after division by a small cell mass. WorkRoundoff covers lost quadratic
// products. Weights, masses and spectral bounds retain strict checks.
use super::finite as viscous_value;

impl VoxelMaterialState {
    fn strain_product(&self, a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
        if self.strips.is_some() {
            viscous_value(a * b)
        } else {
            super::finite_product(a, b)
        }
    }
    fn viscous_sum(&self, x: f64) -> Result<f64, VoxelMaterialError> {
        if self.strips.is_some() {
            viscous_value(x)
        } else {
            checked(x)
        }
    }
    fn viscous_product(&self, a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
        if self.strips.is_some() {
            viscous_value(a * b)
        } else {
            multiply(a, b)
        }
    }
    pub(super) fn viscous_ratio(
        &self,
        value: f64,
        divisor: f64,
    ) -> Result<f64, VoxelMaterialError> {
        if self.strips.is_some() && divisor.is_normal() {
            viscous_value(value / divisor)
        } else {
            divide(value, divisor)
        }
    }
}

#[derive(Clone, Copy, Default)]
struct WorkRoundoff {
    tiny: f64,
}

impl WorkRoundoff {
    fn product(&mut self, a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
        let value = a * b;
        if value.is_finite() && !value.is_normal() && a != 0.0 && b != 0.0 {
            self.tiny = upper(self.tiny + f64::MIN_POSITIVE)?;
            return Ok(0.0);
        }
        checked(value)
    }

    // Multiply the larger velocity by the mass first. If that product
    // underflows for a normal mass, the smaller velocity cannot recover it.
    fn weighted_product(&mut self, mass: f64, a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
        let (large, small) = if a.abs() >= b.abs() { (a, b) } else { (b, a) };
        let scaled = self.product(mass, large)?;
        self.product(scaled, small)
    }

    fn square(
        &mut self,
        weight: f64,
        value: f64,
        outward: bool,
    ) -> Result<f64, VoxelMaterialError> {
        let square = value * value;
        if value != 0.0 && square.is_finite() && !square.is_normal() {
            // Apply the weight first to recover representable weighted squares.
            // If this product underflows, so does its product with |value| < 1.
            let scaled = self.product(weight, value)?;
            let scaled = if outward { upper(scaled)? } else { scaled };
            self.product(scaled, value)
        } else {
            let square = if outward {
                upper(square)?
            } else {
                checked(square)?
            };
            self.product(weight, square)
        }
    }

    fn absorb(&mut self, other: Self) -> Result<(), VoxelMaterialError> {
        if other.tiny != 0.0 {
            self.tiny = upper(self.tiny + other.tiny)?;
        }
        Ok(())
    }

    fn budget(mut self, operations: usize, scale: f64) -> Result<f64, VoxelMaterialError> {
        let relative = upper(self.product(gamma(operations)?, scale)?)?;
        if self.tiny == 0.0 {
            Ok(relative)
        } else {
            upper(relative + self.tiny)
        }
    }
}

/// Energies (J) and power (W) of a friction update.
#[derive(Default)]
struct Advance {
    before: f64,
    after: f64,
    update: f64,
    work: f64,
    absolute_work: f64,
    energy: WorkRoundoff,
    power: WorkRoundoff,
}

/// Faces of a row that are updated together.
const LANES: usize = 32;

impl Advance {
    /// Update a piece of a row whose faces have the given masses in kg.
    /// Returns false without a change if a value needs the checked arithmetic.
    fn piece(&mut self, speeds: &mut [f64], force: &[f64], dt: f64, masses: &[f64; LANES]) -> bool {
        let count = speeds.len();
        let [mut old, mut push, mut fresh] = [[0.; LANES]; 3];
        old[..count].copy_from_slice(speeds);
        push[..count].copy_from_slice(force);
        // Energies before, after and of the change, work and its size.
        let mut sums = [[0.; 5]; 4];
        let mut plain = true;
        // Products of these stay in the range of normal numbers.
        let sound = |x: f64| (x == 0.) | ((x.abs() > 1e-70) & (x.abs() < 1e70));
        for first in (0..LANES).step_by(4) {
            for (k, sums) in sums.iter_mut().enumerate() {
                let i = first + k;
                let mass = masses[i];
                let delta = -(dt * push[i] / mass);
                let new = old[i] + delta;
                let work = old[i] * push[i];
                sums[0] += mass * (old[i] * old[i]);
                sums[1] += mass * (new * new);
                sums[2] += mass * (delta * delta);
                sums[3] += work;
                sums[4] += work.abs();
                plain &= sound(old[i]) & sound(new) & sound(delta) & sound(push[i]);
                plain &= (mass > 1e-70) & (mass < 1e70);
                fresh[i] = new;
            }
        }
        if !plain {
            return false;
        }
        let [before, after, update, work, absolute] =
            std::array::from_fn(|n| (sums[0][n] + sums[1][n]) + (sums[2][n] + sums[3][n]));
        speeds.copy_from_slice(&fresh[..count]);
        self.before += 0.5 * before;
        self.after += 0.5 * after;
        self.update += 0.5 * update;
        self.work += work;
        self.absolute_work += absolute * (1. + 64. * f64::EPSILON);
        true
    }

    fn absorb(&mut self, part: Self) -> Result<(), VoxelMaterialError> {
        self.before = checked(self.before + part.before)?;
        self.after = checked(self.after + part.after)?;
        self.update = checked(self.update + part.update)?;
        self.work = checked(self.work + part.work)?;
        self.absolute_work = upper(self.absolute_work + part.absolute_work)?;
        self.energy.absorb(part.energy)?;
        self.power.absorb(part.power)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ViscosityReport {
    /// Tangential stress magnitudes over cut patches at the viscous stage.
    /// Absent for other geometries and for unrepresentable summaries.
    pub cut_wall_shear: Option<CutWallShear>,
    /// Force and torque on the solid about its centroid. On a fixed
    /// geometry these sum tangential reactions at patch positions. The
    /// moving-cut update reports the force and torque work-conjugate to
    /// rigid motion, including normal strains at blocked MAC samples.
    pub wall_reaction: ForceTorque,
    /// Part of the reported solid shear force (N) whose transpose lands
    /// on fixed velocity samples, for example at a reentrant corner.
    /// Positive on the solid. Only the remaining part changes fluid momentum.
    pub constrained_solid_shear_n: [f64; 3],
    /// Tangential force on exterior walls, indexed by `[axis][low/high][component]`.
    pub domain_wall_force_n: [[[f64; 3]; 2]; 3],
    /// Maximum rate (1/s) across explicitly advanced strain terms.
    pub spectral_bound: f64,
    /// Kinetic energy before viscosity, including any wall profiles (J).
    pub kinetic_before: f64,
    /// Kinetic energy after viscosity, including any wall profiles (J).
    pub kinetic_after: f64,
    /// Interval-mean viscous loss rate (W), excluding numerical damping.
    pub dissipation: f64,
    /// Work of prescribed boundary speeds, developed end shear and
    /// temporary strip forcing, including both terms below.
    pub prescribed_work_j: f64,
    /// Work of the acceleration predictor during the two wall stages.
    pub strip_source_work_j: f64,
    /// Work of translating wall means into and out of the predictor.
    /// Together with strip_source_work_j this counts the net work left
    /// in the viscous update. The full pressure and body impulses follow.
    pub strip_reset_work_j: f64,
    /// Velocity-increment correction from explicitly sampled impulses.
    pub explicit_correction_j: f64,
    /// Loss from off-midpoint integration of implicit wall layers.
    pub implicit_damping_j: f64,
    /// Power residual of the explicit strain assembly (W).
    pub work_error: f64,
    pub work_budget: f64,
    /// Absolute residual in ΔK − work + dt × dissipation + implicit
    /// damping − explicit correction, in joules.
    pub identity_error: f64,
    pub arithmetic_budget: f64,
}

#[derive(Clone, Copy)]
struct Dof {
    axis: usize,
    index: usize,
    coefficient: f64,
    mass: f64,
}
impl Dof {
    fn sample(
        state: &VoxelMaterialState,
        axis: usize,
        p: [usize; 3],
        coefficient: f64,
    ) -> Result<Dof, VoxelMaterialError> {
        Region::Whole.sample(state, axis, p, coefficient)
    }
}

/// Friction of a turbulent layer on a tank wall beside a voxel, over that of a
/// linear profile with the same speed.
fn turbulence(state: &VoxelMaterialState, normal: Axis, p: [usize; 3]) -> f64 {
    let grid = &state.grid;
    let speed = Axis::ALL.into_iter().filter(|&axis| axis != normal);
    let speed = speed.map(|axis| {
        let mut high = p;
        high[axis.index()] += 1;
        let [a, b] = [p, high].map(|p| state.velocity(axis)[grid.face_unchecked(axis, p)]);
        0.5 * (a + b)
    });
    let speed = speed.fold(0_f64, |sum, v| sum.hypot(v));
    let d = normal.index();
    let width = state.stretch.as_ref().map_or(1., |s| s.width(d, p[d]));
    let distance = 0.5 * width * grid.spacing()[d];
    let phase = state.liquid_fraction[grid.cell_unchecked(p)];
    let kinematic = state.materials.viscosity(phase) / state.materials.density(phase);
    if kinematic == 0. {
        return 1.;
    }
    wall_law::factor(speed * distance / kinematic)
}

const EMPTY: Dof = Dof {
    axis: 0,
    index: 0,
    coefficient: 0.0,
    mass: 0.0,
};
fn panel_stiffness(
    state: &VoxelMaterialState,
    normal: Axis,
    fluid: [usize; 3],
) -> Result<f64, VoxelMaterialError> {
    let grid = state.geometry();
    let h = grid.spacing()[normal.index()];
    let mu = state
        .materials
        .viscosity(state.liquid_fraction[grid.cell_unchecked(fluid)]);
    // Each tangential sample owns half a wall panel and is half a cell from it.
    let stiffness = multiply(mu, divide(divide(grid.cell_volume(), h)?, h)?)?;
    Ok(state.stretch.as_ref().map_or(stiffness, |s| {
        let d = normal.index();
        stiffness * (s.area(d, fluid) / s.width(d, fluid[d]))
    }))
}

/// The velocity that receives one part of a strain.
#[derive(Clone, Copy)]
struct Target {
    axis: u8,
    fixed: bool,
    index: usize,
}

impl From<&Dof> for Target {
    fn from(dof: &Dof) -> Self {
        Self {
            // An axis is 0, 1 or 2.
            axis: dof.axis as u8,
            fixed: dof.mass == 0.0,
            index: dof.index,
        }
    }
}

/// One evaluated strain. The size matters: one thread adds all of them.
#[derive(Clone, Copy)]
enum Strain<const N: usize> {
    Skipped,
    Ready([Target; N], Response<N>),
}

impl<const N: usize> Strain<N> {
    fn new(
        state: &VoxelMaterialState,
        dofs: &[Dof; N],
        weight: f64,
    ) -> Result<Self, VoxelMaterialError> {
        let response = Response::new::<false>(state, dofs, weight, 0.0)?;
        Ok(Self::Ready(dofs.each_ref().map(Target::from), response))
    }
}

/// Force, power and stability bound of one strain sample, before they are
/// added to those of other samples.
#[derive(Clone, Copy)]
struct Response<const N: usize> {
    empty: bool,
    strain: f64,
    dissipation: f64,
    work_scale: f64,
    trace_work: f64,
    force: [f64; N],
    /// Bound of a free velocity, or the power of a prescribed one.
    bound: [f64; N],
    roundoff: WorkRoundoff,
}

impl<const N: usize> Response<N> {
    /// At most `N` samples contribute to the strain.
    fn new<const SOLID: bool>(
        state: &VoxelMaterialState,
        dofs: &[Dof],
        weight: f64,
        trace: f64,
    ) -> Result<Self, VoxelMaterialError> {
        let mut out = Self {
            empty: false,
            strain: 0.0,
            dissipation: 0.0,
            work_scale: 0.0,
            trace_work: 0.0,
            force: [0.0; N],
            bound: [0.0; N],
            roundoff: WorkRoundoff::default(),
        };
        if weight == 0.0 {
            out.empty = true;
            return Ok(out);
        }
        let mut strain = trace;
        let mut absolute_strain = trace.abs();
        let mut alpha = [0.0; 4];
        let mut alpha_sum = 0.0;
        for (i, dof) in dofs.iter().enumerate() {
            let stored = state.velocity[dof.axis][dof.index];
            if dof.mass == 0.0 && stored == 0.0 {
                continue;
            }
            let term = state.strain_product(dof.coefficient, stored)?;
            strain = viscous_value(strain + term)?;
            let scale = term.abs();
            if scale != 0. || absolute_strain != 0. {
                let magnitude = if scale == 0. { 0. } else { scale.next_up() };
                absolute_strain = viscous_value((absolute_strain + magnitude).next_up())?;
            }
            if dof.mass > 0.0 {
                let root = dof.mass.sqrt().next_down();
                alpha[i] = upper(divide(dof.coefficient.abs(), root)?)?;
                alpha_sum = upper(alpha_sum + alpha[i])?;
            }
        }
        out.strain = strain;
        out.dissipation = out.roundoff.square(weight, strain, false)?;
        // T = sum |c_i u_i| bounds cancellation inside a strain and in its
        // force-work contributions. W*T^2 also covers the sensitivity of the
        // stored strain, unlike the small signed final u.Ku or W*strain^2.
        out.work_scale = upper(out.roundoff.square(weight, absolute_strain, true)?)?;
        if trace != 0.0 {
            out.trace_work = out
                .roundoff
                .product(trace, state.viscous_product(weight, strain)?)?;
        }
        for (i, dof) in dofs.iter().enumerate() {
            let speed = state.velocity[dof.axis][dof.index];
            if dof.mass == 0.0 && !SOLID && speed == 0.0 {
                continue;
            }
            let value = state.strain_product(multiply(weight, dof.coefficient)?, strain)?;
            out.force[i] = value;
            if dof.mass > 0.0 {
                out.bound[i] = upper(multiply(upper(multiply(weight, alpha[i])?)?, alpha_sum)?)?;
            } else if speed != 0.0 {
                out.bound[i] = out.roundoff.product(speed, value)?;
            }
        }
        Ok(out)
    }
}

pub(crate) struct MaterialViscosityWorkspace {
    grid: GridGeometry,
    eddy: Option<eddy::Wale>,
    sst: Option<Box<channel_sst::Channel>>,
    quadratic_outer: bool,
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    gpu: Option<cuda::Exclusive<rheon_cuda::CutWorkspace>>,
    ku: [Vec<f64>; 3],
    row_bound: [Vec<f64>; 3],
    dissipation: f64,
    strain_work_scale: f64,
    power_roundoff: WorkRoundoff,
    cut_shear_totals: cut::ShearTotals,
    wall_reaction: ForceTorque,
    /// The part of `wall_reaction` on each moving body, about the same point.
    body_reactions: [ForceTorque; crate::cut_cell::MAX_CUT_BODIES],
    constrained_solid_shear_n: [f64; 3],
    domain_wall_force_n: [[[f64; 3]; 2]; 3],
    /// Moments of these forces about the origin of the coordinates.
    domain_wall_torque_n_m: [[[f64; 3]; 2]; 3],
    prescribed_power: f64,
    /// Rate of the extra damping by implicit friction, and the imbalance
    /// that its solver leaves.
    implicit_power: f64,
    implicit_slack: f64,
    allocated_bytes: usize,
}
impl MaterialViscosityWorkspace {
    pub(crate) fn new(grid: &GridGeometry, limit: usize) -> Result<Self, VoxelMaterialError> {
        check_limit(payload(0, 2, grid)?, limit)?;
        let ku = faces(grid)?;
        let row_bound = faces(grid)?;
        let allocated_bytes = capacity(ku.iter().chain(row_bound.iter()))?;
        check_limit(allocated_bytes, limit)?;
        Ok(Self {
            grid: grid.clone(),
            eddy: None,
            sst: None,
            quadratic_outer: false,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            gpu: None,
            ku,
            row_bound,
            dissipation: 0.0,
            strain_work_scale: 0.0,
            power_roundoff: WorkRoundoff::default(),
            cut_shear_totals: Default::default(),
            wall_reaction: ForceTorque::default(),
            body_reactions: Default::default(),
            constrained_solid_shear_n: [0.; 3],
            domain_wall_force_n: [[[0.0; 3]; 2]; 3],
            domain_wall_torque_n_m: [[[0.0; 3]; 2]; 3],
            prescribed_power: 0.0,
            implicit_power: 0.,
            implicit_slack: 0.,
            allocated_bytes,
        })
    }
    pub(crate) fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }
    // The next strain assembly rebuilds both fields. A periodic energy
    // audit can borrow them before assembly or between diffusion and
    // projection, which uses neither field.
    pub(super) fn energy_scratch(&mut self) -> (&mut [Vec<f64>; 3], &mut [Vec<f64>; 3]) {
        (&mut self.ku, &mut self.row_bound)
    }
    fn strain(
        &mut self,
        state: &VoxelMaterialState,
        dofs: &[Dof],
        weight: f64,
    ) -> Result<(), VoxelMaterialError> {
        self.strain_with_trace::<false>(state, dofs, weight, 0.0)
    }

    fn solid_strain(
        &mut self,
        state: &VoxelMaterialState,
        dofs: &[Dof],
        weight: f64,
    ) -> Result<(), VoxelMaterialError> {
        self.strain_with_trace::<true>(state, dofs, weight, 0.0)
    }

    fn strain_with_trace<const SOLID: bool>(
        &mut self,
        state: &VoxelMaterialState,
        dofs: &[Dof],
        weight: f64,
        trace: f64,
    ) -> Result<(), VoxelMaterialError> {
        let response = Response::<4>::new::<SOLID>(state, dofs, weight, trace)?;
        self.add_response::<SOLID, 4>(state, dofs.iter().map(Target::from), &response)
    }

    /// Add the parts of one strain to the shared fields and totals. These
    /// sums round, so every caller must keep a fixed order of the strains.
    fn add_response<const SOLID: bool, const N: usize>(
        &mut self,
        state: &VoxelMaterialState,
        targets: impl IntoIterator<Item = Target>,
        response: &Response<N>,
    ) -> Result<(), VoxelMaterialError> {
        self.add_parts::<SOLID, true, N>(state, targets, response, |_| true)
    }

    /// Like [Self::add_response], but only for the chosen targets. Without
    /// `FREE` add only the totals and the parts of fixed targets.
    fn add_parts<const SOLID: bool, const FREE: bool, const N: usize>(
        &mut self,
        state: &VoxelMaterialState,
        targets: impl IntoIterator<Item = Target>,
        response: &Response<N>,
        chosen: impl Fn(usize) -> bool,
    ) -> Result<(), VoxelMaterialError> {
        if response.empty {
            return Ok(());
        }
        self.power_roundoff.absorb(response.roundoff)?;
        self.dissipation = checked(self.dissipation + response.dissipation)?;
        self.strain_work_scale = upper(self.strain_work_scale + response.work_scale)?;
        if response.trace_work != 0.0 {
            self.prescribed_power = checked(self.prescribed_power + response.trace_work)?;
        }
        for (i, target) in targets.into_iter().enumerate() {
            if !chosen(i) {
                continue;
            }
            let (d, k, value) = (usize::from(target.axis), target.index, response.force[i]);
            if target.fixed {
                if SOLID {
                    // A fixed sample can carry a force even at zero
                    // velocity. Record the same transpose that would
                    // have acted on a free mass, without applying it.
                    let total = &mut self.constrained_solid_shear_n[d];
                    *total = state.viscous_sum(*total + value)?;
                }
                if state.velocity[d][k] != 0.0 {
                    self.prescribed_power = checked(self.prescribed_power + response.bound[i])?;
                }
                continue;
            }
            if FREE {
                self.ku[d][k] = viscous_value(self.ku[d][k] + value)?;
                self.row_bound[d][k] = upper(self.row_bound[d][k] + response.bound[i])?;
            }
        }
        Ok(())
    }
    fn assemble(
        &mut self,
        state: &VoxelMaterialState,
        cancelled: impl FnMut() -> bool,
    ) -> Result<f64, VoxelMaterialError> {
        self.assemble_region(state, Region::Whole, cancelled)?;
        let base = self.spectral_bound();
        if self.quadratic_outer {
            // See outer.rs for the full three-component work bound.
            upper(multiply(3., base)?)
        } else {
            Ok(base)
        }
    }

    fn assemble_region(
        &mut self,
        state: &VoxelMaterialState,
        region: Region,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        if &self.grid != state.geometry() {
            return Err(VoxelMaterialError::GeometryMismatch);
        }
        self.reset();
        if let Some(model) = &mut self.eddy {
            model.prepare(state, &mut cancelled)?;
        }
        self.assemble_bulk(state, region, &mut cancelled)?;
        self.assemble_end_shear(state)?;
        if let Some(model) = &mut self.sst {
            model.record_bulk_work(state, self.dissipation)?;
        }
        if !matches!(region, Region::Exterior(..)) {
            self.assemble_solid_shear(state, &mut cancelled)?;
        }
        if self.quadratic_outer {
            if !matches!(region, Region::Whole) {
                return Err(VoxelMaterialError::InvalidSettings);
            }
            self.assemble_quadratic_outer(state, &mut cancelled)
        } else {
            self.assemble_exterior_shear(state, region, None, &mut cancelled)
        }
    }

    fn reset(&mut self) {
        self.dissipation = 0.0;
        self.strain_work_scale = 0.0;
        self.power_roundoff = WorkRoundoff::default();
        self.cut_shear_totals = Default::default();
        self.wall_reaction = ForceTorque::default();
        self.body_reactions = Default::default();
        self.constrained_solid_shear_n = [0.; 3];
        self.domain_wall_force_n = [[[0.0; 3]; 2]; 3];
        self.domain_wall_torque_n_m = [[[0.0; 3]; 2]; 3];
        self.prescribed_power = 0.0;
        self.implicit_power = 0.;
        self.implicit_slack = 0.;
    }

    fn spectral_bound(&self) -> f64 {
        self.row_bound.iter().fold(0., |most, bounds| {
            crate::parallel::maximum(most, bounds.len(), |i| bounds[i])
        })
    }

    // The wall limit of the eddy viscosity is zero. Only interior strains use the
    // enhanced coefficient. Their stresses and stability bound share it.
    pub(super) fn bulk_viscosity(&self, state: &VoxelMaterialState, i: usize) -> f64 {
        if let Some(model) = &self.sst {
            return model.dynamic_viscosity(i);
        }
        match &self.eddy {
            Some(model) => model.effective[i],
            None => state.materials.viscosity(state.liquid_fraction[i]),
        }
    }

    fn assemble_bulk(
        &mut self,
        state: &VoxelMaterialState,
        region: Region,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        self.assemble_bulk_with_wall(state, region, None, cancelled)
    }

    /// The two samples and the integrated viscosity of a normal strain.
    fn normal_strain(
        &self,
        state: &VoxelMaterialState,
        region: Region,
        p: [usize; 3],
        d: usize,
    ) -> Result<([Dof; 2], f64), VoxelMaterialError> {
        let cell = self.grid.cell_unchecked(p);
        let mu = checked(self.bulk_viscosity(state, cell))?;
        let mut hi = p;
        hi[d] += 1;
        let mut h = self.grid.spacing()[d];
        let mut volume = state.wet_volume(cell);
        if let Some(stretch) = &state.stretch {
            h *= stretch.width(d, p[d]);
            volume *= stretch.size(p);
        }
        let a = divide(1.0, h)?;
        let dofs = [
            region.sample(state, d, p, -a)?,
            region.sample(state, d, hi, a)?,
        ];
        let weight = multiply(2.0, multiply(mu, volume)?)?;
        Ok((dofs, weight))
    }

    fn shear_strain(
        &self,
        state: &VoxelMaterialState,
        region: Region,
        near: Option<&Marks>,
        (a, b): (usize, usize),
        p: [usize; 3],
    ) -> Result<Strain<4>, VoxelMaterialError> {
        let n = self.grid.counts();
        let mut h = self.grid.spacing();
        if !state.periodic.active_face(a, p[a], n[a]) || !state.periodic.active_face(b, p[b], n[b])
        {
            return Ok(Strain::Skipped);
        }
        let previous_a = state.periodic.previous(a, p[a], n[a]);
        let previous_b = state.periodic.previous(b, p[b], n[b]);
        let mut cells = [p; 4];
        cells[1][a] = previous_a;
        cells[2][b] = previous_b;
        cells[3][a] = previous_a;
        cells[3][b] = previous_b;
        if cells.into_iter().any(|p| {
            region.covered(p) || state.solid_cell(p) || near.is_some_and(|near| near.cell(p))
        }) {
            return Ok(Strain::Skipped);
        }
        // On cut cells take the harmonic mean of integrated
        // coefficients. Each contribution then vanishes with
        // the volume supporting its strain sample.
        let cut = state.cut_cell_geometry();
        let mut mu = [0.0; 4];
        for (coefficient, cell) in mu.iter_mut().zip(cells) {
            let i = self.grid.cell_unchecked(cell);
            let viscosity = self.bulk_viscosity(state, i);
            *coefficient = match cut {
                Some(g) => multiply(viscosity, g.fluid_volumes()[i])?,
                None => viscosity,
            };
        }
        let minimum = mu.iter().copied().fold(f64::INFINITY, f64::min);
        let harmonic = if minimum == 0.0 {
            0.0
        } else {
            let mut denominator = 0.0;
            for x in mu {
                denominator = checked(denominator + divide(minimum, x)?)?;
            }
            multiply(minimum, divide(4.0, denominator)?)?
        };
        let mut harmonic = harmonic;
        if let Some(stretch) = &state.stretch {
            // The strain fills the box between the centres of its voxels.
            let [gap_a, gap_b] = [stretch.gap(a, p[a]), stretch.gap(b, p[b])];
            let c = 3 - a - b;
            harmonic *= gap_a * gap_b * stretch.width(c, p[c]);
            h[a] *= gap_a;
            h[b] *= gap_b;
        }
        let mut pa = p;
        pa[b] = previous_b;
        let mut pb = p;
        pb[a] = previous_a;
        let ca = divide(1.0, h[b])?;
        let cb = divide(1.0, h[a])?;
        let mut dofs = [EMPTY; 4];
        dofs[0] = region.sample(state, a, pa, -ca)?;
        dofs[1] = region.sample(state, a, p, ca)?;
        dofs[2] = region.sample(state, b, pb, -cb)?;
        dofs[3] = region.sample(state, b, p, cb)?;
        let weight = if cut.is_some() {
            if dofs.iter().any(|dof| dof.mass == 0.0) {
                return Ok(Strain::Skipped);
            }
            harmonic
        } else {
            multiply(harmonic, self.grid.cell_volume())?
        };
        Strain::new(state, &dofs, weight)
    }

    fn assemble_bulk_with_wall(
        &mut self,
        state: &VoxelMaterialState,
        region: Region,
        near: Option<&Marks>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if self.gpu.is_some()
            && !self.eddy.as_ref().is_some_and(|model| model.bodies)
            && state.stretch.is_none()
        {
            return self.assemble_cuda(state, region, near, cancelled);
        }
        if let Some(near) = near
            && matches!(region, Region::Whole)
            && state.periodic.0 == [false; 3]
            && state.strips.is_none()
            && state.developed_axis.is_none()
            && self.sst.is_none()
        {
            return self.assemble_around_walls(state, near, cancelled);
        }
        self.assemble_every_strain(state, region, near, cancelled)
    }

    fn assemble_every_strain(
        &mut self,
        state: &VoxelMaterialState,
        region: Region,
        near: Option<&Marks>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        for a in &mut self.ku {
            a.fill(0.0);
        }
        for a in &mut self.row_bound {
            a.fill(0.0);
        }
        if let Some(axis) = state.developed_axis {
            return self.assemble_developed(state, axis, cancelled);
        }
        let n = self.grid.counts();
        in_order(
            self,
            n.into_iter().product(),
            cancelled,
            |this, i| {
                let p = super::coordinate(&this.grid, i);
                let mut strains = [Strain::<2>::Skipped; 3];
                if region.covered(p) || state.solid_cell(p) || near.is_some_and(|near| near.cell(p))
                {
                    return Ok(strains);
                }
                for (d, strain) in strains.iter_mut().enumerate() {
                    let (dofs, weight) = this.normal_strain(state, region, p, d)?;
                    *strain = Strain::new(state, &dofs, weight)?;
                }
                Ok(strains)
            },
            |this, _, strains| {
                for strain in &strains {
                    if let Strain::Ready(targets, response) = strain {
                        this.add_response::<false, 2>(state, *targets, response)?;
                    }
                }
                Ok(())
            },
        )?;
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            let mut dims = n;
            dims[a] += 1;
            dims[b] += 1;
            in_order(
                self,
                dims.into_iter().product(),
                cancelled,
                |this, i| {
                    let p = [i % dims[0], i / dims[0] % dims[1], i / (dims[0] * dims[1])];
                    this.shear_strain(state, region, near, (a, b), p)
                },
                |this, _, strain| {
                    if let Strain::Ready(targets, response) = &strain {
                        this.add_response::<false, 4>(state, *targets, response)?;
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
    fn assemble_exterior_shear(
        &mut self,
        state: &VoxelMaterialState,
        region: Region,
        near: Option<&Marks>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        let grid = state.geometry();
        let counts = grid.counts();
        // A wall at rest in the laboratory has the opposite tangential speed
        // in a grid translating along periodic axes.
        let frame_speed = state
            .solid_frame()
            .map_or([0.0; 3], |frame| frame.velocity_m_s);
        for normal in Axis::ALL {
            let d = normal.index();
            for (side, enabled) in state.no_slip_walls.0[d].into_iter().enumerate() {
                if !enabled {
                    continue;
                }
                for mut fluid in lower_plane(grid, d) {
                    if cancelled() {
                        return Err(VoxelMaterialError::Cancelled);
                    }
                    fluid[d] = side * (counts[d] - 1);
                    if region.covered(fluid)
                        || state.solid_cell(fluid)
                        || near.is_some_and(|near| near.cell(fluid))
                    {
                        continue;
                    }
                    let mut stiffness = panel_stiffness(state, normal, fluid)?;
                    if self.eddy.as_ref().is_some_and(|model| model.bodies) {
                        stiffness = multiply(stiffness, turbulence(state, normal, fluid))?;
                    }
                    for tangent in Axis::ALL.into_iter().filter(|&axis| axis != normal) {
                        let a = tangent.index();
                        for offset in [0, 1] {
                            let mut p = fluid;
                            p[a] += offset;
                            let dof = region.sample(state, a, p, 1.0)?;
                            let speed = checked(state.velocity[a][dof.index] + frame_speed[a])?;
                            let reaction = multiply(stiffness, speed)?;
                            self.strain_with_trace::<false>(
                                state,
                                &[dof],
                                stiffness,
                                frame_speed[a],
                            )?;
                            let force = &mut self.domain_wall_force_n[d][side][a];
                            *force = checked(*force + reaction)?;
                            let mut at = state.face_middle_m(tangent, p);
                            at[d] = state.plane_m(d, side * counts[d]);
                            self.add_wall_torque((d, side), a, reaction, at);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Moment about the origin of a force along `a` on a side of the domain.
    fn add_wall_torque(&mut self, (d, side): (usize, usize), a: usize, force: f64, at: [f64; 3]) {
        let [b, c] = [(a + 1) % 3, (a + 2) % 3];
        let torque = &mut self.domain_wall_torque_n_m[d][side];
        torque[b] += at[c] * force;
        torque[c] -= at[b] * force;
    }

    /// Friction on the sides of the domain in the last step, with moments
    /// about the origin of the coordinates.
    pub(in crate::voxel_material) fn domain_wall_loads(&self) -> [[ForceTorque; 2]; 3] {
        std::array::from_fn(|d| {
            std::array::from_fn(|side| ForceTorque {
                force_n: self.domain_wall_force_n[d][side],
                torque_n_m: self.domain_wall_torque_n_m[d][side],
            })
        })
    }

    fn assemble_solid_shear(
        &mut self,
        state: &VoxelMaterialState,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        let Some(solid) = state.solid() else {
            return Ok(());
        };
        let grid = &state.grid;
        let center = solid.center(grid);
        if let Some(cut) = state.cut_cell_geometry() {
            for wall in cut.walls() {
                if cancelled() {
                    return Err(VoxelMaterialError::Cancelled);
                }
                self.cut_shear(state, cut, wall)?;
            }
            return Ok(());
        }
        solid.panels(|normal, _, face, fluid| {
            if cancelled() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let d = normal.index();
            let h = grid.spacing()[d];
            let stiffness = panel_stiffness(state, normal, fluid)?;
            for tangent in Axis::ALL.into_iter().filter(|&axis| axis != normal) {
                let a = tangent.index();
                for offset in [0, 1] {
                    let mut p = fluid;
                    p[a] += offset;
                    let dof = Dof::sample(state, a, p, 1.0)?;
                    let force = multiply(stiffness, state.velocity[a][dof.index])?;
                    self.solid_strain(state, &[dof], stiffness)?;
                    let mut position = grid
                        .face_position(tangent, p)
                        .ok_or(VoxelMaterialError::GeometryMismatch)?;
                    position[d] = grid.origin()[d] + face[d] as f64 * h;
                    self.wall_reaction.apply(
                        tangent,
                        force,
                        std::array::from_fn(|i| position[i] - center[i]),
                    )?;
                }
            }
            Ok(())
        })
    }
    pub(crate) fn apply(
        &mut self,
        state: &mut VoxelMaterialState,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ViscosityReport, VoxelMaterialError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(VoxelMaterialError::InvalidTimeStep);
        }
        let spectral_bound = self.assemble(state, &mut cancelled)?;
        self.advance_viscosity(state, dt, spectral_bound, Region::Whole, cancelled)
            .map(|(report, _, _)| report)
    }

    fn advance_viscosity(
        &mut self,
        state: &mut VoxelMaterialState,
        dt: f64,
        spectral_bound: f64,
        region: Region,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(ViscosityReport, f64, f64), VoxelMaterialError> {
        self.advance_with_mass(
            state,
            dt,
            spectral_bound,
            (matches!(region, Region::Whole), false),
            |s, axis, p, _| region.mass(s, axis, p),
            cancelled,
        )
    }

    /// Apply the same strain rows with a diagonal change of inertia.
    /// The original row bounds R dominate the symmetric strain matrix
    /// K in the sense K <= diag(R_i m_i), from 2ab <= a² + b² on
    /// each mass-normalized cross term. Thus max R_i m_i / M_i bounds
    /// the spectrum with the new masses M. Fixed faces stay fixed.
    pub(super) fn apply_with_cut_mass(
        &mut self,
        state: &mut VoxelMaterialState,
        masses: &[Vec<f64>; 3],
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ViscosityReport, VoxelMaterialError> {
        self.assemble_region(state, Region::Whole, &mut cancelled)?;
        let mut bound = 0.0_f64;
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, _] = self.grid.face_counts(axis);
            for (i, &row) in self.row_bound[d].iter().enumerate() {
                if row == 0. {
                    continue;
                }
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                let old = face_mass(state, state.liquid_fraction(), axis, p)?;
                let ratio = upper(divide(old, masses[d][i])?)?;
                bound = bound.max(upper(multiply(row, ratio)?)?);
            }
        }
        self.advance_with_mass(
            state,
            dt,
            bound,
            (true, false),
            |_, axis, _, i| Ok(masses[axis.index()][i]),
            cancelled,
        )
        .map(|(report, _, _)| report)
    }

    /// Apply the friction on the faces of one axis. The speeds are kept out
    /// of `state` meanwhile. Sums use fixed blocks of faces and so do not
    /// depend on the number of threads.
    fn advance_axis(
        &self,
        state: &VoxelMaterialState,
        (axis, dt, whole): (Axis, f64, bool),
        velocity: &mut [f64],
        mass_at: &(
             impl Fn(&VoxelMaterialState, Axis, [usize; 3], usize) -> Result<f64, VoxelMaterialError>
             + Sync
         ),
        total: &mut Advance,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        let [nx, ny, _] = self.grid.face_counts(axis);
        let ku = &self.ku[axis.index()];
        let mut none = vec![(); velocity.len()]; // takes no memory
        let one =
            |part: &mut Advance, i: usize, speed: &mut f64| -> Result<(), VoxelMaterialError> {
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                let mass = mass_at(state, axis, p, i)?;
                if mass == 0. {
                    return Ok(());
                }
                let old = *speed;
                let force = ku[i];
                if old.to_bits() == 0 && force == 0.0 {
                    return Ok(());
                }
                let impulse = dt * force;
                let delta = if impulse.abs() < f64::MIN_POSITIVE
                    && force != 0.
                    && mass.is_normal()
                    && mass < 1.
                {
                    // Divide first if scaling by dt lost significant bits.
                    state.viscous_product(-dt, force / mass)?
                } else {
                    -state.viscous_ratio(state.viscous_product(dt, force)?, mass)?
                };
                let new = state.viscous_sum(old + delta)?;
                for (speed, energy) in [
                    (old, &mut part.before),
                    (new, &mut part.after),
                    (delta, &mut part.update),
                ] {
                    let square = part.energy.square(mass, speed, false)?;
                    *energy = checked(*energy + part.energy.product(0.5, square)?)?;
                }
                let work = part.power.product(old, force)?;
                part.work = checked(part.work + work)?;
                part.absolute_work = upper(part.absolute_work + upper(work.abs())?)?;
                *speed = new;
                Ok(())
            };
        super::ordered::in_rows(
            self.grid.face_counts(axis),
            velocity,
            &mut none,
            cancelled,
            Advance::default,
            |part, p, row, _| {
                let first = self.grid.face_unchecked(axis, p);
                for (k, piece) in row.chunks_mut(LANES).enumerate() {
                    let start = k * LANES;
                    let i = first + start;
                    let force = &ku[i..i + piece.len()];
                    let p = [p[0] + start, p[1], p[2]];
                    let density = whole.then(|| even_density(state, axis, p, piece.len()));
                    if let Some(density) = density.flatten() {
                        let mut masses = [1.; LANES];
                        if let Some(stretch) = &state.stretch {
                            stretch.duals(axis.index(), p, &mut masses[..piece.len()]);
                        }
                        let voxel = self.grid.cell_volume() * density;
                        if part.piece(piece, force, dt, &masses.map(|size| size * voxel)) {
                            continue;
                        }
                    }
                    for (offset, speed) in piece.iter_mut().enumerate() {
                        one(part, i + offset, speed)?;
                    }
                }
                Ok(())
            },
            |part| total.absorb(part),
        )
    }

    fn advance_with_mass(
        &mut self,
        state: &mut VoxelMaterialState,
        dt: f64,
        spectral_bound: f64,
        // The second one tells that open water carries its whole mass.
        (check_decay, whole): (bool, bool),
        mass_at: impl Fn(
            &VoxelMaterialState,
            Axis,
            [usize; 3],
            usize,
        ) -> Result<f64, VoxelMaterialError>
        + Sync,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(ViscosityReport, f64, f64), VoxelMaterialError> {
        let number = multiply(dt, spectral_bound)?;
        if number > 1.0 {
            return Err(VoxelMaterialError::ViscousStability { number });
        }
        let mut total = Advance::default();
        for axis in Axis::ALL {
            let d = axis.index();
            let mut velocity = std::mem::take(&mut state.velocity[d]);
            let result = self.advance_axis(
                state,
                (axis, dt, whole),
                &mut velocity,
                &mass_at,
                &mut total,
                &mut cancelled,
            );
            state.velocity[d] = velocity;
            result?;
            state
                .periodic
                .copy_seam(&self.grid, axis, &mut state.velocity[d]);
        }
        let Advance {
            before,
            after,
            update: update_energy,
            work,
            absolute_work,
            energy: mut energy_roundoff,
            power,
        } = total;
        self.power_roundoff.absorb(power)?;
        let power_work_error =
            (work + self.prescribed_power - self.dissipation - self.implicit_power).abs();
        let power_budget = std::mem::take(&mut self.power_roundoff).budget(
            128 * self.grid.cell_len(),
            upper(upper(self.strain_work_scale + absolute_work)? + self.dissipation)?,
        )?;
        let power_budget = upper(power_budget + self.implicit_slack)?;
        if power_work_error > power_budget {
            return Err(VoxelMaterialError::Balance {
                stage: "strain work",
                actual: power_work_error,
                budget: power_budget,
            });
        }
        let dissipated = energy_roundoff.product(dt, self.dissipation)?;
        let prescribed_work_j = energy_roundoff.product(dt, self.prescribed_power)?;
        let energy_change = checked(checked(after - before)? - prescribed_work_j)?;
        let implicit_damping_j = energy_roundoff.product(dt, self.implicit_power)?;
        let lost = checked(dissipated + implicit_damping_j)?;
        let identity_error = checked(energy_change + lost - update_energy)?.abs();
        let propagated = upper(energy_roundoff.product(dt, power_budget)?)?;
        let direct_arithmetic_budget = energy_roundoff.budget(
            128 * self.grid.cell_len(),
            before
                + after
                + dissipated
                + update_energy
                + prescribed_work_j.abs()
                + implicit_damping_j.abs(),
        )?;
        let arithmetic_budget = upper(direct_arithmetic_budget + propagated)?;
        if self.quadratic_outer {
            // A local wall row may add energy. Check the global bound on
            // the explicit correction before accepting the full update.
            let allowed = 0.5 * number * dissipated;
            let excess = checked((update_energy - allowed).max(0.))?;
            if excess > arithmetic_budget {
                return Err(VoxelMaterialError::Balance {
                    stage: "quadratic exterior strain",
                    actual: excess,
                    budget: arithmetic_budget,
                });
            }
        }
        // A nested region may gain energy from its partner. The combined
        // update checks decay after both local identities have passed.
        if identity_error > arithmetic_budget || (check_decay && energy_change > arithmetic_budget)
        {
            return Err(VoxelMaterialError::Balance {
                stage: "viscous energy",
                actual: identity_error.max(energy_change),
                budget: arithmetic_budget,
            });
        }
        Ok((
            ViscosityReport {
                cut_wall_shear: self.cut_shear_totals.report(),
                wall_reaction: self.wall_reaction,
                constrained_solid_shear_n: self.constrained_solid_shear_n,
                domain_wall_force_n: self.domain_wall_force_n,
                spectral_bound,
                kinetic_before: before,
                kinetic_after: after,
                dissipation: self.dissipation,
                prescribed_work_j,
                strip_source_work_j: 0.,
                strip_reset_work_j: 0.,
                explicit_correction_j: update_energy,
                implicit_damping_j,
                work_error: power_work_error,
                work_budget: power_budget,
                identity_error,
                arithmetic_budget,
            },
            update_energy,
            work,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::roundoff;
    use super::super::{MaterialPair, MaterialProperties};
    use super::*;
    const LIMIT: usize = 64 * 1024 * 1024;

    #[test]
    fn half_cell_no_slip_traction_balances_the_steady_parabola() {
        let rho = 2.0;
        let mu = 0.5;
        let acceleration = 2.0;
        let h = 0.125;
        let grid = GridGeometry::new([4, 8, 4], [0.5, h, 0.5], [0.0; 3]).unwrap();
        let material = MaterialProperties::new(rho, mu).unwrap();
        let mut state = VoxelMaterialState::new_with_periodic_axes(
            grid.clone(),
            MaterialPair::new(material, material),
            &vec![1.0; grid.cell_len()],
            [true, false, true],
            LIMIT,
        )
        .unwrap();
        state.no_slip_walls = super::super::NoSlipWalls([[false; 2], [true; 2], [false; 2]]);
        for k in 0..4 {
            for j in 0..8 {
                let y = (j as f64 + 0.5) * h;
                let speed = rho * acceleration / (2.0 * mu) * (y * (1.0 - y) + 0.25 * h * h);
                for i in 0..=4 {
                    state.velocity[0][grid.face_unchecked(Axis::X, [i, j, k])] = speed;
                }
            }
        }
        let reference = state.velocity[0].clone();
        let mut stress = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        let dt = 0.005;
        let report = stress.apply(&mut state, dt, || false).unwrap();
        for (&before, &after) in reference.iter().zip(state.velocity(Axis::X)) {
            assert!((after - before + acceleration * dt).abs() < 1e-14);
        }
        let expected = 4.0 * rho * acceleration * 0.5;
        for force in report.domain_wall_force_n[1] {
            assert!((force[0] - expected).abs() < 1e-14);
            assert_eq!(force[1..], [0.0; 2]);
        }
        assert_eq!(report.prescribed_work_j, 0.0);
    }

    #[test]
    fn stationary_laboratory_fluid_has_no_wall_shear_in_a_translating_grid() {
        let grid = GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap();
        let material = MaterialProperties::new(1.0, 0.25).unwrap();
        let mut state = VoxelMaterialState::new_with_periodic_axes(
            grid.clone(),
            MaterialPair::new(material, material),
            &vec![1.0; grid.cell_len()],
            [true, false, false],
            LIMIT,
        )
        .unwrap();
        state.no_slip_walls = super::super::NoSlipWalls([[false; 2], [true; 2], [false; 2]]);
        state.frame = Some(super::super::SolidFrame {
            translation_m: [0.0; 3],
            velocity_m_s: [0.25, 0.0, 0.0],
        });
        state.velocity[0].fill(-0.25);
        let report = MaterialViscosityWorkspace::new(&grid, LIMIT)
            .unwrap()
            .apply(&mut state, 0.005, || false)
            .unwrap();
        assert_eq!(report.domain_wall_force_n, [[[0.0; 3]; 2]; 3]);
        assert_eq!(report.prescribed_work_j, 0.0);
        assert_eq!(report.dissipation, 0.0);
        assert!(state.velocity(Axis::X).iter().all(|&speed| speed == -0.25));
    }

    #[test]
    fn solid_panel_shear_reaction_matches_linear_wall_gradient_and_moment() {
        let grid = GridGeometry::new([6; 3], [0.25; 3], [0.0; 3]).unwrap();
        let solid = crate::SolidBox::new(&grid, [2; 3], [4; 3]).unwrap();
        let properties = MaterialProperties::new(1.0, 0.1).unwrap();
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            MaterialPair::new(properties, properties),
            &vec![1.0; grid.cell_len()],
            [false; 3],
            Some(crate::solid_mask::OccupiedSolid::Box(solid)),
            LIMIT,
        )
        .unwrap();
        for z in 2..4 {
            for x in 2..=4 {
                state.velocity[0][grid.face_unchecked(Axis::X, [x, 1, z])] = 0.4;
            }
        }
        let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        let report = workspace.apply(&mut state, 0.001, || false).unwrap();
        assert!((report.wall_reaction.force_n[0] - 0.08).abs() < 1e-14);
        assert!((report.wall_reaction.torque_n_m[2] - 0.02).abs() < 1e-14);
        assert!(report.wall_reaction.torque_n_m[1].abs() < 1e-14);
    }
    fn tiny_periodic_shear(rho: f64) -> Result<VoxelMaterialState, VoxelMaterialError> {
        let grid = GridGeometry::new([4; 3], [0.25; 3], [0.; 3]).unwrap();
        let fluid = MaterialProperties::new(rho, rho / 64.).unwrap();
        let mut state = VoxelMaterialState::new_with_periodic_axes(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &[1.; 64],
            [true; 3],
            LIMIT,
        )
        .unwrap();
        // The X checkerboard has viscous decay rate 4ν/h² = 1/s.
        // At density one, every force is half the smallest normal.
        for (i, u) in state.velocity[1].iter_mut().enumerate() {
            *u = if i % 2 == 0 { 32. } else { -32. } * f64::MIN_POSITIVE;
        }
        let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        workspace.apply(&mut state, 1. / 16., || false)?;
        Ok(state)
    }

    #[test]
    fn periodic_shear_recovers_normal_velocity_from_tiny_force() {
        let state = tiny_periodic_shear(1.).unwrap();
        for (i, &u) in state.velocity(Axis::Y).iter().enumerate() {
            assert_eq!(u, if i % 2 == 0 { 30. } else { -30. } * f64::MIN_POSITIVE);
        }
    }

    #[test]
    fn periodic_shear_rejects_a_force_that_rounds_to_zero() {
        // Scaling both coefficients preserves the decay rate, but the
        // force on each sample no longer fits in the intermediate array.
        assert!(matches!(
            tiny_periodic_shear(2_f64.powi(-64)),
            Err(VoxelMaterialError::ArithmeticFailure)
        ));
    }

    #[test]
    fn periodic_strain_uses_one_seam_and_matches_a_shear_wave_decay() {
        const N: usize = 8;
        let spacing = [0.2, 0.3, 0.4];
        let grid = GridGeometry::new([N as u64; 3], spacing, [0.0; 3]).unwrap();
        let mu = 0.1;
        let rho = 2.0;
        let properties = MaterialProperties::new(rho, mu).unwrap();
        let mut state = VoxelMaterialState::new_with_periodic_axes(
            grid.clone(),
            MaterialPair::new(properties, properties),
            &vec![0.5; grid.cell_len()],
            [true, true, false],
            LIMIT,
        )
        .unwrap();
        // A single transverse velocity depends on X. The seam at X=0
        // contributes to the strain between the final and first columns.
        for z in 0..N {
            for y in 0..=N {
                for x in 0..N {
                    let idx = grid.face_unchecked(Axis::Y, [x, y, z]);
                    state.velocity[1][idx] = (std::f64::consts::TAU * x as f64 / N as f64).cos();
                }
            }
        }
        let initial = state.velocity[1].clone();
        let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        let dt = 0.004;
        let eigenvalue = 4.0 * (std::f64::consts::PI / N as f64).sin().powi(2) / spacing[0].powi(2);
        let factor = 1.0 - dt * (mu / rho) * eigenvalue;
        let report = workspace.apply(&mut state, dt, || false).unwrap();
        for (&actual, old) in state.velocity[1].iter().zip(initial) {
            assert!((actual - factor * old).abs() < 5e-15);
        }
        assert!(
            state.velocity[0]
                .iter()
                .chain(&state.velocity[2])
                .all(|&u| u == 0.0)
        );
        assert!((report.kinetic_after - factor * factor * report.kinetic_before).abs() < 1e-12);
    }

    fn fixture(mu: [f64; 2]) -> VoxelMaterialState {
        let g = GridGeometry::new([4; 3], [0.2, 0.3, 0.4], [0.0; 3]).unwrap();
        let f = (0..g.cell_len())
            .map(|i| if (i / 4) % 4 < 2 { 1.0 } else { 0.0 })
            .collect::<Vec<_>>();
        let pair = MaterialPair::new(
            MaterialProperties::new(1000.0, mu[0]).unwrap(),
            MaterialProperties::new(1.0, mu[1]).unwrap(),
        );
        let mut s = VoxelMaterialState::new(g, pair, &f, LIMIT).unwrap();
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = s.grid.face_counts(axis);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if p[d] > 0 && p[d] < 4 {
                            s.velocity[d][s.grid.face_unchecked(axis, p)] =
                                ((i + 2 * j + 3 * k + d) % 7) as f64 * 0.125 - 0.25;
                        }
                    }
                }
            }
        }
        s
    }
    #[test]
    fn variable_stress_matches_independent_dense_rank_one_form_and_energy() {
        let mut s = fixture([0.01, 0.0001]);
        let g = s.grid.clone();
        let h = g.spacing();
        let v = g.cell_volume();
        let lengths = Axis::ALL.map(|a| g.face_len(a));
        let offsets = [0, lengths[0], lengths[0] + lengths[1]];
        let size = lengths.iter().sum();
        let mut dense = vec![vec![0.0; size]; size];
        let index = |d: usize, p: [usize; 3]| {
            let dims = g.face_counts(Axis::ALL[d]);
            offsets[d] + p[0] + dims[0] * (p[1] + dims[1] * p[2])
        };
        let dynamic = |d: usize, p: [usize; 3]| p[d] > 0 && p[d] < 4;
        let mu = |p: [usize; 3]| if p[1] < 2 { 0.01 } else { 0.0001 };
        let mut add = |sites: &[(usize, [usize; 3], f64)], weight: f64| {
            for &(a, p, ca) in sites {
                if !dynamic(a, p) {
                    continue;
                }
                for &(b, q, cb) in sites {
                    if dynamic(b, q) {
                        dense[index(a, p)][index(b, q)] += weight * ca * cb;
                    }
                }
            }
        };
        for k in 0..4 {
            for j in 0..4 {
                for i in 0..4 {
                    let p = [i, j, k];
                    for d in 0..3 {
                        let mut q = p;
                        q[d] += 1;
                        add(&[(d, p, -1.0 / h[d]), (d, q, 1.0 / h[d])], 2.0 * v * mu(p));
                    }
                }
            }
        }
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            let mut dims = [4; 3];
            dims[a] += 1;
            dims[b] += 1;
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if p[a] == 0 || p[a] == 4 || p[b] == 0 || p[b] == 4 {
                            continue;
                        }
                        let mut ca = p;
                        ca[a] -= 1;
                        let mut cb = p;
                        cb[b] -= 1;
                        let mut cc = ca;
                        cc[b] -= 1;
                        let harmonic =
                            4.0 / (1.0 / mu(p) + 1.0 / mu(ca) + 1.0 / mu(cb) + 1.0 / mu(cc));
                        add(
                            &[
                                (a, cb, -1.0 / h[b]),
                                (a, p, 1.0 / h[b]),
                                (b, ca, -1.0 / h[a]),
                                (b, p, 1.0 / h[a]),
                            ],
                            harmonic * v,
                        );
                    }
                }
            }
        }
        let input = s.velocity.iter().flatten().copied().collect::<Vec<_>>();
        let expected = dense
            .iter()
            .map(|row| row.iter().zip(&input).map(|(a, u)| a * u).sum::<f64>())
            .collect::<Vec<_>>();
        let mut w = MaterialViscosityWorkspace::new(&g, LIMIT).unwrap();
        let bound = w.assemble(&s, || false).unwrap();
        for (a, b) in w.ku.iter().flatten().zip(&expected) {
            assert!((a - b).abs() < 1e-13);
        }
        let work = input.iter().zip(&expected).map(|(a, b)| a * b).sum::<f64>();
        assert!((work - w.dissipation).abs() < 1e-13);
        assert!(work > 0.0);
        let mut masses = vec![0.0; size];
        for d in 0..3 {
            let dims = g.face_counts(Axis::ALL[d]);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if !dynamic(d, p) {
                            continue;
                        }
                        let mut q = p;
                        q[d] -= 1;
                        let rho = |r: [usize; 3]| if r[1] < 2 { 1000.0 } else { 1.0 };
                        masses[index(d, p)] = v * (rho(p) + rho(q)) * 0.5;
                    }
                }
            }
        }
        let mut independent_bound = 0.0_f64;
        for i in 0..size {
            if masses[i] == 0.0 {
                continue;
            }
            let row = (0..size)
                .filter(|&j| masses[j] > 0.0)
                .map(|j| dense[i][j].abs() / (masses[i] * masses[j]).sqrt())
                .sum::<f64>();
            independent_bound = independent_bound.max(row);
        }
        assert!(bound + 1e-12 >= independent_bound);
        let dt = 0.25 / bound;
        let report = w.apply(&mut s, dt, || false).unwrap();
        assert!(report.kinetic_after < report.kinetic_before);
        assert!(report.identity_error <= report.arithmetic_budget);
        assert!(matches!(
            w.apply(&mut s, 2.0 / bound, || false),
            Err(VoxelMaterialError::ViscousStability { .. })
        ));
    }
    #[test]
    fn piecewise_linear_shear_has_constant_traction_and_zero_interior_force() {
        let n = 6usize;
        let h = [0.25, 0.5, 0.75];
        let grid = GridGeometry::new([6; 3], h, [0.0; 3]).unwrap();
        let viscosity = [0.02, 0.002];
        let traction = 0.002;
        let interface = 3.0 * h[1];
        let sample = |j: usize| {
            let y = (j as f64 + 0.5) * h[1];
            traction * (y.min(interface) / viscosity[0] + (y - interface).max(0.0) / viscosity[1])
        };
        let fraction = (0..n * n * n)
            .map(|index| if index / n % n < 3 { 1.0 } else { 0.0 })
            .collect::<Vec<_>>();
        let materials = MaterialPair::new(
            MaterialProperties::new(1000.0, viscosity[0]).unwrap(),
            MaterialProperties::new(1.0, viscosity[1]).unwrap(),
        );
        let mut state = VoxelMaterialState::new(grid.clone(), materials, &fraction, LIMIT).unwrap();
        // Analytic u_x(y)=integral(tau/mu dy), continuous at y=1.5m.
        // Only interior x faces are assigned; fixed normal wall faces stay zero.
        for k in 0..n {
            for j in 0..n {
                for i in 1..n {
                    let face = i + (n + 1) * (j + n * k);
                    state.velocity[0][face] = sample(j);
                }
            }
        }
        let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        workspace.assemble(&state, || false).unwrap();
        assert!(workspace.dissipation > 0.0);
        let volume = h.into_iter().product::<f64>();
        // Independent half-interval viscous resistance, rather than the
        // implementation's four-cell harmonic coefficient or strain rows.
        let resistance = |lower_j: usize| {
            let lower = (lower_j as f64 + 0.5) * h[1];
            let upper = lower + h[1];
            let below = (upper.min(interface) - lower.min(interface)).max(0.0);
            let above = h[1] - below;
            below / viscosity[0] + above / viscosity[1]
        };
        for j in [2usize, 3] {
            let lower = sample(j - 1);
            let center = sample(j);
            let upper = sample(j + 1);
            let low_resistance = resistance(j - 1);
            let high_resistance = resistance(j);
            let low_traction = (center - lower) / low_resistance;
            let high_traction = (upper - center) / high_resistance;
            let low_scale = (center.abs() + lower.abs()) / low_resistance;
            let high_scale = (upper.abs() + center.abs()) / high_resistance;
            let epsilon = 256.0 * f64::EPSILON;
            assert!((low_traction - traction).abs() <= epsilon * (low_scale + traction));
            assert!((high_traction - traction).abs() <= epsilon * (high_scale + traction));
            let face = 3 + (n + 1) * (j + n * 3);
            let absolute_expression = (volume / h[1]) * (low_scale + high_scale + 2.0 * traction);
            assert!(
                workspace.ku[0][face].abs() <= epsilon * absolute_expression,
                "j={j}: interior Kux={} exceeds analytic zero-force allowance {}",
                workspace.ku[0][face],
                epsilon * absolute_expression
            );
        }
    }

    #[test]
    fn zero_viscosity_is_exact_identity_and_distinct_mu_changes_stress() {
        let mut zero = fixture([0.0, 0.0]);
        let before = zero.velocity.clone();
        let mut w = MaterialViscosityWorkspace::new(&zero.grid, LIMIT).unwrap();
        let r = w.apply(&mut zero, 0.1, || false).unwrap();
        assert_eq!(zero.velocity, before);
        assert_eq!(r.spectral_bound, 0.0);
        assert_eq!(r.dissipation, 0.0);
        let low = fixture([0.0001, 0.0001]);
        let high = fixture([0.01, 0.0001]);
        w.assemble(&low, || false).unwrap();
        let force_low = w.ku.clone();
        w.assemble(&high, || false).unwrap();
        assert!(
            w.ku.iter()
                .flatten()
                .zip(force_low.iter().flatten())
                .any(|(a, b)| (a - b).abs() > 1e-8)
        );
    }
    #[test]
    fn near_rigid_strain_uses_absolute_expression_scale() {
        let g = GridGeometry::new([4; 3], [0.2, 0.3, 0.4], [0.0; 3]).unwrap();
        let pair = MaterialPair::new(
            MaterialProperties::new(1.0, 0.3).unwrap(),
            MaterialProperties::new(1.0, 0.0).unwrap(),
        );
        let f = (0..g.cell_len())
            .map(|i| {
                let p = super::super::coordinate(&g, i);
                if p.iter().all(|&x| x == 1 || x == 2) {
                    1.0
                } else {
                    0.0
                }
            })
            .collect::<Vec<_>>();
        let mut s = VoxelMaterialState::new(g.clone(), pair, &f, LIMIT).unwrap();
        let common = 2.0_f64.powi(40);
        let delta = 2.0_f64.powi(-10);
        for k in 1..=2 {
            for j in 1..=2 {
                for i in 1..=3 {
                    s.velocity[0][g.face_unchecked(Axis::X, [i, j, k])] = common;
                }
            }
        }
        let first = g.face_unchecked(Axis::X, [1, 1, 1]);
        let second = g.face_unchecked(Axis::X, [2, 1, 1]);
        s.velocity[0][second] += delta;
        let mut w = MaterialViscosityWorkspace::new(&g, LIMIT).unwrap();
        // Independent two-entry rank-one reference: c=(-1,1), W=0.3.
        // The exact dyadic difference is delta, while the two work terms
        // are about 10^15 times larger than their signed sum.
        w.strain(
            &s,
            &[
                Dof {
                    axis: 0,
                    index: first,
                    coefficient: -1.0,
                    mass: 1.0,
                },
                Dof {
                    axis: 0,
                    index: second,
                    coefficient: 1.0,
                    mass: 1.0,
                },
            ],
            0.3,
        )
        .unwrap();
        let t = common + (common + delta);
        assert!(w.strain_work_scale >= 0.3 * t * t);
        assert_eq!(w.dissipation, 0.3 * delta * delta);
        let terms = [common * w.ku[0][first], (common + delta) * w.ku[0][second]];
        let work = terms[0] + terms[1];
        let error = (work - w.dissipation).abs();
        let old_signed_budget = roundoff(128 * g.cell_len(), work.abs() + w.dissipation).unwrap();
        assert!(error > old_signed_budget);
        let absolute_budget = roundoff(
            128 * g.cell_len(),
            w.strain_work_scale + terms.iter().map(|x| x.abs()).sum::<f64>() + w.dissipation,
        )
        .unwrap();
        assert!(error <= absolute_budget);
        // The actual assembled anisotropic island also traverses apply's work
        // gate and energy gate. This is a stress component fixture, not a
        // divergence-free initial velocity or a supported authored input.
        let bound = w.assemble(&s, || false).unwrap();
        let report = w.apply(&mut s, 0.25 / bound, || false).unwrap();
        assert!(report.work_error <= report.work_budget);
        assert!(report.identity_error <= report.arithmetic_budget);
    }
}
