use super::{PressureBackend, VoxelMaterialError, allocate, capacity, check_limit, payload};
use crate::pressure::{
    Stall, Start, check_rhs_compatibility, fit_start, full_pressure_report, pressure_threshold,
    residual_l2, residual_report, validate_pressure_settings,
};
use crate::{
    GridGeometry, OperatorError, PressureError, PressureOperator, PressureReport, PressureSettings,
};
use rheon_cuda::Workspace;

const _: () = assert!(super::MAX_VOXEL_AXIS_CELLS.pow(3) <= rheon_cuda::MAX_CELLS);

pub(super) struct CudaPressure {
    device: Workspace,
    lower: [Vec<f64>; 3],
    dirichlet: Vec<f64>,
    pressure: Vec<f64>,
    residual: Vec<f64>,
    start: Start,
    allocated_bytes: usize,
}

fn recurrence_error(error: rheon_cuda::Error, iteration: usize) -> VoxelMaterialError {
    match error {
        rheon_cuda::Error::Breakdown => PressureError::Breakdown { iteration }.into(),
        error => VoxelMaterialError::CudaPressureFailure(error.to_string()),
    }
}

impl CudaPressure {
    pub(super) fn new(
        grid: &GridGeometry,
        limit: usize,
        backend: PressureBackend,
    ) -> Result<Self, VoxelMaterialError> {
        let n = grid.cell_len();
        let required = payload(backend.host_pressure_cell_arrays(), 0, grid)?;
        check_limit(required, limit)?;
        let lower = [allocate(n)?, allocate(n)?, allocate(n)?];
        let dirichlet = allocate(n)?;
        let pressure = allocate(n)?;
        let residual = allocate(n)?;
        let allocated_bytes = capacity(lower.iter().chain([&dirichlet, &pressure, &residual]))?;
        check_limit(allocated_bytes, limit)?;
        let device = if backend.is_multigrid() {
            Workspace::with_multigrid(grid.counts())
        } else {
            Workspace::new(grid.counts())
        }
        .map_err(|e| VoxelMaterialError::CudaPressureUnavailable(e.to_string()))?;
        Ok(Self {
            device,
            lower,
            dirichlet,
            pressure,
            residual,
            start: Start::Zero,
            allocated_bytes,
        })
    }

    pub(super) fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    /// See [crate::pressure::PressureWorkspace::set_layer_widths].
    pub(super) fn set_layer_widths(
        &mut self,
        widths: [&[f64]; 3],
    ) -> Result<(), VoxelMaterialError> {
        if self.device.is_multigrid() {
            let levels = crate::pressure::pair_layers(widths.map(<[f64]>::to_vec));
            self.device
                .set_levels(&levels)
                .map_err(|e| VoxelMaterialError::CudaPressureUnavailable(e.to_string()))?;
        }
        Ok(())
    }

    /// See [crate::pressure::PressureWorkspace::start_from].
    pub(super) fn start_from(&mut self, earlier: &[f64]) {
        if self.device.is_multigrid() {
            self.pressure.copy_from_slice(earlier);
            self.start = Start::Earlier;
        }
    }

    pub(super) fn start_projected(&mut self) {
        if self.device.is_multigrid() {
            self.start = Start::Projected;
        }
    }

    pub(super) fn pressure(&self) -> &[f64] {
        &self.pressure
    }

    pub(super) fn solve(
        &mut self,
        operator: &PressureOperator<'_>,
        rhs: &[f64],
        dt: f64,
        settings: PressureSettings,
        reference: usize,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, VoxelMaterialError> {
        let system = PressureSystem {
            operator,
            resident_cut: false,
            start: std::mem::take(&mut self.start),
            rhs,
            dt,
            settings,
            reference,
        };
        system.solve(
            &mut self.pressure,
            &mut self.residual,
            |initial, gauge| {
                let lower = self.lower.each_mut().map(Vec::as_mut_slice);
                let multigrid = self.device.is_multigrid();
                let stencil = if multigrid {
                    operator.cuda_multigrid_stencil(lower, &mut self.dirichlet)?
                } else {
                    operator.cuda_stencil(lower, &mut self.dirichlet)?
                };
                let correction = if multigrid {
                    operator.low_rank()?
                } else {
                    None
                };
                self.device
                    .begin_with_correction(
                        stencil,
                        correction.as_ref().map(|c| rheon_cuda::Correction {
                            ends: &c.ends,
                            signs: &c.signs,
                            cells: &c.cells,
                            weights: &c.weights,
                        }),
                        initial,
                        gauge.filter(|_| multigrid),
                    )
                    .map_err(|e| recurrence_error(e, 0))
            },
            cancelled,
        )
    }

    pub(super) fn project_cut(
        &mut self,
        state: &super::VoxelMaterialState,
        predictor: [&[f64]; 3],
        (dt, settings): (f64, PressureSettings),
        bulk: &mut rheon_cuda::CutWorkspace,
        scratch: CutScratch<'_>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<super::ProjectionReport, VoxelMaterialError> {
        if cancelled() {
            return Err(VoxelMaterialError::Cancelled);
        }
        validate_pressure_settings(dt, settings)?;
        let cut = state
            .cut_cell_geometry()
            .ok_or(VoxelMaterialError::IncompatibleSolidGeometry)?;
        let grid = state.geometry();
        let open = super::pressure::open_boundary(state, false);
        let input = rheon_cuda::ProjectionInput {
            spacing: grid.spacing(),
            periodic: state.periodic_axes(),
            dt,
            densities: [
                state.materials.liquid().density(),
                state.materials.gas().density(),
            ],
            pressure: open.map_or([[None; 2]; 3], |s| s.pressure),
            full_volume: grid.cell_volume(),
            volumes: cut.fluid_volumes(),
            fractions: state.liquid_fraction(),
            velocity: predictor,
            areas: crate::Axis::ALL.map(|axis| cut.open_areas(axis)),
        };
        let CutScratch {
            mut density,
            rhs,
            velocity,
            divergence,
        } = scratch;
        let mut prepared = self
            .device
            .prepare_cut(bulk, input, density.each_mut().map(|v| &mut **v), rhs)
            .map_err(|e| recurrence_error(e, 0))?;
        // Keep validation independent of the device graph. The host
        // evaluates the complete operator from physical areas and densities
        // and checks the divergence of the actual downloaded velocities.
        let operator = PressureOperator::with_periodic_face_densities(
            grid,
            density.map(|v| &*v),
            state.periodic,
        )?
        .with_solid(state.solid())
        .with_open_faces(open);
        operator.validate_velocity_f64(predictor)?;
        let reference = if operator.has_gauge() {
            super::multigrid_reference(
                grid,
                state.materials(),
                state.liquid_fraction(),
                state.solid(),
            )
        } else {
            0
        };
        let system = PressureSystem {
            operator: &operator,
            resident_cut: true,
            start: Start::Zero,
            rhs,
            dt,
            settings,
            reference,
        };
        let pressure = system.solve(
            &mut self.pressure,
            &mut self.residual,
            |_, gauge| prepared.begin(gauge).map_err(|e| recurrence_error(e, 0)),
            &mut cancelled,
        )?;
        if cancelled() {
            return Err(VoxelMaterialError::Cancelled);
        }
        prepared
            .correct(velocity.each_mut().map(Vec::as_mut_slice))
            .map_err(|e| recurrence_error(e, pressure.iterations))?;
        operator.divergence_f64(velocity.each_ref().map(Vec::as_slice), divergence)?;
        let actual_divergence_max = divergence.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
        if actual_divergence_max > settings.divergence_limit {
            return Err(VoxelMaterialError::Divergence {
                actual: actual_divergence_max,
                limit: settings.divergence_limit,
            });
        }
        if cancelled() {
            return Err(VoxelMaterialError::Cancelled);
        }
        Ok(super::ProjectionReport {
            pressure,
            actual_divergence_max,
        })
    }
}

pub(super) struct CutScratch<'a> {
    pub density: [&'a mut [f64]; 3],
    pub rhs: &'a mut [f64],
    pub velocity: &'a mut [Vec<f64>; 3],
    pub divergence: &'a mut [f64],
}

struct PressureSystem<'a> {
    operator: &'a PressureOperator<'a>,
    resident_cut: bool,
    start: Start,
    rhs: &'a [f64],
    dt: f64,
    settings: PressureSettings,
    reference: usize,
}

impl PressureSystem<'_> {
    // Both upload and device assembly share every acceptance and restart
    // check. The recurrence begins with the true residual of its first
    // pressure, which is zero on the device unless it gets an earlier one.
    // Only the gauge is eliminated.
    fn solve<'s>(
        self,
        pressure: &mut [f64],
        residual: &mut [f64],
        begin: impl FnOnce(&[f64], Option<usize>) -> Result<rheon_cuda::Solve<'s>, VoxelMaterialError>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, VoxelMaterialError> {
        let Self {
            operator,
            resident_cut,
            start,
            rhs,
            dt,
            settings,
            reference,
        } = self;
        operator.validate_cells(rhs)?;
        crate::parallel::check_each(rhs.len(), 1, |i| {
            if !operator.is_wet(i) && rhs[i] != 0.0 {
                return Err(OperatorError::NonZeroAirRhs { cell: i });
            }
            Ok(())
        })?;
        validate_pressure_settings(dt, settings)?;
        if cancelled() {
            return Err(PressureError::Cancelled { iterations: 0 }.into());
        }
        let blocks = operator.sums_in_blocks();
        check_rhs_compatibility(operator, rhs, blocks)?;
        let threshold = pressure_threshold(rhs, settings, blocks)?;
        let qualifies = |report: PressureReport| {
            report.true_residual_l2 <= threshold
                && report.predicted_divergence_max <= settings.divergence_limit
        };
        let gauge = operator.has_gauge().then_some(reference);
        if start == Start::Earlier {
            fit_start(operator, rhs, pressure, residual, gauge)?;
        } else {
            pressure.fill(0.0);
        }
        let mut report = if resident_cut {
            // Device assembly validated each graph row before downloading
            // the RHS, including all prescribed pressure terms. K is linear
            // and K*0 is exactly zero, even for dry identity rows.
            residual.copy_from_slice(rhs);
            residual_report(operator, residual, dt, 0)?
        } else {
            full_pressure_report(operator, rhs, pressure, residual, dt, 0)?
        };
        if qualifies(report) || start.suffices(report, settings) {
            return Ok(report);
        }
        let count = settings.max_iterations;
        if count > 0 {
            if let Some(i) = gauge {
                residual[i] = 0.;
            }
            let mut solver = begin(residual, gauge)?;
            if start == Start::Earlier {
                solver
                    .start_from(pressure)
                    .map_err(|e| recurrence_error(e, 0))?;
            }
            let mut stall = Stall::default();
            for iteration in 1..=count {
                if cancelled() {
                    return Err(PressureError::Cancelled {
                        iterations: iteration - 1,
                    }
                    .into());
                }
                let norm = solver
                    .advance()
                    .map_err(|e| recurrence_error(e, iteration))?;
                let mut replace = false;
                if norm <= threshold || iteration == count {
                    solver
                        .read(pressure)
                        .map_err(|e| recurrence_error(e, iteration))?;
                    // Use the full host operator, including the eliminated gauge
                    // row, to qualify the downloaded candidate.
                    report =
                        full_pressure_report(operator, rhs, pressure, residual, dt, iteration)?;
                    if qualifies(report) {
                        return Ok(report);
                    }
                    stall.check(report)?;
                    if let Some(i) = gauge {
                        residual[i] = 0.0;
                    }
                    replace = residual_l2(residual, blocks) > threshold;
                }
                if iteration == count {
                    break;
                }
                solver
                    .continue_with(replace.then_some(residual))
                    .map_err(|e| recurrence_error(e, iteration))?;
            }
        }
        Err(PressureError::IterationLimit {
            iterations: count,
            residual_max: report.true_residual_max,
        }
        .into())
    }
}
