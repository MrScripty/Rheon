//! Direct inverse of the integrated constant-density box pressure stencil.
//! Prescribed pressures enter the RHS, leaving homogeneous Dirichlet
//! conditions for the inverse. Walls and fixed normal speeds use Neumann.
use crate::pressure::{
    check_rhs_compatibility, full_pressure_report, pressure_threshold, residual_report,
    validate_pressure_settings,
};
use crate::voxel_material::{
    VoxelMaterialError as Error, VoxelMaterialState as State, allocate, check_limit,
    supports_counts,
};
use crate::{
    GridGeometry, OperatorError, PressureError, PressureOperator, PressureReport, PressureSettings,
};
use std::f64::consts::PI;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::voxel_material) enum Ends {
    Periodic,
    // True at each prescribed pressure face, in low/high order.
    Pressure([bool; 2]),
}

#[derive(Clone, Copy, PartialEq)]
struct Stencil {
    ends: [Ends; 3],
    density: f64,
}

impl Stencil {
    fn for_state(state: &State) -> Result<Self, Error> {
        let periodic = state.periodic_axes();
        let open = state.open_boundaries();
        let phase = state.liquid_fraction()[0];
        if state.solid().is_some()
            || state.solid_frame().is_some()
            || state.refinement_axes().contains(&true)
            || (phase != 0. && phase != 1.)
            || state.liquid_fraction().iter().any(|&f| f != phase)
            || open
                .0
                .iter()
                .flatten()
                .flatten()
                .any(|f| f.inflow().liquid_fraction != phase)
        {
            return Err(Error::InvalidSettings);
        }
        // Inlet ramp states can have zero speed even though the configured
        // target speed is positive. Only the pressure topology matters here.
        if periodic
            .iter()
            .enumerate()
            .any(|(d, &wrap)| wrap && open.0[d].iter().any(Option::is_some))
        {
            return Err(Error::InvalidSettings);
        }
        let ends = std::array::from_fn(|d| {
            if periodic[d] {
                Ends::Periodic
            } else {
                Ends::Pressure(open.0[d].map(|face| face.and_then(|f| f.pressure()).is_some()))
            }
        });
        Ok(Self {
            ends,
            density: state.materials().density(phase),
        })
    }

    fn has_gauge(self) -> bool {
        self.ends
            .into_iter()
            .all(|end| matches!(end, Ends::Periodic | Ends::Pressure([false, false])))
    }
}

pub(in crate::voxel_material) struct Basis {
    n: usize,
    // Eigenvalues, then the orthonormal analysis matrix and its transpose.
    table: Vec<f64>,
}

impl Basis {
    pub(in crate::voxel_material) fn len(n: usize) -> usize {
        n + 2 * n * n
    }

    pub(in crate::voxel_material) fn new(n: usize, weight: f64, ends: Ends) -> Result<Self, Error> {
        let mut table = allocate(Self::len(n))?;
        let (eigen, matrices) = table.split_at_mut(n);
        let (rows, columns) = matrices.split_at_mut(n * n);
        for (mode, value) in eigen.iter_mut().enumerate() {
            // Wave number in turns per cell. Cell-centred samples reflect
            // oddly at prescribed pressures and evenly at fixed speeds.
            // Unlike ends require a half-integer number of half waves.
            let (k, denominator, sine) = match ends {
                Ends::Periodic => (mode.div_ceil(2), n, mode % 2 == 0),
                Ends::Pressure([false, false]) => (mode, 2 * n, false),
                Ends::Pressure([true, true]) => (mode + 1, 2 * n, true),
                Ends::Pressure([low, _]) => (2 * mode + 1, 4 * n, low),
            };
            *value = weight * (4. * (PI * k as f64 / denominator as f64).sin().powi(2));
            if k != 0 && !value.is_normal() {
                return Err(OperatorError::InvalidCoefficient.into());
            }
            let single = k == 0 || 2 * k == denominator;
            let multiplicity = if single { 1.0 } else { 2.0 };
            let factor = (multiplicity / n as f64).sqrt();
            for i in 0..n {
                // Integer phase reduction bounds the arguments even at the
                // highest spatial frequencies. Use exact alternating signs
                // at Nyquist to preserve the constant mode cancellation.
                let phase = if ends == Ends::Periodic {
                    2 * i
                } else {
                    2 * i + 1
                };
                let angle = PI * ((k * phase) % (2 * denominator)) as f64 / denominator as f64;
                let shape = if single {
                    if k > 0 && i % 2 == 1 { -1. } else { 1. }
                } else if sine {
                    angle.sin()
                } else {
                    angle.cos()
                };
                rows[mode * n + i] = factor * shape;
                columns[i * n + mode] = factor * shape;
            }
        }
        Ok(Self { n, table })
    }

    pub(in crate::voxel_material) fn capacity(&self) -> usize {
        self.table.capacity()
    }

    pub(in crate::voxel_material) fn eigenvalues(&self) -> &[f64] {
        &self.table[..self.n]
    }

    pub(in crate::voxel_material) fn transform(
        &self,
        input: &[f64],
        output: &mut [f64],
        stride: usize,
        inverse: bool,
        checkpoint: &mut impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let n = self.n;
        let (rows, columns) = self.table[n..].split_at(n * n);
        output.fill(0.);
        // Poll after about a million multiply-adds, or every plane for
        // large strides. A full 3D transform is too long to run blindly.
        let mut remaining = 0_usize;
        let mut poll = |work| {
            if remaining == 0 {
                checkpoint()?;
                remaining = 1 << 20;
            }
            remaining = remaining.saturating_sub(work);
            Ok::<_, Error>(())
        };
        // Keep the innermost accumulation contiguous for SIMD on all axes.
        if stride == 1 {
            let matrix = if inverse { rows } else { columns };
            for (line, dest) in input.chunks_exact(n).zip(output.chunks_exact_mut(n)) {
                poll(n * n)?;
                for (&x, weights) in line.iter().zip(matrix.chunks_exact(n)) {
                    for (y, &w) in dest.iter_mut().zip(weights) {
                        *y += x * w;
                    }
                }
            }
        } else {
            let matrix = if inverse { columns } else { rows };
            let width = stride * n;
            for (block, dest) in input
                .chunks_exact(width)
                .zip(output.chunks_exact_mut(width))
            {
                for (plane, weights) in dest.chunks_exact_mut(stride).zip(matrix.chunks_exact(n)) {
                    poll(width)?;
                    for (source, &w) in block.chunks_exact(stride).zip(weights) {
                        for (y, &x) in plane.iter_mut().zip(source) {
                            *y += x * w;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) struct ChannelPressure {
    stencil: Stencil,
    basis: [Basis; 3],
    spacing: [f64; 3],
    pressure: Vec<f64>,
    residual: Vec<f64>,
    scratch: Vec<f64>,
}

impl ChannelPressure {
    pub(super) fn from_state(state: &State, limit: usize) -> Result<Self, Error> {
        Self::new(state.geometry(), Stencil::for_state(state)?, limit)
    }

    // Recheck at each solve since the workspace may outlive the input
    // state. Boundary values can change without changing the inverse.
    pub(super) fn check_state(&self, state: &State) -> Result<(), Error> {
        if self.stencil != Stencil::for_state(state)? {
            return Err(OperatorError::InvalidPressureDomain.into());
        }
        Ok(())
    }

    fn new(grid: &GridGeometry, stencil: Stencil, limit: usize) -> Result<Self, Error> {
        if !supports_counts(grid) {
            return Err(Error::UnsupportedCounts);
        }
        let density = stencil.density;
        if !density.is_finite() || density <= 0. {
            return Err(OperatorError::InvalidDensity.into());
        }
        // The voxel count bound above also bounds all payload arithmetic.
        let counts = grid.counts();
        let len = grid.cell_len();
        let scalars = 3 * len + counts.into_iter().map(Basis::len).sum::<usize>();
        check_limit(scalars * size_of::<f64>(), limit)?;
        let h = grid.spacing();
        let basis = |d: usize| {
            let area = h[(d + 1) % 3] * h[(d + 2) % 3];
            Basis::new(counts[d], area / (density * h[d]), stencil.ends[d])
        };
        let solver = Self {
            stencil,
            basis: [basis(0)?, basis(1)?, basis(2)?],
            spacing: h,
            pressure: allocate(len)?,
            residual: allocate(len)?,
            scratch: allocate(len)?,
        };
        check_limit(solver.allocated_bytes(), limit)?;
        Ok(solver)
    }

    pub(super) fn allocated_bytes(&self) -> usize {
        let tables = self.basis.iter().map(|b| b.table.capacity()).sum::<usize>();
        (tables + self.pressure.capacity() + self.residual.capacity() + self.scratch.capacity())
            * size_of::<f64>()
    }

    pub(super) fn pressure(&self) -> &[f64] {
        &self.pressure
    }

    // Apply the inverse to the latest full residual. Roundoff in a highly
    // anisotropic box may require a further residual correction.
    fn correct(
        &mut self,
        iterations: usize,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let [x, y, z] = &self.basis;
        let axes = [(x, 1), (y, x.n), (z, x.n * y.n)];
        let (mut input, mut output) = (&mut self.residual, &mut self.scratch);
        let mut checkpoint = || {
            if cancelled() {
                Err(PressureError::Cancelled { iterations }.into())
            } else {
                Ok(())
            }
        };
        for inverse in [false, true] {
            for (axis, stride) in axes {
                axis.transform(input, output, stride, inverse, &mut checkpoint)?;
                std::mem::swap(&mut input, &mut output);
            }
            if !inverse {
                checkpoint()?;
                for (plane, &ez) in input.chunks_exact_mut(x.n * y.n).zip(z.eigenvalues()) {
                    for (row, &ey) in plane.chunks_exact_mut(x.n).zip(y.eigenvalues()) {
                        for (v, &ex) in row.iter_mut().zip(x.eigenvalues()) {
                            let eig = (ex + ey) + ez;
                            // Only the constant mode has zero eigenvalue.
                            *v = if eig == 0. { 0. } else { *v / eig };
                        }
                    }
                }
            }
        }
        checkpoint()?;
        // Keep the absolute pressure when prescribed by a boundary.
        let reference = if self.stencil.has_gauge() {
            input[0]
        } else {
            0.
        };
        for (p, &dp) in self.pressure.iter_mut().zip(input.iter()) {
            *p += dp - reference;
        }
        Ok(())
    }

    pub(super) fn solve(
        &mut self,
        operator: &PressureOperator<'_>,
        rhs: &[f64],
        dt: f64,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, Error> {
        if operator.geometry().counts() != self.basis.each_ref().map(|b| b.n)
            || operator.geometry().spacing() != self.spacing
            || operator.has_gauge() != self.stencil.has_gauge()
        {
            return Err(OperatorError::InvalidPressureDomain.into());
        }
        operator.validate_cells(rhs)?;
        validate_pressure_settings(dt, settings)?;
        if cancelled() {
            return Err(PressureError::Cancelled { iterations: 0 }.into());
        }
        check_rhs_compatibility(operator, rhs, false)?;
        let threshold = pressure_threshold(rhs, settings, false)?;
        self.pressure.fill(0.);
        self.residual.copy_from_slice(rhs);
        let mut report = residual_report(operator, rhs, dt, 0)?;
        while report.true_residual_l2 > threshold
            || report.predicted_divergence_max > settings.divergence_limit
        {
            if report.iterations == settings.max_iterations {
                return Err(PressureError::IterationLimit {
                    iterations: report.iterations,
                    residual_max: report.true_residual_max,
                }
                .into());
            }
            self.correct(report.iterations, &mut cancelled)?;
            report = full_pressure_report(
                operator,
                rhs,
                &self.pressure,
                &mut self.residual,
                dt,
                report.iterations + 1,
            )?;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod open_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Axis, periodic::PeriodicAxes};

    const RHO: f64 = 1.72;
    const DT: f64 = 0.001;
    const SETTINGS: PressureSettings = PressureSettings {
        relative_residual: 1e-11,
        absolute_residual: 1e-13,
        divergence_limit: 1e-9,
        max_iterations: 1,
    };

    fn channel(normal: usize) -> Stencil {
        Stencil {
            ends: std::array::from_fn(|d| {
                if d == normal {
                    Ends::Pressure([false; 2])
                } else {
                    Ends::Periodic
                }
            }),
            density: RHO,
        }
    }

    fn fixture(counts: [u64; 3], normal: usize, check: impl FnOnce(&PressureOperator<'_>)) {
        let grid = GridGeometry::new(counts, [0.37, 0.0625, 0.19], [0.; 3]).unwrap();
        let density = Axis::ALL.map(|axis| vec![RHO; grid.face_len(axis)]);
        let operator = PressureOperator::with_periodic_face_densities(
            &grid,
            density.each_ref().map(Vec::as_slice),
            PeriodicAxes(std::array::from_fn(|d| d != normal)),
        )
        .unwrap();
        let mut weights = Axis::ALL.map(|axis| vec![0.; grid.face_len(axis)]);
        let mut diagonal = vec![0.; grid.cell_len()];
        let prepared = operator
            .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
            .unwrap();
        check(&prepared);
    }

    #[test]
    fn recovers_mixed_modes_with_arbitrary_wall_axis_and_unequal_spacing() {
        for counts in [[4, 6, 8], [5, 7, 9], [9, 6, 5], [32, 48, 32]] {
            for normal in 0..3 {
                fixture(counts, normal, |op| {
                    let grid = op.geometry();
                    let mut solver =
                        ChannelPressure::new(grid, channel(normal), usize::MAX).unwrap();
                    let exact: Vec<_> = (0..grid.cell_len())
                        .map(|i| {
                            let x = i as f64;
                            (x * 1.37).sin() + (x * 0.22).cos() + if i % 2 == 0 { 1. } else { -1. }
                        })
                        .collect();
                    let mut rhs = vec![0.; exact.len()];
                    op.apply_full(&exact, &mut rhs).unwrap();
                    let report = solver.solve(op, &rhs, DT, SETTINGS, || false).unwrap();
                    assert_eq!(report.iterations, 1);
                    assert_eq!(solver.pressure()[0], 0.);
                    let mut applied = vec![0.; exact.len()];
                    op.apply_full(solver.pressure(), &mut applied).unwrap();
                    let mut maximum = 0_f64;
                    for i in 0..exact.len() {
                        let error = solver.pressure()[i] - (exact[i] - exact[0]);
                        assert!(error.abs() < 1e-10, "{counts:?}, {normal}, {i}: {error}");
                        maximum = maximum.max((applied[i] - rhs[i]).abs());
                    }
                    assert_eq!(report.true_residual_max, maximum);
                    assert_eq!(
                        report.predicted_divergence_max,
                        maximum * DT / grid.cell_volume()
                    );
                });
            }
        }
    }

    #[test]
    fn zero_iterations_requires_both_gates_and_clears_previous_pressure() {
        fixture([6, 7, 6], 1, |op| {
            let grid = op.geometry();
            let mut solver = ChannelPressure::new(grid, channel(1), usize::MAX).unwrap();
            let mut rhs = vec![0.; grid.cell_len()];
            rhs[0] = 1.;
            rhs[1] = -1.;
            solver.solve(op, &rhs, DT, SETTINGS, || false).unwrap();
            assert_ne!(solver.pressure()[1], 0.);
            for (absolute_residual, divergence_limit) in [(2., 0.), (0., 1e6)] {
                let settings = PressureSettings {
                    max_iterations: 0,
                    absolute_residual,
                    divergence_limit,
                    ..SETTINGS
                };
                let error = solver.solve(op, &rhs, DT, settings, || false).unwrap_err();
                assert_eq!(
                    error,
                    Error::Pressure(PressureError::IterationLimit {
                        iterations: 0,
                        residual_max: 1.
                    })
                );
            }
            rhs.fill(0.);
            let settings = PressureSettings {
                max_iterations: 0,
                ..SETTINGS
            };
            let report = solver.solve(op, &rhs, DT, settings, || false).unwrap();
            assert_eq!(report.iterations, 0);
            assert!(solver.pressure().iter().all(|&p| p == 0.));
        });
    }

    #[test]
    fn reports_full_residual_after_exhausting_the_allowed_corrections() {
        fixture([5, 7, 6], 0, |op| {
            let grid = op.geometry();
            let mut solver = ChannelPressure::new(grid, channel(0), usize::MAX).unwrap();
            let mut rhs = vec![0.; grid.cell_len()];
            rhs[0] = -1.;
            rhs[10] = 1.;
            // A sum inside the RHS roundoff allowance is compatible, but
            // no pressure can make the unshifted full residual exactly zero.
            rhs[20] = 1e-14;
            let settings = PressureSettings {
                max_iterations: 2,
                relative_residual: 0.,
                absolute_residual: 0.,
                ..SETTINGS
            };
            let error = solver.solve(op, &rhs, DT, settings, || false).unwrap_err();
            let mut applied = vec![0.; rhs.len()];
            op.apply_full(solver.pressure(), &mut applied).unwrap();
            let residual_max = applied
                .iter()
                .zip(rhs)
                .map(|(p, r)| (p - r).abs())
                .fold(0., f64::max);
            assert!(residual_max > 0.);
            assert_eq!(
                error,
                Error::Pressure(PressureError::IterationLimit {
                    iterations: 2,
                    residual_max
                })
            );
        });
    }

    #[test]
    fn rejects_invalid_configurations_and_honors_cancellation_in_the_transform() {
        fixture([4, 5, 6], 2, |op| {
            let grid = op.geometry();
            let mut solver = ChannelPressure::new(grid, channel(2), usize::MAX).unwrap();
            let required = solver.allocated_bytes();
            let limit = required - 1;
            assert_eq!(
                ChannelPressure::new(grid, channel(2), limit).err(),
                Some(Error::BufferLimit { required, limit })
            );
            assert!(ChannelPressure::new(grid, channel(2), required).is_ok());
            assert_eq!(
                ChannelPressure::new(
                    grid,
                    Stencil {
                        density: f64::NAN,
                        ..channel(2)
                    },
                    required
                )
                .err(),
                Some(Error::Operator(OperatorError::InvalidDensity))
            );
            let mut rhs = vec![0.; grid.cell_len()];
            rhs[0] = 1.;
            assert!(matches!(
                solver.solve(op, &rhs, DT, SETTINGS, || false),
                Err(Error::Pressure(PressureError::IncompatibleRhs { .. }))
            ));
            rhs[1] = -1.;
            assert_eq!(
                solver.solve(op, &rhs, 0., SETTINGS, || false).unwrap_err(),
                Error::Pressure(PressureError::InvalidSettings)
            );
            let mut calls = 0;
            let err = solver
                .solve(op, &rhs, DT, SETTINGS, || {
                    calls += 1;
                    calls == 4
                })
                .unwrap_err();
            assert_eq!(
                err,
                Error::Pressure(PressureError::Cancelled { iterations: 0 })
            );
            solver.solve(op, &rhs, DT, SETTINGS, || false).unwrap();
        });
    }
}
