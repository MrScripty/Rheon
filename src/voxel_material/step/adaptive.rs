//! Step doubling for fixed, isothermal cut cells. Only the conservative
//! two-half-step solution can become authoritative. Extrapolation is a
//! diagnostic on the integrated pressure load alone.
use super::{
    MAX_STEP_ATTEMPTS, Trial, VoxelMaterialError as Error, VoxelMaterialSimulation as Simulation,
    VoxelMaterialStage as Stage, VoxelMaterialState as State, VoxelMaterialStepReport as Report,
    check_limit, checked, divide, payload, retry_timestep,
};
use crate::{
    Axis, GridGeometry,
    solid_mask::OccupiedSolid,
    voxel_material::{ForceTorque, transport::phase::phase_sum},
};
use std::mem::swap;

/// Absolute tolerances for a comparison of two integrations over the same
/// time interval. All four are required and must be positive and finite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemporalTolerance {
    /// Wet-volume-weighted L1 fraction difference, in cubic metres.
    pub phase_m3: f64,
    /// Largest difference in any stored MAC component.
    pub speed_m_s: f64,
    /// Euclidean norm of the integrated pressure force difference.
    pub force_n: f64,
    /// Euclidean norm of the pressure moment difference about the solid centroid.
    pub torque_n_m: f64,
}

/// Local discrepancy between the two accepted-quality trial endpoints.
/// This is neither a global error bound nor a measure of spatial error.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemporalDifference {
    pub phase_m3: f64,
    pub speed_m_s: f64,
    pub force_n: f64,
    pub torque_n_m: f64,
    pub maximum_ratio: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct AdaptiveStepReport {
    /// The two actual accepted subintervals, including their independent
    /// transport, stress, divergence and conservation checks.
    pub halves: [Report; 2],
    pub dt: f64,
    pub trials: usize,
    pub rejected_intervals: usize,
    pub difference: TemporalDifference,
    /// First-order Richardson estimate, 2 * fine - coarse. Never fed into
    /// momentum, pressure, the wall traction or a recorded field.
    pub estimated_pressure_load: ForceTorque,
    pub suggested_dt: f64,
}

/// A timestep controller with one reusable additional state. Fixed bodies
/// share geometry across all three states. Thermal state has a separate
/// publication lifecycle and is excluded from this controller.
pub struct AdaptiveCutCells {
    simulation: Simulation,
    spare: State,
    tolerance: TemporalTolerance,
    last: Option<AdaptiveStepReport>,
}

impl AdaptiveCutCells {
    /// Add this to the host budget for the chosen cut-cell configuration.
    pub fn additional_payload(grid: &GridGeometry) -> Result<usize, Error> {
        payload(2, 1, grid)
    }

    pub fn new(simulation: Simulation, tolerance: TemporalTolerance) -> Result<Self, Error> {
        if [
            tolerance.phase_m3,
            tolerance.speed_m_s,
            tolerance.force_n,
            tolerance.torque_n_m,
        ]
        .into_iter()
        .any(|v| !v.is_normal() || v <= 0.)
        {
            return Err(Error::InvalidTemporalTolerance);
        }
        let state = simulation.state();
        let cut = state
            .cut_cell_geometry()
            .ok_or(Error::UnsupportedAdaptiveModel)?;
        if simulation.thermal.is_some()
            || state.uses_wall_strips()
            || state.solid_frame().is_some()
            || simulation.response.is_some()
        {
            return Err(Error::UnsupportedAdaptiveModel);
        }
        let limit = simulation.config.memory_limit;
        let used = simulation.allocated_bytes();
        check_limit(
            used.checked_add(Self::additional_payload(state.geometry())?)
                .ok_or(Error::CapacityOverflow)?,
            limit,
        )?;
        let mut spare = State::new_with_solid(
            state.geometry().clone(),
            state.materials(),
            state.liquid_fraction(),
            state.periodic_axes(),
            Some(OccupiedSolid::Cut(cut.clone())),
            limit - used,
        )?;
        spare.open = state.open;
        spare.planar_wall_traction = state.uses_planar_wall_traction();
        spare.averaged_wall_traction = state.uses_averaged_wall_traction();
        spare.prism_traction = state.prism_traction;
        spare.no_slip_walls = state.no_slip_walls;
        Ok(Self {
            simulation,
            spare,
            tolerance,
            last: None,
        })
    }

    pub fn state(&self) -> &State {
        self.simulation.state()
    }
    pub fn last_report(&self) -> Option<AdaptiveStepReport> {
        self.last
    }
    pub fn allocated_bytes(&self) -> usize {
        self.simulation.allocated_bytes() + self.spare.allocated_bytes()
    }

    /// Request an upper bound in seconds. The previous accepted discrepancy
    /// controls growth. Failed trials and cancellation preserve all visible
    /// fields, clocks, reports and the next-step recommendation.
    pub fn step(
        &mut self,
        maximum_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<AdaptiveStepReport, Error> {
        if !maximum_dt.is_normal() || maximum_dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let request = self
            .last
            .map_or(maximum_dt, |r| maximum_dt.min(r.suggested_dt));
        let mut dt = self.simulation.limited_dt(request)?;
        let mut trials = 0;
        for attempt in 1..=MAX_STEP_ATTEMPTS {
            match self.compare(dt, &mut trials, &mut cancelled) {
                Ok((trial, mut report)) => {
                    report.rejected_intervals = attempt - 1;
                    self.simulation.commit_trial(trial, &mut cancelled)?;
                    self.last = Some(report);
                    return Ok(report);
                }
                Err(error) => {
                    if attempt == MAX_STEP_ATTEMPTS {
                        return Err(error);
                    }
                    let scale = match error {
                        Error::Courant { actual, limit } => limit / actual,
                        Error::ViscousStability { number } => 1.0 / number,
                        Error::TemporalToleranceExceeded { ratio, .. } => {
                            (0.85 / ratio).clamp(0.1, 0.8)
                        }
                        _ => return Err(error),
                    };
                    dt = retry_timestep(dt, scale, attempt)?;
                }
            }
        }
        Err(Error::ArithmeticFailure)
    }

    fn compare(
        &mut self,
        dt: f64,
        trials: &mut usize,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(Trial, AdaptiveStepReport), Error> {
        let h = divide(dt, 2.)?;
        let sim = &mut self.simulation;
        // Neither trial ever writes the accepted state. Rotate only scratch.
        *trials += 1;
        let first = sim.trial(h, 1, None, cancelled, None)?;
        swap(&mut self.spare, &mut sim.candidate);
        *trials += 1;
        let second = sim.trial(h, 1, Some((&self.spare, &first)), cancelled, None)?;
        swap(&mut self.spare, &mut sim.candidate);
        *trials += 1;
        let coarse = sim.trial(dt, 1, None, cancelled, None)?;
        let fine = second
            .report
            .solid_load
            .ok_or(Error::UnsupportedAdaptiveModel)?
            .pressure;
        let base = coarse
            .report
            .solid_load
            .ok_or(Error::UnsupportedAdaptiveModel)?
            .pressure;
        let difference = self
            .tolerance
            .compare(&self.spare, &sim.candidate, fine, base)?;
        let ratio = difference.maximum_ratio;
        if ratio > 1. {
            return Err(Error::TemporalToleranceExceeded { ratio, dt });
        }
        let extrapolate = |a: [f64; 3], b: [f64; 3]| -> Result<[f64; 3], Error> {
            let mut result = a;
            for d in 0..3 {
                result[d] = checked(a[d] + (a[d] - b[d]))?;
            }
            Ok(result)
        };
        let estimated_pressure_load = ForceTorque {
            force_n: extrapolate(fine.force_n, base.force_n)?,
            torque_n_m: extrapolate(fine.torque_n_m, base.torque_n_m)?,
        };
        // State truncation differences scale quadratically. The last
        // interval pressure can have a first-order lag, so limit growth
        // and reduce linearly on pressure-dominated failures.
        let factor = (0.85 / ratio.sqrt()).clamp(0.5, 2.0);
        let suggested_dt = checked(dt * factor)?;
        let report = AdaptiveStepReport {
            halves: [first.report, second.report],
            dt,
            trials: *trials,
            rejected_intervals: 0,
            difference,
            estimated_pressure_load,
            suggested_dt,
        };
        swap(&mut self.spare, &mut sim.candidate);
        Ok((second, report))
    }
}

impl TemporalTolerance {
    fn compare(
        self,
        fine: &State,
        coarse: &State,
        load: ForceTorque,
        base: ForceTorque,
    ) -> Result<TemporalDifference, Error> {
        let volume = fine
            .cut_cell_geometry()
            .ok_or(Error::UnsupportedAdaptiveModel)?
            .fluid_volumes();
        let phase_m3 = phase_sum(
            volume
                .iter()
                .zip(fine.liquid_fraction())
                .zip(coarse.liquid_fraction())
                .map(|((&v, &a), &b)| v * (a - b).abs()),
        )?;
        let mut speed_m_s = 0.0_f64;
        for axis in Axis::ALL {
            for (&a, &b) in fine.velocity(axis).iter().zip(coarse.velocity(axis)) {
                speed_m_s = speed_m_s.max(checked((a - b).abs())?);
            }
        }
        let norm =
            |a: [f64; 3], b: [f64; 3]| checked((a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]));
        let force_n = norm(load.force_n, base.force_n)?;
        let torque_n_m = norm(load.torque_n_m, base.torque_n_m)?;
        let maximum_ratio = checked(
            (phase_m3 / self.phase_m3)
                .max(speed_m_s / self.speed_m_s)
                .max(force_n / self.force_n)
                .max(torque_n_m / self.torque_n_m),
        )?;
        Ok(TemporalDifference {
            phase_m3,
            speed_m_s,
            force_n,
            torque_n_m,
            maximum_ratio,
        })
    }
}
