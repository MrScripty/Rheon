//! Composite energy on the same exterior and child masses as shared diffusion.
use super::{
    Axis, Error, RefinedCutCells, RefinedStepReport, Simulation, Stage, State, StepAudit,
    ViscousCoupling, WallBlock, checked, multiply, pressure,
};
use crate::voxel_material::{MomentumTransport, viscosity::Region};

/// Composite physical momentum and two kinetic energy measurements.
/// Each physical cell contributes half its mass to each adjacent face
/// of a component. Covered coarse cells contribute nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefinedEnergyStage {
    /// Kinetic energy of the stored staggered velocities in J.
    pub kinetic_j: f64,
    /// With moment pressure, the energy in J after subtracting the
    /// returned fine flux moments from coarse tangential velocities.
    /// Full-span pressure also represents variation of the normal
    /// velocity within the adjacent coarse half volume.
    /// Matched pressure also subtracts neighbouring velocity differences
    /// with the weights of the pressure mass. Equal to kinetic_j for
    /// methods without moment return.
    pub paired_j: f64,
    /// Momentum of the stored velocities in world XYZ, in N·s.
    pub momentum_ns: [f64; 3],
}

/// Measurements from a single accepted periodic interval. Projection
/// includes the exchanges between levels and all pressure iterations.
/// For each metric the kinetic change from diffusion to the endpoint
/// equals projection work minus projection loss, up to roundoff.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefinedEnergy {
    /// Initial accepted state.
    pub before: RefinedEnergyStage,
    /// After shared momentum transport, before diffusion.
    pub transported: RefinedEnergyStage,
    /// After diffusion, before pressure exchange.
    pub diffused: RefinedEnergyStage,
    /// Final accepted state.
    pub after: RefinedEnergyStage,
    /// Sum of mass times velocity change times final velocity in J.
    pub projection_work_j: f64,
    /// Half the sum of mass times squared velocity change in J.
    pub projection_loss_j: f64,
    /// Projection work in J using paired velocities at both stages.
    pub paired_projection_work_j: f64,
    /// Projection loss in J using paired velocities at both stages.
    pub paired_projection_loss_j: f64,
}

impl RefinedCutCells {
    /// Advance a fixed, partially refined periodic single fluid and
    /// measure energy directly from the stage velocities. Requires an
    /// unforced domain without solids, centered transport, shared
    /// two-way advection and shared viscosity. Reuses stage scratch.
    /// A failed or cancelled trial publishes neither state nor report.
    pub fn step_with_periodic_energy(
        &mut self,
        requested_dt: f64,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(RefinedStepReport, RefinedEnergy), Error> {
        self.step_with_periodic_stages(requested_dt, cancelled, |_, _, _| {})
    }

    /// Advance as in [Self::step_with_periodic_energy] and inspect trial
    /// velocities on both grids. Immediately after each energy measurement,
    /// `observe` receives the stage, coarse state and fine state. The two
    /// stages are [Transport](crate::voxel_material::VoxelMaterialStage::Transport)
    /// before diffusion and [Viscosity](crate::voxel_material::VoxelMaterialStage::Viscosity)
    /// before pressure exchange. Use the geometry and face velocities in m/s
    /// during the call. Trial clocks, generation and pressure can be stale.
    ///
    /// A shorter timestep can repeat either observation. Only the last pair
    /// belongs to the returned report on success. Failure or cancellation may
    /// follow any observation and leaves the accepted fields unchanged.
    /// Discard all trial measurements on error. The solver cannot undo
    /// side effects of the callback.
    pub fn step_with_periodic_stages(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
        mut observe: impl FnMut(Stage, &State, &State),
    ) -> Result<(RefinedStepReport, RefinedEnergy), Error> {
        // Only the periodic constructor admits a parent without a solid.
        // It establishes the uniform pure phase and unforced physics.
        let passes = self
            .two_way
            .filter(|p| p.shared_advection && p.viscosity != ViscousCoupling::Local)
            .ok_or(Error::UnsupportedPeriodicFlow)?;
        if self.coarse().solid().is_some()
            || self.coarse().periodic_axes() != [true; 3]
            || !self.fine().refinement_axes().contains(&true)
            || self.parent.momentum_transport() != MomentumTransport::Centered
            || self.parent.config.gravity != [0.; 3]
            || self.growth.is_some()
        {
            return Err(Error::UnsupportedPeriodicFlow);
        }
        let mut audit = Audit {
            block: self.block,
            paired: passes.pressure.returns_moments(),
            zero_mean: passes.pressure.zero_mean(),
            full_span: matches!(
                passes.pressure.subfaces,
                Some(pressure::SubfaceMethod::FullSpan | pressure::SubfaceMethod::Matched)
            ),
            matched: passes.pressure.matched(),
            result: RefinedEnergy::default(),
            observe: &mut observe,
        };
        audit.result.before = audit.snapshot(
            &self.parent.state,
            &self.child.state,
            self.parent.viscosity.energy_scratch().1,
            Stage::BeforeTransport,
            &mut cancelled,
        )?;
        let report = self.step_audited(
            requested_dt,
            &mut cancelled,
            StepAudit::Periodic(&mut audit),
        )?;
        Ok((report, audit.result))
    }
}

type Faces = [Vec<f64>; 3];

pub(super) struct Audit<'a> {
    block: WallBlock,
    paired: bool,
    zero_mean: bool,
    full_span: bool,
    matched: bool,
    result: RefinedEnergy,
    observe: &'a mut dyn FnMut(Stage, &State, &State),
}

impl Audit<'_> {
    // Assemble Tw from the full current fine field. Its contribution
    // to an exterior link must be summed before squaring a velocity.
    fn offsets<'a>(
        &self,
        outer: &State,
        inner: &State,
        scratch: &'a mut Faces,
        stage: Stage,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<Option<&'a Faces>, Error> {
        if !self.paired {
            return Ok(None);
        }
        pressure::transpose::offsets(
            outer,
            inner,
            self.block,
            self.zero_mean,
            scratch,
            stage,
            cancel,
        )?;
        Ok(Some(scratch))
    }

    fn snapshot(
        &self,
        outer: &State,
        inner: &State,
        scratch: &mut Faces,
        stage: Stage,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<RefinedEnergyStage, Error> {
        let offsets = self.offsets(outer, inner, scratch, stage, cancel)?;
        let mut sums = Sums::default();
        sums.level(
            outer,
            Region::Exterior(self.block, false),
            offsets,
            None,
            stage,
            cancel,
        )?;
        sums.level(inner, Region::Child(false), None, None, stage, cancel)?;
        if self.full_span {
            sums.paired.coarse_variation(self.block, inner, None)?;
        }
        if self.matched {
            self.match_energy(&mut sums.paired, outer, offsets, None, stage, cancel)?;
        }
        sums.snapshot()
    }

    // Integrate each pair once, independently of the pressure passes.
    // M = D - L subtracts the graph's quadratic form at all four stages.
    fn match_energy(
        &self,
        metric: &mut Metric,
        state: &State,
        offsets: Option<&Faces>,
        start: Option<(&Faces, &Faces)>,
        stage: Stage,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let offsets = offsets.ok_or(Error::UnsupportedPeriodicFlow)?;
        let mass = multiply(
            state.materials.density(state.liquid_fraction()[0]),
            state.grid.cell_volume(),
        )?;
        pressure::matched::visit(state, self.block, stage, cancel, |face| {
            let (a, i) = (face.axis, face.index);
            face.forward(|j, weight| {
                let difference = |u: &Faces, t: &Faces| {
                    checked(checked(u[a][j] - t[a][j])? - checked(u[a][i] - t[a][i])?)
                };
                let end = difference(&state.velocity, offsets)?;
                let initial = start.map(|(u, t)| difference(u, t)).transpose()?;
                metric.add(multiply(-weight, mass)?, end, initial)
            })
        })
    }

    pub(super) fn transported(
        &mut self,
        parent: &mut Simulation,
        child: &Simulation,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        self.result.transported = self.snapshot(
            &parent.candidate,
            &child.candidate,
            parent.viscosity.energy_scratch().1,
            Stage::Transport,
            cancel,
        )?;
        (self.observe)(Stage::Transport, &parent.candidate, &child.candidate);
        Ok(())
    }

    pub(super) fn diffused(
        &mut self,
        parent: &mut Simulation,
        child: &mut Simulation,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        // Both strain calculations are finished. Keep the actual two
        // predictors and their coarse offsets until projection finishes.
        for grid in [&mut *parent, &mut *child] {
            for (dest, source) in grid
                .viscosity
                .energy_scratch()
                .0
                .iter_mut()
                .zip(&grid.candidate.velocity)
            {
                if cancel(Stage::Viscosity) {
                    return Err(Error::Cancelled);
                }
                dest.copy_from_slice(source);
            }
        }
        self.result.diffused = self.snapshot(
            &parent.candidate,
            &child.candidate,
            parent.viscosity.energy_scratch().1,
            Stage::Viscosity,
            cancel,
        )?;
        (self.observe)(Stage::Viscosity, &parent.candidate, &child.candidate);
        Ok(())
    }

    pub(super) fn finish(
        &mut self,
        parent: &mut Simulation,
        child: &mut Simulation,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        // The pressure residual and interface checks have consumed the
        // applied impulse arrays. The next transport rebuilds them.
        let stage = Stage::Projection;
        let offsets = self.offsets(
            &parent.candidate,
            &child.candidate,
            parent.transport.pressure_scratch(),
            stage,
            cancel,
        )?;
        let (outer, old) = parent.viscosity.energy_scratch();
        let (inner, _) = child.viscosity.energy_scratch();
        let mut sums = Sums::default();
        sums.level(
            &parent.candidate,
            Region::Exterior(self.block, false),
            offsets,
            Some((outer, self.paired.then_some(&*old))),
            stage,
            cancel,
        )?;
        sums.level(
            &child.candidate,
            Region::Child(false),
            None,
            Some((inner, None)),
            stage,
            cancel,
        )?;
        if self.full_span {
            sums.paired
                .coarse_variation(self.block, &child.candidate, Some(inner))?;
        }
        if self.matched {
            self.match_energy(
                &mut sums.paired,
                &parent.candidate,
                offsets,
                Some((outer, old)),
                stage,
                cancel,
            )?;
        }
        self.result.after = sums.snapshot()?;
        self.result.projection_work_j = sums.stored.work.value()?;
        self.result.projection_loss_j = sums.stored.loss.value()?;
        self.result.paired_projection_work_j = sums.paired.work.value()?;
        self.result.paired_projection_loss_j = sums.paired.loss.value()?;
        Ok(())
    }
}

// Projection work can be tiny compared with opposing face terms.
#[derive(Default)]
struct Sum {
    high: f64,
    low: f64,
}

impl Sum {
    fn add(&mut self, x: f64) -> Result<(), Error> {
        let next = checked(self.high + x)?;
        let error = if self.high.abs() >= x.abs() {
            (self.high - next) + x
        } else {
            (x - next) + self.high
        };
        self.low = checked(self.low + checked(error)?)?;
        self.high = next;
        Ok(())
    }

    fn value(&self) -> Result<f64, Error> {
        checked(self.high + self.low)
    }
}

#[derive(Default)]
struct Metric {
    kinetic: Sum,
    work: Sum,
    loss: Sum,
}

impl Metric {
    // The coarse normal velocity already carries the shared mean on
    // half a coarse cell. Resolve its variance on four equal subfaces.
    // The extra mass per deviation is one fine cell, twice a fine half.
    fn coarse_variation(
        &mut self,
        block: WallBlock,
        fine: &State,
        previous: Option<&Faces>,
    ) -> Result<(), Error> {
        let rho = fine.materials.density(fine.liquid_fraction()[0]);
        let mass = multiply(rho, fine.grid.cell_volume())?;
        block.visit(|axis, _, children| {
            let ids = children.map(|q| fine.grid.face_unchecked(axis, q));
            let deviations = |u: &[f64]| pressure::deviations(ids.map(|i| u[i]));
            let end = deviations(fine.velocity(axis))?;
            let start = previous.map(|u| deviations(&u[axis.index()])).transpose()?;
            for (k, speed) in end.into_iter().enumerate() {
                self.add(mass, speed, start.map(|w| w[k]))?;
            }
            Ok(())
        })
    }

    fn add(&mut self, mass: f64, speed: f64, previous: Option<f64>) -> Result<(), Error> {
        self.kinetic
            .add(multiply(multiply(0.5 * mass, speed)?, speed)?)?;
        if let Some(initial) = previous {
            let delta = checked(speed - initial)?;
            let impulse = multiply(mass, delta)?;
            self.work.add(multiply(impulse, speed)?)?;
            self.loss.add(multiply(0.5 * impulse, delta)?)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Sums {
    momentum: [Sum; 3],
    stored: Metric,
    paired: Metric,
}

impl Sums {
    fn level(
        &mut self,
        state: &State,
        region: Region,
        offsets: Option<&Faces>,
        start: Option<(&Faces, Option<&Faces>)>,
        stage: Stage,
        cancel: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        for axis in Axis::ALL {
            let d = axis.index();
            let mut n = state.grid.face_counts(axis);
            // Each periodic seam is represented at index zero. The
            // child owns both ends of each artificial axis instead.
            n[d] -= usize::from(state.periodic.0[d]);
            for z in 0..n[2] {
                if cancel(stage) {
                    return Err(Error::Cancelled);
                }
                for y in 0..n[1] {
                    for x in 0..n[0] {
                        let p = [x, y, z];
                        let mass = region.mass(state, axis, p)?;
                        if mass == 0. {
                            continue;
                        }
                        let i = state.grid.face_unchecked(axis, p);
                        let speed = state.velocity(axis)[i];
                        let previous = start.map(|(u, _)| u[d][i]);
                        self.momentum[d].add(multiply(mass, speed)?)?;
                        self.stored.add(mass, speed, previous)?;
                        let paired = checked(speed - offsets.map_or(0., |t| t[d][i]))?;
                        let initial = start
                            .map(|(u, t)| checked(u[d][i] - t.map_or(0., |t| t[d][i])))
                            .transpose()?;
                        self.paired.add(mass, paired, initial)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<RefinedEnergyStage, Error> {
        let [x, y, z] = &self.momentum;
        Ok(RefinedEnergyStage {
            kinetic_j: self.stored.kinetic.value()?,
            paired_j: self.paired.kinetic.value()?,
            momentum_ns: [x.value()?, y.value()?, z.value()?],
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::voxel_material::{
        MaterialPair, MaterialProperties, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    };
    use crate::{GridGeometry, PressureSettings};

    const RHO: f64 = 2.;

    fn flow(viscosity: f64) -> RefinedCutCells {
        let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
        let fluid = MaterialProperties::new(RHO, viscosity).unwrap();
        let mut parent = Simulation::new_with_pressure_backend(
            grid,
            MaterialPair::new(fluid, fluid),
            &[1.; 512],
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-10,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 500,
                },
                memory_limit: 8 << 20,
            },
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            PressureBackend::Multigrid,
        )
        .unwrap();
        // Tangential variation gives a nonzero Tw at both artificial
        // planes while preserving every initial tile rate exactly.
        let velocity = |a: Axis, [x, y, _]: [f64; 3]| [y - 0.5, x / 8., (x + y) / 16.][a.index()];
        parent.initialize_periodic_velocity(velocity).unwrap();
        let mut run =
            RefinedCutCells::new_periodic(parent, [2, 0, 0], [6, 8, 8], 0, velocity).unwrap();
        run.enable_two_way_with_pressure_passes(2, 2, 2);
        run.enable_moment_subface_pressure().unwrap();
        run.enable_viscous_coupling().unwrap();
        run.enable_subface_viscosity().unwrap();
        run
    }

    // Each physical cell owns half of both adjacent samples. Integrate
    // these halves independently of the audit's unique-face weights.
    fn measure(block: WallBlock, coarse: &State, fine: &State) -> (f64, [f64; 3]) {
        let mut kinetic = 0.;
        let mut momentum = [0.; 3];
        for (state, covered) in [(coarse, true), (fine, false)] {
            let grid = state.geometry();
            let [nx, ny, nz] = grid.counts();
            let half_mass = 0.5 * RHO * grid.cell_volume();
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        if covered && block.contains([x, y, z]) {
                            continue;
                        }
                        for axis in Axis::ALL {
                            let d = axis.index();
                            for side in [0, 1] {
                                let mut p = [x, y, z];
                                p[d] += side;
                                let u = state.velocity(axis)[grid.face_index(axis, p).unwrap()];
                                kinetic += 0.5 * half_mass * u * u;
                                momentum[d] += half_mass * u;
                            }
                        }
                    }
                }
            }
        }
        (kinetic, momentum)
    }

    #[test]
    fn last_periodic_observations_match_the_accepted_stages_after_viscous_retry() {
        // High viscosity forces a shorter trial after transport has finished.
        let mut run = flow(1.);
        let block = run.block();
        let mut samples = Vec::new();
        let (report, energy) = run
            .step_with_periodic_stages(
                1. / 128.,
                |_| false,
                |stage, coarse, fine| samples.push((stage, measure(block, coarse, fine))),
            )
            .unwrap();
        assert!(report.fine.attempts > 1);
        assert_eq!(report.fine.generation, 1);
        let (stage, diffused) = samples.pop().unwrap();
        assert_eq!(stage, Stage::Viscosity);
        let (stage, transported) = samples.pop().unwrap();
        assert_eq!(stage, Stage::Transport);
        assert_eq!(samples[0].0, Stage::Transport);
        assert_ne!(samples[0].1, transported);
        assert!(energy.transported.kinetic_j > energy.diffused.kinetic_j);
        for ((kinetic, momentum), stage) in [
            (transported, energy.transported),
            (diffused, energy.diffused),
        ] {
            assert!((kinetic - stage.kinetic_j).abs() < 1e-13);
            for (a, b) in momentum.into_iter().zip(stage.momentum_ns) {
                assert!((a - b).abs() < 1e-13);
            }
        }
    }

    #[test]
    fn scratch_is_rebuilt_after_cancellation_and_after_audited_projection() {
        let mut tested = flow(0.01);
        let mut control = flow(0.01);
        let dt = 1. / 4096.;
        let stages = [Stage::Transport, Stage::Viscosity];
        for (stop, expected) in [
            (Stage::BeforeTransport, &stages[..0]),
            (Stage::Viscosity, &stages[..1]),
            (Stage::BeforeCommit, &stages[..]),
        ] {
            let mut seen = Vec::new();
            let trial =
                tested.step_with_periodic_stages(dt, |s| s == stop, |stage, _, _| seen.push(stage));
            assert!(matches!(trial, Err(Error::Cancelled)));
            assert_eq!(seen, expected);
            assert!(tested.last_report().is_none());
            for (a, b) in [
                (tested.coarse(), control.coarse()),
                (tested.fine(), control.fine()),
            ] {
                assert_eq!(a.generation(), 0);
                assert_eq!(a.time(), 0.);
                assert!(a.pressure().is_none());
                for axis in Axis::ALL {
                    assert_eq!(a.velocity(axis), b.velocity(axis));
                }
            }
        }
        let (_, energy) = tested.step_with_periodic_energy(dt, |_| false).unwrap();
        assert_ne!(energy.before.kinetic_j, energy.before.paired_j);
        control.step(dt, |_| false).unwrap();
        for run in [&mut tested, &mut control] {
            run.step(dt, |_| false).unwrap();
        }
        for (a, b) in [
            (tested.coarse(), control.coarse()),
            (tested.fine(), control.fine()),
        ] {
            assert_eq!(a.generation(), 2);
            assert_eq!(a.pressure(), b.pressure());
            for axis in Axis::ALL {
                assert_eq!(a.velocity(axis), b.velocity(axis));
            }
        }
    }
}
