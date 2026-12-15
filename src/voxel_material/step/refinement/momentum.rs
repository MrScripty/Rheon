//! Open-flow impulse balance over the uncovered parent and the fine block.
//! Work only on trial data. Neither the result nor a replacement level is
//! published until both projections and all measurements have succeeded.
mod pressure;
use super::{
    Axis, Error, OpenExchange, RefinedCutCells, RefinedStepReport, Report, Simulation, Stage,
    State, TransportReport, WallBlock, checked, multiply, stress, sum,
};
use crate::voxel_material::{OpenMomentum, coordinate, sum_checked, transport::CompositeImpulse};

/// Composite momentum accounting over one accepted interval. Impulses
/// are in N·s in world XYZ, positive on the fluid. The composite retains
/// one half of each adjacent cell at an artificial boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RefinedOpenMomentum {
    /// Physical surfaces and measured momentum. The start precedes any
    /// expansion. All residuals remove the reported transfer once.
    /// The pressure discretization includes the interface pressure defect.
    /// The operator residual also accounts for viscosity mismatch and
    /// resetting the artificial normal velocities. Closure substitutes
    /// the staggered advection including its interface imbalance.
    pub balance: OpenMomentum,
    /// Measured composite momentum after spatial transfer and before stepping.
    pub momentum_after_transfer_ns: [f64; 3],
    /// Shell and child momentum change reported by growth, zero on a fixed grid.
    pub transfer_ns: [f64; 3],
    /// Independently measured change across growth minus the shell calculation.
    pub transfer_closure_ns: [f64; 3],
    /// Subset of exterior advection on shared half-tiles that terminate
    /// at prescribed physical velocities.
    pub perimeter_advection_ns: [f64; 3],
    /// Subset of interface viscosity on mixed stencils with a prescribed
    /// physical endpoint, measured when shear is shared.
    pub perimeter_viscosity_ns: [f64; 3],
    /// Net impulse across artificial advection links between free velocities.
    pub interface_advection_ns: [f64; 3],
    /// Advective impulse into the fine region from its artificial boundary.
    pub advection_into_fine_ns: [f64; 3],
    /// Net viscous impulse left by the two levels at the interface.
    pub interface_viscosity_ns: [f64; 3],
    /// Pressure impulse from the jump between adjacent coarse and fine cells.
    pub matched_pressure_ns: [f64; 3],
    /// Impulse applied by iteration on the shared normal velocities.
    pub pressure_feedback_ns: [f64; 3],
    /// Tangential predictor change on exterior coarse links. Included
    /// in pressure discretization. The interface error below measures
    /// only the shared normal impulse.
    pub moment_transfer_ns: [f64; 3],
    /// Applied interface pressure minus the adjacent-cell jump. Opposite
    /// in sign to the missing impulse in the two-way pressure report.
    pub interface_pressure_ns: [f64; 3],
    /// Impulse from replacing fine predictor normals with the closed
    /// parent rates, after removing acceleration shared by both levels.
    pub trace_reset_ns: [f64; 3],
}

impl RefinedCutCells {
    /// Step both levels atomically and account for momentum in the
    /// physical fluid, including any block expansion. Supports one-way
    /// and two-way globally stepped open flows. Local subcycling uses
    /// different transport stages and is excluded. No grid-sized audit
    /// buffers are allocated. The discrepancies are diagnostics.
    pub fn step_with_open_momentum(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(RefinedStepReport, RefinedOpenMomentum), Error> {
        if self.coarse().open.is_empty() || self.parent.uses_local_transport() {
            return Err(Error::UnsupportedOpenMomentum);
        }
        let mut audit = Audit::default();
        let start = Levels::new(self.coarse(), self.fine(), self.block);
        let p = start.momentum(Stage::BeforeTransport, &mut cancelled)?;
        audit.result.balance.momentum_before_ns = p;
        audit.result.momentum_after_transfer_ns = p;
        let report = self.step_internal(requested_dt, cancelled, Some(&mut audit))?;
        Ok((report, audit.result))
    }
}

#[derive(Clone, Copy)]
struct Levels<'a> {
    coarse: &'a State,
    fine: &'a State,
    block: WallBlock,
    rho: f64,
}

impl<'a> Levels<'a> {
    fn new(coarse: &'a State, fine: &'a State, block: WallBlock) -> Self {
        Self {
            coarse,
            fine,
            block,
            rho: coarse.materials.density(coarse.liquid_fraction[0]),
        }
    }

    fn regions(self) -> impl Iterator<Item = (&'a State, Option<WallBlock>)> {
        let outer = (self.block.low != [0; 3]).then_some((self.coarse, Some(self.block)));
        outer.into_iter().chain([(self.fine, None)])
    }

    fn momentum(
        self,
        stage: Stage,
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<[f64; 3], Error> {
        let mut result = [0.; 3];
        for (state, covered) in self.regions() {
            let grid = state.geometry();
            for axis in Axis::ALL {
                let d = axis.index();
                let speed = state.velocity(axis);
                let impulse = sum_checked((0..grid.cell_len()).map(|i| {
                    if i.is_multiple_of(4096) && cancel(stage) {
                        return Err(Error::Cancelled);
                    }
                    let mut q = coordinate(grid, i);
                    if covered.is_some_and(|b| b.contains(q)) {
                        return Ok(0.);
                    }
                    let lo = speed[grid.face_unchecked(axis, q)];
                    q[d] += 1;
                    let hi = speed[grid.face_unchecked(axis, q)];
                    multiply(
                        multiply(self.rho, state.wet_volume(i))?,
                        0.5 * lo + 0.5 * hi,
                    )
                }))?;
                result[d] = checked(result[d] + impulse)?;
            }
        }
        Ok(result)
    }

    // Four fine half cells together weigh rho V_coarse / 4. Only the
    // departure of their mean from the parent survives in net momentum.
    fn gap(self) -> Result<[f64; 3], Error> {
        let mass = multiply(0.25 * self.rho, self.coarse.grid.cell_volume())?;
        let mut gap = [0.; 3];
        self.block.visit(|axis, p, children| {
            let d = axis.index();
            let u = self.coarse.velocity[d][self.coarse.grid.face_unchecked(axis, p)];
            let delta = sum(children.into_iter().map(|q| {
                0.25 * (self.fine.velocity[d][self.fine.grid.face_unchecked(axis, q)] - u)
            }))?;
            gap[d] = checked(gap[d] + multiply(mass, delta)?)?;
            Ok(())
        })?;
        Ok(gap)
    }
}

#[derive(Default)]
pub(super) struct Audit {
    result: RefinedOpenMomentum,
    flux: CompositeImpulse,
    stress: stress::Stress,
    sampled: [f64; 3],
    transported: [f64; 3],
    diffused: [f64; 3],
    gap: [f64; 3],
}

impl Audit {
    pub(super) fn growth(
        &mut self,
        outer: &State,
        inner: &State,
        block: WallBlock,
        transfer: [f64; 3],
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let p = Levels::new(outer, inner, block).momentum(Stage::Transport, cancel)?;
        self.result.momentum_after_transfer_ns = p;
        self.result.transfer_ns = transfer;
        for d in 0..3 {
            self.result.transfer_closure_ns[d] = sum([
                p[d],
                -self.result.balance.momentum_before_ns[d],
                -transfer[d],
            ]
            .into_iter())?;
        }
        Ok(())
    }

    pub(super) fn advect(
        &mut self,
        parent: &mut Simulation,
        child: &mut Simulation,
        block: WallBlock,
        dt: f64,
        paired: bool,
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(TransportReport, TransportReport), Error> {
        // Reset all trial accumulators on every retry. The transferred
        // state and the old accepted momentum remain fixed across trials.
        self.flux = CompositeImpulse::default();
        self.sampled = self.result.momentum_after_transfer_ns;
        self.gap = [0.; 3];
        if parent.sampling(&parent.state) {
            let a = parent
                .transport_sample
                .as_ref()
                .ok_or(Error::InvalidInletRamp)?;
            let b = child
                .transport_sample
                .as_ref()
                .ok_or(Error::InvalidInletRamp)?;
            let sampled = Levels::new(a, b, block);
            self.sampled = sampled.momentum(Stage::Transport, cancel)?;
            let old = Levels::new(&parent.state, &child.state, block).gap()?;
            let provisional = sampled.gap()?;
            for d in 0..3 {
                self.gap[d] = checked(old[d] - provisional[d])?;
            }
        }
        let outer = parent.prepare_transport(dt, None, cancel)?;
        let inner = child.prepare_transport(dt, None, cancel)?;
        let mut stop = || cancel(Stage::Transport);
        if paired {
            outer.paired_audited(inner, block, Default::default(), stop, Some(&mut self.flux))
        } else {
            let a = outer.finish_region(block, false, &mut stop, &mut self.flux)?;
            let b = inner.finish_region(block, true, stop, &mut self.flux)?;
            Ok((a, b))
        }
    }

    pub(super) fn before_diffusion(
        &mut self,
        parent: &Simulation,
        child: &Simulation,
        block: WallBlock,
        shared: bool,
        dt: f64,
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let states = Levels::new(&parent.candidate, &child.candidate, block);
        self.transported = states.momentum(Stage::Viscosity, cancel)?;
        self.stress = stress::measure(states.coarse, states.fine, block, shared, dt, cancel)?;
        Ok(())
    }

    pub(super) fn after_diffusion(
        &mut self,
        parent: &Simulation,
        child: &Simulation,
        block: WallBlock,
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let states = Levels::new(&parent.candidate, &child.candidate, block);
        self.diffused = states.momentum(Stage::Viscosity, cancel)?;
        for (gap, value) in self.gap.iter_mut().zip(states.gap()?) {
            *gap = checked(*gap + value)?;
        }
        Ok(())
    }
}

pub(super) struct Control<'a> {
    pub block: WallBlock,
    pub gravity: [f64; 3],
    pub applied: Option<&'a [Vec<f64>; 3]>,
    pub moment: Option<super::MomentTransfer>,
    pub exchange: &'a [[OpenExchange; 2]; 3],
    pub step: &'a Report,
}

impl Audit {
    // Whole coverage uses the single-grid operator audit, including its
    // summation order. Growth precedes the accepted fine interval.
    pub(super) fn whole(&mut self, mut balance: OpenMomentum) -> Result<(), Error> {
        balance.momentum_before_ns = self.result.balance.momentum_before_ns;
        for (d, gap) in self.result.transfer_closure_ns.into_iter().enumerate() {
            balance.residual_ns[d] = checked(balance.residual_ns[d] + gap)?;
            balance.operator_residual_ns[d] = checked(balance.operator_residual_ns[d] + gap)?;
            balance.closure_ns[d] = checked(balance.closure_ns[d] + gap)?;
        }
        self.result.balance = balance;
        Ok(())
    }

    pub(super) fn finish(
        &mut self,
        start: &State,
        coarse: &State,
        fine: &State,
        control: Control<'_>,
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let end = Levels::new(coarse, fine, control.block);
        let dt = control.step.dt;
        let r = &mut self.result;
        let pressure = end.forces(start, &control, r, cancel)?;
        let gap = end.gap()?;
        let loads = control
            .step
            .solid_load
            .ok_or(Error::UnsupportedOpenMomentum)?;
        let b = &mut r.balance;
        b.momentum_after_ns = end.momentum(Stage::Projection, cancel)?;
        b.dual_exterior_ns = self.flux.exterior;
        b.dual_blocked_ns = self.flux.blocked;
        r.perimeter_advection_ns = self.flux.constrained;
        r.perimeter_viscosity_ns = self.stress.perimeter;
        r.interface_advection_ns = self.flux.interface;
        r.advection_into_fine_ns = self.flux.into_fine;
        b.viscosity_ns = self.stress.normal;
        b.viscosity_trace_ns = self.stress.trace;
        b.wall_shear_ns = self.stress.wall;
        b.constrained_shear_ns = self.stress.constrained;
        b.solid_normal_ns = self.stress.solid_normal;
        r.interface_viscosity_ns = self.stress.interface;
        for d in 0..3 {
            r.trace_reset_ns[d] = checked(gap[d] - self.gap[d])?;
            // All solid stencils belong to the child. A tangential
            // sample may be blocked by another wall in a narrow slot.
            b.constrained_shear_ns[d] = checked(
                b.constrained_shear_ns[d]
                    - multiply(dt, control.step.viscosity.constrained_solid_shear_n[d])?,
            )?;
            b.solid_pressure_ns[d] = multiply(dt, loads.pressure.force_n[d])?;
            b.solid_viscosity_ns[d] = multiply(dt, loads.viscosity.force_n[d])?;
            b.transport_ns[d] =
                sum_checked(control.exchange.iter().flatten().map(|face| {
                    checked(face.momentum_in_kg_m_s[d] - face.momentum_out_kg_m_s[d])
                }))?;
            let surface = checked(sum(b.pressure_ns[d].into_iter())? - b.solid_pressure_ns[d])?;
            let viscous = sum([
                sum(b.viscosity_ns[d].into_iter())?,
                b.wall_shear_ns[d],
                -b.solid_viscosity_ns[d],
            ]
            .into_iter())?;
            let projected = sum([b.gravity_ns[d], b.prescribed_change_ns[d], surface].into_iter())?;
            let shift = checked(self.sampled[d] - r.momentum_after_transfer_ns[d])?;
            b.transport_residual_ns[d] =
                sum([self.transported[d], -self.sampled[d], -b.transport_ns[d]].into_iter())?;
            b.viscosity_residual_ns[d] =
                sum([self.diffused[d], -self.transported[d], -viscous].into_iter())?;
            b.pressure_residual_ns[d] =
                sum([b.momentum_after_ns[d], -self.diffused[d], shift, -projected].into_iter())?;
            b.pressure_discretization_ns[d] = checked(pressure[d] - surface)?;
            // Start at the pre-growth state, using the shell measurement
            // rather than forcing agreement with the global before/after sum.
            b.residual_ns[d] = sum([
                b.momentum_after_ns[d],
                -b.momentum_before_ns[d],
                -r.transfer_ns[d],
                -b.transport_ns[d],
                -viscous,
                -projected,
            ]
            .into_iter())?;
            b.operator_residual_ns[d] = sum([
                b.residual_ns[d],
                -b.pressure_discretization_ns[d],
                b.solid_normal_ns[d],
                b.constrained_shear_ns[d],
                -r.interface_viscosity_ns[d],
                -r.trace_reset_ns[d],
            ]
            .into_iter())?;
            b.closure_ns[d] = sum([
                b.operator_residual_ns[d],
                b.transport_ns[d],
                -b.dual_exterior_ns[d],
                -b.dual_blocked_ns[d],
                -r.interface_advection_ns[d],
            ]
            .into_iter())?;
        }
        Ok(())
    }
}
