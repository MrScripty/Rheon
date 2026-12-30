use crate::geometry::{Axis, GridGeometry};
use crate::periodic::{PeriodicAxes, lower_plane};
use crate::solid_mask::SolidView;
use std::fmt;

/// A rejected numerical operation. Output scratch may be partially overwritten
/// after ArithmeticFailure; an accepted simulation state must never alias it.
#[derive(Debug, Clone, PartialEq)]
pub enum OperatorError {
    InvalidDensity,
    InvalidTimeStep,
    InvalidCoefficient,
    InvalidPressureDomain,
    NonZeroAirRhs { cell: usize },
    LengthMismatch,
    NonFiniteInput,
    NonZeroWallVelocity { axis: Axis, index: usize },
    InvalidPrescribedFaceVelocity { axis: Axis, index: usize },
    MismatchedPeriodicVelocity { axis: Axis, index: usize },
    ArithmeticFailure,
}

impl fmt::Display for OperatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDensity => write!(f, "density must be finite and positive"),
            Self::InvalidTimeStep => write!(f, "time step must be finite and positive"),
            Self::InvalidCoefficient => {
                write!(f, "pressure coefficient is not finite and positive")
            }
            Self::InvalidPressureDomain => write!(f, "invalid cell-aligned pressure domain"),
            Self::NonZeroAirRhs { cell } => write!(f, "inactive air RHS is nonzero at {cell}"),
            Self::LengthMismatch => {
                write!(f, "field length does not match validated grid geometry")
            }
            Self::NonFiniteInput => write!(f, "field contains a nonfinite value"),
            Self::NonZeroWallVelocity { axis, index } => {
                write!(f, "fixed wall velocity is nonzero on {axis:?} face {index}")
            }
            Self::InvalidPrescribedFaceVelocity { axis, index } => {
                write!(
                    f,
                    "prescribed speed differs from the stored speed on {axis:?} face {index}"
                )
            }
            Self::MismatchedPeriodicVelocity { axis, index } => {
                write!(
                    f,
                    "periodic copy differs from its partner on {axis:?} face {index}"
                )
            }
            Self::ArithmeticFailure => write!(f, "numerical operation produced a nonfinite value"),
        }
    }
}

impl std::error::Error for OperatorError {}

struct PreparedBox<'a> {
    face_weights: [&'a [f64]; 3],
    diagonal: &'a [f64],
    elimination: Option<&'a dyn PressureElimination>,
}

/// A local Schur complement on a prepared hydraulic graph. The unmodified
/// edge conductances remain the aggregation and Jacobi preconditioner.
pub(crate) trait PressureElimination: Sync {
    fn subtract(&self, pressure: &[f64], out: &mut [f64]) -> Result<(), OperatorError>;
    fn scaled_residual(&self, residual: &[f64], dt: f64) -> f64;
    /// Append the same correction as signed columns.
    #[cfg(any(
        test,
        all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
    ))]
    fn columns(&self, out: &mut LowRank) -> Result<(), OperatorError>;
}

/// A sparse symmetric correction, the sum of sign·c·cᵀ over its columns.
/// Each entry stands for w·(x[a] − x[b]), or w·x[a] without a second cell.
/// Differences keep the effect of a constant pressure exactly zero.
#[cfg(any(
    test,
    all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
))]
#[derive(Default)]
pub(crate) struct LowRank {
    /// End of the entries of each column.
    pub ends: Vec<usize>,
    pub signs: Vec<f64>,
    pub cells: Vec<[u32; 2]>,
    pub weights: Vec<f64>,
}

#[cfg(any(
    test,
    all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
))]
impl LowRank {
    pub(crate) const NONE: u32 = u32::MAX;

    /// Entries with zero weight are left out.
    pub(crate) fn push(
        &mut self,
        sign: f64,
        entries: impl Iterator<Item = ([usize; 2], f64)>,
    ) -> Result<(), OperatorError> {
        let full = |_| OperatorError::ArithmeticFailure;
        for (cells, w) in entries.filter(|&(_, w)| w != 0.) {
            if !w.is_finite() {
                return Err(OperatorError::ArithmeticFailure);
            }
            let id = |cell| match cell {
                usize::MAX => Ok(Self::NONE),
                cell => u32::try_from(cell).map_err(full),
            };
            self.cells
                .try_reserve(1)
                .map_err(|_| OperatorError::ArithmeticFailure)?;
            self.weights
                .try_reserve(1)
                .map_err(|_| OperatorError::ArithmeticFailure)?;
            self.cells.push([id(cells[0])?, id(cells[1])?]);
            self.weights.push(w);
        }
        self.ends.push(self.cells.len());
        self.signs.push(sign);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn add(&self, x: &[f64], out: &mut [f64]) {
        let at = |i: u32| if i == Self::NONE { 0. } else { x[i as usize] };
        let mut start = 0;
        for (&end, sign) in self.ends.iter().zip(&self.signs) {
            let column = || self.cells[start..end].iter().zip(&self.weights[start..end]);
            let value: f64 = column().map(|(&[a, b], w)| w * (at(a) - at(b))).sum();
            for (&[a, b], w) in column() {
                out[a as usize] += sign * w * value;
                if b != Self::NONE {
                    out[b as usize] -= sign * w * value;
                }
            }
            start = end;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct OpenPressureBoundary<'a> {
    pub profile: Option<PrescribedPlane<'a>>,
    pub pressure: [[Option<f64>; 2]; 3],
    pub normal_velocity: [[f64; 2]; 3],
}

/// A stationary normal velocity on one opening. The remaining two
/// coordinates are packed in cyclic order, starting after the normal.
#[derive(Clone, Copy)]
pub(crate) struct PrescribedPlane<'a> {
    pub axis: Axis,
    pub side: usize,
    pub values: &'a [f64],
}

pub(crate) fn plane_index(d: usize, p: [usize; 3], dims: [usize; 3]) -> usize {
    let a = (d + 1) % 3;
    p[a] + dims[a] * p[(d + 2) % 3]
}

fn exterior_side(index: usize, count: usize) -> Option<usize> {
    if index == 0 {
        Some(0)
    } else if index == count {
        Some(1)
    } else {
        None
    }
}

/// Symmetric integrated pressure operator for a single connected rectangular
/// domain with fixed impermeable walls. Pressure is cell centered, speed is
/// face centered, and units are metres, seconds, kilograms.
pub struct PressureOperator<'a> {
    grid: &'a GridGeometry,
    face_area: [f64; 3],
    weight: [f64; 3],
    box_diagonals: [f64; 64],
    acceleration_factor: [f64; 3],
    surface: Option<crate::column_surface::PressureSurface<'a>>,
    flat_columns: Option<crate::FlatColumnMacGeometry<'a>>,
    face_densities: Option<[&'a [f64]; 3]>,
    prepared_box: Option<PreparedBox<'a>>,
    periodic: PeriodicAxes,
    solid: Option<SolidView<'a>>,
    // For an interval solve, both endpoints must be dry to pin a row.
    sweep_end: Option<&'a [f64]>,
    open: Option<OpenPressureBoundary<'a>>,
    interface_normals: [Option<&'a [f64]>; 3],
}

impl<'a> PressureOperator<'a> {
    pub fn new(grid: &'a GridGeometry, density: f64) -> Result<Self, OperatorError> {
        if !density.is_finite() || density <= 0.0 {
            return Err(OperatorError::InvalidDensity);
        }
        let h = grid.spacing();
        let face_area = [h[1] * h[2], h[0] * h[2], h[0] * h[1]];
        let acceleration_factor = std::array::from_fn(|d| 1.0 / (density * h[d]));
        let weight = std::array::from_fn(|d| face_area[d] * acceleration_factor[d]);
        for d in 0..3 {
            if !face_area[d].is_finite()
                || face_area[d] <= 0.0
                || !acceleration_factor[d].is_finite()
                || acceleration_factor[d] <= 0.0
                || !weight[d].is_finite()
                || weight[d] <= 0.0
            {
                return Err(OperatorError::InvalidCoefficient);
            }
        }
        Ok(Self {
            grid,
            face_area,
            weight,
            box_diagonals: std::array::from_fn(|mask| {
                let mut value = 0.0;
                // Same lower/upper X/Y/Z addition order as diagonal(). The
                // mask encodes neighbors, so singleton axes need no special case.
                for side in 0..6 {
                    if mask & (1 << side) != 0 {
                        value += weight[side / 2];
                    }
                }
                value
            }),
            acceleration_factor,
            surface: None,
            flat_columns: None,
            face_densities: None,
            prepared_box: None,
            periodic: PeriodicAxes::default(),
            solid: None,
            sweep_end: None,
            open: None,
            interface_normals: [None; 3],
        })
    }

    /// Filled sealed box with one positive density per MAC face. Interior
    /// values are the mass of two adjacent half cells divided by cell volume.
    /// Boundary values are checked but do not introduce wall momentum degrees.
    /// The borrowed coefficients must belong to the same candidate as the RHS.
    pub fn with_face_densities(
        grid: &'a GridGeometry,
        densities: [&'a [f64]; 3],
    ) -> Result<Self, OperatorError> {
        let h = grid.spacing();
        let face_area = [h[1] * h[2], h[0] * h[2], h[0] * h[1]];
        for axis in Axis::ALL {
            let d = axis.index();
            if densities[d].len() != grid.face_len(axis) {
                return Err(OperatorError::LengthMismatch);
            }
            for &rho in densities[d] {
                if !rho.is_finite() || rho <= 0.0 {
                    return Err(OperatorError::InvalidDensity);
                }
                let acceleration = 1.0 / (rho * h[d]);
                if !acceleration.is_normal()
                    || !(face_area[d] * acceleration).is_normal()
                    || face_area[d] <= 0.0
                {
                    return Err(OperatorError::InvalidCoefficient);
                }
            }
        }
        Ok(Self {
            grid,
            face_area,
            weight: [0.0; 3],
            box_diagonals: [0.0; 64],
            acceleration_factor: [0.0; 3],
            surface: None,
            flat_columns: None,
            face_densities: Some(densities),
            prepared_box: None,
            periodic: PeriodicAxes::default(),
            solid: None,
            sweep_end: None,
            open: None,
            interface_normals: [None; 3],
        })
    }

    pub(crate) fn with_periodic_face_densities(
        grid: &'a GridGeometry,
        densities: [&'a [f64]; 3],
        periodic: PeriodicAxes,
    ) -> Result<Self, OperatorError> {
        Self::with_face_densities(grid, densities)?.with_periodic_axes(periodic)
    }

    pub(crate) fn with_periodic_axes(
        mut self,
        periodic: PeriodicAxes,
    ) -> Result<Self, OperatorError> {
        if periodic
            .0
            .into_iter()
            .zip(self.grid.counts())
            .any(|(wrap, n)| wrap && n < 2)
        {
            return Err(OperatorError::InvalidPressureDomain);
        }
        self.periodic = periodic;
        Ok(self)
    }

    pub(crate) fn with_solid(mut self, solid: Option<SolidView<'a>>) -> Self {
        self.solid = solid;
        self
    }

    // A prescribed-flux nest retains a pressure gauge. Its normal speeds
    // are spatially varying, fixed throughout correction, and checked
    // again when differentiating the updated faces.
    pub(crate) fn with_interface_normals(mut self, expected: [Option<&'a [f64]>; 3]) -> Self {
        self.interface_normals = expected;
        self
    }

    pub(crate) fn with_open_faces(mut self, open: Option<OpenPressureBoundary<'a>>) -> Self {
        self.open = open;
        self
    }

    /// Materialize the fixed coefficients of one variable-density solve in
    /// caller-owned scratch. Velocity correction uses the original face
    /// densities to divide the signed pressure difference by density times spacing.
    pub(crate) fn prepare_box<'scratch>(
        &self,
        mut weights: [&'scratch mut [f64]; 3],
        diagonal: &'scratch mut [f64],
    ) -> Result<PressureOperator<'scratch>, OperatorError>
    where
        'a: 'scratch,
    {
        let densities = self
            .face_densities
            .ok_or(OperatorError::InvalidPressureDomain)?;
        if diagonal.len() != self.grid.cell_len()
            || (0..3).any(|d| weights[d].len() != densities[d].len())
        {
            return Err(OperatorError::LengthMismatch);
        }
        for (d, values) in weights.iter_mut().enumerate() {
            let spacing = self.grid.spacing()[d];
            if let Some(SolidView::Cut(cut)) = self.solid {
                let areas = cut.open_areas(Axis::ALL[d]);
                for ((weight, &density), &area) in values.iter_mut().zip(densities[d]).zip(areas) {
                    *weight = area / (density * spacing);
                    if area > 0.0 && !weight.is_normal() {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                }
                continue;
            }
            for (weight, &density) in values.iter_mut().zip(densities[d]) {
                *weight = self.face_area[d] / (density * spacing);
            }
            if let Some(solid) = self.solid {
                let axis = Axis::ALL[d];
                solid.for_each_blocked_face(axis, |p| {
                    values[self.grid.face_unchecked(axis, p)] = 0.0;
                });
            }
        }
        Ok(self.with_box_weights(weights.map(|w| &*w), diagonal))
    }

    /// Interval transport supplies one common conductance per face, including
    /// links that open or close during the step. Both endpoint meshes retain
    /// their physical meaning. Neither is the transport graph by itself.
    pub(crate) fn prepare_swept_box(
        mut self,
        next: &'a crate::CutCellGeometry,
        weights: [&'a [f64]; 3],
        diagonal: &'a mut [f64],
    ) -> Result<Self, OperatorError> {
        if !matches!(self.solid, Some(SolidView::Cut(_)))
            || next.geometry() != self.grid
            || self.surface.is_some()
            || self.flat_columns.is_some()
        {
            return Err(OperatorError::InvalidPressureDomain);
        }
        if diagonal.len() != self.grid.cell_len()
            || Axis::ALL
                .iter()
                .any(|&axis| weights[axis.index()].len() != self.grid.face_len(axis))
        {
            return Err(OperatorError::LengthMismatch);
        }
        self.sweep_end = Some(next.fluid_volumes());
        Ok(self.with_box_weights(weights, diagonal))
    }

    fn with_box_weights<'s>(
        &self,
        weights: [&'s [f64]; 3],
        diagonal: &'s mut [f64],
    ) -> PressureOperator<'s>
    where
        'a: 's,
    {
        let counts = self.grid.counts();
        let done: Result<(), std::convert::Infallible> = crate::parallel::try_for_each_chunk_mut(
            diagonal,
            crate::observation::CalculationStage::FieldUpdate,
            2048,
            |start, chunk| {
                crate::parallel::for_each_row_mut(chunk, start, counts, |_, [x, y, z], row| {
                    for (i, value) in row.iter_mut().enumerate() {
                        *value = self.sum_diagonal([x + i, y, z], |axis, q| {
                            weights[axis.index()][self.grid.face_unchecked(axis, q)]
                        });
                    }
                    Ok(())
                })
            },
        );
        match done {
            Ok(()) => (),
            Err(never) => match never {},
        }
        self.for_each_dry(|i| diagonal[i] = 1.0);
        PressureOperator {
            prepared_box: Some(PreparedBox {
                face_weights: weights,
                diagonal,
                elimination: None,
            }),
            ..*self
        }
    }

    pub(crate) fn with_elimination(
        mut self,
        elimination: &'a dyn PressureElimination,
    ) -> Result<Self, OperatorError> {
        let prepared = self
            .prepared_box
            .as_mut()
            .ok_or(OperatorError::InvalidPressureDomain)?;
        prepared.elimination = Some(elimination);
        Ok(self)
    }

    fn for_each_dry(&self, mut visit: impl FnMut(usize)) {
        let dry = |i: &usize| self.sweep_end.is_none_or(|end| end[*i] == 0.);
        match self.solid {
            Some(SolidView::Cut(cut)) => {
                let cells = cut.dry_indices().iter().map(|&i| i as usize);
                cells.filter(dry).for_each(visit);
            }
            Some(solid) => solid.for_each_cell(|p| {
                let i = self.grid.cell_unchecked(p);
                if dry(&i) {
                    visit(i);
                }
            }),
            None => (),
        }
    }

    /// Set the entries of all dry cells. Every application of the operator
    /// needs this, and a casing can leave most of the grid dry.
    fn set_dry(&self, values: &mut [f64], value: impl Fn(usize) -> f64 + Sync) {
        let Some(SolidView::Cut(cut)) = self.solid else {
            return self.for_each_dry(|i| values[i] = value(i));
        };
        let cells = cut.dry_indices();
        let result: Result<(), std::convert::Infallible> = crate::parallel::try_for_each_chunk_mut(
            values,
            crate::observation::CalculationStage::FieldUpdate,
            2048,
            |start, values| {
                let first = cells.partition_point(|&i| (i as usize) < start);
                for &i in &cells[first..] {
                    let i = i as usize;
                    let Some(entry) = values.get_mut(i - start) else {
                        break;
                    };
                    if self.sweep_end.is_none_or(|end| end[i] == 0.) {
                        *entry = value(i);
                    }
                }
                Ok(())
            },
        );
        match result {
            Ok(()) => (),
            Err(never) => match never {},
        }
    }

    /// A moving tank adds long sums in blocks, on any thread. The established
    /// methods keep their serial sums to the bit.
    pub(crate) fn sums_in_blocks(&self) -> bool {
        self.sweep_end.is_some()
    }

    pub(crate) fn prepared_diagonal(&self) -> Result<&[f64], OperatorError> {
        self.prepared_box
            .as_ref()
            .map(|b| b.diagonal)
            .ok_or(OperatorError::InvalidPressureDomain)
    }

    /// Conductance of every face of a prepared operator, and the periodic axes.
    /// Those on the ends of other axes have no meaning.
    pub(crate) fn box_weights(&self) -> Result<([&[f64]; 3], [bool; 3]), OperatorError> {
        self.prepared_box
            .as_ref()
            .map(|b| (b.face_weights, self.periodic.0))
            .ok_or(OperatorError::InvalidPressureDomain)
    }

    /// Weights entering each cell from the negative direction along an axis.
    /// Blocked and exterior faces carry zero. Each periodic seam occurs once.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    fn lower_weights(&self, axis: Axis, out: &mut [f64]) -> Result<(), OperatorError> {
        let d = axis.index();
        let prepared = self.prepared_box.as_ref();
        let weights = prepared
            .ok_or(OperatorError::InvalidPressureDomain)?
            .face_weights[d];
        crate::parallel::try_for_each_chunk_mut(
            out,
            crate::observation::CalculationStage::FieldUpdate,
            2048,
            |start, out| {
                crate::parallel::for_each_row_mut(out, start, self.grid.counts(), |_, p, out| {
                    let face = self.grid.face_unchecked(axis, p);
                    out.copy_from_slice(&weights[face..face + out.len()]);
                    if p[d] == 0 && !self.periodic.0[d] {
                        let edge = if d == 0 { 1 } else { out.len() };
                        out[..edge].fill(0.);
                    }
                    Ok(())
                })
            },
        )
    }

    pub(crate) fn clear_solid_pressure(&self, values: &mut [f64]) {
        self.set_dry(values, |_| 0.);
    }

    /// Pack one weight per undirected edge. The kernel wraps all indices,
    /// so sealed seams and blocked faces must have exactly zero weight.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn cuda_stencil<'s>(
        &'s self,
        lower: [&'s mut [f64]; 3],
        dirichlet: &'s mut [f64],
    ) -> Result<rheon_cuda::Stencil<'s>, OperatorError> {
        if self.low_rank()?.is_some() {
            return Err(OperatorError::InvalidPressureDomain);
        }
        self.pack_cuda_stencil(lower, dirichlet, self.has_gauge())
    }

    /// The part of the operator that the packed stencil leaves out.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn low_rank(&self) -> Result<Option<LowRank>, OperatorError> {
        let Some(update) = self.prepared_box.as_ref().and_then(|p| p.elimination) else {
            return Ok(None);
        };
        let mut out = LowRank::default();
        update.columns(&mut out)?;
        Ok(Some(out))
    }

    /// The multigrid cycle operates on the compatible full Laplacian. The device
    /// eliminates the selected reference only in the Krylov recurrence. It
    /// also needs [Self::low_rank].
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn cuda_multigrid_stencil<'s>(
        &'s self,
        lower: [&'s mut [f64]; 3],
        dirichlet: &'s mut [f64],
    ) -> Result<rheon_cuda::Stencil<'s>, OperatorError> {
        self.pack_cuda_stencil(lower, dirichlet, false)
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    fn pack_cuda_stencil<'s>(
        &'s self,
        mut lower: [&'s mut [f64]; 3],
        dirichlet: &'s mut [f64],
        eliminate_origin: bool,
    ) -> Result<rheon_cuda::Stencil<'s>, OperatorError> {
        let diagonal = self.prepared_diagonal()?;
        let counts = self.grid.counts();
        if counts.contains(&1) {
            return Err(OperatorError::InvalidPressureDomain);
        }
        if dirichlet.len() != diagonal.len() || lower.iter().any(|w| w.len() != diagonal.len()) {
            return Err(OperatorError::LengthMismatch);
        }
        for (axis, lower) in Axis::ALL.into_iter().zip(&mut lower) {
            self.lower_weights(axis, lower)?;
        }
        crate::parallel::for_each_mut(dirichlet, 0, |_, value| *value = 0.);
        self.set_dry(dirichlet, |_| 1.);
        if eliminate_origin {
            // Eliminate the six edges incident to cell zero. Its residual
            // stays zero, so retaining the prepared diagonal is harmless.
            dirichlet[0] = diagonal[0];
            for (d, edges) in lower.iter_mut().enumerate() {
                let mut p = [0; 3];
                p[d] = 1;
                let next = self.grid.cell_unchecked(p);
                dirichlet[next] += std::mem::take(&mut edges[next]);
                p[d] = counts[d] - 1;
                let previous = self.grid.cell_unchecked(p);
                dirichlet[previous] += std::mem::take(&mut edges[0]);
            }
        } else if let Some(open) = self.open {
            for axis in Axis::ALL {
                let d = axis.index();
                for side in 0..2 {
                    if self.periodic.0[d] || open.pressure[d][side].is_none() {
                        continue;
                    }
                    for mut p in crate::periodic::lower_plane(self.grid, d) {
                        p[d] = side * (counts[d] - 1);
                        let cell = self.grid.cell_unchecked(p);
                        p[d] += side;
                        dirichlet[cell] += 2.0 * self.face_weight(axis, p);
                    }
                }
            }
        }
        Ok(rheon_cuda::Stencil {
            diagonal,
            dirichlet,
            lower: lower.map(|w| &*w),
        })
    }

    /// Atmospheric zero at a resolved wet/air face, half a cell from the
    /// wet pressure center. Outer box faces remain impermeable. No gauge is
    /// imposed: every wet component of this slab touches the pressure surface.
    pub fn with_free_surface(
        grid: &'a GridGeometry,
        density: f64,
        surface: &'a crate::SlabFreeSurface,
    ) -> Result<Self, OperatorError> {
        if surface.grid() != grid {
            return Err(OperatorError::InvalidPressureDomain);
        }
        let mut operator = Self::new(grid, density)?;
        if operator
            .weight
            .iter()
            .chain(&operator.acceleration_factor)
            .any(|v| !(2.0 * v).is_finite())
        {
            return Err(OperatorError::InvalidCoefficient);
        }
        operator.surface = Some(crate::column_surface::PressureSurface::Slab(surface));
        Ok(operator)
    }
    /// Ghost-fluid pressure distances from the reconstructed column height
    /// field. No minimum-distance clamp; unsupported scales are rejected.
    pub fn with_columns(
        grid: &'a GridGeometry,
        density: f64,
        surface: crate::ColumnSurfaceView<'a>,
    ) -> Result<Self, OperatorError> {
        if surface.grid() != grid {
            return Err(OperatorError::InvalidPressureDomain);
        }
        let mut operator = Self::new(grid, density)?;
        operator.surface = Some(crate::column_surface::PressureSurface::Columns(surface));
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = grid.face_counts(axis);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if p[d] == 0 || p[d] >= grid.counts()[d] {
                            continue;
                        }
                        let scale = surface.face_scale(axis, p);
                        for base in [operator.weight[d], operator.acceleration_factor[d]] {
                            let value = base * scale;
                            if !value.is_finite()
                                || value.is_subnormal()
                                || (value == 0.0 && scale != 0.0)
                            {
                                return Err(OperatorError::InvalidCoefficient);
                            }
                        }
                    }
                }
            }
        }
        Ok(operator)
    }
    /// Matched liquid dual-face mass and integrated flux geometry for a fixed
    /// flat column domain. Distinct from the frozen full-inertia column mode.
    pub fn with_flat_column_masses(
        grid: &'a GridGeometry,
        density: f64,
        surface: crate::ColumnSurfaceView<'a>,
    ) -> Result<Self, OperatorError> {
        if surface.grid() != grid {
            return Err(OperatorError::InvalidPressureDomain);
        }
        let geometry = crate::FlatColumnMacGeometry::new(surface, density)
            .map_err(|_| OperatorError::InvalidPressureDomain)?;
        let mut operator = Self::new(grid, density)?;
        operator.surface = Some(crate::column_surface::PressureSurface::Columns(surface));
        operator.flat_columns = Some(geometry);
        Ok(operator)
    }
    pub(crate) fn row_volume(&self, cell: usize) -> f64 {
        if let Some(SolidView::Cut(cut)) = self.solid {
            let volume = cut.fluid_volumes()[cell];
            return self.sweep_end.map_or(volume, |end| volume.max(end[cell]));
        }
        self.flat_columns
            .map_or(self.grid.cell_volume(), |g| g.cell_volume(cell).unwrap())
    }
    pub(crate) fn scaled_residual_divergence(&self, residual: &[f64], dt: f64) -> f64 {
        let local = self
            .prepared_box
            .as_ref()
            .and_then(|b| b.elimination)
            .map_or(0., |elimination| elimination.scaled_residual(residual, dt));
        if self.flat_columns.is_none() && !matches!(self.solid, Some(SolidView::Cut(_))) {
            let size = |cell: usize| residual[cell].abs();
            crate::parallel::maximum(0., residual.len(), size) * dt / self.grid.cell_volume()
        } else {
            crate::parallel::maximum(local, residual.len(), |cell| {
                if self.is_wet(cell) {
                    residual[cell].abs() * dt / self.row_volume(cell)
                } else {
                    0.
                }
            })
        }
    }
    pub(crate) fn neighbor_weight(&self, axis: Axis, p: [usize; 3]) -> f64 {
        if self.sweep_end.is_some()
            && let Some(prepared) = &self.prepared_box
        {
            return prepared.face_weights[axis.index()][self.grid.face_unchecked(axis, p)];
        }
        if self.solid.is_some_and(|solid| solid.blocks_face(axis, p)) {
            return 0.0;
        }
        if let Some(densities) = self.face_densities {
            let d = axis.index();
            let index = self.grid.face_unchecked(axis, p);
            let area = match self.solid {
                Some(SolidView::Cut(cut)) => cut.open_areas(axis)[index],
                _ => self.face_area[d],
            };
            return area / (densities[d][index] * self.grid.spacing()[d]);
        }
        self.flat_columns
            .map_or(self.weight[axis.index()], |g| g.weight(axis, p))
    }
    // Only the sealed full box has constant weights and all cells wet. Keep
    // coefficient authority here while allowing SGS to skip surface queries.
    #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
    pub(crate) fn fixed_box_weights(&self) -> Option<[f64; 3]> {
        self.uniform_box_weights()
    }
    fn uniform_box_weights(&self) -> Option<[f64; 3]> {
        // The fast diagonal masks count only neighbours inside the box.
        (self.surface.is_none()
            && self.face_densities.is_none()
            && self.sweep_end.is_none()
            && !self.periodic.0.contains(&true))
        .then_some(self.weight)
    }
    fn face_weight(&self, axis: Axis, p: [usize; 3]) -> f64 {
        // Only a free surface needs the wet/dry classification on both sides.
        let Some(surface) = self.surface else {
            return self.neighbor_weight(axis, p);
        };
        if let Some(geometry) = self.flat_columns {
            return geometry.weight(axis, p);
        }

        let d = axis.index();
        let mut low = p;
        low[d] = self.periodic.previous(d, p[d], self.grid.counts()[d]);
        let a = self.is_wet(self.grid.cell_unchecked(low));
        let b = self.is_wet(self.grid.cell_unchecked(p));
        if a && b {
            self.weight[d]
        } else if a || b {
            self.weight[d] * surface.scale(axis, p)
        } else {
            0.0
        }
    }
    pub(crate) fn has_gauge(&self) -> bool {
        self.surface.is_none() && self.open.is_none()
    }
    pub(crate) fn is_wet(&self, cell: usize) -> bool {
        if self.sweep_end.is_some_and(|end| end[cell] > 0.) {
            return true;
        }
        self.surface.is_none_or(|s| s.is_wet(cell))
            && self
                .solid
                .is_none_or(|solid| !solid.contains_index(self.grid, cell))
    }
    pub(crate) fn clear_inactive(&self, candidate: [&mut [f32]; 3]) {
        if let Some(surface) = self.surface {
            for (d, field) in candidate.into_iter().enumerate() {
                let axis = Axis::ALL[d];
                let [nx, ny, nz] = self.grid.face_counts(axis);
                for k in 0..nz {
                    for j in 0..ny {
                        for i in 0..nx {
                            let p = [i, j, k];
                            if !surface.face_active(axis, p) {
                                field[self.grid.face_unchecked(axis, p)] = 0.0;
                            }
                        }
                    }
                }
            }
        }
    }
    pub(crate) fn extend_column_band(&self, candidate: [&mut [f32]; 3]) {
        let Some(crate::column_surface::PressureSurface::Columns(surface)) = self.surface else {
            return;
        };
        let up = surface.axis().index();
        for (d, field) in candidate.into_iter().enumerate() {
            let axis = Axis::ALL[d];
            let dims = self.grid.face_counts(axis);
            // Read only an active lower face: a copied air value cannot become
            // the donor for another layer. Outer impermeable faces stay zero.
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if p[d] == 0
                            || p[d] == self.grid.counts()[d]
                            || p[up] == 0
                            || surface.face_active(axis, p)
                        {
                            continue;
                        }
                        let mut below = p;
                        below[up] -= 1;
                        if surface.face_active(axis, below) {
                            field[self.grid.face_unchecked(axis, p)] =
                                field[self.grid.face_unchecked(axis, below)];
                        }
                    }
                }
            }
        }
    }
    fn correction(&self, axis: Axis, p: [usize; 3], pressure: &[f64]) -> Option<f64> {
        let d = axis.index();
        let mut low = p;
        low[d] = self.periodic.previous(d, low[d], self.grid.counts()[d]);
        let left = self.grid.cell_unchecked(low);
        let right = self.grid.cell_unchecked(p);
        if let Some(densities) = self.face_densities {
            return Some(
                (pressure[right] - pressure[left])
                    / (densities[d][self.grid.face_unchecked(axis, p)] * self.grid.spacing()[d]),
            );
        }
        if let Some(geometry) = self.flat_columns {
            let acceleration = geometry.acceleration(axis, p);
            if acceleration == 0.0 {
                return None;
            }
            let a = if self.is_wet(left) {
                pressure[left]
            } else {
                0.0
            };
            let b = if self.is_wet(right) {
                pressure[right]
            } else {
                0.0
            };
            return Some(acceleration * (b - a));
        }
        match (self.is_wet(left), self.is_wet(right)) {
            (true, true) => Some(self.acceleration_factor[d] * (pressure[right] - pressure[left])),
            (true, false) => Some(
                self.surface.map_or(1.0, |s| s.scale(axis, p))
                    * self.acceleration_factor[d]
                    * (-pressure[left]),
            ),
            (false, true) => Some(
                self.surface.map_or(1.0, |s| s.scale(axis, p))
                    * self.acceleration_factor[d]
                    * pressure[right],
            ),
            (false, false) => None,
        }
    }

    pub fn geometry(&self) -> &GridGeometry {
        self.grid
    }

    /// Apply K = B diag(area/(density*distance)) B^T without imposing a gauge.
    pub fn apply_full(&self, pressure: &[f64], out: &mut [f64]) -> Result<(), OperatorError> {
        self.validate_cells(pressure)?;
        if out.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        if let Some(prepared) = &self.prepared_box {
            self.apply_prepared_box(pressure, out, prepared.face_weights)?;
            if let Some(update) = prepared.elimination {
                update.subtract(pressure, out)?;
            }
            self.set_dry(out, |cell| pressure[cell]);
            self.add_periodic_edges(pressure, out)?;
            return self.add_open_diagonal(pressure, out);
        }
        let [nx, ny, _] = self.grid.counts();
        let counts = self.grid.counts();
        let strides = [1, nx, nx * ny];
        let box_weights = self.uniform_box_weights();
        crate::parallel::try_for_each_chunk_mut(
            out,
            crate::observation::CalculationStage::PressureOperator,
            2048,
            |start, out| {
                let probe = crate::observation::WorkProbe::new(
                    crate::observation::CalculationStage::PressureOperator,
                );
                crate::parallel::for_each_row_mut(out, start, counts, |row_start, origin, out| {
                    for (local, output) in out.iter_mut().enumerate() {
                        let row = row_start + local;
                        let coordinate = [origin[0] + local, origin[1], origin[2]];
                        probe.visit(coordinate);
                        if let Some(weights) = box_weights {
                            let mut value = 0.0;
                            for d in 0..3 {
                                if coordinate[d] > 0 {
                                    value +=
                                        weights[d] * (pressure[row] - pressure[row - strides[d]]);
                                }
                                if coordinate[d] + 1 < counts[d] {
                                    value +=
                                        weights[d] * (pressure[row] - pressure[row + strides[d]]);
                                }
                            }
                            if !value.is_finite() {
                                return Err(OperatorError::ArithmeticFailure);
                            }
                            *output = value;
                            continue;
                        }
                        if !self.is_wet(row) {
                            *output = pressure[row];
                            continue;
                        }
                        let mut value = 0.0;
                        for d in 0..3 {
                            if coordinate[d] > 0 {
                                let mut neighbor = coordinate;
                                neighbor[d] -= 1;
                                let other = self.grid.cell_unchecked(neighbor);
                                value += if self.is_wet(other) {
                                    self.neighbor_weight(Axis::ALL[d], coordinate)
                                        * (pressure[row] - pressure[other])
                                } else {
                                    self.face_weight(Axis::ALL[d], coordinate) * pressure[row]
                                };
                            }
                            if coordinate[d] + 1 < self.grid.counts()[d] {
                                let mut neighbor = coordinate;
                                neighbor[d] += 1;
                                let other = self.grid.cell_unchecked(neighbor);
                                value += if self.is_wet(other) {
                                    self.neighbor_weight(Axis::ALL[d], neighbor)
                                        * (pressure[row] - pressure[other])
                                } else {
                                    self.face_weight(Axis::ALL[d], neighbor) * pressure[row]
                                };
                            }
                        }
                        if !value.is_finite() {
                            return Err(OperatorError::ArithmeticFailure);
                        }
                        *output = value;
                    }
                    Ok(())
                })
            },
        )?;
        self.add_periodic_edges(pressure, out)?;
        self.add_open_diagonal(pressure, out)
    }

    pub(crate) fn pressure_faces(
        &self,
        mut call: impl FnMut(usize, f64, f64) -> Result<(), OperatorError>,
    ) -> Result<(), OperatorError> {
        let Some(open) = self.open else {
            return Ok(());
        };
        for axis in Axis::ALL {
            let d = axis.index();
            for (side, value) in open.pressure[d].into_iter().enumerate() {
                let Some(prescribed) = value else {
                    continue;
                };
                for mut cell in lower_plane(self.grid, d) {
                    cell[d] = side * (self.grid.counts()[d] - 1);
                    let mut face = cell;
                    face[d] += side;
                    let weight = self.prepared_box.as_ref().map_or_else(
                        || self.neighbor_weight(axis, face),
                        |prepared| prepared.face_weights[d][self.grid.face_unchecked(axis, face)],
                    );
                    let coefficient = 2.0 * weight;
                    if !coefficient.is_finite() {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                    call(self.grid.cell_unchecked(cell), coefficient, prescribed)?;
                }
            }
        }
        Ok(())
    }

    fn add_open_diagonal(&self, p: &[f64], out: &mut [f64]) -> Result<(), OperatorError> {
        if let (Some(open), Some(prepared)) = (self.open, &self.prepared_box) {
            return self.add_open_rows(open, prepared.face_weights, p, out);
        }
        self.pressure_faces(|row, coefficient, _| {
            out[row] += coefficient * p[row];
            if !out[row].is_finite() {
                return Err(OperatorError::ArithmeticFailure);
            }
            Ok(())
        })
    }

    /// [Self::add_open_diagonal] for prepared weights, along whole rows of the
    /// openings. This runs in every iteration.
    fn add_open_rows(
        &self,
        open: OpenPressureBoundary<'_>,
        weights: [&[f64]; 3],
        p: &[f64],
        out: &mut [f64],
    ) -> Result<(), OperatorError> {
        let n = self.grid.counts();
        let mut finite = true;
        for axis in Axis::ALL {
            let d = axis.index();
            // Rows run along x, or along y on the ends of x.
            let along = usize::from(d == 0);
            let across = 3 - d - along;
            let faces = self.grid.face_counts(axis);
            let step = [[1, 1], [n[0], faces[0]]][along];
            for side in [0, 1] {
                if open.pressure[d][side].is_none() {
                    continue;
                }
                for row in 0..n[across] {
                    let mut face = [0; 3];
                    face[across] = row;
                    let mut cell = face;
                    cell[d] = side * (n[d] - 1);
                    face[d] = side * n[d];
                    let cell = self.grid.cell_unchecked(cell);
                    let face = self.grid.face_unchecked(axis, face);
                    let mut add = |cell: usize, face: usize| {
                        let coefficient = 2.0 * weights[d][face];
                        let value = out[cell] + coefficient * p[cell];
                        finite &= coefficient.is_finite() && value.is_finite();
                        out[cell] = value;
                    };
                    for i in 0..n[along] {
                        add(cell + i * step[0], face + i * step[1]);
                    }
                }
            }
        }
        if finite {
            Ok(())
        } else {
            Err(OperatorError::ArithmeticFailure)
        }
    }

    fn add_periodic_edges(&self, pressure: &[f64], out: &mut [f64]) -> Result<(), OperatorError> {
        for axis in Axis::ALL {
            let d = axis.index();
            if !self.periodic.0[d] {
                continue;
            }
            for first in lower_plane(self.grid, d) {
                let mut last = first;
                last[d] = self.grid.counts()[d] - 1;
                let left = self.grid.cell_unchecked(last);
                let right = self.grid.cell_unchecked(first);
                // One seam edge contributes equal and opposite fluxes.
                let weight = self.prepared_box.as_ref().map_or_else(
                    || self.face_weight(axis, first),
                    |prepared| prepared.face_weights[d][self.grid.face_unchecked(axis, first)],
                );
                let flux = weight * (pressure[right] - pressure[left]);
                out[right] += flux;
                out[left] -= flux;
                if !out[right].is_finite() || !out[left].is_finite() {
                    return Err(OperatorError::ArithmeticFailure);
                }
            }
        }
        Ok(())
    }

    fn apply_prepared_box(
        &self,
        pressure: &[f64],
        out: &mut [f64],
        weights: [&[f64]; 3],
    ) -> Result<(), OperatorError> {
        let counts = self.grid.counts();
        let [nx, ny, _] = counts;
        // Each MAC field is extended only along its own normal axis.
        let normal_strides = [1, nx, nx * ny];
        crate::parallel::try_for_each_chunk_mut(
            out,
            crate::observation::CalculationStage::PressureOperator,
            2048,
            |start, out| {
                let probe = crate::observation::WorkProbe::new(
                    crate::observation::CalculationStage::PressureOperator,
                );
                crate::parallel::for_each_row_mut(out, start, counts, |row_start, origin, out| {
                    let first_face = Axis::ALL.map(|axis| self.grid.face_unchecked(axis, origin));
                    let inside = (1..3).all(|d| origin[d] > 0 && origin[d] + 1 < counts[d]);
                    let entry = |local: usize, output: &mut f64| {
                        let p = [origin[0] + local, origin[1], origin[2]];
                        let row = row_start + local;
                        let center = pressure[row];
                        probe.visit(p);
                        let mut value = 0.0;
                        for d in 0..3 {
                            let face = first_face[d] + local;
                            if p[d] > 0 {
                                value +=
                                    weights[d][face] * (center - pressure[row - normal_strides[d]]);
                            }
                            if p[d] + 1 < counts[d] {
                                value += weights[d][face + normal_strides[d]]
                                    * (center - pressure[row + normal_strides[d]]);
                            }
                        }
                        if !value.is_finite() {
                            return Err(OperatorError::ArithmeticFailure);
                        }
                        *output = value;
                        Ok(())
                    };
                    if !inside {
                        return (0..).zip(out).try_for_each(|(i, output)| entry(i, output));
                    }
                    // Only the ends of such a row lack a neighbour. Add the six
                    // terms in the same order, without a branch per cell.
                    let len = out.len();
                    let low = usize::from(origin[0] == 0);
                    let high = (len - usize::from(origin[0] + len == nx)).max(low);
                    for i in (0..low).chain(high..len) {
                        entry(i, &mut out[i])?;
                    }
                    let middle = &mut out[low..high];
                    let n = middle.len();
                    (0..n).for_each(|i| probe.visit([origin[0] + low + i, origin[1], origin[2]]));
                    let row = row_start + low;
                    let at = |i: usize| &pressure[i..i + n];
                    let p = at(row);
                    let below = normal_strides.map(|stride| at(row - stride));
                    let above = normal_strides.map(|stride| at(row + stride));
                    let face = |d: usize, i: usize| &weights[d][i + low..i + low + n];
                    let lower: [_; 3] = std::array::from_fn(|d| face(d, first_face[d]));
                    let upper: [_; 3] =
                        std::array::from_fn(|d| face(d, first_face[d] + normal_strides[d]));
                    for i in 0..n {
                        let mut value = 0.0;
                        for d in 0..3 {
                            value += lower[d][i] * (p[i] - below[d][i]);
                            value += upper[d][i] * (p[i] - above[d][i]);
                        }
                        middle[i] = value;
                    }
                    if !middle.iter().all(|v| v.is_finite()) {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                    Ok(())
                })
            },
        )
    }

    /// Build the full (ungauged) RHS from signed integrated face flux.
    /// Walls must already satisfy the fixed-box contract.
    pub fn build_rhs(
        &self,
        velocity: [&[f32]; 3],
        dt: f64,
        out: &mut [f64],
    ) -> Result<(), OperatorError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(OperatorError::InvalidTimeStep);
        }
        self.validate_velocity(velocity)?;
        if out.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        let [nx, ny, nz] = self.grid.counts();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    let cell = self.grid.cell_unchecked(p);
                    if !self.is_wet(cell) {
                        out[cell] = 0.0;
                        continue;
                    }
                    let mut flux = 0.0;
                    for axis in Axis::ALL {
                        let d = axis.index();
                        let mut upper = p;
                        upper[d] += 1;
                        let lo = self.grid.face_unchecked(axis, p);
                        let hi = self.grid.face_unchecked(axis, upper);
                        if let Some(geometry) = self.flat_columns {
                            flux += geometry.flux_area(axis, p).unwrap()
                                * f64::from(velocity[d][lo])
                                - geometry.flux_area(axis, upper).unwrap()
                                    * f64::from(velocity[d][hi]);
                        } else {
                            flux += self.face_area[d]
                                * (f64::from(velocity[d][lo]) - f64::from(velocity[d][hi]));
                        }
                    }
                    let value = flux / dt;
                    if !value.is_finite() {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                    out[self.grid.cell_unchecked(p)] = value;
                }
            }
        }
        Ok(())
    }

    /// Direct physical divergence; independently scaled from the integrated
    /// RHS. This checks every cell, including a pressure gauge cell.
    pub fn divergence(&self, velocity: [&[f32]; 3], out: &mut [f64]) -> Result<(), OperatorError> {
        self.validate_velocity(velocity)?;
        if out.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        if let Some(geometry) = self.flat_columns {
            for (cell, value) in out.iter_mut().enumerate() {
                if !self.is_wet(cell) {
                    *value = 0.0;
                    continue;
                }
                let [nx, ny, _] = self.grid.counts();
                let p = [cell % nx, (cell / nx) % ny, cell / (nx * ny)];
                let mut flux = 0.0;
                for axis in Axis::ALL {
                    let d = axis.index();
                    let mut hi = p;
                    hi[d] += 1;
                    flux += geometry.flux_area(axis, hi).unwrap()
                        * f64::from(velocity[d][self.grid.face_unchecked(axis, hi)])
                        - geometry.flux_area(axis, p).unwrap()
                            * f64::from(velocity[d][self.grid.face_unchecked(axis, p)]);
                }
                *value = flux / self.row_volume(cell);
                if !value.is_finite() {
                    return Err(OperatorError::ArithmeticFailure);
                }
            }
            return Ok(());
        }
        let [nx, ny, nz] = self.grid.counts();
        let h = self.grid.spacing();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let x = velocity[0];
                    let y = velocity[1];
                    let z = velocity[2];
                    let value = (f64::from(x[self.grid.face_unchecked(Axis::X, [i + 1, j, k])])
                        - f64::from(x[self.grid.face_unchecked(Axis::X, [i, j, k])]))
                        / h[0]
                        + (f64::from(y[self.grid.face_unchecked(Axis::Y, [i, j + 1, k])])
                            - f64::from(y[self.grid.face_unchecked(Axis::Y, [i, j, k])]))
                            / h[1]
                        + (f64::from(z[self.grid.face_unchecked(Axis::Z, [i, j, k + 1])])
                            - f64::from(z[self.grid.face_unchecked(Axis::Z, [i, j, k])]))
                            / h[2];
                    if !value.is_finite() {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                    out[self.grid.cell_unchecked([i, j, k])] = value;
                }
            }
        }
        Ok(())
    }

    /// Subtract the physical pressure gradient into separate f32 face buffers.
    /// Boundary faces remain zero. The rounding error is measured separately
    /// by the all-cell divergence acceptance gate.
    pub fn correct_velocity(
        &self,
        old: [&[f32]; 3],
        pressure: &[f64],
        dt: f64,
        output: [&mut [f32]; 3],
    ) -> Result<(), OperatorError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(OperatorError::InvalidTimeStep);
        }
        self.validate_velocity(old)?;
        self.validate_cells(pressure)?;
        for axis in Axis::ALL {
            let d = axis.index();
            if output[d].len() != self.grid.face_len(axis) {
                return Err(OperatorError::LengthMismatch);
            }
        }
        for (d, output_axis) in output.into_iter().enumerate() {
            let axis = Axis::ALL[d];
            let dims = self.grid.face_counts(axis);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        let index = self.grid.face_unchecked(axis, p);
                        if p[d] == 0 || p[d] == self.grid.counts()[d] {
                            output_axis[index] = 0.0;
                            continue;
                        }
                        let mut left = p;
                        left[d] -= 1;
                        let difference = pressure[self.grid.cell_unchecked(p)]
                            - pressure[self.grid.cell_unchecked(left)];
                        let value = if self.surface.is_some() || self.face_densities.is_some() {
                            self.correction(axis, p, pressure)
                                .map_or(0.0, |gradient| f64::from(old[d][index]) - dt * gradient)
                        } else {
                            f64::from(old[d][index]) - dt * self.acceleration_factor[d] * difference
                        };
                        if !value.is_finite() || value.abs() > f64::from(f32::MAX) {
                            return Err(OperatorError::ArithmeticFailure);
                        }
                        output_axis[index] = value as f32;
                    }
                }
            }
        }
        Ok(())
    }

    /// Correct only a disposable candidate in place. Each face depends on its
    /// own old value and immutable pressure, so no third face buffer is needed.
    /// Error can leave candidate partially written; never pass accepted state.
    pub fn correct_candidate_in_place(
        &self,
        pressure: &[f64],
        dt: f64,
        candidate: [&mut [f32]; 3],
    ) -> Result<(), OperatorError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(OperatorError::InvalidTimeStep);
        }
        self.validate_velocity([candidate[0], candidate[1], candidate[2]])?;
        self.validate_cells(pressure)?;
        for (d, values) in candidate.into_iter().enumerate() {
            let axis = Axis::ALL[d];
            let dims = self.grid.face_counts(axis);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if p[d] == 0 || p[d] == self.grid.counts()[d] {
                            continue;
                        }
                        let index = self.grid.face_unchecked(axis, p);
                        let mut left = p;
                        left[d] -= 1;
                        let difference = pressure[self.grid.cell_unchecked(p)]
                            - pressure[self.grid.cell_unchecked(left)];
                        let value = if self.surface.is_some() || self.face_densities.is_some() {
                            self.correction(axis, p, pressure)
                                .map_or(0.0, |gradient| f64::from(values[index]) - dt * gradient)
                        } else {
                            f64::from(values[index]) - dt * self.acceleration_factor[d] * difference
                        };
                        if !value.is_finite() || value.abs() > f64::from(f32::MAX) {
                            return Err(OperatorError::ArithmeticFailure);
                        }
                        values[index] = value as f32;
                    }
                }
            }
        }
        Ok(())
    }

    /// Integrated outward flux. Each interior face contributes the same
    /// rounded value with opposite signs to the two adjacent control volumes.
    fn cut_flux(&self, cut: &crate::CutCellGeometry, velocity: [&[f64]; 3], p: [usize; 3]) -> f64 {
        let mut result = 0.0;
        for axis in Axis::ALL {
            let d = axis.index();
            let mut hi = p;
            hi[d] += 1;
            let q = |f| {
                let i = self.grid.face_unchecked(axis, f);
                cut.open_areas(axis)[i] * velocity[d][i]
            };
            result += q(hi) - q(p);
        }
        result
    }

    /// Full-box binary64 RHS. Surface/column distances belong to the existing
    /// f32 paths and are deliberately not inferred for this new interface.
    pub fn build_rhs_f64(
        &self,
        velocity: [&[f64]; 3],
        dt: f64,
        out: &mut [f64],
    ) -> Result<(), OperatorError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(OperatorError::InvalidTimeStep);
        }
        self.validate_velocity_f64(velocity)?;
        if out.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        let [nx, ny, nz] = self.grid.counts();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    let mut flux = 0.0;
                    if let Some(SolidView::Cut(cut)) = self.solid {
                        flux = -self.cut_flux(cut, velocity, p);
                    } else {
                        for axis in Axis::ALL {
                            let d = axis.index();
                            let mut hi = p;
                            hi[d] += 1;
                            flux += self.face_area[d]
                                * (velocity[d][self.grid.face_unchecked(axis, p)]
                                    - velocity[d][self.grid.face_unchecked(axis, hi)]);
                        }
                    }
                    let value = flux / dt;
                    if !value.is_finite() {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                    out[self.grid.cell_unchecked(p)] = value;
                }
            }
        }
        self.pressure_faces(|row, coefficient, prescribed| {
            out[row] += coefficient * prescribed;
            if !out[row].is_finite() {
                return Err(OperatorError::ArithmeticFailure);
            }
            Ok(())
        })
    }

    /// Directly differentiate stored full-box binary64 faces, including gauge.
    pub fn divergence_f64(
        &self,
        velocity: [&[f64]; 3],
        out: &mut [f64],
    ) -> Result<(), OperatorError> {
        self.validate_velocity_f64(velocity)?;
        if out.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        let [nx, ny, nz] = self.grid.counts();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    let mut value = 0.0;
                    if let Some(SolidView::Cut(cut)) = self.solid {
                        let volume = cut.fluid_volumes()[self.grid.cell_unchecked(p)];
                        if volume > 0.0 {
                            value = self.cut_flux(cut, velocity, p) / volume;
                        }
                    } else {
                        for axis in Axis::ALL {
                            let d = axis.index();
                            let mut hi = p;
                            hi[d] += 1;
                            value += (velocity[d][self.grid.face_unchecked(axis, hi)]
                                - velocity[d][self.grid.face_unchecked(axis, p)])
                                / self.grid.spacing()[d];
                        }
                    }
                    if !value.is_finite() {
                        return Err(OperatorError::ArithmeticFailure);
                    }
                    out[self.grid.cell_unchecked(p)] = value;
                }
            }
        }
        Ok(())
    }

    /// Correct disposable full-box binary64 candidate faces. An error can leave
    /// scratch partly written; accepted state must not alias this candidate.
    pub fn correct_candidate_f64(
        &self,
        pressure: &[f64],
        dt: f64,
        candidate: [&mut [f64]; 3],
    ) -> Result<(), OperatorError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(OperatorError::InvalidTimeStep);
        }
        self.validate_velocity_f64([candidate[0], candidate[1], candidate[2]])?;
        self.validate_cells(pressure)?;
        for (d, field) in candidate.into_iter().enumerate() {
            let axis = Axis::ALL[d];
            let [nx, ny, nz] = self.grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        if let Some(open) = self.open
                            && let Some(side) = exterior_side(p[d], self.grid.counts()[d])
                            && let Some(prescribed) = open.pressure[d][side]
                        {
                            let mut cell = p;
                            cell[d] -= side;
                            let delta = if side == 0 {
                                pressure[self.grid.cell_unchecked(cell)] - prescribed
                            } else {
                                prescribed - pressure[self.grid.cell_unchecked(cell)]
                            };
                            let index = self.grid.face_unchecked(axis, p);
                            let rho = self
                                .face_densities
                                .ok_or(OperatorError::InvalidPressureDomain)?[d][index];
                            let corrected = field[index]
                                - dt * (delta / (rho * (0.5 * self.grid.spacing()[d])));
                            if !corrected.is_finite() {
                                return Err(OperatorError::ArithmeticFailure);
                            }
                            field[index] = corrected;
                            continue;
                        }
                        if !self.periodic.active_face(d, p[d], self.grid.counts()[d])
                            || self.solid.is_some_and(|solid| solid.blocks_face(axis, p))
                        {
                            continue;
                        }
                        let index = self.grid.face_unchecked(axis, p);
                        let gradient = self
                            .correction(axis, p, pressure)
                            .ok_or(OperatorError::InvalidPressureDomain)?;
                        let value = field[index] - dt * gradient;
                        if !value.is_finite() {
                            return Err(OperatorError::ArithmeticFailure);
                        }
                        field[index] = value;
                    }
                }
            }
            self.periodic.copy_seam(self.grid, axis, field);
        }
        Ok(())
    }

    pub(crate) fn validate_velocity_f64(&self, velocity: [&[f64]; 3]) -> Result<(), OperatorError> {
        if self.surface.is_some() || self.flat_columns.is_some() {
            return Err(OperatorError::InvalidPressureDomain);
        }
        for axis in Axis::ALL {
            let d = axis.index();
            if velocity[d].len() != self.grid.face_len(axis) {
                return Err(OperatorError::LengthMismatch);
            }
            if !crate::parallel::all(velocity[d], |v| v.is_finite()) {
                return Err(OperatorError::NonFiniteInput);
            }
            let [nx, ny, nz] = self.grid.face_counts(axis);
            crate::parallel::check_each(ny * nz, nx, |row| {
                for i in 0..nx {
                    {
                        let p = [i, row % ny, row / ny];
                        // A spanning solid blocks both copies of a periodic
                        // seam, even when the two supplied speeds agree.
                        if self.solid.is_some_and(|solid| solid.blocks_face(axis, p)) {
                            let index = self.grid.face_unchecked(axis, p);
                            if velocity[d][index] != 0.0 {
                                return Err(OperatorError::NonZeroWallVelocity { axis, index });
                            }
                        } else if p[d] == 0 || p[d] == self.grid.counts()[d] {
                            let index = self.grid.face_unchecked(axis, p);
                            if self.periodic.0[d] {
                                if p[d] == self.grid.counts()[d] {
                                    let mut lower = p;
                                    lower[d] = 0;
                                    if velocity[d][index]
                                        != velocity[d][self.grid.face_unchecked(axis, lower)]
                                    {
                                        return Err(OperatorError::MismatchedPeriodicVelocity {
                                            axis,
                                            index,
                                        });
                                    }
                                }
                            } else {
                                let side = usize::from(p[d] != 0);
                                let boundary = self.open;
                                if boundary.is_some_and(|open| open.pressure[d][side].is_some()) {
                                    continue;
                                }
                                let expected = if let Some(normals) = self.interface_normals[d] {
                                    *normals.get(index).ok_or(OperatorError::LengthMismatch)?
                                } else if let Some(plane) = boundary.and_then(|open| open.profile)
                                    && plane.axis == axis
                                    && plane.side == side
                                {
                                    let i = plane_index(d, p, self.grid.counts());
                                    *plane.values.get(i).ok_or(OperatorError::LengthMismatch)?
                                } else {
                                    boundary.map_or(0.0, |open| open.normal_velocity[d][side])
                                };
                                if velocity[d][index] != expected {
                                    return Err(if expected == 0.0 {
                                        OperatorError::NonZeroWallVelocity { axis, index }
                                    } else {
                                        OperatorError::InvalidPrescribedFaceVelocity { axis, index }
                                    });
                                }
                            }
                        }
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(crate) fn uniform_row_diagonals(&self, origin: [usize; 3]) -> Option<[f64; 3]> {
        self.uniform_box_weights()?;
        let counts = self.grid.counts();
        // Y and Z neighbors are shared by the whole X row.
        let mut mask = 0;
        for d in 1..3 {
            mask |= usize::from(origin[d] > 0) << (2 * d);
            mask |= usize::from(origin[d] + 1 < counts[d]) << (2 * d + 1);
        }
        let neighbor = usize::from(counts[0] > 1);
        Some([
            self.box_diagonals[mask | (neighbor << 1)],
            self.box_diagonals[mask | 3],
            self.box_diagonals[mask | neighbor],
        ])
    }

    pub(crate) fn diagonal(&self, coordinate: [usize; 3]) -> f64 {
        if self.uniform_box_weights().is_some() {
            let counts = self.grid.counts();
            let mut mask = 0;
            for d in 0..3 {
                mask |= usize::from(coordinate[d] > 0) << (2 * d);
                mask |= usize::from(coordinate[d] + 1 < counts[d]) << (2 * d + 1);
            }
            return self.box_diagonals[mask];
        }
        if let Some(prepared) = &self.prepared_box {
            return prepared.diagonal[self.grid.cell_unchecked(coordinate)];
        }
        if !self.is_wet(self.grid.cell_unchecked(coordinate)) {
            return 1.0;
        }
        self.sum_diagonal(coordinate, |axis, p| self.face_weight(axis, p))
    }

    fn sum_diagonal(
        &self,
        coordinate: [usize; 3],
        weight: impl Fn(Axis, [usize; 3]) -> f64,
    ) -> f64 {
        let mut value = 0.0;
        for d in 0..3 {
            if coordinate[d] > 0 || self.periodic.0[d] {
                value += weight(Axis::ALL[d], coordinate);
            } else if self.open.is_some_and(|open| open.pressure[d][0].is_some()) {
                value += 2.0 * weight(Axis::ALL[d], coordinate);
            }
            if coordinate[d] + 1 < self.grid.counts()[d] || self.periodic.0[d] {
                let mut hi = coordinate;
                hi[d] = self.periodic.next(d, hi[d], self.grid.counts()[d]);
                value += weight(Axis::ALL[d], hi);
            } else if self.open.is_some_and(|open| open.pressure[d][1].is_some()) {
                let mut hi = coordinate;
                hi[d] += 1;
                value += 2.0 * weight(Axis::ALL[d], hi);
            }
        }
        value
    }

    pub(crate) fn validate_cells(&self, values: &[f64]) -> Result<(), OperatorError> {
        if values.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        if !crate::parallel::all(values, |x| x.is_finite()) {
            return Err(OperatorError::NonFiniteInput);
        }
        Ok(())
    }

    pub(crate) fn validate_velocity(&self, velocity: [&[f32]; 3]) -> Result<(), OperatorError> {
        for axis in Axis::ALL {
            let d = axis.index();
            if velocity[d].len() != self.grid.face_len(axis) {
                return Err(OperatorError::LengthMismatch);
            }
            if velocity[d].iter().any(|v| !v.is_finite()) {
                return Err(OperatorError::NonFiniteInput);
            }
            let dims = self.grid.face_counts(axis);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if p[d] == 0 || p[d] == self.grid.counts()[d] {
                            let index = self.grid.face_unchecked(axis, p);
                            if velocity[d][index] != 0.0 {
                                return Err(OperatorError::NonZeroWallVelocity { axis, index });
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod fixed_box_tests {
    use super::*;

    #[test]
    fn periodic_uniform_impulse_reaches_both_neighbours_on_every_axis() {
        // A two-cell ring has two distinct faces connecting the same cells.
        for d in 0..3 {
            for n in [2, 5] {
                let mut size = [1; 3];
                size[d] = n as u64;
                let mut h = [1.; 3];
                h[d] = 0.25;
                let grid = GridGeometry::new(size, h, [0.; 3]).unwrap();
                let mut periodic = PeriodicAxes::default();
                periodic.0[d] = true;
                let op = PressureOperator::new(&grid, 2.)
                    .unwrap()
                    .with_periodic_axes(periodic)
                    .unwrap();
                let mut p = vec![0.; n];
                p[0] = 1.;
                let mut product = vec![0.; n];
                op.apply_full(&p, &mut product).unwrap();
                // Each face carries area / (rho * h) = 2.
                let mut expected = vec![0.; n];
                expected[0] = 4.;
                expected[1] -= 2.;
                expected[n - 1] -= 2.;
                assert_eq!(product, expected);
            }
        }
    }

    // Cells on edges and corners of the box touch several openings.
    #[test]
    fn rows_of_open_faces_match_single_faces_bit_for_bit() {
        let grid = GridGeometry::new([5, 4, 3], [0.15, 0.26, 0.31], [0.0; 3]).unwrap();
        let density = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| 1.0 + (i * 7 % 17) as f64 * 2.3)
                .collect::<Vec<_>>()
        });
        let p = (0..grid.cell_len())
            .map(|i| (i * 11 % 19) as f64 - 7.7)
            .collect::<Vec<_>>();
        for closed in 0..6 {
            let mut pressure = [[Some(1.0); 2]; 3];
            pressure[closed / 2][closed % 2] = None;
            let op = PressureOperator::with_periodic_face_densities(
                &grid,
                density.each_ref().map(Vec::as_slice),
                PeriodicAxes::default(),
            )
            .unwrap()
            .with_open_faces(Some(OpenPressureBoundary {
                profile: None,
                pressure,
                normal_velocity: [[0.0; 2]; 3],
            }));
            let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
            let mut diagonal = vec![0.0; grid.cell_len()];
            let prepared = op
                .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                .unwrap();
            let [mut single, mut rows] = [0.5, 0.5].map(|v| vec![v; p.len()]);
            prepared
                .pressure_faces(|cell, coefficient, _| {
                    single[cell] += coefficient * p[cell];
                    Ok(())
                })
                .unwrap();
            prepared.add_open_diagonal(&p, &mut rows).unwrap();
            assert_eq!(single, rows);
            let mut endless = p.clone();
            endless[0] = f64::INFINITY;
            assert_eq!(
                prepared.add_open_diagonal(&endless, &mut rows),
                Err(OperatorError::ArithmeticFailure)
            );
        }
    }

    #[test]
    fn periodic_uniform_diagonal_counts_seam_neighbours_at_channel_walls() {
        let grid = GridGeometry::new([4, 3, 2], [1.; 3], [0.; 3]).unwrap();
        let op = PressureOperator::new(&grid, 1.)
            .unwrap()
            .with_periodic_axes(PeriodicAxes([true, false, true]))
            .unwrap();
        for z in 0..2 {
            for y in 0..3 {
                let expected = if y == 1 { 6. } else { 5. };
                for x in 0..4 {
                    assert_eq!(op.diagonal([x, y, z]), expected);
                }
                if let Some(row) = op.uniform_row_diagonals([0, y, z]) {
                    assert_eq!(row, [expected; 3]);
                }
            }
        }
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn cuda_edges_represent_the_reduced_cpu_operator_for_walls_periodicity_and_open_faces() {
        let grid = GridGeometry::new([6, 5, 4], [0.15, 0.26, 0.31], [0.0; 3]).unwrap();
        let solid = crate::SolidBox::new(&grid, [2, 1, 1], [4, 3, 3]).unwrap();
        let mask = crate::SolidMask::from_cells(&grid, [[2, 1, 1], [2, 1, 2], [3, 1, 2]]).unwrap();
        let density = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| 1.0 + (i % 17) as f64 * 2.5)
                .collect::<Vec<_>>()
        });
        let pressure_faces = OpenPressureBoundary {
            profile: None,
            pressure: [[Some(-1.0), Some(3.0)], [None; 2], [None, Some(0.0)]],
            normal_velocity: [[0.0; 2]; 3],
        };
        let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
        let mut diagonal = vec![0.0; grid.cell_len()];
        let mut product = vec![0.0; grid.cell_len()];
        let mut lower = Axis::ALL.map(|_| vec![0.0; grid.cell_len()]);
        let mut dirichlet = vec![0.0; grid.cell_len()];
        for (periodic, open, solid) in [
            ([false; 3], None, SolidView::Box(solid)),
            ([true; 3], None, SolidView::Box(solid)),
            (
                [false, true, false],
                Some(pressure_faces),
                SolidView::Box(solid),
            ),
            (
                [false, true, false],
                Some(pressure_faces),
                SolidView::Mask(&mask),
            ),
        ] {
            let operator = PressureOperator::with_periodic_face_densities(
                &grid,
                density.each_ref().map(Vec::as_slice),
                PeriodicAxes(periodic),
            )
            .unwrap()
            .with_solid(Some(solid))
            .with_open_faces(open);
            let operator = operator
                .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                .unwrap();
            let mut pressure = (0..grid.cell_len())
                .map(|i| ((i * 11 % 59) as f64 - 25.0) / 3.0)
                .collect::<Vec<_>>();
            if operator.has_gauge() {
                pressure[0] = 0.0;
            }
            operator.apply_full(&pressure, &mut product).unwrap();
            let stencil = operator
                .cuda_stencil(lower.each_mut().map(Vec::as_mut_slice), &mut dirichlet)
                .unwrap();
            for (i, &expected) in product.iter().enumerate() {
                let p = [i % 6, i / 6 % 5, i / 30];
                assert_eq!(
                    stencil.diagonal[i].to_bits(),
                    operator.diagonal(p).to_bits()
                );
                let mut packed = stencil.dirichlet[i] * pressure[i];
                for (d, &n) in grid.counts().iter().enumerate() {
                    let mut q = p;
                    q[d] = (p[d] + n - 1) % n;
                    let previous = grid.cell_unchecked(q);
                    q[d] = (p[d] + 1) % n;
                    let next = grid.cell_unchecked(q);
                    let edges = stencil.lower[d];
                    if i == 0 && operator.has_gauge() {
                        assert_eq!(edges[i], 0.0);
                        assert_eq!(edges[next], 0.0);
                    }
                    packed += edges[i] * (pressure[i] - pressure[previous]);
                    packed += edges[next] * (pressure[i] - pressure[next]);
                }
                if i != 0 || !operator.has_gauge() {
                    assert!((packed - expected).abs() <= 2e-15);
                }
            }
        }
    }

    #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
    #[test]
    fn variable_full_box_declines_uniform_sgs_weights() {
        let grid = GridGeometry::new([4; 3], [0.2; 3], [0.0; 3]).unwrap();
        let rho = Axis::ALL.map(|axis| vec![2.0; grid.face_len(axis)]);
        let variable =
            PressureOperator::with_face_densities(&grid, rho.each_ref().map(|v| v.as_slice()))
                .unwrap();
        assert_eq!(variable.fixed_box_weights(), None);
        assert!((variable.neighbor_weight(Axis::X, [1, 1, 1]) - 0.1).abs() < 1e-15);
        assert!(
            PressureOperator::new(&grid, 2.0)
                .unwrap()
                .fixed_box_weights()
                .is_some()
        );
    }

    #[test]
    fn prepared_box_matches_current_face_densities_bit_for_bit() {
        let grid = GridGeometry::new([7, 1, 5], [0.17, 0.31, 0.26], [0.0; 3]).unwrap();
        let [nx, ny, _] = grid.counts();
        let pressure: Vec<_> = (0..grid.cell_len()).map(|i| (i as f64).sin()).collect();
        let mut weights = Axis::ALL.map(|axis| vec![f64::NAN; grid.face_len(axis)]);
        let mut diagonal = vec![f64::NAN; grid.cell_len()];
        let mut expected = vec![0.0; grid.cell_len()];
        let mut actual = vec![0.0; grid.cell_len()];

        for offset in [0, 11] {
            let density = Axis::ALL.map(|axis| {
                (0..grid.face_len(axis))
                    .map(|i| 1.0 + ((i + offset) % 17) as f64 * 3.1)
                    .collect::<Vec<_>>()
            });
            let operator =
                PressureOperator::with_face_densities(&grid, density.each_ref().map(Vec::as_slice))
                    .unwrap();
            let prepared = operator
                .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                .unwrap();
            operator.apply_full(&pressure, &mut expected).unwrap();
            prepared.apply_full(&pressure, &mut actual).unwrap();

            for i in 0..grid.cell_len() {
                let p = [i % nx, (i / nx) % ny, i / (nx * ny)];
                assert_eq!(
                    prepared.diagonal(p).to_bits(),
                    operator.diagonal(p).to_bits()
                );
                assert_eq!(actual[i].to_bits(), expected[i].to_bits());
            }
        }
    }
    #[test]
    fn cached_boundary_diagonals_match_original_order_for_every_row() {
        for counts in [[5, 4, 3], [1, 7, 2], [3, 1, 1], [1, 1, 1]] {
            let grid = GridGeometry::new(counts, [0.13, 0.27, 0.41], [-1.0, 2.0, 0.3]).unwrap();
            let operator = PressureOperator::new(&grid, 1.37).unwrap();
            let counts = grid.counts();
            for z in 0..counts[2] {
                for y in 0..counts[1] {
                    let [left, interior, right] =
                        operator.uniform_row_diagonals([0, y, z]).unwrap();
                    for x in 0..counts[0] {
                        let p = [x, y, z];
                        let mut original = 0.0_f64;
                        for d in 0..3 {
                            if p[d] > 0 {
                                original += operator.face_weight(Axis::ALL[d], p);
                            }
                            if p[d] + 1 < counts[d] {
                                let mut hi = p;
                                hi[d] += 1;
                                original += operator.face_weight(Axis::ALL[d], hi);
                            }
                        }
                        assert_eq!(operator.diagonal(p).to_bits(), original.to_bits());
                        let row_diagonal = if x == 0 {
                            left
                        } else if x + 1 == counts[0] {
                            right
                        } else {
                            interior
                        };
                        assert_eq!(row_diagonal.to_bits(), original.to_bits());
                    }
                }
            }
        }
    }

    #[test]
    fn prepared_rows_match_the_plain_operator_to_the_last_bit() {
        use crate::{CollisionMesh, CutCellGeometry, MeshPolicy};
        // Large enough for several threads, with rows split between chunks.
        let grid = GridGeometry::new([41, 29, 17], [0.13, 0.27, 0.41], [0.; 3]).unwrap();
        let corner = |i: usize| {
            let at = |d: usize, lo: f64, hi: f64| {
                grid.spacing()[d] * if i >> d & 1 == 0 { lo } else { hi }
            };
            [at(0, 3.3, 30.6), at(1, 5.25, 21.5), at(2, 2.75, 12.4)]
        };
        let faces = [
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ];
        let mesh = CollisionMesh::new(
            (0..8).map(corner).collect(),
            faces.to_vec(),
            MeshPolicy::TwoSidedSurface,
        )
        .unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, 1 << 26).unwrap();
        assert!(cut.occupied_count() > 3000);
        let density = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| 1. + (i % 13) as f64 * 2.25)
                .collect::<Vec<_>>()
        });
        let op = PressureOperator::with_periodic_face_densities(
            &grid,
            density.each_ref().map(Vec::as_slice),
            crate::periodic::PeriodicAxes([false, true, false]),
        )
        .unwrap()
        .with_solid(Some(SolidView::Cut(&cut)));
        let mut weights = Axis::ALL.map(|axis| vec![0.; grid.face_len(axis)]);
        let mut diagonal = vec![0.; grid.cell_len()];
        let prepared = op
            .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
            .unwrap();
        let mut pressure = (0..grid.cell_len())
            .map(|i| ((i * 7919) % 1009) as f64 * 0.37 - 180.)
            .collect::<Vec<_>>();
        let [mut plain, mut fast] = [(); 2].map(|_| vec![f64::NAN; grid.cell_len()]);
        op.apply_full(&pressure, &mut plain).unwrap();
        prepared.apply_full(&pressure, &mut fast).unwrap();
        for (a, b) in plain.iter().zip(&fast) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        prepared.clear_solid_pressure(&mut pressure);
        for (p, &volume) in pressure.iter().zip(cut.fluid_volumes()) {
            assert!(volume > 0. || *p == 0.);
        }
    }
}
