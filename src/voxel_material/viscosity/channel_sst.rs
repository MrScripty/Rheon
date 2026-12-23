//! Lagged, two-equation SST-2003m transport on a uniform 3D grid.
//! Only publish after the momentum, pressure and cancellation checks pass.
mod distance;
mod strain;
use super::{
    Axis, ChannelEddyViscosity, MaterialViscosityWorkspace as Workspace,
    VoxelMaterialError as Error, VoxelMaterialState as State, check_limit, checked, divide, eddy,
    multiply, sst,
};
use crate::voxel_material::{
    acceleration::Total, allocate, coordinate, transport::TransportWorkspace,
};

type Result<T> = std::result::Result<T, Error>;

/// Values carried by fluid entering through a velocity or pressure face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SstInflow {
    /// Turbulent kinetic energy (m²/s²), nonnegative.
    pub k: f64,
    /// Specific dissipation rate (1/s), positive.
    pub omega: f64,
}

/// One external reservoir per opening, indexed by [axis][low/high].
/// Keep wall and periodic entries empty. Outflow always takes its
/// turbulence values from inside the domain.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SstBoundaries(pub [[Option<SstInflow>; 2]; 3]);

fn valid_k(x: f64) -> bool {
    x == 0. || (x > 0. && x.is_normal())
}

fn valid_omega(x: f64) -> bool {
    x > 0. && x.is_normal()
}

/// Spatial discretization of SST-2003m production. Both choices freeze
/// eddy viscosity, blending functions and the cap at the transport input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SstProduction {
    /// Use the actual bulk strain rows of the momentum predictor.
    /// The uncapped k source sums to the modeled bulk loss per unit mass.
    StrainWork,
    /// Pointwise velocity gradients including the no-slip wall trace.
    /// Useful as a control. On coarse meshes this may generate substantially
    /// more k than the work removed by the modeled stresses.
    CellGradient,
}

/// Fluid-volume means for one accepted step. All terms use the units of the
/// transported scalar, including the time-integrated sources and wall input.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelSstBalance {
    pub before: f64,
    pub after: f64,
    pub production: f64,
    /// Positive magnitude, evaluated with the implicit scalar.
    pub destruction: f64,
    /// Signed contribution to omega, zero for k.
    pub cross_diffusion: f64,
    /// Signed molecular input from all no-slip walls.
    pub wall: f64,
    /// Positive advected input, including pressure backflow.
    pub inflow: f64,
    /// Positive advected export.
    pub outflow: f64,
    /// Absolute mismatch of the mean change and applied source terms.
    pub defect: f64,
}

/// Accepted k and omega budgets and the explicit transport bound.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelSstReport {
    /// Turbulent kinetic energy per unit mass, m²/s².
    pub k: ChannelSstBalance,
    /// Specific dissipation rate, 1/s.
    pub omega: ChannelSstBalance,
    /// Largest sum of outgoing donor and explicit diffusion weights.
    pub courant: f64,
    /// Mean uncapped SST production integrated over the step (m²/s²).
    pub strain_production: f64,
    /// Integrated bulk strain loss of the velocity predictor per unit
    /// mass (m²/s²). Excludes the molecular wall terms.
    pub bulk_work: f64,
    /// Same bulk strain with only molecular viscosity (m²/s²).
    pub molecular_bulk_work: f64,
}

#[derive(Default, Clone, Copy)]
struct Cell {
    mu: f64,
    diffusion: [f64; 2],
    production: sst::Production,
    omega_sink: f64,
    cross: f64,
}

type Report = (ChannelSstReport, ChannelEddyViscosity);

pub(super) struct Channel {
    // The first two fields are never changed during trial evaluation.
    field: [Vec<f64>; 2],
    next: [Vec<f64>; 2],
    cells: Vec<Cell>,
    // Only stored for embedded walls. An empty box uses its six planes.
    distance: Vec<f64>,
    fluid_cells: usize,
    reservoirs: SstBoundaries,
    // Empty planes use the uniform reservoir. Both scalars are sampled
    // on the same material panel with the same signed corrected flux.
    profiles: [[Vec<SstInflow>; 2]; 3],
    rho: f64,
    nu: f64,
    wall: [[f64; 2]; 3],
    dt: f64,
    matched: bool,
    pub(super) end_shear: bool,
    accepted: Option<Report>,
    pending: Option<Report>,
}

impl Workspace {
    pub(in crate::voxel_material) fn enable_sst(
        &mut self,
        state: &State,
        [k, omega]: [&[f64]; 2],
        reservoirs: SstBoundaries,
        production: SstProduction,
        used: usize,
        limit: usize,
    ) -> Result<usize> {
        let grid = state.geometry();
        let n = grid.cell_len();
        if self.eddy.is_some() || self.sst.is_some() {
            return Err(Error::InvalidSettings);
        }
        if k.len() != n || omega.len() != n {
            return Err(Error::LengthMismatch);
        }
        let embedded = state.solid().is_some();
        if (!embedded && state.no_slip_walls.is_empty()) || state.cut_cell_geometry().is_some() {
            return Err(Error::InvalidSettings);
        }
        let mut fluid_cells = 0;
        let mut phase = 0.;
        for i in 0..n {
            if state.solid_index(i) {
                continue;
            }
            if !valid_k(k[i]) || !valid_omega(omega[i]) {
                return Err(Error::InvalidSettings);
            }
            phase = state.liquid_fraction[i];
            fluid_cells += 1;
        }
        if fluid_cells == 0 {
            return Err(Error::InvalidSettings);
        }
        let rho = state.materials.density(phase);
        let nu = divide(state.materials.viscosity(phase), rho)?;
        let mut wall = [[0.; 2]; 3];
        for (d, value) in wall.iter_mut().enumerate() {
            if embedded || state.no_slip_walls.0[d].contains(&true) {
                value[1] = sst::wall_omega(nu, 0.5 * grid.spacing()[d])
                    .map_err(|_| Error::InvalidSettings)?;
            }
            for (side, incoming) in reservoirs.0[d].iter().enumerate() {
                if incoming.is_some() != state.open.0[d][side].is_some()
                    || incoming.is_some_and(|r| !valid_k(r.k) || !valid_omega(r.omega))
                {
                    return Err(Error::InvalidSettings);
                }
            }
        }
        let check = |items: usize, values: usize| {
            let total = items
                .checked_mul(size_of::<Cell>())
                .and_then(|b| b.checked_add(values.checked_mul(size_of::<f64>())?))
                .and_then(|b| b.checked_add(size_of::<Channel>()))
                .and_then(|b| b.checked_add(used))
                .ok_or(Error::CapacityOverflow)?;
            check_limit(total, limit)?;
            Ok::<_, Error>(total)
        };
        let distance_len = if embedded { n } else { 0 };
        check(n, 4 * n + distance_len)?;
        let mut distance = allocate(distance_len)?;
        if embedded {
            distance::fill(state, &mut distance)?;
        }
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(n)
            .map_err(|_| Error::AllocationFailed)?;
        cells.resize(n, Cell::default());
        let mut field = [allocate(n)?, allocate(n)?];
        field[0].copy_from_slice(k);
        field[1].copy_from_slice(omega);
        for (i, &r) in distance.iter().enumerate() {
            if r == 0. {
                field[0][i] = 0.;
                field[1][i] = 0.;
            }
        }
        let next = [allocate(n)?, allocate(n)?];
        let total = check(
            cells.capacity(),
            field.iter().chain(&next).map(Vec::capacity).sum::<usize>() + distance.capacity(),
        )?;
        let bytes = self
            .allocated_bytes
            .checked_add(total - used)
            .ok_or(Error::CapacityOverflow)?;
        self.sst = Some(Box::new(Channel {
            field,
            next,
            cells,
            distance,
            fluid_cells,
            reservoirs,
            profiles: Default::default(),
            rho,
            nu,
            wall,
            dt: 0.,
            matched: production == SstProduction::StrainWork,
            end_shear: false,
            accepted: None,
            pending: None,
        }));
        self.allocated_bytes = bytes;
        Ok(total)
    }

    pub(in crate::voxel_material) fn sst_wall_distance(
        &self,
        state: &State,
        p: [usize; 3],
    ) -> Option<f64> {
        let i = state.geometry().cell_index(p)?;
        let model = self.sst.as_deref()?;
        (!state.solid_index(i)).then(|| distance::at(&model.distance, state, i, p))
    }

    pub(in crate::voxel_material) fn set_sst_inflow(
        &mut self,
        state: &State,
        axis: Axis,
        side: usize,
        mut sample: impl FnMut([usize; 3]) -> SstInflow,
        used: usize,
        limit: usize,
    ) -> Result<usize> {
        let model = self.sst.as_deref_mut().ok_or(Error::InvalidSettings)?;
        let d = axis.index();
        let plane = &mut model.profiles[d][side];
        if state.generation() != 0 || model.reservoirs.0[d][side].is_none() || !plane.is_empty() {
            return Err(Error::InvalidSettings);
        }
        let n = state.geometry().counts();
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        let check = |count: usize| {
            let required = count
                .checked_mul(size_of::<SstInflow>())
                .and_then(|bytes| used.checked_add(bytes))
                .ok_or(Error::CapacityOverflow)?;
            check_limit(required, limit)?;
            Ok::<_, Error>(required)
        };
        let size = n[a] * n[b];
        check(size)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(size)
            .map_err(|_| Error::AllocationFailed)?;
        let total = check(values.capacity())?;
        let mut p = [0; 3];
        p[d] = side * n[d];
        for j in 0..n[b] {
            p[b] = j;
            for i in 0..n[a] {
                p[a] = i;
                if state.solid().is_some_and(|s| s.blocks_face(axis, p)) {
                    // Retain rectangular plane indexing without sampling a reservoir in the solid.
                    values.push(SstInflow { k: 0., omega: 0. });
                    continue;
                }
                let r = sample(p);
                if !valid_k(r.k) || !valid_omega(r.omega) {
                    return Err(Error::InvalidSettings);
                }
                values.push(r);
            }
        }
        self.allocated_bytes = self
            .allocated_bytes
            .checked_add(total - used)
            .ok_or(Error::CapacityOverflow)?;
        *plane = values;
        Ok(total)
    }

    pub(in crate::voxel_material) fn channel_sst(&self) -> Option<(&[f64], &[f64])> {
        let s = self.sst.as_deref()?;
        Some((&s.field[0], &s.field[1]))
    }

    pub(in crate::voxel_material) fn channel_sst_report(&self) -> Option<ChannelSstReport> {
        Some(self.sst.as_deref()?.accepted?.0)
    }

    pub(in crate::voxel_material) fn predict_sst(
        &mut self,
        state: &State,
        predictor: &State,
        transport: &TransportWorkspace,
        dt: f64,
        cancelled: impl FnMut() -> bool,
    ) -> Result<()> {
        if let Some(s) = &mut self.sst {
            s.pending = None;
            s.pending = Some(s.predict(state, predictor, transport, dt, cancelled)?);
            s.dt = dt;
        }
        Ok(())
    }

    pub(in crate::voxel_material) fn commit_sst(&mut self) {
        if let Some(s) = &mut self.sst {
            std::mem::swap(&mut s.field, &mut s.next);
            s.accepted = s.pending.take();
        }
    }
}

#[derive(Default)]
struct Ledger {
    before: Total,
    after: Total,
    production: Total,
    destruction: Total,
    cross: Total,
    wall: Total,
    inflow: Total,
    outflow: Total,
}

impl Ledger {
    fn finish(self, n: f64) -> Result<ChannelSstBalance> {
        let mean = |q: Total| divide(q.result()?, n);
        let before = mean(self.before)?;
        let after = mean(self.after)?;
        let production = mean(self.production)?;
        let destruction = mean(self.destruction)?;
        let cross_diffusion = mean(self.cross)?;
        let wall = mean(self.wall)?;
        let inflow = mean(self.inflow)?;
        let outflow = mean(self.outflow)?;
        let defect = checked(
            (after - before - production + destruction - cross_diffusion - wall - inflow + outflow)
                .abs(),
        )?;
        let scale = before
            + after
            + production
            + destruction
            + inflow
            + outflow
            + (self.wall.absolute + self.cross.absolute) / n;
        let budget = checked(256. * f64::EPSILON * scale)?;
        if defect > budget {
            return Err(Error::Balance {
                stage: "SST scalar transport",
                actual: defect,
                budget,
            });
        }
        Ok(ChannelSstBalance {
            before,
            after,
            production,
            destruction,
            cross_diffusion,
            wall,
            inflow,
            outflow,
            defect,
        })
    }
}

// A blocked interior neighbour is a wall even if the outer plane
// in that direction carries prescribed inflow.
#[derive(Clone, Copy)]
enum Neighbour {
    Fluid(usize),
    Wall,
    Exterior,
}
fn neighbours(state: &State, p: [usize; 3]) -> [[Neighbour; 2]; 3] {
    let grid = state.geometry();
    let n = grid.counts();
    let periodic = state.periodic_axes();
    std::array::from_fn(|d| {
        std::array::from_fn(|side| {
            let mut q = p;
            if p[d] == side * (n[d] - 1) {
                if !periodic[d] {
                    return if state.no_slip_walls.0[d][side] {
                        Neighbour::Wall
                    } else {
                        Neighbour::Exterior
                    };
                }
                q[d] = (1 - side) * (n[d] - 1);
            } else {
                q[d] = p[d] + 2 * side - 1;
            }
            if state.solid_cell(q) {
                Neighbour::Wall
            } else {
                Neighbour::Fluid(grid.cell_unchecked(q))
            }
        })
    })
}

impl Channel {
    pub(super) fn dynamic_viscosity(&self, i: usize) -> f64 {
        self.cells[i].mu
    }

    pub(super) fn accepted_eddy(&self) -> Option<ChannelEddyViscosity> {
        Some(self.accepted?.1)
    }

    fn coefficients(
        &mut self,
        state: &State,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<ChannelEddyViscosity> {
        let grid = state.geometry();
        let h = grid.spacing();
        let mut total = Total::default();
        let mut peak = 0_f64;
        for (i, cell) in self.cells.iter_mut().enumerate() {
            if i % 4096 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            if state.solid_index(i) {
                continue;
            }
            let p = coordinate(grid, i);
            let nb = neighbours(state, p);
            let grad = |a: usize| {
                std::array::from_fn(|d| {
                    let q = &self.field[a];
                    let difference = |side: usize| match nb[d][side] {
                        Neighbour::Fluid(j) => q[j] - q[i],
                        Neighbour::Wall => 2. * (self.wall[d][a] - q[i]),
                        Neighbour::Exterior => 0.,
                    };
                    (difference(1) - difference(0)) / (2. * h[d])
                })
            };
            let distance = distance::at(&self.distance, state, i, p);
            let omega = self.field[1][i];
            let (t, production, strain2) = sst::evaluate_source(&sst::SstPoint {
                density: self.rho,
                nu: self.nu,
                k: self.field[0][i],
                omega,
                wall_distance: distance,
                velocity_gradient: eddy::gradient(state, p)?,
                grad_k: grad(0),
                grad_omega: grad(1),
            })
            .map_err(|_| Error::ArithmeticFailure)?;
            *cell = Cell {
                mu: multiply(self.rho, checked(self.nu + t.nu_t)?)?,
                diffusion: [t.k_diffusivity, t.omega_diffusivity],
                production,
                omega_sink: divide(t.omega_destruction, omega)?,
                cross: t.cross_diffusion,
            };
            total.add(t.nu_t);
            // Temporary strain field. Each row is consumed before
            // overwriting that location with the candidate k value.
            self.next[0][i] = if self.matched { 0. } else { strain2 };
            peak = peak.max(t.nu_t);
        }
        Ok(ChannelEddyViscosity {
            mean_m2_s: divide(total.result()?, self.fluid_cells as f64)?,
            max_m2_s: peak,
        })
    }

    fn predict(
        &mut self,
        state: &State,
        predictor: &State,
        transport: &TransportWorkspace,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Report> {
        let eddy = self.coefficients(state, &mut cancelled)?;
        let molecular_bulk_work = self.sample_strain(predictor, dt, &mut cancelled)?;
        let mut uncapped = Total::default();
        let grid = state.geometry();
        let h = grid.spacing();
        let open = !state.open.is_empty();
        let mut ledger = [Ledger::default(), Ledger::default()];
        let mut courant = 0_f64;
        // Leave room for arithmetic in the explicit convex combination.
        const LIMIT: f64 = 0.95;
        for (i, cell) in self.cells.iter().enumerate() {
            if i % 4096 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            if state.solid_index(i) {
                continue;
            }
            let p = coordinate(grid, i);
            let nb = neighbours(state, p);
            let strain2 = checked(self.next[0][i])?;
            uncapped.add(cell.production.nu_t * strain2);
            let production = cell.production.rates(strain2);
            let sink = [multiply(sst::BETA_STAR, self.field[1][i])?, cell.omega_sink];
            for (a, log) in ledger.iter_mut().enumerate() {
                let q = &self.field[a];
                let mut outgoing = 0.;
                let mut incoming = 0.;
                let mut wall = 0.;
                for axis in Axis::ALL {
                    let d = axis.index();
                    for (side, neighbour) in nb[d].into_iter().enumerate() {
                        if matches!(neighbour, Neighbour::Wall) {
                            let weight = 2. * dt * self.nu / h[d] / h[d];
                            outgoing += weight;
                            incoming += weight * self.wall[d][a];
                            wall += weight * (self.wall[d][a] - q[i]);
                        } else if matches!(neighbour, Neighbour::Fluid(_))
                            || self.reservoirs.0[d][side].is_some()
                        {
                            let mut f = p;
                            f[d] += side;
                            let index = grid.face_unchecked(axis, f);
                            // Open runs share the corrected volume rate used by
                            // material transport, including the pressure anchor.
                            let rate = if open {
                                transport.volume_rates(axis, index).0 / grid.cell_volume()
                            } else {
                                state.velocity(axis)[index] / h[d]
                            };
                            let signed = if side == 0 { -rate } else { rate };
                            if let Neighbour::Fluid(j) = neighbour {
                                let diffusion = 0.5
                                    * (cell.diffusion[a] + self.cells[j].diffusion[a])
                                    / h[d]
                                    / h[d];
                                outgoing += dt * (diffusion + signed.max(0.));
                                incoming += dt * (diffusion + (-signed).max(0.)) * q[j];
                            } else if let Some(uniform) = self.reservoirs.0[d][side] {
                                let plane = &self.profiles[d][side];
                                let r = if plane.is_empty() {
                                    uniform
                                } else {
                                    plane[crate::operator::plane_index(d, p, grid.counts())]
                                };
                                let gain = dt * (-signed).max(0.) * [r.k, r.omega][a];
                                let loss = dt * signed.max(0.);
                                outgoing += loss;
                                incoming += gain;
                                log.inflow.add(gain);
                                log.outflow.add(loss * q[i]);
                            }
                        }
                    }
                }
                courant = courant.max(checked(outgoing)?);
                // Scan every row to get the limiting step in a single retry.
                if courant > LIMIT {
                    continue;
                }
                let cross = if a == 1 { cell.cross } else { 0. };
                let cross_sink = if cross < 0. {
                    divide(-cross, q[i])?
                } else {
                    0.
                };
                let gain = checked(dt * production[a])?;
                let transported = checked((1. - outgoing) * q[i] + incoming)?;
                let value = divide(
                    checked(transported + gain + dt * cross.max(0.))?,
                    checked(1. + dt * (sink[a] + cross_sink))?,
                )?;
                if value < 0. || (a == 1 && value == 0.) {
                    return Err(Error::ArithmeticFailure);
                }
                self.next[a][i] = value;
                log.before.add(q[i]);
                log.after.add(value);
                log.production.add(gain);
                log.destruction.add(dt * sink[a] * value);
                log.cross.add(dt * (cross.max(0.) - cross_sink * value));
                log.wall.add(wall);
            }
        }
        if courant > LIMIT {
            return Err(Error::Courant {
                actual: courant,
                limit: LIMIT,
            });
        }
        let [k, w] = ledger;
        let n = self.fluid_cells as f64;
        Ok((
            ChannelSstReport {
                k: k.finish(n)?,
                omega: w.finish(n)?,
                courant,
                strain_production: multiply(dt, divide(uncapped.result()?, n)?)?,
                bulk_work: 0.,
                molecular_bulk_work,
            },
            eddy,
        ))
    }
}
