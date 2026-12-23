//! Serial cell-centered ideal-gas Euler with atomic publication.
use crate::{Axis, GridGeometry};
use std::{fmt, mem::size_of, time::Instant};

mod hllc;
mod mixture;
pub use mixture::{
    GasMixtureFace, GasMixtureProperties, GasMixtureSimulation, GasMixtureView, GasSpeciesBalance,
};

/// Conservative cell averages: rho, mx, my, mz, total energy density (SI).
pub type ConservativeState = [f64; 5];
pub const COMPRESSIBLE_METHOD: &str = "llf-euler-periodic-v1";
const BOUNDARY_METHOD: &str = "llf-euler-cartesian-boundaries-v1";
const MAX_RETRIES: u8 = 8;

/// Boundary condition on one whole Cartesian face of the ideal-gas domain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CompressibleFace {
    /// Connect to the opposite face, which must also be periodic.
    Periodic,
    /// Reflect normal momentum at a stationary, impermeable slip wall.
    SlipWall,
    /// Use the adjacent interior state as the exterior state.
    Extrapolated,
    /// Use this fixed exterior state with the simulation's ideal-gas EOS.
    Reservoir(ConservativeState),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressibleStage {
    Initialization,
    Preflight,
    Cfl,
    Candidate,
    Diagnostics,
    Publication,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressibleCause {
    Nonfinite,
    NonpositiveDensity,
    NegativeSpeciesDensity,
    NonpositiveInternalEnergy,
    InvalidThermodynamics,
    Arithmetic,
}

/// Context of an EOS, candidate or reduction failure. Components use U order,
/// followed by the partial densities for a species-resolved simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressibleFailure {
    pub stage: CompressibleStage,
    pub cell: Option<usize>,
    pub component: Option<usize>,
    pub cause: CompressibleCause,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CompressibleError {
    InvalidParameter {
        name: &'static str,
    },
    UnmatchedPeriodicFaces {
        axis: Axis,
    },
    InvalidReservoir {
        axis: Axis,
        upper: bool,
        failure: CompressibleFailure,
    },
    StateLength {
        expected: usize,
        actual: usize,
    },
    InvalidReservoirComposition {
        axis: Axis,
        upper: bool,
        expected: usize,
        actual: usize,
    },
    InvalidState(CompressibleFailure),
    CapacityOverflow,
    BufferLimit {
        required: usize,
        limit: usize,
    },
    Allocation,
    Arithmetic(CompressibleFailure),
    Cancelled(CompressibleCheckpoint),
    NonadvancingTime {
        time: f64,
        dt: f64,
    },
    GenerationOverflow,
    RetryExhausted {
        attempts: u8,
        last_dt: f64,
        last: CompressibleFailure,
    },
}

impl fmt::Display for CompressibleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "compressible Euler: {self:?}")
    }
}
impl std::error::Error for CompressibleError {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressiblePrimitive {
    pub density: f64,
    pub velocity: [f64; 3],
    pub pressure: f64,
    pub internal_energy_density: f64,
    pub temperature: f64,
    pub sound_speed: f64,
}

/// Constant calorically perfect gas. No floors or pressure gauge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdealGas {
    gamma: f64,
    gas_constant: f64,
    cv: f64,
}

fn failure(
    stage: CompressibleStage,
    cell: Option<usize>,
    component: Option<usize>,
    cause: CompressibleCause,
) -> CompressibleFailure {
    CompressibleFailure {
        stage,
        cell,
        component,
        cause,
    }
}

impl IdealGas {
    pub fn new(gamma: f64, gas_constant: f64) -> Result<Self, CompressibleError> {
        if !gamma.is_finite() || gamma <= 1.0 {
            return Err(CompressibleError::InvalidParameter { name: "gamma" });
        }
        if !gas_constant.is_finite() || gas_constant <= 0.0 {
            return Err(CompressibleError::InvalidParameter {
                name: "gas_constant",
            });
        }
        let cv = gas_constant / (gamma - 1.0);
        if !cv.is_finite() || cv <= 0.0 {
            return Err(CompressibleError::InvalidParameter { name: "cv" });
        }
        Ok(Self {
            gamma,
            gas_constant,
            cv,
        })
    }
    pub fn gamma(self) -> f64 {
        self.gamma
    }
    pub fn gas_constant(self) -> f64 {
        self.gas_constant
    }
    pub fn cv(self) -> f64 {
        self.cv
    }

    pub fn primitive(
        self,
        u: ConservativeState,
    ) -> Result<CompressiblePrimitive, CompressibleError> {
        self.derive(u, CompressibleStage::Initialization, None)
            .map_err(CompressibleError::InvalidState)
    }

    fn derive(
        self,
        u: ConservativeState,
        stage: CompressibleStage,
        cell: Option<usize>,
    ) -> Result<CompressiblePrimitive, CompressibleFailure> {
        let (velocity, internal_energy_density) = mechanical_state(u, stage, cell)?;
        let pressure = (self.gamma - 1.0) * internal_energy_density;
        let temperature = pressure / (u[0] * self.gas_constant);
        let sound_squared = self.gamma * pressure / u[0];
        let sound_speed = sound_squared.sqrt();
        if [pressure, temperature, sound_squared, sound_speed]
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.0)
            || !(u[0] * self.gas_constant).is_finite()
        {
            return Err(failure(
                stage,
                cell,
                Some(4),
                CompressibleCause::InvalidThermodynamics,
            ));
        }
        Ok(CompressiblePrimitive {
            density: u[0],
            velocity,
            pressure,
            internal_energy_density,
            temperature,
            sound_speed,
        })
    }

    pub fn conservative(
        self,
        density: f64,
        velocity: [f64; 3],
        pressure: f64,
    ) -> Result<ConservativeState, CompressibleError> {
        if !pressure.is_finite() || pressure <= 0.0 {
            return Err(CompressibleError::InvalidParameter { name: "pressure" });
        }
        if velocity.iter().any(|v| !v.is_finite()) {
            return Err(CompressibleError::InvalidParameter { name: "velocity" });
        }
        let momentum: [f64; 3] = velocity.map(|v| density * v);
        let energy = pressure / (self.gamma - 1.0)
            + 0.5
                * (momentum[0] * velocity[0]
                    + momentum[1] * velocity[1]
                    + momentum[2] * velocity[2]);
        let u = [density, momentum[0], momentum[1], momentum[2], energy];
        self.primitive(u)?;
        Ok(u)
    }

    /// Flux through a unit Cartesian normal. `positive=false` reverses it.
    pub fn physical_flux(
        self,
        u: ConservativeState,
        axis: Axis,
        positive: bool,
    ) -> Result<ConservativeState, CompressibleError> {
        let p = self.primitive(u)?;
        let mut flux = flux(u, p.velocity[axis.index()], p.pressure, axis.index());
        if flux.iter().any(|v| !v.is_finite()) {
            return Err(CompressibleError::Arithmetic(failure(
                CompressibleStage::Candidate,
                None,
                None,
                CompressibleCause::Arithmetic,
            )));
        }
        if !positive {
            flux = flux.map(|v| -v);
        }
        Ok(flux)
    }
}

#[inline(always)]
fn mechanical_state(
    u: ConservativeState,
    stage: CompressibleStage,
    cell: Option<usize>,
) -> Result<([f64; 3], f64), CompressibleFailure> {
    for (component, value) in u.iter().enumerate() {
        if !value.is_finite() {
            return Err(failure(
                stage,
                cell,
                Some(component),
                CompressibleCause::Nonfinite,
            ));
        }
    }
    if u[0] <= 0.0 {
        return Err(failure(
            stage,
            cell,
            Some(0),
            CompressibleCause::NonpositiveDensity,
        ));
    }
    let velocity: [f64; 3] = std::array::from_fn(|d| u[d + 1] / u[0]);
    let kinetic = 0.5 * (u[1] * velocity[0] + u[2] * velocity[1] + u[3] * velocity[2]);
    let internal_energy_density = u[4] - kinetic;
    if !kinetic.is_finite()
        || !internal_energy_density.is_finite()
        || velocity.iter().any(|v| !v.is_finite())
    {
        return Err(failure(stage, cell, Some(4), CompressibleCause::Arithmetic));
    }
    if internal_energy_density <= 0.0 {
        return Err(failure(
            stage,
            cell,
            Some(4),
            CompressibleCause::NonpositiveInternalEnergy,
        ));
    }
    Ok((velocity, internal_energy_density))
}

fn flux(u: ConservativeState, normal: f64, pressure: f64, axis: usize) -> ConservativeState {
    let mut f = u.map(|v| v * normal);
    f[axis + 1] += pressure;
    f[4] += pressure * normal;
    f
}

#[derive(Clone, Copy, Default)]
struct FluxPrimitive {
    velocity: [f64; 3],
    pressure: f64,
    sound_speed: f64,
}

impl FluxPrimitive {
    fn signal_speed(self, axis: usize) -> f64 {
        self.velocity[axis].abs() + self.sound_speed
    }
}

#[derive(Clone, Copy)]
enum ExteriorFace {
    SlipWall,
    Extrapolated,
    Reservoir(ConservativeState, FluxPrimitive),
}

impl ExteriorFace {
    fn ghost(
        self,
        mut state: ConservativeState,
        mut primitive: FluxPrimitive,
        axis: usize,
    ) -> (ConservativeState, FluxPrimitive) {
        match self {
            Self::SlipWall => {
                state[axis + 1] = -state[axis + 1];
                primitive.velocity[axis] = -primitive.velocity[axis];
                (state, primitive)
            }
            Self::Extrapolated => (state, primitive),
            Self::Reservoir(state, primitive) => (state, primitive),
        }
    }
}

fn prepare_exterior<F>(
    faces: [[F; 2]; 3],
    mut prepare: impl FnMut(F, Axis, usize) -> Result<Option<ExteriorFace>, CompressibleError>,
) -> Result<[Option<[ExteriorFace; 2]>; 3], CompressibleError> {
    let mut exterior = [None; 3];
    for (axis, [lower, upper]) in Axis::ALL.into_iter().zip(faces) {
        exterior[axis.index()] = match (prepare(lower, axis, 0)?, prepare(upper, axis, 1)?) {
            (None, None) => None,
            (Some(lower), Some(upper)) => Some([lower, upper]),
            _ => return Err(CompressibleError::UnmatchedPeriodicFaces { axis }),
        };
    }
    Ok(exterior)
}

impl From<CompressiblePrimitive> for FluxPrimitive {
    fn from(p: CompressiblePrimitive) -> Self {
        Self {
            velocity: p.velocity,
            pressure: p.pressure,
            sound_speed: p.sound_speed,
        }
    }
}

/// Deterministic cooperative checkpoints; no hard latency bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressibleCheckpoint {
    pub stage: CompressibleStage,
    /// Zero for preflight; candidate attempts are numbered 1..=9.
    pub attempt: u8,
    pub cell: Option<usize>,
}

fn checkpoint(
    cancel: &mut impl FnMut(CompressibleCheckpoint) -> bool,
    stage: CompressibleStage,
    attempt: u8,
    cell: Option<usize>,
) -> Result<(), CompressibleError> {
    let point = CompressibleCheckpoint {
        stage,
        attempt,
        cell,
    };
    if cancel(point) {
        Err(CompressibleError::Cancelled(point))
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressibleDiagnostics {
    /// Compensated volume-integrated U, in the declared SI unit system.
    pub totals: ConservativeState,
    pub min_density: f64,
    pub min_pressure: f64,
    pub min_internal_energy_density: f64,
    pub min_temperature: f64,
    pub max_speed: f64,
    pub max_mach: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompressibleStepReport<Eos = IdealGas> {
    pub requested_dt: f64,
    pub accepted_dt: f64,
    pub time: f64,
    pub generation: u64,
    /// max over cells of sum of incident alpha / spacing (two faces per axis).
    pub incident_acoustic_rate: f64,
    /// Explicit timestep bound including enabled species diffusion.
    pub cfl_bound: f64,
    pub controlling_cell: usize,
    pub diagnostics: CompressibleDiagnostics,
    /// Signed outward transfer during this accepted step in integrated U units.
    /// Indexed by X/Y/Z, then lower/upper. Periodic seams have no exterior transfer.
    pub boundary_transfer: [[ConservativeState; 2]; 3],
    /// Change in integrated U plus the sum of outward boundary transfers.
    pub ledger_residual: ConservativeState,
    /// Current totals minus initialization totals, including physical exchange.
    pub initial_total_drift: ConservativeState,
    pub attempts: u8,
    pub rejections: u8,
    pub last_rejection: Option<CompressibleFailure>,
    /// Faces using LLF instead of HLLC in the accepted attempt.
    pub flux_fallbacks: u64,
    pub method: &'static str,
    pub eos: Eos,
    pub counts: [usize; 3],
    pub spacing: [f64; 3],
    pub origin: [f64; 3],
    pub managed_capacity_bytes: usize,
    /// Host monotonic elapsed observation; distinct from simulated time.
    pub host_step_seconds: f64,
    /// Accumulated candidate flux/update time, including rejected attempts.
    pub host_kernel_seconds: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct CompressibleView<'a> {
    pub geometry: &'a GridGeometry,
    pub eos: IdealGas,
    pub conservative: &'a [ConservativeState],
    pub time: f64,
    pub generation: u64,
    pub diagnostics: CompressibleDiagnostics,
    pub last_report: Option<&'a CompressibleStepReport>,
}

/// Owns accepted state and bounded reusable scratch. Failed calls publish nothing.
pub struct CompressibleSimulation {
    core: EulerSimulation<IdealGas>,
}

struct EulerSimulation<Gas: GasModel> {
    grid: GridGeometry,
    gas: Gas,
    cfl: f64,
    diffusion_rate: f64,
    // None denotes a periodic axis with a single shared seam.
    exterior: [Option<[ExteriorFace; 2]>; 3],
    accepted: Vec<ConservativeState>,
    candidate: Vec<ConservativeState>,
    flux_primitives: Vec<FluxPrimitive>,
    rates: Vec<f64>,
    bytes: usize,
    time: f64,
    generation: u64,
    diagnostics: CompressibleDiagnostics,
    initial_totals: ConservativeState,
    last_report: Option<CompressibleStepReport<Gas::Properties>>,
}

#[derive(Clone, Copy)]
enum CellBuffer {
    Accepted,
    Candidate,
}

enum TransportFace {
    Interior {
        left: usize,
        right: usize,
        densities: [f64; 2],
        pressures: [f64; 2],
    },
    Open {
        cell: usize,
        axis: usize,
        side: usize,
        reservoir: bool,
    },
}

#[derive(Clone, Copy)]
struct FluxScale {
    spacing: f64,
    dt: f64,
    volume: f64,
}

struct CandidateFluxes {
    boundary_transfer: [[ConservativeState; 2]; 3],
    fallbacks: u64,
}

/// Owns model-specific thermodynamics and any additional conserved fields.
/// Candidate hooks can modify scratch only. The shared solver controls retries
/// and calls publish after every field and diagnostic has passed.
trait GasModel {
    type Properties: Clone;

    fn properties(&self) -> Self::Properties;
    fn method(&self, periodic: bool) -> &'static str;
    fn primitive(
        &self,
        state: ConservativeState,
        buffer: CellBuffer,
        stage: CompressibleStage,
        cell: usize,
    ) -> Result<CompressiblePrimitive, CompressibleFailure>;
    fn allocated_bytes(&self) -> usize {
        0
    }
    fn diffusion_rate(&self, _: &GridGeometry) -> f64 {
        0.0
    }
    fn uses_hllc_flux(&self) -> bool {
        false
    }
    fn reset_candidate(&mut self) {}
    /// Return the shared diffusive energy flux in W/m² when enabled.
    fn transport(
        &mut self,
        _: TransportFace,
        _: SpeciesTransport,
        _: FluxScale,
    ) -> Result<Option<f64>, CompressibleError> {
        Ok(None)
    }
    fn advance_cell(
        &mut self,
        _: usize,
        _: f64,
        _: f64,
        _: &mut ConservativeState,
    ) -> Result<(), CompressibleError> {
        Ok(())
    }
    fn finalize_candidate(&mut self) -> Result<(), CompressibleError> {
        Ok(())
    }
    fn publish(&mut self) {}
}

impl GasModel for IdealGas {
    type Properties = Self;

    fn properties(&self) -> Self::Properties {
        *self
    }
    fn method(&self, periodic: bool) -> &'static str {
        if periodic {
            COMPRESSIBLE_METHOD
        } else {
            BOUNDARY_METHOD
        }
    }
    fn primitive(
        &self,
        state: ConservativeState,
        _: CellBuffer,
        stage: CompressibleStage,
        cell: usize,
    ) -> Result<CompressiblePrimitive, CompressibleFailure> {
        self.derive(state, stage, Some(cell))
    }
}

fn reserve<T: Clone>(n: usize, value: T) -> Result<Vec<T>, CompressibleError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| CompressibleError::Allocation)?;
    v.resize(n, value);
    Ok(v)
}

fn euler_payload(cell_count: usize) -> Result<usize, CompressibleError> {
    cell_count
        .checked_mul(
            2 * size_of::<ConservativeState>() + size_of::<FluxPrimitive>() + size_of::<f64>(),
        )
        .ok_or(CompressibleError::CapacityOverflow)
}

fn check_payload(required: usize, limit: usize) -> Result<(), CompressibleError> {
    if required > limit {
        return Err(CompressibleError::BufferLimit { required, limit });
    }
    Ok(())
}

fn check_cfl(cfl: f64) -> Result<(), CompressibleError> {
    if !cfl.is_finite() || cfl <= 0.0 || cfl > 0.5 {
        return Err(CompressibleError::InvalidParameter { name: "cfl" });
    }
    Ok(())
}

fn capacity_bytes(buffers: &[(usize, usize)]) -> Result<usize, CompressibleError> {
    buffers
        .iter()
        .try_fold(0usize, |sum, &(count, size)| {
            count.checked_mul(size).and_then(|v| sum.checked_add(v))
        })
        .ok_or(CompressibleError::CapacityOverflow)
}

impl CompressibleSimulation {
    /// Construct a uniform accepted state at t=0. Payload cap covers two U
    /// buffers, flux primitives and incident rates, excluding caller data,
    /// stack and allocator/RSS.
    pub fn new(
        grid: GridGeometry,
        eos: IdealGas,
        cfl: f64,
        payload_limit: usize,
        uniform: ConservativeState,
    ) -> Result<Self, CompressibleError> {
        eos.primitive(uniform)?;
        Self::from_fn(grid, eos, cfl, payload_limit, |_, _| uniform)
    }

    /// Construct nonuniform conservative cell averages at t=0/generation=0.
    /// No owner escapes until all fields and diagnostics are admissible.
    pub fn from_fn(
        grid: GridGeometry,
        eos: IdealGas,
        cfl: f64,
        payload_limit: usize,
        initial: impl FnMut([usize; 3], [f64; 3]) -> ConservativeState,
    ) -> Result<Self, CompressibleError> {
        Self::from_fn_with_boundaries(
            grid,
            eos,
            cfl,
            payload_limit,
            [[CompressibleFace::Periodic; 2]; 3],
            initial,
        )
    }

    /// Construct cell averages with immutable whole-face conditions.
    /// Pairs are ordered X/Y/Z, each with lower then upper. A periodic
    /// declaration must be matched, and reservoirs must satisfy the gas EOS.
    pub fn from_fn_with_boundaries(
        grid: GridGeometry,
        eos: IdealGas,
        cfl: f64,
        payload_limit: usize,
        faces: [[CompressibleFace; 2]; 3],
        mut initial: impl FnMut([usize; 3], [f64; 3]) -> ConservativeState,
    ) -> Result<Self, CompressibleError> {
        check_cfl(cfl)?;
        let exterior = prepare_exterior(faces, |face, axis, side| {
            Ok(match face {
                CompressibleFace::Periodic => None,
                CompressibleFace::SlipWall => Some(ExteriorFace::SlipWall),
                CompressibleFace::Extrapolated => Some(ExteriorFace::Extrapolated),
                CompressibleFace::Reservoir(state) => {
                    let primitive = eos
                        .derive(state, CompressibleStage::Initialization, None)
                        .map_err(|failure| CompressibleError::InvalidReservoir {
                            axis,
                            upper: side == 1,
                            failure,
                        })?;
                    Some(ExteriorFace::Reservoir(state, primitive.into()))
                }
            })
        })?;
        let core = EulerSimulation::new(grid, eos, exterior, cfl, payload_limit, |_, _, p, x| {
            Ok(initial(p, x))
        })?;
        Ok(Self { core })
    }
    pub fn allocated_bytes(&self) -> usize {
        self.core.bytes
    }
    pub fn cfl(&self) -> f64 {
        self.core.cfl
    }
    /// Active whole-face configuration, in X/Y/Z and lower/upper order.
    pub fn boundaries(&self) -> [[CompressibleFace; 2]; 3] {
        self.core.exterior.map(|pair| {
            pair.map_or([CompressibleFace::Periodic; 2], |pair| {
                pair.map(|face| match face {
                    ExteriorFace::SlipWall => CompressibleFace::SlipWall,
                    ExteriorFace::Extrapolated => CompressibleFace::Extrapolated,
                    ExteriorFace::Reservoir(state, _) => CompressibleFace::Reservoir(state),
                })
            })
        })
    }
    pub fn view(&self) -> CompressibleView<'_> {
        CompressibleView {
            geometry: &self.core.grid,
            eos: self.core.gas,
            conservative: &self.core.accepted,
            time: self.core.time,
            generation: self.core.generation,
            diagnostics: self.core.diagnostics,
            last_report: self.core.last_report.as_ref(),
        }
    }

    /// Replace the complete state and initial budget at a finite nonnegative
    /// clock. Success increments generation and clears the last step report.
    pub fn initialize(
        &mut self,
        state: &[ConservativeState],
        time: f64,
    ) -> Result<(), CompressibleError> {
        if state.len() != self.core.accepted.len() {
            return Err(CompressibleError::StateLength {
                expected: self.core.accepted.len(),
                actual: state.len(),
            });
        }
        let [nx, ny, _] = self.core.grid.counts();
        self.initialize_with(time, |p, _| state[p[0] + nx * (p[1] + ny * p[2])])
    }

    /// Callback supplies conservative cell averages; no allocation during calls.
    pub fn initialize_with(
        &mut self,
        time: f64,
        mut state: impl FnMut([usize; 3], [f64; 3]) -> ConservativeState,
    ) -> Result<(), CompressibleError> {
        if !time.is_finite() || time < 0.0 {
            return Err(CompressibleError::InvalidParameter { name: "time" });
        }
        let generation = self
            .core
            .generation
            .checked_add(1)
            .ok_or(CompressibleError::GenerationOverflow)?;
        let [nx, ny, nz] = self.core.grid.counts();
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let p = [x, y, z];
                    let i = self.core.grid.cell_unchecked(p);
                    let u = state(
                        p,
                        self.core
                            .grid
                            .cell_position(p)
                            .expect("validated loop coordinates"),
                    );
                    self.core
                        .gas
                        .derive(u, CompressibleStage::Initialization, Some(i))
                        .map_err(CompressibleError::InvalidState)?;
                    self.core.candidate[i] = u;
                }
            }
        }
        let diagnostics = diagnose(
            &self.core.candidate,
            &self.core.gas,
            CellBuffer::Candidate,
            self.core.grid.cell_volume(),
            CompressibleStage::Initialization,
            0,
            &mut |_| false,
        )?;
        std::mem::swap(&mut self.core.accepted, &mut self.core.candidate);
        self.core.time = time;
        self.core.generation = generation;
        self.core.diagnostics = diagnostics;
        self.core.initial_totals = diagnostics.totals;
        self.core.last_report = None;
        Ok(())
    }

    /// Evolve and atomically publish one accepted step.
    pub fn step(
        &mut self,
        requested_dt: f64,
        cancel: impl FnMut(CompressibleCheckpoint) -> bool,
    ) -> Result<CompressibleStepReport, CompressibleError> {
        self.core.step(requested_dt, cancel)
    }
}

impl<Gas: GasModel> EulerSimulation<Gas> {
    fn new(
        grid: GridGeometry,
        mut gas: Gas,
        exterior: [Option<[ExteriorFace; 2]>; 3],
        cfl: f64,
        payload_limit: usize,
        mut initial: impl FnMut(
            &mut Gas,
            usize,
            [usize; 3],
            [f64; 3],
        ) -> Result<ConservativeState, CompressibleError>,
    ) -> Result<Self, CompressibleError> {
        let n = grid.cell_len();
        let required = euler_payload(n)?
            .checked_add(gas.allocated_bytes())
            .ok_or(CompressibleError::CapacityOverflow)?;
        check_payload(required, payload_limit)?;
        let diffusion_rate = gas.diffusion_rate(&grid);
        if !diffusion_rate.is_finite() {
            return Err(CompressibleError::InvalidParameter {
                name: "mass_diffusivity_m2_s for this grid",
            });
        }
        let mut accepted = reserve(n, [0.0; 5])?;
        let candidate = reserve(n, [0.0; 5])?;
        let flux_primitives = reserve(n, FluxPrimitive::default())?;
        let rates = reserve(n, 0.0)?;
        let bytes = capacity_bytes(&[
            (accepted.capacity(), size_of::<ConservativeState>()),
            (candidate.capacity(), size_of::<ConservativeState>()),
            (flux_primitives.capacity(), size_of::<FluxPrimitive>()),
            (rates.capacity(), size_of::<f64>()),
            (gas.allocated_bytes(), 1),
        ])?;
        check_payload(bytes, payload_limit)?;
        let [nx, ny, nz] = grid.counts();
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let coordinate = [x, y, z];
                    let cell = grid.cell_unchecked(coordinate);
                    accepted[cell] = initial(
                        &mut gas,
                        cell,
                        coordinate,
                        grid.cell_position(coordinate)
                            .expect("validated loop coordinates"),
                    )?;
                }
            }
        }
        let diagnostics = diagnose(
            &accepted,
            &gas,
            CellBuffer::Accepted,
            grid.cell_volume(),
            CompressibleStage::Initialization,
            0,
            &mut |_| false,
        )?;
        Ok(Self {
            grid,
            gas,
            cfl,
            diffusion_rate,
            exterior,
            accepted,
            candidate,
            flux_primitives,
            rates,
            bytes,
            time: 0.0,
            generation: 0,
            diagnostics,
            initial_totals: diagnostics.totals,
            last_report: None,
        })
    }
    /// dt is capped by actual incident-face CFL and halved on candidate failure.
    /// At most eight halvings (nine attempts), always from the accepted state.
    fn step(
        &mut self,
        requested_dt: f64,
        mut cancel: impl FnMut(CompressibleCheckpoint) -> bool,
    ) -> Result<CompressibleStepReport<Gas::Properties>, CompressibleError> {
        let started = Instant::now();
        if !requested_dt.is_finite() || requested_dt <= 0.0 {
            return Err(CompressibleError::InvalidParameter {
                name: "requested_dt",
            });
        }
        checkpoint(&mut cancel, CompressibleStage::Preflight, 0, None)?;
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(CompressibleError::GenerationOverflow)?;
        let (incident_acoustic_rate, controlling_cell) = self.incident_rates(&mut cancel)?;
        let periodic = self.exterior.iter().all(Option::is_none);
        let cfl_bound = self.cfl / (incident_acoustic_rate + self.diffusion_rate);
        if !cfl_bound.is_finite() || cfl_bound <= 0.0 {
            return Err(CompressibleError::Arithmetic(failure(
                CompressibleStage::Cfl,
                Some(controlling_cell),
                None,
                CompressibleCause::Arithmetic,
            )));
        }
        let mut dt = requested_dt.min(cfl_bound);
        let mut last_rejection = None;
        let mut host_kernel_seconds = 0.0;
        for attempt in 1..=MAX_RETRIES + 1 {
            checkpoint(&mut cancel, CompressibleStage::Candidate, attempt, None)?;
            let time = self.time + dt;
            if !time.is_finite() || time <= self.time {
                return Err(CompressibleError::NonadvancingTime {
                    time: self.time,
                    dt,
                });
            }
            let kernel_started = Instant::now();
            let updated = self.update(dt, attempt, &mut cancel);
            host_kernel_seconds += kernel_started.elapsed().as_secs_f64();
            let candidate = updated.and_then(|fluxes| {
                let diagnostics = diagnose(
                    &self.candidate,
                    &self.gas,
                    CellBuffer::Candidate,
                    self.grid.cell_volume(),
                    CompressibleStage::Diagnostics,
                    attempt,
                    &mut cancel,
                )?;
                self.gas.finalize_candidate()?;
                Ok((diagnostics, fluxes))
            });
            let (diagnostics, fluxes) = match candidate {
                Ok(candidate) => candidate,
                // Flux/divergence arithmetic does not depend on dt. Halving
                // cannot repair it, so it is a terminal operator failure.
                Err(CompressibleError::Arithmetic(cause))
                    if cause.stage == CompressibleStage::Candidate =>
                {
                    return Err(CompressibleError::Arithmetic(cause));
                }
                Err(
                    CompressibleError::InvalidState(cause) | CompressibleError::Arithmetic(cause),
                ) => {
                    if attempt == MAX_RETRIES + 1 {
                        return Err(CompressibleError::RetryExhausted {
                            attempts: attempt,
                            last_dt: dt,
                            last: cause,
                        });
                    }
                    last_rejection = Some(cause);
                    dt *= 0.5;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let ledger_residual = std::array::from_fn(|d| {
                let change = diagnostics.totals[d] - self.diagnostics.totals[d];
                if periodic {
                    return change;
                }
                let mut balance = Compensated::default();
                balance.add(change);
                for transfer in fluxes.boundary_transfer.iter().flatten() {
                    balance.add(transfer[d]);
                }
                balance.total()
            });
            let initial_total_drift =
                std::array::from_fn(|d| diagnostics.totals[d] - self.initial_totals[d]);
            if ledger_residual
                .iter()
                .chain(initial_total_drift.iter())
                .any(|v| !v.is_finite())
            {
                return Err(CompressibleError::Arithmetic(failure(
                    CompressibleStage::Diagnostics,
                    None,
                    None,
                    CompressibleCause::Arithmetic,
                )));
            }
            checkpoint(&mut cancel, CompressibleStage::Publication, attempt, None)?;
            let report = CompressibleStepReport {
                requested_dt,
                accepted_dt: dt,
                time,
                generation,
                incident_acoustic_rate,
                cfl_bound,
                controlling_cell,
                diagnostics,
                boundary_transfer: fluxes.boundary_transfer,
                ledger_residual,
                initial_total_drift,
                attempts: attempt,
                rejections: attempt - 1,
                last_rejection,
                flux_fallbacks: fluxes.fallbacks,
                method: self.gas.method(periodic),
                eos: self.gas.properties(),
                counts: self.grid.counts(),
                spacing: self.grid.spacing(),
                origin: self.grid.origin(),
                managed_capacity_bytes: self.bytes,
                host_step_seconds: started.elapsed().as_secs_f64(),
                host_kernel_seconds,
            };
            self.gas.publish();
            std::mem::swap(&mut self.accepted, &mut self.candidate);
            self.time = time;
            self.generation = generation;
            self.diagnostics = diagnostics;
            self.last_report = Some(report.clone());
            return Ok(report);
        }
        unreachable!("bounded attempts return on final rejection")
    }

    fn incident_rates(
        &mut self,
        cancel: &mut impl FnMut(CompressibleCheckpoint) -> bool,
    ) -> Result<(f64, usize), CompressibleError> {
        self.rates.fill(0.0);
        let counts = self.grid.counts();
        let spacing = self.grid.spacing();
        for (axis, dx) in spacing.into_iter().enumerate() {
            let exterior = &self.exterior[axis];
            let periodic = exterior.is_none();
            for (i, j) in forward_neighbors(counts, axis).enumerate() {
                checkpoint(cancel, CompressibleStage::Cfl, 0, Some(i))?;
                if axis == 0 {
                    // Derive the first cell of each X row, then each new right
                    // endpoint in turn. The wrap reuses the first cell, even
                    // on a singleton axis.
                    if i.is_multiple_of(counts[0]) {
                        self.flux_primitives[i] = self.derive_flux_primitive(i)?;
                    }
                    if j > i {
                        self.flux_primitives[j] = self.derive_flux_primitive(j)?;
                    }
                }
                if !periodic && j <= i {
                    continue;
                }
                let left = self.flux_primitives[i];
                let right = self.flux_primitives[j];
                let alpha = left.signal_speed(axis).max(right.signal_speed(axis));
                let rate = alpha / dx;
                self.rates[i] += rate;
                self.rates[j] += rate;
                if !rate.is_finite() || !self.rates[i].is_finite() || !self.rates[j].is_finite() {
                    return Err(CompressibleError::Arithmetic(failure(
                        CompressibleStage::Cfl,
                        Some(i),
                        None,
                        CompressibleCause::Arithmetic,
                    )));
                }
            }
            if let Some(pair) = exterior {
                for (side, face) in pair.iter().copied().enumerate() {
                    for i in exterior_cells(counts, axis, side) {
                        checkpoint(cancel, CompressibleStage::Cfl, 0, Some(i))?;
                        let inside = self.flux_primitives[i];
                        let (_, outside) = face.ghost(self.accepted[i], inside, axis);
                        self.rates[i] +=
                            inside.signal_speed(axis).max(outside.signal_speed(axis)) / dx;
                        if !self.rates[i].is_finite() {
                            return Err(CompressibleError::Arithmetic(failure(
                                CompressibleStage::Cfl,
                                Some(i),
                                None,
                                CompressibleCause::Arithmetic,
                            )));
                        }
                    }
                }
            }
        }
        let mut control = 0;
        for i in 1..self.rates.len() {
            if self.rates[i] > self.rates[control] {
                control = i;
            }
        }
        Ok((self.rates[control], control))
    }

    fn derive_flux_primitive(&self, cell: usize) -> Result<FluxPrimitive, CompressibleError> {
        let p = self
            .gas
            .primitive(
                self.accepted[cell],
                CellBuffer::Accepted,
                CompressibleStage::Cfl,
                cell,
            )
            .map_err(CompressibleError::InvalidState)?;
        Ok(p.into())
    }

    fn update(
        &mut self,
        dt: f64,
        attempt: u8,
        cancel: &mut impl FnMut(CompressibleCheckpoint) -> bool,
    ) -> Result<CandidateFluxes, CompressibleError> {
        // Accumulate dU/dt in candidate scratch, then update it in place.
        // Every retry starts from the same accepted U and its flux primitives.
        self.candidate.fill([0.0; 5]);
        self.gas.reset_candidate();
        let counts = self.grid.counts();
        let volume = self.grid.cell_volume();
        let use_hllc = self.gas.uses_hllc_flux();
        let mut fluxes = CandidateFluxes {
            boundary_transfer: [[[0.0; 5]; 2]; 3],
            fallbacks: 0,
        };
        for (axis, dx) in self.grid.spacing().into_iter().enumerate() {
            let scale = FluxScale {
                spacing: dx,
                dt,
                volume,
            };
            let exterior = &self.exterior[axis];
            let periodic = exterior.is_none();
            for (i, j) in forward_neighbors(counts, axis).enumerate() {
                checkpoint(cancel, CompressibleStage::Candidate, attempt, Some(i))?;
                if i == j || (!periodic && j < i) {
                    continue;
                }
                let ul = self.accepted[i];
                let ur = self.accepted[j];
                let pl = self.flux_primitives[i];
                let pr = self.flux_primitives[j];
                let (face_flux, transport) =
                    face_flux((ul, pl), (ur, pr), axis, use_hllc, &mut fluxes.fallbacks);
                for (d, shared) in face_flux.into_iter().enumerate() {
                    let rate = shared / dx;
                    self.candidate[i][d] -= rate;
                    self.candidate[j][d] += rate;
                    if !shared.is_finite()
                        || !rate.is_finite()
                        || !self.candidate[i][d].is_finite()
                        || !self.candidate[j][d].is_finite()
                    {
                        return Err(CompressibleError::Arithmetic(failure(
                            CompressibleStage::Candidate,
                            Some(i),
                            Some(d),
                            CompressibleCause::Arithmetic,
                        )));
                    }
                }
                if let Some(energy_flux) = self.gas.transport(
                    TransportFace::Interior {
                        left: i,
                        right: j,
                        densities: [ul[0], ur[0]],
                        pressures: [pl.pressure, pr.pressure],
                    },
                    transport,
                    scale,
                )? {
                    let rate = energy_flux / dx;
                    self.candidate[i][4] -= rate;
                    self.candidate[j][4] += rate;
                    if !self.candidate[i][4].is_finite() || !self.candidate[j][4].is_finite() {
                        return Err(CompressibleError::Arithmetic(failure(
                            CompressibleStage::Candidate,
                            Some(i),
                            Some(4),
                            CompressibleCause::Arithmetic,
                        )));
                    }
                }
            }
            if let Some(pair) = exterior {
                for (side, face) in pair.iter().copied().enumerate() {
                    let mut transfer = [Compensated::default(); 5];
                    for i in exterior_cells(counts, axis, side) {
                        checkpoint(cancel, CompressibleStage::Candidate, attempt, Some(i))?;
                        let inside = (self.accepted[i], self.flux_primitives[i]);
                        let outside = face.ghost(inside.0, inside.1, axis);
                        let (left, right) = if side == 0 {
                            (outside, inside)
                        } else {
                            (inside, outside)
                        };
                        let (positive_flux, transport) =
                            face_flux(left, right, axis, use_hllc, &mut fluxes.fallbacks);
                        let outward = if side == 0 {
                            positive_flux.map(|f| -f)
                        } else {
                            positive_flux
                        };
                        for (d, value) in outward.into_iter().enumerate() {
                            let rate = value / dx;
                            self.candidate[i][d] -= rate;
                            if !rate.is_finite() || !self.candidate[i][d].is_finite() {
                                return Err(CompressibleError::Arithmetic(failure(
                                    CompressibleStage::Candidate,
                                    Some(i),
                                    Some(d),
                                    CompressibleCause::Arithmetic,
                                )));
                            }
                            transfer[d].add((rate * dt) * volume);
                            if !transfer[d].total().is_finite() {
                                return Err(CompressibleError::Arithmetic(failure(
                                    CompressibleStage::Diagnostics,
                                    Some(i),
                                    Some(d),
                                    CompressibleCause::Arithmetic,
                                )));
                            }
                        }
                        if !matches!(face, ExteriorFace::SlipWall) {
                            self.gas.transport(
                                TransportFace::Open {
                                    cell: i,
                                    axis,
                                    side,
                                    reservoir: matches!(face, ExteriorFace::Reservoir(..)),
                                },
                                transport,
                                scale,
                            )?;
                        }
                    }
                    fluxes.boundary_transfer[axis][side] = transfer.map(Compensated::total);
                }
            }
        }
        for i in 0..self.accepted.len() {
            checkpoint(cancel, CompressibleStage::Candidate, attempt, Some(i))?;
            self.candidate[i] =
                std::array::from_fn(|d| self.accepted[i][d] + dt * self.candidate[i][d]);
            self.gas
                .advance_cell(i, dt, volume, &mut self.candidate[i])?;
            self.gas
                .primitive(
                    self.candidate[i],
                    CellBuffer::Candidate,
                    CompressibleStage::Candidate,
                    i,
                )
                .map_err(CompressibleError::InvalidState)?;
        }
        Ok(fluxes)
    }
}

#[derive(Clone, Copy)]
struct LlfTransport {
    left_speed: f64,
    right_speed: f64,
    alpha: f64,
}

impl LlfTransport {
    #[inline]
    fn flux(self, ul: f64, ur: f64, fl: f64, fr: f64) -> f64 {
        0.5 * fl + 0.5 * fr - (0.5 * self.alpha) * (ur - ul)
    }
}

#[derive(Clone, Copy)]
enum SpeciesTransport {
    Llf(LlfTransport),
    Hllc {
        from_left: bool,
        density: f64,
        mass_flux: f64,
    },
}

impl SpeciesTransport {
    fn advected(self, left: f64, right: f64) -> f64 {
        match self {
            Self::Llf(llf) => llf.flux(left, right, left * llf.left_speed, right * llf.right_speed),
            Self::Hllc {
                from_left,
                density,
                mass_flux,
            } => {
                let partial = if from_left { left } else { right };
                (partial / density) * mass_flux
            }
        }
    }
}

fn face_flux(
    left: (ConservativeState, FluxPrimitive),
    right: (ConservativeState, FluxPrimitive),
    axis: usize,
    use_hllc: bool,
    fallbacks: &mut u64,
) -> (ConservativeState, SpeciesTransport) {
    if use_hllc {
        if let Some(result) = hllc::hllc_flux(left, right, axis) {
            return result;
        }
        *fallbacks += 1;
    }
    let (flux, transport) = llf_flux(left, right, axis);
    (flux, SpeciesTransport::Llf(transport))
}

#[inline]
fn llf_flux(
    (ul, pl): (ConservativeState, FluxPrimitive),
    (ur, pr): (ConservativeState, FluxPrimitive),
    axis: usize,
) -> (ConservativeState, LlfTransport) {
    let transport = LlfTransport {
        left_speed: pl.velocity[axis],
        right_speed: pr.velocity[axis],
        alpha: pl.signal_speed(axis).max(pr.signal_speed(axis)),
    };
    let fl = flux(ul, pl.velocity[axis], pl.pressure, axis);
    let fr = flux(ur, pr.velocity[axis], pr.pressure, axis);
    (
        std::array::from_fn(|d| transport.flux(ul[d], ur[d], fl[d], fr[d])),
        transport,
    )
}

fn exterior_cells(counts: [usize; 3], axis: usize, side: usize) -> impl Iterator<Item = usize> {
    let stride = counts[..axis].iter().product::<usize>();
    let offset = side * (counts[axis] - 1) * stride;
    (0..counts.iter().product::<usize>())
        .step_by(stride * counts[axis])
        .flat_map(move |base| base + offset..base + offset + stride)
}

fn forward_neighbors(counts: [usize; 3], axis: usize) -> impl Iterator<Item = usize> {
    let stride = counts[..axis].iter().product::<usize>();
    let block = stride * counts[axis];
    // Each axis block advances by one plane and then joins its last plane
    // to its first. Enumerating gives the left cells in x-fast order.
    (0..counts.iter().product::<usize>())
        .step_by(block)
        .flat_map(move |base| (base + stride..base + block).chain(base..base + stride))
}

#[derive(Clone, Copy, Default)]
struct Compensated {
    sum: f64,
    correction: f64,
}
impl Compensated {
    fn add(&mut self, value: f64) {
        let next = self.sum + value;
        self.correction += if self.sum.abs() >= value.abs() {
            (self.sum - next) + value
        } else {
            (value - next) + self.sum
        };
        self.sum = next;
    }
    fn total(self) -> f64 {
        self.sum + self.correction
    }
}

fn diagnose(
    state: &[ConservativeState],
    gas: &impl GasModel,
    buffer: CellBuffer,
    volume: f64,
    stage: CompressibleStage,
    attempt: u8,
    cancel: &mut impl FnMut(CompressibleCheckpoint) -> bool,
) -> Result<CompressibleDiagnostics, CompressibleError> {
    let mut totals = [Compensated::default(); 5];
    let mut result = CompressibleDiagnostics {
        totals: [0.0; 5],
        min_density: f64::INFINITY,
        min_pressure: f64::INFINITY,
        min_internal_energy_density: f64::INFINITY,
        min_temperature: f64::INFINITY,
        max_speed: 0.0,
        max_mach: 0.0,
    };
    for (i, &u) in state.iter().enumerate() {
        checkpoint(cancel, stage, attempt, Some(i))?;
        let p = gas
            .primitive(u, buffer, stage, i)
            .map_err(CompressibleError::InvalidState)?;
        let speed = p.velocity[0].hypot(p.velocity[1]).hypot(p.velocity[2]);
        let mach = speed / p.sound_speed;
        if !speed.is_finite() || !mach.is_finite() {
            return Err(CompressibleError::Arithmetic(failure(
                stage,
                Some(i),
                None,
                CompressibleCause::Arithmetic,
            )));
        }
        result.min_density = result.min_density.min(p.density);
        result.min_pressure = result.min_pressure.min(p.pressure);
        result.min_internal_energy_density = result
            .min_internal_energy_density
            .min(p.internal_energy_density);
        result.min_temperature = result.min_temperature.min(p.temperature);
        result.max_speed = result.max_speed.max(speed);
        result.max_mach = result.max_mach.max(mach);
        for d in 0..5 {
            let weighted = u[d] * volume;
            totals[d].add(weighted);
            if !weighted.is_finite() || !totals[d].total().is_finite() {
                return Err(CompressibleError::Arithmetic(failure(
                    stage,
                    Some(i),
                    Some(d),
                    CompressibleCause::Arithmetic,
                )));
            }
        }
    }
    result.totals = totals.map(Compensated::total);
    Ok(result)
}
