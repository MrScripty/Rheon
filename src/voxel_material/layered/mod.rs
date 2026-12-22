//! Experimental 3D SST-2003m solver with persistent wall-normal layers.
//! A fixed normal inlet speed, a zero modified-pressure outlet, periodic span,
//! and a second wall, slip lid or pressure opening. The lower wall can
//! include one aligned backward-facing step.
mod advection;
mod balance;
mod closure;
mod coupled;
mod energy;
mod inlet;
mod ledge;
mod pressure;
mod quadratic;
mod scalars;
mod shear;
mod stress;
mod top;

use super::{
    ChannelSstReport, MaterialProperties, MomentumTransport, SstInflow,
    VoxelMaterialError as Error, allocate, capacity, check_limit, checked, divide, faces, finite,
    payload, sst, sst_column::buffer,
};
use crate::{Axis, GridGeometry};
pub use advection::AdvectionReport;
pub use balance::{XBalance, XRegion};
pub use coupled::QuadraticReport;
pub use energy::KineticBalance;
pub use inlet::{InletFlux, InletTangents};
pub use ledge::{Ledge, StepLoad};
pub use quadratic::QuadraticBalance;
pub use scalars::ScalarTransport;
pub use shear::XyShear;
pub use stress::StressReport;
pub use top::{TopExchange, TopOpening};

type Velocity = [Vec<f64>; 3];

// The graded solver alone can retain just the constant Fourier mode
// in Z. X and Y still need the usual inlet, wall and outlet stencils.
fn supports_counts(grid: &GridGeometry) -> bool {
    let [nx, ny, nz] = grid.counts();
    let full = 4..=super::MAX_VOXEL_AXIS_CELLS;
    full.contains(&nx)
        && full.contains(&ny)
        && (nz == 1 || full.contains(&nz))
        && grid.cell_len() <= super::MAX_VOXEL_CELLS
}

/// Physical geometry and opening conditions. All lengths are in metres.
/// The X and Z axes have constant spacing. Supply every Y face, including
/// zero and the upper boundary. Each axis accepts 4 through 1000 cells.
/// For spanwise invariant flow only, set nz = 1 and dz to the full span.
/// This retains all three velocity components with zero Z derivatives.
/// One plane cannot resolve variation or instability along Z.
#[derive(Clone, Copy)]
pub struct Duct<'a> {
    pub nx: usize,
    pub nz: usize,
    pub dx: f64,
    pub dz: f64,
    pub y: &'a [f64],
    pub fluid: MaterialProperties,
    /// Use a frictionless impermeable upper wall.
    pub free_lid: bool,
    /// Continue tangential stresses on both sections assuming zero
    /// streamwise gradients of V and W. Otherwise use zero shear there.
    pub developed: bool,
    /// Turbulence carried by any fluid entering at the pressure outlet.
    pub backflow: SstInflow,
}

/// Inlet and initial fields. U and scalars use j + ny * k.
/// See [InletTangents] for the V and W layout and wall constraints.
/// Initially U, k and ω extend along X. Interior V and W start at zero.
/// The tangential traces prescribe incoming momentum during advection.
pub struct Profile<'a> {
    pub u: &'a [f64],
    pub v: &'a [f64],
    pub w: &'a [f64],
    pub scalars: &'a [SstInflow],
    /// Initial −∂p/∂x in Pa/m, for example ρ times a channel drive.
    /// Subsequent gradients evolve from pressure corrections.
    pub pressure_drop_per_m: f64,
}

/// Diagnostics for the accepted interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayeredReport {
    pub time_s: f64,
    pub max_divergence_per_s: f64,
    pub advection: AdvectionReport,
    pub stress: StressReport,
    pub turbulence: ChannelSstReport,
    /// Upper pressure opening only. Momentum and kinetic transport are in
    /// the top entries of the advection report.
    pub top: Option<TopExchange>,
    /// Pressure and shear on the two exposed faces of a backward step.
    pub step_load: Option<StepLoad>,
}

struct Mesh {
    // Indexing only. Never use its uniform Y spacing or cell volumes.
    grid: GridGeometry,
    h: Vec<f64>,
    y: Vec<f64>,
    dx: f64,
    dz: f64,
    nx: usize,
    ny: usize,
    nz: usize,
    nu: f64,
    rho: f64,
    free_lid: bool,
    developed: bool,
    top: Option<TopOpening>,
    step: Option<Ledge>,
}

impl Mesh {
    fn volume(&self) -> f64 {
        if let Some(s) = self.step {
            let upstream = s.lip as f64 * (self.y[self.ny] - self.y[s.height]);
            let downstream = (self.nx - s.lip) as f64 * self.y[self.ny];
            return self.dx * (self.dz * self.nz as f64) * (upstream + downstream);
        }
        (self.dx * self.nx as f64) * (self.dz * self.nz as f64) * self.y[self.ny]
    }

    fn spacing_y(&self, j: usize) -> f64 {
        let upper = if j == self.ny { 0. } else { self.h[j] };
        0.5 * self.h[j - 1] + 0.5 * upper
    }

    fn fixed_normal(&self, a: Axis, p: [usize; 3]) -> bool {
        self.blocked(a, p)
            || (a == Axis::X && p[0] == 0)
            || (a == Axis::Y && (p[1] == 0 || (p[1] == self.ny && self.top.is_none())))
    }

    fn restore_span(&self, v: &mut Velocity) {
        let n = self.nx * self.ny;
        v[2].copy_within(..n, n * self.nz);
    }
}

struct Inlet {
    v: Vec<f64>,
    w: Vec<f64>,
    scalars: Vec<SstInflow>,
    backflow: SstInflow,
}

#[derive(Clone, Copy, Default)]
struct Cell {
    nu_t: f64,
    diffusion: [f64; 2],
    production: sst::Production,
    omega_sink: f64,
    cross: f64,
    strain2: f64,
}

struct Fields {
    velocity: Velocity,
    p: Vec<f64>,
    q: [Vec<f64>; 2],
}

impl Fields {
    fn new(grid: &GridGeometry) -> Result<Self, Error> {
        let n = grid.cell_len();
        Ok(Self {
            velocity: faces(grid)?,
            p: allocate(n)?,
            q: [allocate(n)?, allocate(n)?],
        })
    }

    fn bytes(&self) -> Result<usize, Error> {
        capacity(self.velocity.iter().chain(&self.q).chain([&self.p]))
    }
}

/// Double-buffered CPU solver. The memory limit covers owned vector
/// payloads including pressure tables and scratch. A failed step leaves
/// all public fields and the clock at the last accepted state.
pub struct LayeredSstSimulation {
    mesh: Mesh,
    inlet: Inlet,
    current: Fields,
    next: Fields,
    cells: Vec<Cell>,
    projection: pressure::Projection,
    report: Option<LayeredReport>,
    bytes: usize,
    memory_limit: usize,
    limited: Option<advection::Limited>,
    coupled: Option<coupled::Workspace>,
    scalar_transport: ScalarTransport,
    shear: Option<shear::Recorder>,
    balance: Option<balance::Recorder>,
}

fn valid(s: &SstInflow) -> bool {
    (s.k == 0. || (s.k > 0. && s.k.is_normal())) && s.omega > 0. && s.omega.is_normal()
}

impl LayeredSstSimulation {
    pub fn new(duct: Duct<'_>, initial: Profile<'_>, memory_limit: usize) -> Result<Self, Error> {
        Self::build(duct, initial, None, None, memory_limit)
    }

    /// Replace a slip lid with an upper opening at zero modified pressure.
    /// Set `free_lid = true` and `developed = false`. Both X+ and Y+ have
    /// zero prescribed viscous traction. X+ extrapolates tangential velocity
    /// on backflow in this configuration. Y+ uses the specified reservoir.
    pub fn new_with_pressure_top(
        duct: Duct<'_>,
        initial: Profile<'_>,
        top: TopOpening,
        memory_limit: usize,
    ) -> Result<Self, Error> {
        if !duct.free_lid
            || duct.developed
            || !valid(&top.backflow)
            || top
                .tangential
                .is_some_and(|v| v.iter().any(|u| !u.is_finite()))
        {
            return Err(Error::InvalidSettings);
        }
        Self::build(duct, initial, Some(top), None, memory_limit)
    }

    fn build(
        duct: Duct<'_>,
        initial: Profile<'_>,
        top: Option<TopOpening>,
        step: Option<Ledge>,
        memory_limit: usize,
    ) -> Result<Self, Error> {
        let Duct {
            nx,
            nz,
            dx,
            dz,
            y,
            fluid,
            free_lid,
            developed,
            backflow,
        } = duct;
        let ny = y.len().saturating_sub(1);
        if ny == 0 {
            return Err(Error::UnsupportedCounts);
        }
        let grid = GridGeometry::new(
            [nx as u64, ny as u64, nz as u64],
            [dx, y[ny] / ny as f64, dz],
            [0.; 3],
        )
        .map_err(|_| Error::InvalidSettings)?;
        if !supports_counts(&grid) {
            return Err(Error::UnsupportedCounts);
        }
        let panels = ny * nz;
        let Profile {
            u,
            v,
            w,
            scalars,
            pressure_drop_per_m,
        } = initial;
        if u.len() != panels || scalars.len() != panels {
            return Err(Error::LengthMismatch);
        }
        InletTangents { v, w }.validate(ny, nz, step.map_or(0, |s| s.height), top.is_some())?;
        if let Some(s) = step {
            s.validate(&duct, u)?;
        }
        let rho = fluid.density();
        let nu = divide(fluid.viscosity(), rho)?;
        if y[0] != 0.
            || nu <= 0.
            || !valid(&backflow)
            || !scalars.iter().all(valid)
            || !pressure_drop_per_m.is_finite()
            || !u.iter().all(|x| x.is_finite() && *x >= 0.)
        {
            return Err(Error::InvalidSettings);
        }
        for pair in y.windows(2) {
            let h = pair[1] - pair[0];
            if h <= 0. || !(0.5 * h).is_normal() || !(dx * dz * h).is_normal() {
                return Err(Error::InvalidSettings);
            }
        }
        let arrays = payload(6, 2, &grid)?;
        let extra =
            (v.len() + panels + 2 * ny + 1) * size_of::<f64>() + panels * size_of::<SstInflow>();
        let required = size_of::<Cell>()
            .checked_mul(grid.cell_len())
            .and_then(|n| n.checked_add(arrays))
            .and_then(|n| n.checked_add(extra))
            .ok_or(Error::CapacityOverflow)?;
        check_limit(required, memory_limit)?;
        let copy = |x: &[f64]| -> Result<Vec<f64>, Error> {
            let mut values = allocate(x.len())?;
            values.copy_from_slice(x);
            Ok(values)
        };
        let mut h = allocate(ny)?;
        for (d, p) in h.iter_mut().zip(y.windows(2)) {
            *d = p[1] - p[0];
        }
        let mesh = Mesh {
            grid,
            h,
            y: copy(y)?,
            dx,
            dz,
            nx,
            ny,
            nz,
            nu,
            rho,
            free_lid,
            developed,
            top,
            step,
        };
        let grid = &mesh.grid;
        let projection =
            pressure::Projection::new(&mesh, memory_limit - required).map_err(|e| match e {
                Error::BufferLimit {
                    required: additional,
                    ..
                } => Error::BufferLimit {
                    required: required.saturating_add(additional),
                    limit: memory_limit,
                },
                other => other,
            })?;
        let mut inlet = Inlet {
            v: copy(v)?,
            w: copy(w)?,
            scalars: Vec::new(),
            backflow,
        };
        inlet
            .scalars
            .try_reserve_exact(panels)
            .map_err(|_| Error::AllocationFailed)?;
        inlet.scalars.extend_from_slice(scalars);
        let mut current = Fields::new(grid)?;
        for a in 0..panels {
            current.velocity[0][a * (nx + 1)..(a + 1) * (nx + 1)].fill(u[a]);
            for i in 0..nx {
                if mesh.solid([i, a % ny, a / ny]) {
                    continue;
                }
                let c = a * nx + i;
                current.q[0][c] = scalars[a].k;
                current.q[1][c] = scalars[a].omega;
                current.p[c] = finite(pressure_drop_per_m * ((nx - i) as f64 - 0.5) * dx)?;
            }
        }
        let cells = buffer::<Cell>(grid.cell_len())?;
        let next = Fields::new(grid)?;
        let bytes = capacity([&mesh.h, &mesh.y, &inlet.v, &inlet.w].into_iter())?
            + inlet.scalars.capacity() * size_of::<SstInflow>()
            + cells.capacity() * size_of::<Cell>()
            + projection.allocated_bytes()
            + current.bytes()?
            + next.bytes()?;
        check_limit(bytes, memory_limit)?;
        Ok(Self {
            mesh,
            inlet,
            current,
            next,
            cells,
            projection,
            report: None,
            bytes,
            memory_limit,
            limited: None,
            coupled: None,
            scalar_transport: ScalarTransport::default(),
            shear: None,
            balance: None,
        })
    }

    /// Set a divergence-free MAC field before the first accepted step.
    /// Sample every face including the periodic duplicate, in m/s.
    /// The fixed inlet U trace must match the supplied profile exactly.
    /// Samples on and inside a step must be zero. Any error preserves
    /// the original fields, including pressure.
    pub fn initialize_velocity(
        &mut self,
        divergence_limit: f64,
        mut sample: impl FnMut(Axis, [usize; 3]) -> f64,
    ) -> Result<f64, Error> {
        if self.report.is_some() || !divergence_limit.is_finite() || divergence_limit < 0. {
            return Err(Error::InvalidSettings);
        }
        let m = &self.mesh;
        let v = &mut self.next.velocity;
        for a in Axis::ALL {
            let d = a.index();
            let [nx, ny, nz] = m.grid.face_counts(a);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        let f = m.grid.face_unchecked(a, p);
                        let value = finite(sample(a, p))?;
                        let required = match a {
                            _ if m.blocked(a, p) => Some(0.),
                            Axis::X if i == 0 => Some(self.current.velocity[0][f]),
                            Axis::Y if j == 0 || (j == m.ny && m.top.is_none()) => Some(0.),
                            Axis::Z if k == m.nz => Some(v[2][j * m.nx + i]),
                            _ => None,
                        };
                        if required.is_some_and(|x| x != value) {
                            return Err(Error::InvalidSettings);
                        }
                        v[d][f] = value;
                    }
                }
            }
        }
        let mut worst = 0_f64;
        for k in 0..m.nz {
            for j in 0..m.ny {
                for i in 0..m.nx {
                    let div = finite(pressure::imbalance(m, v, [i, j, k]) / m.h[j])?;
                    worst = worst.max(div.abs());
                }
            }
        }
        if worst > divergence_limit {
            return Err(Error::Divergence {
                actual: worst,
                limit: divergence_limit,
            });
        }
        std::mem::swap(v, &mut self.current.velocity);
        Ok(worst)
    }

    /// Enable monotonized linear momentum reconstruction and a two-stage
    /// SSP Runge–Kutta update before the first accepted step. The old
    /// volume fluxes carry both stages. Scalar transport is independent.
    /// The two scratch vectors share the original constructor's heap
    /// limit. A failed request leaves the simulation unchanged.
    pub fn enable_limited_momentum(&mut self) -> Result<(), Error> {
        if self.report.is_some() {
            return Err(Error::InvalidSettings);
        }
        if self.limited.is_none() {
            let (workspace, bytes) =
                advection::Limited::new(&self.mesh, self.bytes, self.memory_limit)?;
            self.limited = Some(workspace);
            self.bytes = bytes;
        }
        Ok(())
    }

    /// Momentum transport used by the next interval.
    pub fn momentum_transport(&self) -> MomentumTransport {
        if self.limited.is_some() {
            MomentumTransport::LimitedLinear
        } else {
            MomentumTransport::DonorCell
        }
    }

    /// Choose how k and ω are advected before the first accepted step.
    /// Both choices use existing trial storage and the same stability limits.
    pub fn set_scalar_transport(&mut self, method: ScalarTransport) -> Result<(), Error> {
        if self.report.is_some() {
            return Err(Error::InvalidSettings);
        }
        self.scalar_transport = method;
        Ok(())
    }

    /// The scalar advection selected for this simulation.
    pub fn scalar_transport(&self) -> ScalarTransport {
        self.scalar_transport
    }

    pub fn allocated_bytes(&self) -> usize {
        self.bytes
    }
    pub fn report(&self) -> Option<LayeredReport> {
        self.report
    }
    pub fn y_faces(&self) -> &[f64] {
        &self.mesh.y
    }
    /// MAC face velocities in m/s, X fastest. Includes both Z seam copies.
    pub fn velocity(&self, axis: Axis) -> &[f64] {
        &self.current.velocity[axis.index()]
    }
    /// Modified pressure (Pa), X fastest, zero at the outlet face and in solid cells.
    pub fn pressure(&self) -> &[f64] {
        &self.current.p
    }
    /// Cell averages of k and ω, X fastest. Solid cells have both entries zero.
    pub fn turbulence(&self) -> [&[f64]; 2] {
        self.current.q.each_ref().map(Vec::as_slice)
    }

    /// Take one interval. Absolute divergence tolerance is in 1/s.
    /// Reduce dt after a Courant or viscous stability rejection.
    pub fn advance(
        &mut self,
        dt: f64,
        divergence_limit: f64,
        cancelled: impl FnMut() -> bool,
    ) -> Result<LayeredReport, Error> {
        self.advance_interval(dt, divergence_limit, None, cancelled)
    }

    /// Advance one interval with borrowed V and W inlet advection traces.
    /// Both momentum stages use the supplied values. The prescribed U,
    /// k and ω profiles remain fixed. A subsequent [Self::advance] uses
    /// the original traces, even after a rejected or cancelled interval.
    /// The same time and divergence limits as [Self::advance] apply.
    pub fn advance_with_tangents(
        &mut self,
        dt: f64,
        divergence_limit: f64,
        tangents: InletTangents<'_>,
        cancelled: impl FnMut() -> bool,
    ) -> Result<LayeredReport, Error> {
        self.advance_interval(dt, divergence_limit, Some(tangents), cancelled)
    }

    fn advance_interval(
        &mut self,
        dt: f64,
        divergence_limit: f64,
        tangents: Option<InletTangents<'_>>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<LayeredReport, Error> {
        let start = self.report.map_or(0., |r| r.time_s);
        if dt <= 0. || !dt.is_normal() || start + dt <= start || !(start + dt).is_finite() {
            return Err(Error::InvalidTimeStep);
        }
        if divergence_limit < 0. || !divergence_limit.is_finite() {
            return Err(Error::InvalidSettings);
        }
        let m = &self.mesh;
        let tangents = if let Some(traces) = tangents {
            traces.validate(m.ny, m.nz, m.floor(0), m.top.is_some())?;
            traces
        } else {
            self.inlet.tangents()
        };
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let old = &self.current;
        let trial = &mut self.next;
        closure::evaluate(m, old, &mut self.cells, &mut cancelled)?;
        if let Some(recorder) = &mut self.shear {
            recorder.begin();
        }
        if let Some(recorder) = &mut self.balance {
            recorder.begin();
        }
        let output = shear::Momentum {
            velocity: &mut trial.velocity,
            shear: self.shear.as_mut(),
            balance: self.balance.as_mut(),
        };
        let advection = if let Some(work) = &mut self.limited {
            work.advect(m, tangents, &old.velocity, output, dt, &mut cancelled)?
        } else {
            advection::advect(m, tangents, &old.velocity, output, dt, &mut cancelled)?
        };
        let (corrections, mut audit) = if let Some(work) = &mut self.coupled {
            let limits = coupled::freeze(
                m,
                old,
                &mut self.cells,
                &mut work.correction,
                &mut cancelled,
            )?;
            let mut audit = energy::Audit::new(m, old, dt, &mut work.scratch);
            audit.advected(&trial.velocity, &mut cancelled)?;
            (Some(work.correction.as_slice()), Some((limits, audit)))
        } else {
            (None, None)
        };
        let rho_over_dt = divide(m.rho, dt)?;
        predictor(m, &old.p, &mut trial.velocity, rho_over_dt)?;
        if let Some((_, a)) = &mut audit {
            a.predicted(&trial.velocity, &mut cancelled)?;
        }
        let applied = stress::apply(
            m,
            stress::Interval {
                old,
                dt,
                donor_courant: advection.courant,
                corrections,
                audit: audit.as_mut().map(|(_, a)| a),
            },
            shear::Momentum {
                velocity: &mut trial.velocity,
                shear: self.shear.as_mut(),
                balance: self.balance.as_mut(),
            },
            &mut self.cells,
            &mut cancelled,
        )?;
        let stress = applied.stress;
        if let Some((_, a)) = &mut audit {
            a.stressed(&trial.velocity, &mut cancelled)?;
        }
        let mut turbulence = scalars::Transport {
            mesh: m,
            inlet: &self.inlet,
            velocity: &old.velocity,
            cells: &self.cells,
            old: &old.q,
            dt,
        }
        .advance(&mut trial.q, self.scalar_transport, &mut cancelled)?;
        turbulence.bulk_work = stress.bulk_loss_j / (m.rho * m.volume());
        turbulence.molecular_bulk_work = stress.molecular_bulk_loss_j / (m.rho * m.volume());
        turbulence.strain_production = closure::production(m, &self.cells, dt)?;
        checked(turbulence.bulk_work)?;
        checked(turbulence.molecular_bulk_work)?;
        let max_divergence_per_s = self.projection.project(
            m,
            &mut trial.velocity,
            &mut trial.p,
            rho_over_dt,
            &mut cancelled,
        )?;
        if finite(max_divergence_per_s)? > divergence_limit {
            return Err(Error::Divergence {
                actual: max_divergence_per_s,
                limit: divergence_limit,
            });
        }
        let quadratic = if let Some((limits, audit)) = audit {
            let energy = audit.finish(
                trial,
                &advection,
                &stress,
                applied.inlet_j,
                applied.split_j,
                &mut cancelled,
            )?;
            Some(QuadraticReport {
                energy,
                cells: limits.cells,
                limited_cells: limits.limited,
                limited_edges: applied.limited_edges,
                min_scale: limits.minimum,
                frozen_loss_j: applied.frozen_j,
                absolute_work_j: applied.absolute_j,
            })
        } else {
            None
        };
        for (p, base) in trial.p.iter_mut().zip(&old.p) {
            *p = finite(*p + base)?;
        }
        if let Some(recorder) = &mut self.balance {
            recorder.finish(m, old, trial, dt, &mut cancelled)?;
        }
        let step_load = m
            .step
            .map(|s| s.load(m, &trial.p, applied.step_shear))
            .transpose()?;
        let top = m
            .top
            .map(|opening| opening.exchange(m, old, trial, dt))
            .transpose()?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let report = LayeredReport {
            top,
            step_load,
            time_s: start + dt,
            max_divergence_per_s,
            advection,
            stress,
            turbulence,
        };
        std::mem::swap(&mut self.current, &mut self.next);
        if let Some(recorder) = &mut self.shear {
            recorder.accept();
        }
        if let Some(recorder) = &mut self.balance {
            recorder.accept();
        }
        if let Some(work) = &mut self.coupled {
            work.report = quadratic;
        }
        self.report = Some(report);
        Ok(report)
    }
}

// Applying the last accepted gradient before implicit wall diffusion
// makes a steady pressure-driven channel a fixed point of the split.
fn predictor(m: &Mesh, p: &[f64], v: &mut Velocity, rho_over_dt: f64) -> Result<(), Error> {
    let rate = divide(1., rho_over_dt)?;
    for k in 0..m.nz {
        for j in 0..m.ny {
            for i in 0..m.nx {
                if m.solid([i, j, k]) {
                    continue;
                }
                let c = m.grid.cell_unchecked([i, j, k]);
                let z = m.grid.cell_unchecked([i, j, (k + m.nz - 1) % m.nz]);
                let gx = if i + 1 == m.nx {
                    2. * p[c]
                } else {
                    p[c] - p[c + 1]
                };
                v[0][m.grid.face_unchecked(Axis::X, [i + 1, j, k])] += rate * gx / m.dx;
                if j > m.floor(i) {
                    v[1][m.grid.face_unchecked(Axis::Y, [i, j, k])] +=
                        rate * (p[c - m.nx] - p[c]) / m.spacing_y(j);
                }
                if j + 1 == m.ny && m.top.is_some() {
                    v[1][m.grid.face_unchecked(Axis::Y, [i, m.ny, k])] +=
                        rate * p[c] / m.spacing_y(m.ny);
                }
                v[2][c] += rate * (p[z] - p[c]) / m.dz;
            }
        }
    }
    m.restore_span(v);
    Ok(())
}
