//! Fully developed, incompressible SST-2003m flow between stationary
//! parallel walls. This wall-normal operator uses actual layer widths
//! and one shared flux per interface. There is no streamwise variation.
pub(in crate::voxel_material) mod implicit;
mod operator;
pub(in crate::voxel_material) mod remap;
pub use remap::remap;

use super::{
    MaterialProperties, SstProduction, VoxelMaterialError as Error, acceleration::Total, allocate,
    check_limit, checked, divide, finite, multiply, sst,
};

/// Uniform streamwise driving in a plane channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChannelForcing {
    /// Prescribed acceleration in m/s².
    Acceleration(f64),
    /// Impose this volume-mean speed in m/s.
    BulkSpeed(f64),
}

/// Cell averages in a layer parallel to the wall.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SstLayer {
    /// Signed streamwise velocity (m/s).
    pub u: f64,
    /// Turbulent kinetic energy (m²/s²).
    pub k: f64,
    /// Specific dissipation rate (1/s).
    pub omega: f64,
}

impl SstLayer {
    fn valid(self) -> bool {
        self.u.is_finite()
            && self.k.is_finite()
            && self.k >= 0.
            && self.omega.is_normal()
            && self.omega > 0.
    }
}

/// Stress and scalar diffusion on a wall-normal interface. Scalar
/// fluxes are positive in the increasing coordinate direction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayerFlux {
    /// Total shear stress ρ (ν + νt) ∂u/∂y in Pa.
    pub shear_pa: f64,
    /// −Γk ∂k/∂y (m³/s³).
    pub k_flux: f64,
    /// −Γω ∂ω/∂y (m/s²).
    pub omega_flux: f64,
}

/// Audit of an implicit interval or a converged steady solution.
/// Work and production are volume means per unit mass (m²/s³).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnReport {
    /// Number of nonlinear updates. One for a physical time step.
    pub iterations: usize,
    pub acceleration_m_s2: f64,
    pub bulk_m_s: f64,
    /// Force per area on the lower and upper walls in the flow direction.
    pub wall_shear_pa: [f64; 2],
    /// Maximum relative row or prescribed bulk speed imbalance.
    pub relative_residual: f64,
    /// Viscous loss on all interfaces, including both walls.
    pub strain_work: f64,
    /// Loss evaluated with molecular viscosity alone.
    pub molecular_work: f64,
    /// Turbulent strain work delivered to k before limiting production.
    pub uncapped_production: f64,
    pub k_production: f64,
}

#[derive(Clone, Copy, Default)]
struct Cell {
    viscosity: f64,
    diffusivity: [f64; 2],
    production: sst::Production,
    sink: [f64; 2],
    source: [f64; 2],
    cross: f64,
}

struct System {
    width: Vec<f64>,
    cells: Vec<Cell>,
    conductance: Vec<[f64; 3]>,
    walls: [SstLayer; 2],
    height: f64,
    nu: f64,
    rho: f64,
    production: SstProduction,
}

struct Workspace {
    system: System,
    iterate: Vec<SstLayer>,
    next: Vec<SstLayer>,
    // Six contiguous vectors. One solve shares all scratch with the
    // next. No allocation during a time step or nonlinear iteration.
    scratch: Vec<f64>,
}

/// One full channel. The two boundary faces are no-slip walls.
/// There is no assumption of mirror symmetry or equal cell spacing.
/// The column remains unchanged after a failed or cancelled solve.
pub struct SstColumn {
    fluid: MaterialProperties,
    faces: Vec<f64>,
    layers: Vec<SstLayer>,
    flux: Vec<LayerFlux>,
    eddy: Vec<f64>,
    report: Option<ColumnReport>,
    work: Workspace,
    bytes: usize,
}

pub(in crate::voxel_material) fn buffer<T: Default + Clone>(n: usize) -> Result<Vec<T>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| Error::AllocationFailed)?;
    v.resize(n, T::default());
    Ok(v)
}

impl SstColumn {
    /// Construct one column. Supply all face positions in metres from
    /// the lower wall, starting at zero. The memory limit covers owned
    /// heap buffers, including scratch space and accepted diagnostics.
    pub fn new(
        faces: &[f64],
        layers: &[SstLayer],
        fluid: MaterialProperties,
        production: SstProduction,
        memory_limit: usize,
    ) -> Result<Self, Error> {
        let n = layers.len();
        if faces.len() != n + 1 {
            return Err(Error::LengthMismatch);
        }
        if n == 0
            || faces[0] != 0.
            || !layers.iter().all(|q| q.valid())
            || faces
                .windows(2)
                .any(|p| p[0] >= p[1] || !(p[1] - p[0]).is_normal())
            || fluid.viscosity() <= 0.
        {
            return Err(Error::InvalidSettings);
        }
        let cell_bytes = size_of::<Cell>() + 3 * size_of::<SstLayer>() + 8 * size_of::<f64>();
        let face_bytes = size_of::<LayerFlux>() + 4 * size_of::<f64>();
        let required = n
            .checked_mul(cell_bytes + face_bytes)
            .and_then(|v| v.checked_add(face_bytes))
            .ok_or(Error::CapacityOverflow)?;
        check_limit(required, memory_limit)?;
        let nu = divide(fluid.viscosity(), fluid.density())?;
        let mut width = allocate(n)?;
        for (w, p) in width.iter_mut().zip(faces.windows(2)) {
            *w = p[1] - p[0];
        }
        let wall = |h| -> Result<SstLayer, Error> {
            Ok(SstLayer {
                u: 0.,
                k: 0.,
                omega: sst::wall_omega(nu, h * 0.5).map_err(|_| Error::ArithmeticFailure)?,
            })
        };
        let mut out = Self {
            fluid,
            faces: allocate(n + 1)?,
            layers: buffer(n)?,
            flux: buffer(n + 1)?,
            eddy: allocate(n)?,
            report: None,
            bytes: 0,
            work: Workspace {
                system: System {
                    walls: [wall(width[0])?, wall(width[n - 1])?],
                    width,
                    height: faces[n],
                    nu,
                    rho: fluid.density(),
                    production,
                    cells: buffer(n)?,
                    conductance: buffer(n + 1)?,
                },
                iterate: buffer(n)?,
                next: buffer(n)?,
                scratch: allocate(6 * n)?,
            },
        };
        let w = &out.work;
        let s = &w.system;
        out.bytes = (out.faces.capacity()
            + out.eddy.capacity()
            + s.width.capacity()
            + w.scratch.capacity())
            * size_of::<f64>()
            + (out.layers.capacity() + w.iterate.capacity() + w.next.capacity())
                * size_of::<SstLayer>()
            + out.flux.capacity() * size_of::<LayerFlux>()
            + s.cells.capacity() * size_of::<Cell>()
            + s.conductance.capacity() * size_of::<[f64; 3]>();
        check_limit(out.bytes, memory_limit)?;
        out.faces.copy_from_slice(faces);
        out.layers.copy_from_slice(layers);
        Ok(out)
    }

    pub fn faces(&self) -> &[f64] {
        &self.faces
    }
    pub fn layers(&self) -> &[SstLayer] {
        &self.layers
    }
    pub fn fluid(&self) -> MaterialProperties {
        self.fluid
    }
    pub fn production(&self) -> SstProduction {
        self.work.system.production
    }
    pub fn allocated_bytes(&self) -> usize {
        self.bytes
    }
    pub fn report(&self) -> Option<ColumnReport> {
        self.report
    }
    /// Fluxes used by the last accepted solve, in order from low to high wall.
    pub fn fluxes(&self) -> Option<&[LayerFlux]> {
        self.report.map(|_| self.flux.as_slice())
    }
    /// Cell eddy viscosities (m²/s) used to compute those fluxes.
    pub fn eddy_viscosity(&self) -> Option<&[f64]> {
        self.report.map(|_| self.eddy.as_slice())
    }

    /// Advance one physical interval with implicit wall-normal diffusion
    /// and sinks. Closure coefficients and cross-diffusion are lagged.
    /// Production uses the new velocity and the frozen viscosity and cap.
    pub fn advance(&mut self, dt: f64, drive: ChannelForcing) -> Result<ColumnReport, Error> {
        if dt <= 0. || !dt.is_normal() {
            return Err(Error::InvalidTimeStep);
        }
        let rate = divide(1., dt)?;
        let w = &mut self.work;
        let s = &mut w.system;
        s.coefficients(&self.faces, &self.layers)?;
        let a = s.update(&self.layers, &mut w.next, &mut w.scratch, rate, drive)?;
        let report = s.audit(&self.layers, &w.next, rate, a, drive, 1)?;
        self.layers.copy_from_slice(&w.next);
        self.publish(report);
        Ok(report)
    }

    /// Solve the stationary equations with under-relaxed Picard updates.
    /// Check the actual coupled row residuals with freshly evaluated
    /// coefficients before publishing. A steady solve advances no clock.
    pub fn equilibrate(
        &mut self,
        drive: ChannelForcing,
        tolerance: f64,
        max_iterations: usize,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ColumnReport, Error> {
        if !(0.0..1.0).contains(&tolerance) || !tolerance.is_normal() || max_iterations == 0 {
            return Err(Error::InvalidSettings);
        }
        let w = &mut self.work;
        let s = &mut w.system;
        w.iterate.copy_from_slice(&self.layers);
        // At zero drive, the two no-slip walls and positive viscosity
        // enforce u = 0. With no production the only stationary k is zero.
        // Avoid a nonzero relative residual while relaxing toward zero.
        if matches!(
            drive,
            ChannelForcing::Acceleration(0.) | ChannelForcing::BulkSpeed(0.)
        ) {
            for q in &mut w.iterate {
                q.u = 0.;
                q.k = 0.;
            }
        }
        s.coefficients(&self.faces, &w.iterate)?;
        let mut acceleration = 0.;
        let mut residual = f64::INFINITY;
        for iterations in 1..=max_iterations {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let a = s.update(&w.iterate, &mut w.next, &mut w.scratch, 0., drive)?;
            let relax = |old: f64, new: f64| 0.55 * old + 0.45 * new;
            acceleration = if iterations == 1 {
                a
            } else {
                relax(acceleration, a)
            };
            for (q, next) in w.iterate.iter_mut().zip(&w.next) {
                q.u = relax(q.u, next.u);
                q.k = relax(q.k, next.k);
                q.omega = relax(q.omega, next.omega);
            }
            s.coefficients(&self.faces, &w.iterate)?;
            s.sources(&w.iterate)?;
            let report = s.audit(&w.iterate, &w.iterate, 0., acceleration, drive, iterations)?;
            residual = report.relative_residual;
            if residual <= tolerance {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                self.layers.copy_from_slice(&w.iterate);
                self.publish(report);
                return Ok(report);
            }
        }
        Err(Error::UnconvergedSstColumn {
            iterations: max_iterations,
            relative_residual: residual,
        })
    }

    fn publish(&mut self, report: ColumnReport) {
        let s = &self.work.system;
        for (i, v) in self.flux.iter_mut().enumerate() {
            *v = s.flux(&self.layers, i);
        }
        for (v, c) in self.eddy.iter_mut().zip(&s.cells) {
            *v = c.production.nu_t;
        }
        self.report = Some(report);
    }
}
