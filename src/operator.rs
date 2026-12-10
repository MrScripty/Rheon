use crate::geometry::{Axis, GridGeometry};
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
            Self::ArithmeticFailure => write!(f, "numerical operation produced a nonfinite value"),
        }
    }
}

impl std::error::Error for OperatorError {}

struct PreparedBox<'a> {
    face_weights: [&'a [f64]; 3],
    diagonal: &'a [f64],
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
        })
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
            for (weight, &density) in values.iter_mut().zip(densities[d]) {
                *weight = self.face_area[d] / (density * spacing);
            }
        }
        let [nx, ny, nz] = self.grid.counts();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    diagonal[self.grid.cell_unchecked(p)] = self.sum_diagonal(p, |axis, q| {
                        weights[axis.index()][self.grid.face_unchecked(axis, q)]
                    });
                }
            }
        }
        Ok(PressureOperator {
            prepared_box: Some(PreparedBox {
                face_weights: weights.map(|axis| &*axis),
                diagonal,
            }),
            ..*self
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
        self.flat_columns
            .map_or(self.grid.cell_volume(), |g| g.cell_volume(cell).unwrap())
    }
    pub(crate) fn scaled_residual_divergence(&self, residual: &[f64], dt: f64) -> f64 {
        if self.flat_columns.is_none() {
            residual.iter().fold(0.0_f64, |a, b| a.max(b.abs())) * dt / self.grid.cell_volume()
        } else {
            residual
                .iter()
                .enumerate()
                .filter(|(cell, _)| self.is_wet(*cell))
                .fold(0.0_f64, |a, (cell, b)| {
                    a.max(b.abs() * dt / self.row_volume(cell))
                })
        }
    }
    pub(crate) fn neighbor_weight(&self, axis: Axis, p: [usize; 3]) -> f64 {
        if let Some(densities) = self.face_densities {
            let d = axis.index();
            return self.face_area[d]
                / (densities[d][self.grid.face_unchecked(axis, p)] * self.grid.spacing()[d]);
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
        (self.surface.is_none() && self.face_densities.is_none()).then_some(self.weight)
    }
    fn face_weight(&self, axis: Axis, p: [usize; 3]) -> f64 {
        if self.face_densities.is_some() {
            return self.neighbor_weight(axis, p);
        }
        if let Some(geometry) = self.flat_columns {
            return geometry.weight(axis, p);
        }

        let mut low = p;
        low[axis.index()] -= 1;
        let a = self.is_wet(self.grid.cell_unchecked(low));
        let b = self.is_wet(self.grid.cell_unchecked(p));
        if a && b {
            self.weight[axis.index()]
        } else if a || b {
            self.weight[axis.index()] * self.surface.map_or(1.0, |s| s.scale(axis, p))
        } else {
            0.0
        }
    }
    pub(crate) fn has_gauge(&self) -> bool {
        self.surface.is_none()
    }
    pub(crate) fn is_wet(&self, cell: usize) -> bool {
        self.surface.is_none_or(|s| s.is_wet(cell))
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
        low[d] -= 1;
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
            return self.apply_prepared_box(pressure, out, prepared.face_weights);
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
        )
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
                    for (local, output) in out.iter_mut().enumerate() {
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
                    for axis in Axis::ALL {
                        let d = axis.index();
                        let mut hi = p;
                        hi[d] += 1;
                        flux += self.face_area[d]
                            * (velocity[d][self.grid.face_unchecked(axis, p)]
                                - velocity[d][self.grid.face_unchecked(axis, hi)]);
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
                    for axis in Axis::ALL {
                        let d = axis.index();
                        let mut hi = p;
                        hi[d] += 1;
                        value += (velocity[d][self.grid.face_unchecked(axis, hi)]
                            - velocity[d][self.grid.face_unchecked(axis, p)])
                            / self.grid.spacing()[d];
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
                        if p[d] == 0 || p[d] == self.grid.counts()[d] {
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
            if velocity[d].iter().any(|v| !v.is_finite()) {
                return Err(OperatorError::NonFiniteInput);
            }
            let [nx, ny, nz] = self.grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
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
            if coordinate[d] > 0 {
                value += weight(Axis::ALL[d], coordinate);
            }
            if coordinate[d] + 1 < self.grid.counts()[d] {
                let mut hi = coordinate;
                hi[d] += 1;
                value += weight(Axis::ALL[d], hi);
            }
        }
        value
    }

    pub(crate) fn validate_cells(&self, values: &[f64]) -> Result<(), OperatorError> {
        if values.len() != self.grid.cell_len() {
            return Err(OperatorError::LengthMismatch);
        }
        if values.iter().any(|x| !x.is_finite()) {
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
}
