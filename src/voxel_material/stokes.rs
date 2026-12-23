//! Unsteady Stokes flow on a sealed cut mesh. Keep the pressure and
//! viscosity conventions paired without changing material advection.
mod balance;

use super::{
    CutPressureWeights, MaterialPair, MaterialProjectionWorkspace, MaterialProperties, NoSlipWalls,
    PressureBackend, ProjectionReport, ViscosityReport, VoxelMaterialConfig,
    VoxelMaterialError as Error, VoxelMaterialState as State, allocate, capacity, check_limit,
    checked, face_mass, faces, multiply, payload, viscosity::MaterialViscosityWorkspace,
};
use crate::{Axis, CutCellGeometry, CutCellWall, solid_mask::OccupiedSolid};

type Fields = [Vec<f64>; 3];

/// Experimental single-fluid unsteady Stokes flow from rest around a
/// stationary part. Uses no-slip walls on the part and all six box faces.
/// Advances explicit viscous strain, imposed acceleration and an
/// incompressible projection. There is no advective or thermal step.
///
/// With diagonal weights T the stored velocity v carries momentum with
/// mass ρ h A T and the physical aperture speed is u = T v. Both strain
/// and acceleration act on v. Without weights v = u and the standard
/// staggered masses and pressure correction apply.
pub struct CutStokesSimulation<'a> {
    cut: &'a CutCellGeometry,
    config: VoxelMaterialConfig,
    state: State,
    trial: State,
    physical: Fields,
    mass: Fields,
    weights: Option<CutPressureWeights<'a>>,
    stress: MaterialViscosityWorkspace,
    projection: MaterialProjectionWorkspace,
    allocated_bytes: usize,
}

/// Whole-interval balances for an accepted [CutStokesSimulation] step.
/// Forces and impulses are world XYZ. Kinetic energies use stored speeds.
/// Viscous tractions are evaluated at the start of the interval.
#[derive(Clone, Copy, Debug)]
pub struct CutStokesReport {
    pub viscosity: ViscosityReport,
    pub projection: ProjectionReport,
    /// Pressure force on the part inferred from free momentum, N.
    pub pressure_force_n: [f64; 3],
    /// Surface estimate from the same pressure with quadratic reconstruction
    /// and the usual linear fallback, N.
    pub quadratic_force_n: [f64; 3],
    /// Pressure force from the outer box on the fluid, N.
    pub box_pressure_n: [f64; 3],
    /// Normal viscous reaction on blocked interior velocities, N.
    pub solid_normal_n: [f64; 3],
    /// Normal viscous reaction on prescribed exterior velocities, N.
    pub box_normal_n: [f64; 3],
    pub momentum_before_ns: [f64; 3],
    pub momentum_after_ns: [f64; 3],
    /// Includes gravity and the supplied acceleration on free velocities.
    pub body_impulse_ns: [f64; 3],
    /// Absolute momentum defects after all applied wall and body forces.
    pub impulse_error_ns: [f64; 3],
    pub kinetic_after_j: f64,
    /// Imposed impulse times the mean stored speed over that substep.
    pub body_work_j: f64,
    /// Pressure impulse times the final stored speed.
    pub pressure_work_j: f64,
    /// Integrated pressure times net outgoing volume flux.
    pub flux_work_j: f64,
    /// Kinetic energy of the projection increment.
    pub projection_loss_j: f64,
    /// Absolute error in the full kinetic energy balance.
    pub energy_error_j: f64,
}

fn reserve(used: usize, more: usize, limit: usize) -> Result<usize, Error> {
    let total = used.checked_add(more).ok_or(Error::CapacityOverflow)?;
    check_limit(total, limit)?;
    Ok(total)
}

impl<'a> CutStokesSimulation<'a> {
    /// Use `None` for ordinary MAC inertia or `Some(k)` to distribute
    /// the wall mass with [CutPressureWeights::new]. The memory limit
    /// includes the shared cut geometry once and all managed host arrays.
    /// Pressure may run on CPU or CUDA. Viscosity is evaluated on the CPU.
    pub fn new(
        cut: &'a CutCellGeometry,
        fluid: MaterialProperties,
        config: VoxelMaterialConfig,
        backend: PressureBackend,
        links: Option<usize>,
    ) -> Result<Self, Error> {
        let grid = cut.geometry();
        let limit = config.memory_limit;
        let pressure = config.pressure;
        if config.gravity.iter().any(|g| checked(*g).is_err())
            || [
                pressure.divergence_limit,
                pressure.absolute_residual,
                pressure.relative_residual,
            ]
            .iter()
            .any(|x| !x.is_finite() || *x < 0.)
            || pressure.max_iterations == 0
        {
            return Err(Error::InvalidSettings);
        }
        let mut used = cut.allocated_bytes();
        // Two states, projection, stress, mass, physical speed and optional T.
        let arrays = payload(
            6 + backend.host_pressure_cell_arrays(),
            8 + usize::from(links.is_some()),
            grid,
        )?;
        let minimum = reserve(used, arrays, limit)?;
        reserve(minimum, backend.hierarchy_bytes(grid)?, limit)?;
        let weights = links
            .map(|k| CutPressureWeights::new(cut, k, limit - used))
            .transpose()?;
        if let Some(w) = &weights {
            used = reserve(used, w.allocated_bytes(), limit)?;
        }
        let fractions = allocate(grid.cell_len())?;
        let transient = reserve(used, capacity([&fractions].into_iter())?, limit)?;
        let mut state = State::new_with_solid(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &fractions,
            [false; 3],
            Some(OccupiedSolid::Cut(cut.clone())),
            limit - transient,
        )?;
        drop(fractions);
        state.no_slip_walls = NoSlipWalls([[true; 2]; 3]);
        used = reserve(used, state.allocated_bytes(), limit)?;
        let mut trial = state.transport_sample(limit - used)?;
        trial.no_slip_walls = state.no_slip_walls;
        // The projection constructor charges the trial state as well.
        let projection =
            MaterialProjectionWorkspace::new_with_backend(&trial, limit - used, backend)?;
        used = reserve(used, trial.allocated_bytes(), limit)?;
        used = reserve(used, projection.allocated_bytes(), limit)?;
        let stress = MaterialViscosityWorkspace::new(grid, limit - used)?;
        used = reserve(used, stress.allocated_bytes(), limit)?;
        check_limit(payload(0, 2, grid)?, limit - used)?;
        let physical = faces(grid)?;
        let mut mass = faces(grid)?;
        let allocated_bytes = reserve(used, capacity(physical.iter().chain(mass.iter()))?, limit)?;
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, _] = grid.face_counts(axis);
            let h = grid.spacing()[d];
            for (i, m) in mass[d].iter_mut().enumerate() {
                let point = [i % nx, i / nx % ny, i / (nx * ny)];
                if !state.face_active(axis, point) {
                    continue;
                }
                *m = if let Some(w) = &weights {
                    let area = cut.open_areas(axis)[i];
                    multiply(
                        multiply(fluid.density(), h)?,
                        multiply(area, w.scale(axis)[i])?,
                    )?
                } else {
                    face_mass(&state, state.liquid_fraction(), axis, point)?
                };
                if *m <= 0. {
                    return Err(Error::ArithmeticFailure);
                }
            }
        }
        Ok(Self {
            cut,
            config,
            state,
            trial,
            mass,
            physical,
            weights,
            stress,
            projection,
            allocated_bytes,
        })
    }

    /// Managed host payload, including shared cut geometry once.
    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }
    pub fn time(&self) -> f64 {
        self.state.time
    }
    pub fn generation(&self) -> u64 {
        self.state.generation
    }
    /// Physical aperture speeds, m/s, in MAC face order.
    pub fn velocity(&self, axis: Axis) -> &[f64] {
        &self.physical[axis.index()]
    }
    /// Momentum-carrying speeds, m/s, used to evaluate viscous strain.
    pub fn stored_velocity(&self, axis: Axis) -> &[f64] {
        self.state.velocity(axis)
    }
    /// Ratio of aperture to stored speed. Ordinary MAC has unit scale
    /// everywhere and returns `None`.
    pub fn velocity_scale(&self, axis: Axis) -> Option<&[f64]> {
        self.weights.as_ref().map(|w| w.scale(axis))
    }
    /// Accepted cell pressure in Pa, absent before the first step.
    pub fn pressure(&self) -> Option<&[f64]> {
        self.state.pressure()
    }
    /// Endpoint tangential traction on the part in Pa, from stored speeds.
    pub fn cut_wall_shear_pa(
        &self,
    ) -> impl Iterator<Item = Result<(&CutCellWall, [f64; 3]), Error>> {
        self.state.cut_wall_shear_pa()
    }

    /// Advance one requested interval in seconds. Supply three MAC arrays
    /// of accelerations in m/s² in addition to the configured gravity.
    /// Entries on closed and exterior faces must be zero. On an error or
    /// cancellation all accepted fields and the clock remain unchanged.
    /// A [Error::ViscousStability] failure requires a shorter interval.
    pub fn step(
        &mut self,
        dt: f64,
        acceleration: [&[f64]; 3],
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<CutStokesReport, Error> {
        if !dt.is_normal() || dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let time = self.state.time + dt;
        if !time.is_finite() || time <= self.state.time {
            return Err(Error::ClockOverflow);
        }
        let generation = self
            .state
            .generation
            .checked_add(1)
            .ok_or(Error::ClockOverflow)?;
        for d in 0..3 {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            self.trial.velocity[d].copy_from_slice(&self.state.velocity[d]);
        }
        let viscosity = if self.weights.is_some() {
            self.stress
                .apply_with_cut_mass(&mut self.trial, &self.mass, dt, &mut cancelled)?
        } else {
            self.stress.apply(&mut self.trial, dt, &mut cancelled)?
        };
        let metric = balance::Metric {
            cut: self.cut,
            mass: &self.mass,
            weights: self.weights.as_ref(),
            dt,
        };
        let body = super::acceleration::apply(
            &mut self.trial,
            dt,
            acceleration,
            self.config.gravity,
            |_, axis, i| {
                Ok((
                    self.mass[axis.index()][i],
                    self.weights.as_ref().map_or(1., |w| w.scale(axis)[i]),
                ))
            },
            &mut cancelled,
        )?;
        let predictor = self.trial.velocity.each_ref().map(Vec::as_slice);
        let settings = self.config.pressure;
        let projected = match &self.weights {
            Some(weights) => self.projection.project_cut_weighted(
                &self.trial,
                weights,
                predictor,
                dt,
                settings,
                &mut cancelled,
            )?,
            None => {
                self.projection
                    .project(&self.trial, predictor, dt, settings, &mut cancelled)?
            }
        };
        let report = metric.audit(
            &self.state,
            &mut self.trial,
            viscosity,
            body,
            &projected,
            &mut cancelled,
        )?;
        self.trial.pressure.copy_from_slice(projected.pressure());
        self.trial.pressure_available = true;
        self.trial.generation = generation;
        self.trial.time = time;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        for axis in Axis::ALL {
            self.physical[axis.index()].copy_from_slice(projected.velocity(axis));
        }
        std::mem::swap(&mut self.trial, &mut self.state);
        Ok(report)
    }
}
