mod multigrid;
use crate::{GridGeometry, OperatorError, PressureOperator};
use multigrid::Multigrid;
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
pub(crate) use multigrid::pair_layers;
use std::fmt;

/// Preserved pressure approaches. Both use the same operator, gauge, residual
/// and physical acceptance gates; only the SPD preconditioner differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PressureImplementation {
    #[default]
    JacobiPcgV1,
    SymmetricGaussSeidelPcgV1,
}
impl PressureImplementation {
    pub const ALL: [Self; 2] = [Self::JacobiPcgV1, Self::SymmetricGaussSeidelPcgV1];
    pub fn id(self) -> &'static str {
        match self {
            Self::JacobiPcgV1 => "jacobi-pcg-v1",
            Self::SymmetricGaussSeidelPcgV1 => "sgs-pcg-v1",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::JacobiPcgV1 => "Jacobi PCG (original v1)",
            Self::SymmetricGaussSeidelPcgV1 => "Symmetric Gauss-Seidel PCG (v1)",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.id() == id)
    }
}

/// Linear-system and physical stopping conditions. Tolerances are explicit:
/// integrated residual has volume/time^2 units; divergence is inverse seconds.
#[derive(Debug, Clone, Copy)]
pub struct PressureSettings {
    pub relative_residual: f64,
    pub absolute_residual: f64,
    pub divergence_limit: f64,
    pub max_iterations: usize,
}

impl PressureSettings {
    /// Limits for a flow of the given speed through voxels of the given
    /// size. The volume error of any voxel stays below 1e-5 of the volume
    /// that crosses it. A much smaller limit costs iterations without a
    /// visible effect on the flow, most of all next to a cut wall.
    pub fn for_flow(speed_m_s: f64, spacing_m: f64) -> Self {
        Self {
            relative_residual: 1e-6,
            absolute_residual: 1e-14,
            divergence_limit: 1e-5 * speed_m_s / spacing_m,
            max_iterations: 2000,
        }
    }

    /// Solve to half of the divergence limit. The check of the corrected
    /// flow also looks at each pocket of a split voxel, so it can find more
    /// than the solver predicts. A failure there costs a whole step, but the
    /// margin costs about one iteration.
    pub(crate) fn with_margin(self) -> Self {
        Self {
            divergence_limit: 0.5 * self.divergence_limit,
            ..self
        }
    }
}

/// Successful pressure qualification before f32 velocity correction.
/// Actual corrected-velocity divergence remains a separate acceptance gate.
#[derive(Debug, Clone, Copy)]
pub struct PressureReport {
    pub iterations: usize,
    pub true_residual_l2: f64,
    pub true_residual_max: f64,
    pub predicted_divergence_max: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PressureError {
    Operator(OperatorError),
    InvalidSettings,
    /// Initial guesses require a finite, gauge-zero sealed-domain pressure.
    #[cfg(feature = "accepted-pressure-warm-start")]
    InvalidInitialPressure,
    BufferLimit {
        required: usize,
        limit: usize,
    },
    AllocationFailed,
    IncompatibleRhs {
        sum: f64,
        rounding_budget: f64,
    },
    Breakdown {
        iteration: usize,
    },
    IterationLimit {
        iterations: usize,
        residual_max: f64,
    },
    Cancelled {
        iterations: usize,
    },
}

impl fmt::Display for PressureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Operator(e) => write!(f, "{e}"),
            #[cfg(feature = "accepted-pressure-warm-start")]
            Self::InvalidInitialPressure => write!(
                f,
                "initial pressure requires a sealed operator and zero gauge"
            ),
            Self::InvalidSettings => write!(f, "pressure settings must be finite and nonnegative"),
            Self::BufferLimit { required, limit } => write!(
                f,
                "pressure buffers require {required} bytes, limit is {limit}"
            ),
            Self::AllocationFailed => write!(f, "pressure workspace allocation failed"),
            Self::IncompatibleRhs {
                sum,
                rounding_budget,
            } => write!(
                f,
                "sealed-domain RHS sum {sum} exceeds rounding budget {rounding_budget}"
            ),
            Self::Breakdown { iteration } => {
                write!(f, "pressure arithmetic broke down at iteration {iteration}")
            }
            Self::IterationLimit {
                iterations,
                residual_max,
            } => write!(
                f,
                "pressure iteration limit {iterations}, full residual maximum {residual_max}"
            ),
            Self::Cancelled { iterations } => {
                write!(f, "pressure solve cancelled after {iterations} iterations")
            }
        }
    }
}

impl std::error::Error for PressureError {}

impl From<OperatorError> for PressureError {
    fn from(value: OperatorError) -> Self {
        Self::Operator(value)
    }
}

fn allocate(n: usize) -> Result<Vec<f64>, PressureError> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(n)
        .map_err(|_| PressureError::AllocationFailed)?;
    values.resize(n, 0.0);
    Ok(values)
}

fn compensated_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0_f64;
    let mut correction = 0.0_f64;
    for value in values {
        let next = sum + value;
        correction += if sum.abs() >= value.abs() {
            (sum - next) + value
        } else {
            (value - next) + sum
        };
        sum = next;
    }
    sum + correction
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    #[cfg(feature = "parallel")]
    let _timer = crate::scheduling::SerialTimer::new(
        crate::observation::CalculationStage::Reduction,
        a.len(),
    );
    let probe = crate::observation::WorkProbe::new(crate::observation::CalculationStage::Reduction);
    compensated_sum(a.iter().zip(b).enumerate().map(|(i, (x, y))| {
        probe.visit_index(i);
        x * y
    }))
}

/// Compensated sum of `term(0) + ... + term(count - 1)` over fixed blocks.
/// Blocks can run on any thread. Their size depends on the count alone, so
/// the result does not depend on the number of threads.
fn block_sum(count: usize, term: impl Fn(usize) -> f64 + Sync) -> f64 {
    const BLOCKS: usize = 256;
    let block = count.div_ceil(BLOCKS).max(4096);
    let mut totals = [0.0; BLOCKS];
    let used = &mut totals[..count.div_ceil(block)];
    let sum = |i: usize| compensated_sum((i * block..count.min((i + 1) * block)).map(&term));
    #[cfg(feature = "parallel")]
    if used.len() > 1 && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        used.par_iter_mut()
            .enumerate()
            .for_each(|(i, total)| *total = sum(i));
        return compensated_sum(used.iter().copied());
    }
    for (i, total) in used.iter_mut().enumerate() {
        *total = sum(i);
    }
    compensated_sum(used.iter().copied())
}

pub(crate) fn validate_pressure_settings(
    dt: f64,
    settings: PressureSettings,
) -> Result<(), PressureError> {
    if !dt.is_finite()
        || dt <= 0.0
        || [
            settings.relative_residual,
            settings.absolute_residual,
            settings.divergence_limit,
        ]
        .iter()
        .any(|v| !v.is_finite() || *v < 0.0)
    {
        return Err(PressureError::InvalidSettings);
    }
    Ok(())
}

pub(crate) fn check_rhs_compatibility(
    operator: &PressureOperator<'_>,
    rhs: &[f64],
    blocks: bool,
) -> Result<(), PressureError> {
    let [sum, sum_abs] = if blocks {
        [
            block_sum(rhs.len(), |i| rhs[i]),
            block_sum(rhs.len(), |i| rhs[i].abs()),
        ]
    } else {
        [
            compensated_sum(rhs.iter().copied()),
            compensated_sum(rhs.iter().map(|v| v.abs())),
        ]
    };
    let rounding_budget = (64.0 * f64::EPSILON) * sum_abs;
    if !sum.is_finite() || !sum_abs.is_finite() {
        return Err(PressureError::Breakdown { iteration: 0 });
    }
    if operator.has_gauge() && sum.abs() > rounding_budget {
        return Err(PressureError::IncompatibleRhs {
            sum,
            rounding_budget,
        });
    }
    Ok(())
}

pub(crate) fn residual_l2(residual: &[f64], blocks: bool) -> f64 {
    if blocks {
        block_sum(residual.len(), |i| residual[i] * residual[i]).sqrt()
    } else {
        dot(residual, residual).sqrt()
    }
}

pub(crate) fn pressure_threshold(
    rhs: &[f64],
    settings: PressureSettings,
    blocks: bool,
) -> Result<f64, PressureError> {
    let rhs_l2 = residual_l2(rhs, blocks);
    let threshold = settings
        .absolute_residual
        .max(settings.relative_residual * rhs_l2);
    if !rhs_l2.is_finite() || !threshold.is_finite() {
        return Err(PressureError::Breakdown { iteration: 0 });
    }
    Ok(threshold)
}

/// Detects an iterate at the rounding floor. A sliver cell can need a
/// smaller residual than the pressure can represent, so its divergence
/// limit stays out of reach. The updates are then lost to rounding and
/// every check returns the same report.
#[derive(Default)]
pub(crate) struct Stall {
    last: Option<[u64; 3]>,
    repeats: usize,
}

impl Stall {
    const LIMIT: usize = 8;

    /// Record a rejected report.
    pub(crate) fn check(&mut self, report: PressureReport) -> Result<(), PressureError> {
        let key = [
            report.true_residual_l2,
            report.true_residual_max,
            report.predicted_divergence_max,
        ]
        .map(f64::to_bits);
        self.repeats = if self.last == Some(key) {
            self.repeats + 1
        } else {
            0
        };
        self.last = Some(key);
        if self.repeats == Self::LIMIT {
            return Err(PressureError::Breakdown {
                iteration: report.iterations,
            });
        }
        Ok(())
    }
}

pub(crate) fn full_pressure_report(
    operator: &PressureOperator<'_>,
    rhs: &[f64],
    pressure: &[f64],
    product: &mut [f64],
    dt: f64,
    iterations: usize,
) -> Result<PressureReport, PressureError> {
    operator.apply_full(pressure, product)?;
    crate::parallel::for_each_mut(product, 0, |i, value| *value = rhs[i] - *value);
    residual_report(operator, product, dt, iterations)
}

pub(crate) fn residual_report(
    operator: &PressureOperator<'_>,
    residual: &[f64],
    dt: f64,
    iterations: usize,
) -> Result<PressureReport, PressureError> {
    let l2 = residual_l2(residual, operator.sums_in_blocks());
    let maximum = crate::parallel::maximum(0., residual.len(), |i| residual[i].abs());
    let divergence = operator.scaled_residual_divergence(residual, dt);
    if !l2.is_finite() || !divergence.is_finite() {
        return Err(PressureError::Breakdown {
            iteration: iterations,
        });
    }
    Ok(PressureReport {
        iterations,
        true_residual_l2: l2,
        true_residual_max: maximum,
        predicted_divergence_max: divergence,
    })
}

/// Report of a flow that is kept without a solve. Its pressure is zero, so the
/// residual is the source of the system that was left out.
pub(crate) fn unsolved_report(source: &[f64], divergence: f64) -> PressureReport {
    PressureReport {
        iterations: 0,
        true_residual_l2: residual_l2(source, true),
        true_residual_max: crate::parallel::maximum(0., source.len(), |i| source[i].abs()),
        predicted_divergence_max: divergence,
    }
}

// SGS shares previously completed tiles through atomic f64 bit storage. It
// replaces the existing preconditioned array, retaining the same 8-byte payload
// per cell; Jacobi and core-only builds retain ordinary f64 storage.
enum Preconditioned {
    Serial(Vec<f64>),
    #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
    Wavefront(Vec<std::sync::atomic::AtomicU64>),
}
impl Preconditioned {
    fn new(n: usize, method: PressureImplementation) -> Result<Self, PressureError> {
        #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
        if method == PressureImplementation::SymmetricGaussSeidelPcgV1
            && n >= crate::sgs::MIN_VALUES
        {
            let mut values = Vec::new();
            values
                .try_reserve_exact(n)
                .map_err(|_| PressureError::AllocationFailed)?;
            values.resize_with(n, || std::sync::atomic::AtomicU64::new(0));
            return Ok(Self::Wavefront(values));
        }
        let _ = method;
        Ok(Self::Serial(allocate(n)?))
    }
    fn capacity(&self) -> usize {
        match self {
            Self::Serial(v) => v.capacity(),
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(v) => v.capacity(),
        }
    }
    fn get(&self, i: usize) -> f64 {
        match self {
            Self::Serial(v) => v[i],
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(v) => f64::from_bits(v[i].load(std::sync::atomic::Ordering::Relaxed)),
        }
    }
    fn set(&mut self, i: usize, value: f64) {
        match self {
            Self::Serial(v) => v[i] = value,
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(v) => v[i].store(value.to_bits(), std::sync::atomic::Ordering::Relaxed),
        }
    }
    fn serial(&self) -> &[f64] {
        match self {
            Self::Serial(v) => v,
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(_) => unreachable!("Jacobi retains ordinary f64 storage"),
        }
    }

    fn serial_mut(&mut self) -> &mut [f64] {
        match self {
            Self::Serial(v) => v,
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(_) => unreachable!("Jacobi retains ordinary f64 storage"),
        }
    }
    fn dot(&self, values: &[f64]) -> f64 {
        match self {
            Self::Serial(v) => dot(values, v),
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(_) => {
                let _timer = crate::scheduling::SerialTimer::new(
                    crate::observation::CalculationStage::Reduction,
                    values.len(),
                );
                let probe = crate::observation::WorkProbe::new(
                    crate::observation::CalculationStage::Reduction,
                );
                compensated_sum(values.iter().enumerate().map(|(i, v)| {
                    probe.visit_index(i);
                    v * self.get(i)
                }))
            }
        }
    }
    fn copy_to(&self, output: &mut [f64]) {
        match self {
            Self::Serial(v) => output.copy_from_slice(v),
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            Self::Wavefront(_) => crate::parallel::for_each_mut(output, 0, |i, v| *v = self.get(i)),
        }
    }
}

/// Where the next multigrid solve starts.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Start {
    #[default]
    Zero,
    /// The pressure array holds an earlier solution of a similar system.
    Earlier,
    /// The flow is already projected. Keep it if it meets the divergence
    /// limit, instead of reducing its remaining error further.
    Projected,
}

impl Start {
    pub(crate) fn suffices(self, report: PressureReport, settings: PressureSettings) -> bool {
        self == Self::Projected && report.predicted_divergence_max <= settings.divergence_limit
    }
}

/// Scale an earlier pressure to leave the smallest error in the energy norm,
/// which therefore never exceeds that of a zero start. A sealed domain
/// needs a zero at its `reference` cell.
pub(crate) fn fit_start(
    operator: &PressureOperator<'_>,
    rhs: &[f64],
    pressure: &mut [f64],
    product: &mut [f64],
    reference: Option<usize>,
) -> Result<(), PressureError> {
    if let Some(i) = reference {
        let shift = pressure[i];
        crate::parallel::for_each_mut(pressure, 0, |_, p| *p -= shift);
    }
    operator.clear_solid_pressure(pressure);
    operator.apply_full(pressure, product)?;
    let work = block_sum(rhs.len(), |i| pressure[i] * rhs[i]);
    let energy = block_sum(rhs.len(), |i| pressure[i] * product[i]);
    let scale = if energy > 0. { work / energy } else { 0. };
    let scale = if scale.is_finite() { scale } else { 0. };
    crate::parallel::for_each_mut(pressure, 0, |_, p| *p *= scale);
    Ok(())
}

/// Six reusable binary64 cell arrays. Solve calls allocate no field buffers; optional
/// parallel scratch writes use the caller's Rayon pool and scheduler.
/// The allocation limit covers Vec-capacity payload, not allocator metadata,
/// stack diagnostics, velocity/tracer fields, output images or process RSS.
pub struct PressureWorkspace {
    implementation: PressureImplementation,
    pressure: Vec<f64>,
    rhs: Vec<f64>,
    residual: Vec<f64>,
    direction: Vec<f64>,
    product: Vec<f64>,
    preconditioned: Preconditioned,
    multigrid: Option<Multigrid>,
    start: Start,
    #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
    sgs_plan: crate::sgs::SweepPlan,
    allocated_bytes: usize,
}

impl PressureWorkspace {
    pub fn new(grid: &GridGeometry, limit: usize) -> Result<Self, PressureError> {
        Self::with_implementation(grid, limit, PressureImplementation::default())
    }

    pub fn with_implementation(
        grid: &GridGeometry,
        limit: usize,
        implementation: PressureImplementation,
    ) -> Result<Self, PressureError> {
        let n = grid.cell_len();
        let required = n.checked_mul(48).ok_or(PressureError::AllocationFailed)?;
        if required > limit {
            return Err(PressureError::BufferLimit { required, limit });
        }
        let pressure = allocate(n)?;
        let rhs = allocate(n)?;
        let residual = allocate(n)?;
        let direction = allocate(n)?;
        let product = allocate(n)?;
        let preconditioned = Preconditioned::new(n, implementation)?;
        let allocated_bytes = [
            pressure.capacity(),
            rhs.capacity(),
            residual.capacity(),
            direction.capacity(),
            product.capacity(),
            preconditioned.capacity(),
        ]
        .iter()
        .try_fold(0_usize, |sum, &capacity| {
            capacity
                .checked_mul(8)
                .and_then(|bytes| sum.checked_add(bytes))
        })
        .ok_or(PressureError::AllocationFailed)?;
        if allocated_bytes > limit {
            return Err(PressureError::BufferLimit {
                required: allocated_bytes,
                limit,
            });
        }
        Ok(Self {
            implementation,
            pressure,
            rhs,
            residual,
            direction,
            product,
            preconditioned,
            multigrid: None,
            start: Start::Zero,
            #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
            sgs_plan: crate::sgs::SweepPlan::default(),
            allocated_bytes,
        })
    }

    /// Gauge used by the most recent sealed solve, including a shifted
    /// multigrid reference in the lighter phase.
    pub(crate) fn sealed_reference(&self) -> usize {
        self.multigrid.as_ref().map_or(0, |mg| mg.reference)
    }

    /// Let the next solve start from an earlier solution. Only multigrid
    /// uses it. The established methods keep their recurrence to the bit.
    pub(crate) fn start_from(&mut self, earlier: &[f64]) {
        if self.multigrid.is_some() {
            self.pressure.copy_from_slice(earlier);
            self.start = Start::Earlier;
        }
    }

    /// Whether [Self::start_projected] has an effect.
    pub(crate) fn accepts_projected(&self) -> bool {
        self.multigrid.is_some()
    }

    pub(crate) fn start_projected(&mut self) {
        if self.multigrid.is_some() {
            self.start = Start::Projected;
        }
    }

    pub(crate) fn set_multigrid_reference(&mut self, reference: impl FnOnce() -> usize) {
        if let Some(hierarchy) = &mut self.multigrid {
            hierarchy.reference = reference();
        }
    }

    pub(crate) fn hierarchy_bytes(grid: &GridGeometry) -> Option<usize> {
        Multigrid::minimum_bytes(grid.counts())
    }

    pub(crate) fn with_multigrid(grid: &GridGeometry, limit: usize) -> Result<Self, PressureError> {
        let extra = Self::hierarchy_bytes(grid).ok_or(PressureError::AllocationFailed)?;
        let mut workspace = Self::new(grid, limit.saturating_sub(extra))?;
        let hierarchy = Multigrid::new(grid.counts())?;
        let required = workspace
            .allocated_bytes
            .checked_add(hierarchy.allocated_bytes()?)
            .ok_or(PressureError::AllocationFailed)?;
        if required > limit {
            return Err(PressureError::BufferLimit { required, limit });
        }
        workspace.multigrid = Some(hierarchy);
        workspace.allocated_bytes = required;
        Ok(workspace)
    }

    /// Rebuild the multigrid levels for layers of different widths.
    pub(crate) fn set_layer_widths(
        &mut self,
        widths: [&[f64]; 3],
        limit: usize,
    ) -> Result<(), PressureError> {
        if let Some(hierarchy) = &mut self.multigrid {
            let next = Multigrid::with_layers(widths.map(<[f64]>::to_vec))?;
            let required = self.allocated_bytes - hierarchy.allocated_bytes()?;
            let required = required
                .checked_add(next.allocated_bytes()?)
                .ok_or(PressureError::AllocationFailed)?;
            if required > limit {
                return Err(PressureError::BufferLimit { required, limit });
            }
            *hierarchy = next;
            self.allocated_bytes = required;
        }
        Ok(())
    }

    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    /// Last pressure scratch. Closed mode fixes gauge cell zero; free-surface
    /// mode fixes air storage to atmospheric zero and does not pin a wet cell.
    /// Consumers must only use it
    /// as an accepted solve after a successful solve result.
    pub fn pressure(&self) -> &[f64] {
        &self.pressure
    }

    /// Reuses operator-product scratch after a solve. Pressure remains intact;
    /// this independently differentiates actual f32 faces on every cell.
    pub fn actual_divergence_max(
        &mut self,
        operator: &PressureOperator<'_>,
        velocity: [&[f32]; 3],
    ) -> Result<f64, PressureError> {
        operator.divergence(velocity, &mut self.product)?;
        Ok(self
            .product
            .iter()
            .enumerate()
            .filter(|(i, _)| operator.is_wet(*i))
            .fold(0.0_f64, |a, (_, b)| a.max(b.abs())))
    }

    pub fn solve_velocity(
        &mut self,
        operator: &PressureOperator<'_>,
        velocity: [&[f32]; 3],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, PressureError> {
        operator.build_rhs(velocity, dt, &mut self.rhs)?;
        self.solve_loaded(
            operator,
            #[cfg(feature = "accepted-pressure-warm-start")]
            None,
            dt,
            settings,
            cancelled,
        )
    }

    /// Explicit RHS entry point for independently assembled fixtures/consumers.
    /// The full closed-domain RHS must be compatible; it is never mean-shifted.
    pub fn solve_rhs(
        &mut self,
        operator: &PressureOperator<'_>,
        rhs: &[f64],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, PressureError> {
        operator.validate_cells(rhs)?;
        if self.rhs.len() != rhs.len() {
            return Err(OperatorError::LengthMismatch.into());
        }
        if !operator.has_gauge() {
            for (cell, &value) in rhs.iter().enumerate() {
                if !operator.is_wet(cell) && value != 0.0 {
                    return Err(OperatorError::NonZeroAirRhs { cell }.into());
                }
            }
        }
        self.rhs.copy_from_slice(rhs);
        self.solve_loaded(
            operator,
            #[cfg(feature = "accepted-pressure-warm-start")]
            None,
            dt,
            settings,
            cancelled,
        )
    }

    /// Explicit caller-supplied initial pressure in Pa for a sealed operator.
    /// This borrows a guess, not proof that any state owner accepted it. No dt
    /// rescaling or recurrence is reused. Full current-RHS qualification applies.
    #[cfg(feature = "accepted-pressure-warm-start")]
    pub fn solve_velocity_with_initial_pressure(
        &mut self,
        operator: &PressureOperator<'_>,
        velocity: [&[f32]; 3],
        initial_pressure: &[f64],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, PressureError> {
        operator.build_rhs(velocity, dt, &mut self.rhs)?;
        self.solve_loaded(operator, Some(initial_pressure), dt, settings, cancelled)
    }

    /// Explicit compatible RHS and caller-supplied sealed pressure guess in Pa.
    /// The gauge entry must be zero; incompatible RHS values are never shifted.
    #[cfg(feature = "accepted-pressure-warm-start")]
    pub fn solve_rhs_with_initial_pressure(
        &mut self,
        operator: &PressureOperator<'_>,
        rhs: &[f64],
        initial_pressure: &[f64],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, PressureError> {
        operator.validate_cells(rhs)?;
        if self.rhs.len() != rhs.len() {
            return Err(OperatorError::LengthMismatch.into());
        }
        self.rhs.copy_from_slice(rhs);
        self.solve_loaded(operator, Some(initial_pressure), dt, settings, cancelled)
    }

    fn true_report(
        &mut self,
        operator: &PressureOperator<'_>,
        dt: f64,
        iterations: usize,
    ) -> Result<PressureReport, PressureError> {
        full_pressure_report(
            operator,
            &self.rhs,
            &self.pressure,
            &mut self.product,
            dt,
            iterations,
        )
    }

    /// The established methods keep their serial sums to the bit.
    fn dot(&self, a: &[f64], b: &[f64]) -> f64 {
        if self.multigrid.is_some() {
            block_sum(a.len().min(b.len()), |i| a[i] * b[i])
        } else {
            dot(a, b)
        }
    }

    fn precondition(&mut self, operator: &PressureOperator<'_>) -> Result<f64, PressureError> {
        if let Some(hierarchy) = &mut self.multigrid {
            hierarchy.apply(
                operator,
                &mut self.residual,
                self.preconditioned.serial_mut(),
                &mut self.product,
            )?;
            return Ok(self.dot(self.preconditioned.serial(), &self.residual));
        }
        match self.implementation {
            PressureImplementation::JacobiPcgV1 => self.precondition_jacobi(operator),
            PressureImplementation::SymmetricGaussSeidelPcgV1 => self.precondition_sgs(operator),
        }
    }

    /// M = (D+L) D^-1 (D+L)^T on the gauge-eliminated SPD system.
    /// Forward and reverse triangular solves share one buffer; no new arrays.
    fn precondition_sgs(&mut self, operator: &PressureOperator<'_>) -> Result<f64, PressureError> {
        if operator.has_gauge() {
            self.residual[0] = 0.0;
            self.preconditioned.set(0, 0.0);
        }
        #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
        if let Preconditioned::Wavefront(values) = &self.preconditioned {
            crate::sgs::apply(operator, &self.residual, values, &mut self.sgs_plan)?;
            return Ok(self.preconditioned.dot(&self.residual));
        }
        let [nx, ny, nz] = operator.geometry().counts();
        let strides = [1, nx, nx * ny];
        let first = usize::from(operator.has_gauge());
        {
            let probe = crate::observation::WorkProbe::new(
                crate::observation::CalculationStage::SgsForward,
            );
            for row in first..self.residual.len() {
                probe.visit_index(row);
                let p = [row % nx, (row / nx) % ny, row / (nx * ny)];
                let diagonal = operator.diagonal(p);
                let mut value = self.residual[row];
                for d in 0..3 {
                    if p[d] > 0 && operator.is_wet(row) && operator.is_wet(row - strides[d]) {
                        value += operator.neighbor_weight(crate::Axis::ALL[d], p)
                            * self.preconditioned.get(row - strides[d]);
                    }
                }
                self.preconditioned.set(row, value / diagonal);
                if !self.preconditioned.get(row).is_finite()
                    || diagonal <= 0.0
                    || !diagonal.is_finite()
                {
                    return Err(PressureError::Breakdown { iteration: 0 });
                }
            }
        }
        {
            let probe = crate::observation::WorkProbe::new(
                crate::observation::CalculationStage::SgsReverse,
            );
            for row in (first..self.residual.len()).rev() {
                probe.visit_index(row);
                let p = [row % nx, (row / nx) % ny, row / (nx * ny)];
                let diagonal = operator.diagonal(p);
                let mut correction = 0.0;
                for d in 0..3 {
                    if p[d] + 1 < [nx, ny, nz][d]
                        && operator.is_wet(row)
                        && operator.is_wet(row + strides[d])
                    {
                        let mut upper = p;
                        upper[d] += 1;
                        correction += operator.neighbor_weight(crate::Axis::ALL[d], upper)
                            * self.preconditioned.get(row + strides[d]);
                    }
                }
                self.preconditioned
                    .set(row, self.preconditioned.get(row) + correction / diagonal);
                if !self.preconditioned.get(row).is_finite() {
                    return Err(PressureError::Breakdown { iteration: 0 });
                }
            }
        }
        Ok(self.preconditioned.dot(&self.residual))
    }

    fn precondition_jacobi(
        &mut self,
        operator: &PressureOperator<'_>,
    ) -> Result<f64, PressureError> {
        let counts = operator.geometry().counts();
        if operator.has_gauge() {
            self.residual[0] = 0.0;
            self.preconditioned.set(0, 0.0);
        }
        crate::parallel::try_for_each_chunk_mut(
            self.preconditioned.serial_mut(),
            crate::observation::CalculationStage::Jacobi,
            2048,
            |start, out| {
                let probe = crate::observation::WorkProbe::new(
                    crate::observation::CalculationStage::Jacobi,
                );
                crate::parallel::for_each_row_mut(out, start, counts, |row_start, origin, out| {
                    let uniform_diagonals = operator.uniform_row_diagonals(origin);
                    for (local, value) in out.iter_mut().enumerate() {
                        let row = row_start + local;
                        let p = [origin[0] + local, origin[1], origin[2]];
                        probe.visit(p);
                        if row == 0 && operator.has_gauge() {
                            continue;
                        }
                        let diagonal = if let Some([left, interior, right]) = uniform_diagonals {
                            if p[0] == 0 {
                                left
                            } else if p[0] + 1 == counts[0] {
                                right
                            } else {
                                interior
                            }
                        } else {
                            operator.diagonal(p)
                        };
                        if !diagonal.is_finite() || diagonal <= 0.0 {
                            return Err(PressureError::Breakdown { iteration: 0 });
                        }
                        *value = self.residual[row] / diagonal;
                    }
                    Ok(())
                })
            },
        )?;
        Ok(self.preconditioned.dot(&self.residual))
    }

    fn solve_loaded(
        &mut self,
        operator: &PressureOperator<'_>,
        #[cfg(feature = "accepted-pressure-warm-start")] initial_pressure: Option<&[f64]>,
        dt: f64,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, PressureError> {
        if self.rhs.len() != operator.geometry().cell_len() {
            return Err(OperatorError::LengthMismatch.into());
        }
        let start = std::mem::take(&mut self.start);
        validate_pressure_settings(dt, settings)?;
        if cancelled() {
            return Err(PressureError::Cancelled { iterations: 0 });
        }
        let blocks = operator.sums_in_blocks();
        check_rhs_compatibility(operator, &self.rhs, blocks)?;
        if start == Start::Earlier {
            let gauge = operator.has_gauge().then(|| self.sealed_reference());
            let (rhs, product) = (&self.rhs, &mut self.product);
            fit_start(operator, rhs, &mut self.pressure, product, gauge)?;
        }
        #[cfg(feature = "accepted-pressure-warm-start")]
        if let Some(initial) = initial_pressure {
            operator.validate_cells(initial)?;
            if !operator.has_gauge() || initial[0] != 0.0 {
                return Err(PressureError::InvalidInitialPressure);
            }
            self.pressure.copy_from_slice(initial);
        } else if start != Start::Earlier {
            self.pressure.fill(0.0);
        }
        #[cfg(not(feature = "accepted-pressure-warm-start"))]
        if start != Start::Earlier {
            self.pressure.fill(0.0);
        }
        let threshold = pressure_threshold(&self.rhs, settings, blocks)?;
        let accepted = |report: PressureReport| {
            report.true_residual_l2 <= threshold
                && report.predicted_divergence_max <= settings.divergence_limit
        };
        let mut report = self.true_report(operator, dt, 0)?;
        if accepted(report) || start.suffices(report, settings) {
            return Ok(report);
        }
        if settings.max_iterations == 0 {
            return Err(PressureError::IterationLimit {
                iterations: 0,
                residual_max: report.true_residual_max,
            });
        }
        if let Some(hierarchy) = &mut self.multigrid {
            hierarchy.prepare(operator)?;
        }
        self.residual.copy_from_slice(&self.product);
        let gauge = operator.has_gauge().then(|| self.sealed_reference());
        // A non-leading reference stays zero through every vector update
        // because both the direction and operator product are zero there.
        let first = usize::from(gauge == Some(0));
        let mut rz = self.precondition(operator)?;
        self.preconditioned.copy_to(&mut self.direction);
        let mut stall = Stall::default();
        for iteration in 1..=settings.max_iterations {
            if cancelled() {
                return Err(PressureError::Cancelled {
                    iterations: iteration - 1,
                });
            }
            operator.apply_full(&self.direction, &mut self.product)?;
            if let Some(cell) = gauge {
                self.product[cell] = 0.0;
            }
            let curvature = self.dot(&self.direction, &self.product);
            if !curvature.is_finite() || curvature <= 0.0 || !rz.is_finite() || rz <= 0.0 {
                return Err(PressureError::Breakdown { iteration });
            }
            let alpha = rz / curvature;
            if !alpha.is_finite() {
                return Err(PressureError::Breakdown { iteration });
            }
            crate::parallel::for_each_pair_mut(
                &mut self.pressure[first..],
                &mut self.residual[first..],
                first,
                |i, pressure, residual| {
                    let i = i + first;
                    *pressure += alpha * self.direction[i];
                    *residual -= alpha * self.product[i];
                },
            );
            let recursive_l2 = self.dot(&self.residual, &self.residual).sqrt();
            let candidate = recursive_l2 <= threshold;
            // Checking true residuals must not discard conjugate directions
            // solely because the physical divergence needs more iterations.
            // Replace/restart when the recursive linear candidate is rejected.
            let mut replaced = false;
            if candidate || iteration == settings.max_iterations {
                report = self.true_report(operator, dt, iteration)?;
                if accepted(report) {
                    return Ok(report);
                }
                if self.multigrid.is_some() {
                    stall.check(report)?;
                }
                // Seeded and multigrid PCG both use a reduced system. A full
                // residual rejection caused only by the excluded gauge row is
                // not recurrence drift: restarting here can discard every
                // useful conjugate direction before the gauge row converges.
                // Full residual/divergence acceptance above remains unchanged;
                // preserve the reference cold recurrence exactly.
                #[cfg(feature = "accepted-pressure-warm-start")]
                let seeded = initial_pressure.is_some();
                #[cfg(not(feature = "accepted-pressure-warm-start"))]
                let seeded = false;
                let replacement_l2 =
                    if let Some(cell) = gauge.filter(|_| seeded || self.multigrid.is_some()) {
                        self.product[cell] = 0.0;
                        residual_l2(&self.product[first..], blocks)
                    } else {
                        report.true_residual_l2
                    };
                if replacement_l2 > threshold {
                    self.residual.copy_from_slice(&self.product);
                    replaced = true;
                }
            }
            if iteration == settings.max_iterations {
                return Err(PressureError::IterationLimit {
                    iterations: iteration,
                    residual_max: report.true_residual_max,
                });
            }
            let next_rz = self.precondition(operator)?;
            if !next_rz.is_finite() || next_rz <= 0.0 {
                return Err(PressureError::Breakdown { iteration });
            }
            if replaced {
                self.preconditioned.copy_to(&mut self.direction);
            } else {
                let beta = next_rz / rz;
                crate::parallel::for_each_mut(
                    &mut self.direction[first..],
                    first,
                    |i, direction| {
                        *direction = self.preconditioned.get(i + first) + beta * *direction;
                    },
                );
            }
            rz = next_rz;
        }
        // Nonempty iteration range returns success or a typed failure above.
        Err(PressureError::IterationLimit {
            iterations: settings.max_iterations,
            residual_max: report.true_residual_max,
        })
    }
}

#[cfg(test)]
mod comparison_tests {
    use super::*;

    #[cfg(feature = "parallel")]
    #[test]
    fn block_sums_do_not_depend_on_the_thread_count() {
        let term = |i: usize| (((i * 7919) % 1009) as f64 - 504.) / 3. * 10f64.powi((i % 9) as i32);
        for count in [0, 1, 4096, 4097, 300_000, 1_500_000] {
            let sum = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| block_sum(count, term))
            };
            assert_eq!(sum(1).to_bits(), sum(4).to_bits());
            let scale = compensated_sum((0..count).map(|i| term(i).abs()));
            let error = sum(1) - compensated_sum((0..count).map(term));
            assert!(
                error.abs() <= 4. * f64::EPSILON * scale,
                "{count}: {error:e}"
            );
        }
    }

    #[cfg(all(feature = "parallel", target_has_atomic = "64"))]
    #[test]
    fn tiled_sgs_matches_serial_bits_across_boundaries_gauge_and_free_surfaces() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let check = |operator: &PressureOperator<'_>| {
            let grid = operator.geometry();
            let n = grid.cell_len();
            let mut serial = PressureWorkspace::with_implementation(
                grid,
                n * 48,
                PressureImplementation::SymmetricGaussSeidelPcgV1,
            )
            .unwrap();
            let mut parallel = PressureWorkspace::with_implementation(
                grid,
                n * 48,
                PressureImplementation::SymmetricGaussSeidelPcgV1,
            )
            .unwrap();
            serial.preconditioned = Preconditioned::Serial(allocate(n).unwrap());
            assert!(matches!(
                parallel.preconditioned,
                Preconditioned::Wavefront(_)
            ));
            for repeat in 0..2 {
                for i in 0..n {
                    let r = if operator.is_wet(i) {
                        ((i * 17 + repeat * 29) % 113) as f64 / 113.0 - 0.5
                    } else {
                        0.0
                    };
                    serial.residual[i] = r;
                    parallel.residual[i] = r;
                }
                // Exercise the original lexicographic sweep directly; avoid
                // invoking the wavefront path from this reference call.
                let reference_pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .build()
                    .unwrap();
                let expected = reference_pool
                    .install(|| serial.precondition_sgs(operator))
                    .unwrap();
                let actual = pool
                    .install(|| parallel.precondition_sgs(operator))
                    .unwrap();
                assert_eq!(actual.to_bits(), expected.to_bits());
                for i in 0..n {
                    assert_eq!(
                        parallel.preconditioned.get(i).to_bits(),
                        serial.preconditioned.get(i).to_bits(),
                        "cell {i}, repetition {repeat}"
                    );
                }
            }
        };
        let grid = GridGeometry::new([35, 32, 31], [0.04, 0.07, 0.13], [0.0; 3]).unwrap();
        check(&PressureOperator::new(&grid, 1.3).unwrap());
        for axis in crate::Axis::ALL {
            let surface = crate::SlabFreeSurface::new(
                grid.clone(),
                axis,
                17,
                crate::VolumeStamp { id: 0, version: 0 },
            )
            .unwrap();
            check(&PressureOperator::with_free_surface(&grid, 1.3, &surface).unwrap());
        }
        let grid = GridGeometry::new([1, 129, 257], [0.05; 3], [0.0; 3]).unwrap();
        check(&PressureOperator::new(&grid, 1.0).unwrap());
        let grid = GridGeometry::new([1, 1, 32769], [0.05; 3], [0.0; 3]).unwrap();
        check(&PressureOperator::new(&grid, 1.0).unwrap());
    }

    #[test]
    fn sgs_matches_independently_assembled_triangular_system() {
        // 2x2x1 uniform grid, eliminate cell0: A=[[2,0,-1],[0,2,-1],[-1,-1,2]].
        // r=[2,4,6]: forward y=[1,2,4.5], reverse z=[3.25,4.25,4.5].
        let g = GridGeometry::new([2, 2, 1], [1.0; 3], [0.0; 3]).unwrap();
        let op = PressureOperator::new(&g, 1.0).unwrap();
        let mut ws = PressureWorkspace::with_implementation(
            &g,
            192,
            PressureImplementation::SymmetricGaussSeidelPcgV1,
        )
        .unwrap();
        ws.residual.copy_from_slice(&[-12.0, 2.0, 4.0, 6.0]);
        let rz = ws.precondition(&op).unwrap();
        let mut values = [0.0; 4];
        ws.preconditioned.copy_to(&mut values);
        assert_eq!(values, [0.0, 3.25, 4.25, 4.5]);
        assert_eq!(rz, 50.5);
    }
}
