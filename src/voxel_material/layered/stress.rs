//! Symmetric MAC stress. Normal strains live in cells. The single
//! mixed stress on an edge supplies both components and SST production.
//! Tangential velocities use implicit Y diffusion. Apply the resulting
//! shear to V before the implicit normal solve.
mod bounded;
use super::{
    Cell, Error, Fields, Mesh, Velocity, checked,
    coupled::{self, Correction},
    energy::Audit,
    finite,
};
use crate::{
    Axis,
    voxel_material::{MAX_VOXEL_AXIS_CELLS as N, acceleration::Total, sst_column::implicit},
};

/// Stress diagnostics for one interval, before the pressure correction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StressReport {
    /// Tangential force exerted by the fluid on the base and lid,
    /// including half panels at openings. The elevated floor and riser
    /// have separate entries in the step load. The Y entries are zero.
    pub wall_force_n: [[f64; 3]; 2],
    /// Net viscous impulse on the free staggered velocities. Omits
    /// reactions on the prescribed inlet and impermeable normal faces.
    pub free_impulse_ns: [f64; 3],
    /// Integrated positive strain losses at the velocities used in each
    /// stress row. Time splitting adds separate kinetic energy terms.
    pub bulk_loss_j: f64,
    pub molecular_bulk_loss_j: f64,
    pub wall_loss_j: f64,
    /// Work on the tangential velocities at developed X sections.
    pub end_work_j: f64,
}

const BASE: usize = 0;
const LID: usize = 1;
const LEDGE: usize = 2;
const RISER: usize = 3;
type StepShear = [[f64; 3]; 2];

#[derive(Default)]
struct Exchange {
    inlet: Total,
    frozen: Total,
    absolute: Total,
    split: Total,
}

impl Exchange {
    fn add(&mut self, stress: f64, volume: f64, old: f64, applied: f64) {
        let frozen = stress * volume * old;
        self.frozen.add(frozen);
        self.absolute.add(frozen.abs());
        self.split.add(stress * volume * applied);
    }
}

pub(super) struct Outcome {
    pub stress: StressReport,
    pub step_shear: StepShear,
    pub inlet_j: f64,
    pub frozen_j: f64,
    pub absolute_j: f64,
    pub split_j: f64,
    pub limited_edges: [usize; 3],
}

#[derive(Default)]
struct Budget {
    wall: [[Total; 3]; 4],
    free: [Total; 3],
    bulk: Total,
    molecular: Total,
    wall_loss: Total,
    end_work: Total,
    exchange: Exchange,
    limited_edges: [usize; 3],
}

impl Budget {
    fn finish(self, rho: f64, dt: f64, coupled: bool) -> Result<Outcome, Error> {
        let force = |v: Total| finite(rho * v.result()?);
        let work = |v: Total| finite(dt * force(v)?);
        let mut wall_force_n = [[0.; 3]; 4];
        for (out, row) in wall_force_n.iter_mut().zip(self.wall) {
            for (y, t) in out.iter_mut().zip(row) {
                *y = force(t)?;
            }
        }
        let [x, y, z] = self.free;
        let [base, lid, ledge, riser] = wall_force_n;
        let extra = |v| if coupled { work(v) } else { Ok(0.) };
        Ok(Outcome {
            stress: StressReport {
                wall_force_n: [base, lid],
                free_impulse_ns: [work(x)?, work(y)?, work(z)?],
                bulk_loss_j: work(self.bulk)?,
                molecular_bulk_loss_j: work(self.molecular)?,
                wall_loss_j: work(self.wall_loss)?,
                end_work_j: work(self.end_work)?,
            },
            step_shear: [ledge, riser],
            inlet_j: extra(self.exchange.inlet)?,
            frozen_j: extra(self.exchange.frozen)?,
            absolute_j: extra(self.exchange.absolute)?,
            split_j: extra(self.exchange.split)?,
            limited_edges: self.limited_edges,
        })
    }

    fn wall_shear(&mut self, side: usize, t: usize, u: f64, coefficient: f64, fixed: bool) {
        let force = coefficient * u;
        self.wall[side][t].add(force);
        self.wall_loss.add(force * u);
        if fixed {
            self.exchange.inlet.add(force * u);
        } else {
            self.free[t].add(-force);
        }
    }

    fn normal(&mut self, m: &Mesh, c: &mut Cell, j: usize, slope: f64) {
        let s = 2. * slope * slope;
        c.strain2 += s;
        let w = s * m.h[j] * m.dx * m.dz;
        self.bulk.add(w * (m.nu + c.nu_t));
        self.molecular.add(w * m.nu);
    }
}

// The tangent t is X or Z. The other direction b is Y (implicit) or
// Z (explicit XZ). Side indices along t repeat at a developed end,
// giving zero ∂t U_b and half the usual edge volume.
#[derive(Clone, Copy, Default)]
struct Edge {
    cells: [usize; 4],
    transverse: [usize; 2],
    section: Option<bool>,
    mu: f64,
    cross: f64,
    correction: f64,
    bound: f64,
}

impl Edge {
    fn new(m: &Mesh, cells: &[Cell], v: &Velocity, p: [usize; 3], t: usize, b: usize) -> Self {
        let mut lo = p;
        lo[b] = if b == 1 {
            p[b] - 1
        } else {
            (p[b] + m.nz - 1) % m.nz
        };
        let mut left = p;
        let mut right = p;
        if t == 0 {
            left[0] = p[0].saturating_sub(1);
            right[0] = p[0].min(m.nx - 1);
        } else {
            left[2] = (p[2] + m.nz - 1) % m.nz;
        }
        // In a single periodic plane both Z neighbors are the same
        // unknown. Only a physical X opening has a one-sided reaction.
        let end = t == 0 && left == right;
        let transverse = [left, right].map(|q| m.grid.face_unchecked(Axis::ALL[b], q));
        let cross = (v[b][transverse[1]] - v[b][transverse[0]]) / if t == 0 { m.dx } else { m.dz };
        let at = |mut q: [usize; 3], r: [usize; 3]| {
            q[b] = r[b];
            m.grid.cell_unchecked(q)
        };
        let ids = [at(left, lo), at(right, lo), at(left, p), at(right, p)];
        let [a, b, c, d] = ids.map(|s| 1. / (m.nu + cells[s].nu_t));
        let l = m.h[lo[1]];
        let h = m.h[p[1]];
        let mu = (l + h) / (0.5 * l * (a + b) + 0.5 * h * (c + d));
        Self {
            cells: ids,
            transverse,
            section: end.then_some(p[0] == 0),
            mu,
            cross,
            correction: 0.,
            bound: f64::INFINITY,
        }
    }

    fn record(
        self,
        m: &Mesh,
        cells: &mut [Cell],
        budget: &mut Budget,
        s: f64,
        volume: f64,
        missing: usize,
    ) -> Result<(f64, f64), Error> {
        let applied = self.applied(m.nu, s)?;
        budget.limited_edges[missing] += usize::from(applied.limited);
        let loss = volume * s * s;
        budget.bulk.add(applied.viscosity * loss);
        budget.molecular.add(m.nu * loss);
        // Each incident cell supplies one quarter of its own volume.
        // A repeated pair on a half-edge is counted with half weight.
        let share = if self.section.is_some() { 0.125 } else { 0.25 };
        for i in self.cells {
            let c = &mut cells[i];
            // Attenuate only the modeled work. The harmonic shares sum
            // to (mu - nu) before this factor, even on a graded row.
            c.strain2 += share * self.mu / (m.nu + c.nu_t) * s * s * applied.retained;
        }
        Ok((applied.stress, applied.eddy))
    }

    fn transfer(
        self,
        field: &mut [f64],
        old: &[f64],
        delta: f64,
        force: f64,
        b: usize,
        budget: &mut Budget,
    ) {
        let [l, r] = self.transverse;
        if let Some(low_end) = self.section {
            let sign = if low_end { -1. } else { 1. };
            budget.free[b].add(sign * force);
            budget.end_work.add(sign * force * old[l]);
            field[l] += sign * delta;
        } else if l != r {
            field[l] += delta;
            field[r] -= delta;
        }
    }
}

struct Update<'a> {
    m: &'a Mesh,
    old: &'a Velocity,
    energy: &'a [f64],
    v: &'a mut Velocity,
    cells: &'a mut [Cell],
    budget: Budget,
    corrections: Option<&'a [Correction]>,
    shear: Option<&'a mut super::shear::Recorder>,
    balance: Option<&'a mut super::balance::Recorder>,
    dt: f64,
}

impl Update<'_> {
    fn edge(&self, p: [usize; 3], t: usize, b: usize) -> Edge {
        let mut edge = Edge::new(self.m, self.cells, self.old, p, t, b);
        if let Some(data) = self.corrections {
            (edge.correction, edge.bound) =
                coupled::edge(self.m, data, self.energy, edge.cells, 3 - t - b);
        }
        edge
    }

    fn horizontal(&mut self, j: usize, k: usize) -> Result<(), Error> {
        let m = self.m;
        let h = m.h[j];
        for i in 0..m.nx {
            if m.solid([i, j, k]) {
                continue;
            }
            let c = m.grid.cell_unchecked([i, j, k]);
            for (axis, d) in [(Axis::X, m.dx), (Axis::Z, m.dz)] {
                let a = axis.index();
                let mut q = [i, j, k];
                let l = m.grid.face_unchecked(axis, q);
                q[a] += 1;
                q[2] %= m.nz;
                let r = m.grid.face_unchecked(axis, q);
                let slope = (self.old[a][r] - self.old[a][l]) / d;
                let mut stress = 2. * (m.nu + self.cells[c].nu_t) * slope;
                if let Some(data) = self.corrections {
                    let extra = data[c].normal[a];
                    stress += extra;
                    self.budget
                        .exchange
                        .add(extra, h * m.dx * m.dz, slope, slope);
                    if a == 0 && i == 0 {
                        self.budget
                            .exchange
                            .inlet
                            .add(-stress * h * m.dz * self.old[a][l]);
                    }
                }
                if axis == Axis::X
                    && let Some(balance) = &mut self.balance
                {
                    balance.normal(i, j, stress * h * m.dz);
                }
                self.budget.normal(m, &mut self.cells[c], j, slope);
                let dv = self.dt * stress / d;
                if a == 0 && (i == 0 || m.blocked(axis, [i, j, k])) {
                    self.budget.free[0].add(-stress * h * m.dz);
                } else {
                    self.v[a][l] += dv;
                }
                self.v[a][r] -= if a == 0 && i + 1 == m.nx { 2. * dv } else { dv };
            }
        }
        for i in 0..=m.nx {
            if m.blocked(Axis::X, [i, j, k]) || ((i == 0 || i == m.nx) && !m.developed) {
                continue;
            }
            let e = self.edge([i, j, k], 0, 2);
            let [l, r] =
                [(k + m.nz - 1) % m.nz, k].map(|z| m.grid.face_unchecked(Axis::X, [i, j, z]));
            let s = (self.old[0][r] - self.old[0][l]) / m.dz + e.cross;
            let width = if e.section.is_some() {
                0.5 * m.dx
            } else {
                m.dx
            };
            let volume = width * m.dz * h;
            let (stress, _) = e.record(m, self.cells, &mut self.budget, s, volume, 1)?;
            if self.corrections.is_some() {
                self.budget.exchange.add(e.correction, volume, s, s);
                if i == 0 {
                    self.budget.exchange.inlet.add(volume * stress * s);
                }
            }
            if i != 0 && l != r {
                self.v[0][l] += self.dt * stress / m.dz;
                self.v[0][r] -= self.dt * stress / m.dz;
            }
            e.transfer(
                &mut self.v[2],
                &self.old[2],
                self.dt * stress / m.dx,
                stress * h * m.dz,
                2,
                &mut self.budget,
            );
        }
        Ok(())
    }

    fn tangent(&mut self, t: usize, i: usize, k: usize, line: &mut Line) -> Result<(), Error> {
        let m = self.m;
        let face = |j| m.grid.face_unchecked(Axis::ALL[t], [i, j, k]);
        let fixed = t == 0 && i == 0;
        let end = t == 0 && (i == 0 || i == m.nx);
        let area = m.dx * m.dz * if end { 0.5 } else { 1. };
        let coupled = !end || m.developed;
        // At the lip the first U sample sits halfway over the step.
        // Only the upstream half has a tangential wall. There is no
        // four-cell XY strain row across the missing quadrant.
        let floor = m.floor(if t == 0 { i.saturating_sub(1) } else { i });
        let lip = t == 0 && m.step.is_some_and(|s| i == s.lip);
        let fraction = if lip { 0.5 } else { 1. };
        let riser = m.step.filter(|s| t == 2 && i == s.lip);
        for j in floor..m.ny {
            line.diag[j] = m.h[j] / self.dt;
            line.rhs[j] = line.diag[j] * self.v[t][face(j)];
            if riser.is_some_and(|s| j < s.height) {
                line.diag[j] += 2. * m.nu * m.h[j] / m.dx / m.dx;
            }
            if j > floor && coupled {
                let e = self.edge([i, j, k], t, 1);
                line.edge[j - 1] = e;
                line.link[j - 1] = e.mu / m.spacing_y(j);
                let cross = e.mu * e.cross + e.correction;
                line.rhs[j - 1] += cross;
                line.rhs[j] -= cross;
            }
        }
        let bottom = if floor == 0 { BASE } else { LEDGE };
        let walls = [(bottom, floor, fraction), (LID, m.ny - 1, 1.)];
        for (side, j, weight) in walls {
            if side != LID || !m.free_lid {
                line.diag[j] += weight * m.nu / (0.5 * m.h[j]);
            }
        }
        if !fixed {
            if coupled {
                line.solve(floor, m.ny)?;
                if self.corrections.is_some() {
                    line.limit_shear(m, floor)?;
                }
            }
            for j in floor..m.ny {
                self.v[t][face(j)] = if coupled {
                    line.out[j]
                } else {
                    finite(line.rhs[j] / line.diag[j])?
                };
            }
        }
        for (side, j, weight) in walls {
            if side != LID || !m.free_lid {
                let coefficient = weight * m.nu / (0.5 * m.h[j]) * area;
                let u = self.v[t][face(j)];
                self.budget.wall_shear(side, t, u, coefficient, fixed);
                if t == 0
                    && side == BASE
                    && let Some(balance) = &mut self.balance
                {
                    balance.wall(i, coefficient * u);
                }
            }
        }
        if let Some(s) = riser {
            for j in 0..s.height {
                self.budget.wall_shear(
                    RISER,
                    t,
                    self.v[t][face(j)],
                    2. * m.nu * m.h[j] * m.dz / m.dx,
                    false,
                );
            }
        }
        if coupled {
            for j in floor + 1..m.ny {
                let edge = line.edge[j - 1];
                let d = m.spacing_y(j);
                let du = (self.v[t][face(j)] - self.v[t][face(j - 1)]) / d;
                let s = du + edge.cross;
                let (stress, eddy) =
                    edge.record(m, self.cells, &mut self.budget, s, area * d, 2 - t)?;
                if self.corrections.is_some() {
                    let old = (self.old[t][face(j)] - self.old[t][face(j - 1)]) / d + edge.cross;
                    self.budget.exchange.add(edge.correction, area * d, old, s);
                    if fixed {
                        self.budget.exchange.inlet.add(area * d * stress * s);
                    }
                }
                if t == 0 {
                    if let Some(shear) = &mut self.shear {
                        shear.stress(
                            m,
                            [i, j, k],
                            [du, edge.cross],
                            eddy,
                            edge.correction,
                            stress,
                        )?;
                    }
                    if let Some(balance) = &mut self.balance {
                        balance.stress(i, j, m.nu * s * area, stress * area);
                    }
                }
                let width = if t == 0 { m.dx } else { m.dz };
                edge.transfer(
                    &mut self.v[1],
                    &self.old[1],
                    self.dt * stress / width,
                    stress * d * (if t == 0 { m.dz } else { m.dx }),
                    1,
                    &mut self.budget,
                );
            }
        }
        Ok(())
    }

    fn normal_y(&mut self, i: usize, k: usize, line: &mut Line) -> Result<(), Error> {
        let m = self.m;
        let face = |j| m.grid.face_unchecked(Axis::Y, [i, j, k]);
        let cell = |j| m.grid.cell_unchecked([i, j, k]);
        let g = |j| 2. * (m.nu + self.cells[cell(j)].nu_t) / m.h[j];
        // A pressure opening adds one unknown over the last half cell.
        // The last cell's stress couples the two V faces on either side
        // of it. There is no prescribed normal stress outside the opening.
        let count = m.ny - usize::from(m.top.is_none());
        let floor = m.floor(i);
        // The V dual centred at the lip touches the riser only over
        // the lower half cell. Use the same area in the sink and force.
        let riser = m.step.filter(|s| i == s.lip);
        let wall = |j: usize, height: usize| {
            let width = if j == height {
                0.5 * m.h[j - 1]
            } else {
                m.spacing_y(j)
            };
            2. * m.nu * width / m.dx
        };
        for j in floor + 1..=count {
            line.diag[j - 1] = m.spacing_y(j) / self.dt;
            line.rhs[j - 1] = line.diag[j - 1] * self.v[1][face(j)];
            if let Some(data) = self.corrections {
                line.rhs[j - 1] -= data[cell(j - 1)].normal[1];
                if j < m.ny {
                    line.rhs[j - 1] += data[cell(j)].normal[1];
                }
            }
            if let Some(s) = riser.filter(|s| j <= s.height) {
                line.diag[j - 1] += wall(j, s.height) / m.dx;
            }
            if j > floor + 1 {
                line.link[j - 2] = g(j - 1);
            }
        }
        line.diag[floor] += g(floor);
        if m.top.is_none() {
            line.diag[count - 1] += g(m.ny - 1);
        }
        line.solve(floor, count)?;
        for j in floor + 1..=count {
            self.v[1][face(j)] = line.out[j - 1];
        }
        if let Some(s) = riser {
            for j in 1..=s.height {
                self.budget.wall_shear(
                    RISER,
                    1,
                    self.v[1][face(j)],
                    wall(j, s.height) * m.dz,
                    false,
                );
            }
        }
        for j in floor..m.ny {
            let slope = (self.v[1][face(j + 1)] - self.v[1][face(j)]) / m.h[j];
            let extra = if let Some(data) = self.corrections {
                let stress = data[cell(j)].normal[1];
                let old = (self.old[1][face(j + 1)] - self.old[1][face(j)]) / m.h[j];
                self.budget
                    .exchange
                    .add(stress, m.h[j] * m.dx * m.dz, old, slope);
                stress
            } else {
                0.
            };
            let c = &mut self.cells[cell(j)];
            self.budget.normal(m, c, j, slope);
            if j == floor || (j + 1 == m.ny && m.top.is_none()) {
                let sign = if j == floor { -1. } else { 1. };
                self.budget.free[1]
                    .add(sign * (2. * (m.nu + c.nu_t) * slope + extra) * m.dx * m.dz);
            }
        }
        Ok(())
    }
}

struct Line {
    diag: [f64; N],
    rhs: [f64; N],
    out: [f64; N],
    link: [f64; N],
    tmp: [f64; N],
    edge: [Edge; N],
}
impl Line {
    fn solve(&mut self, start: usize, n: usize) -> Result<(), Error> {
        implicit::solve(
            &self.diag[start..n],
            &self.link[start..n - 1],
            &self.rhs[start..n],
            &mut self.out[start..n],
            &mut self.tmp,
        )
    }
}

pub(super) struct Interval<'a, 'w> {
    pub old: &'a Fields,
    pub dt: f64,
    pub donor_courant: f64,
    pub corrections: Option<&'a [Correction]>,
    pub audit: Option<&'a mut Audit<'w>>,
}

pub(super) fn apply(
    m: &Mesh,
    input: Interval<'_, '_>,
    output: super::shear::Momentum<'_>,
    cells: &mut [Cell],
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Outcome, Error> {
    let Interval {
        old,
        dt,
        donor_courant,
        corrections,
        mut audit,
    } = input;
    let peak = cells.iter().map(|c| c.nu_t).fold(0., f64::max);
    let z = if m.nz == 1 { 0. } else { m.dz.recip().powi(2) };
    let number = checked(4. * dt * (m.nu + peak) * (m.dx.recip().powi(2) + z))?;
    // Both horizontal stress and donor transport act on the old
    // velocity. Reserve their combined explicit stability margin.
    if number > 1. {
        return Err(Error::ViscousStability { number });
    }
    if number + donor_courant > 1. {
        return Err(Error::Courant {
            actual: number + donor_courant,
            limit: 1.,
        });
    }
    let mut step = Update {
        m,
        old: &old.velocity,
        energy: &old.q[0],
        v: output.velocity,
        shear: output.shear,
        balance: output.balance,
        cells,
        budget: Budget::default(),
        corrections,
        dt,
    };
    let mut line = Line {
        diag: [0.; N],
        rhs: [0.; N],
        out: [0.; N],
        link: [0.; N],
        tmp: [0.; N],
        edge: [Edge::default(); N],
    };
    for k in 0..m.nz {
        for j in 0..m.ny {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            step.horizontal(j, k)?;
        }
    }
    if let Some(a) = &mut audit {
        a.horizontal(step.v, cancelled)?;
    }
    for k in 0..m.nz {
        for i in 0..=m.nx {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            step.tangent(0, i, k, &mut line)?;
            if i < m.nx {
                step.tangent(2, i, k, &mut line)?;
            }
        }
    }
    if let Some(a) = &mut audit {
        a.transverse(step.v, cancelled)?;
    }
    for k in 0..m.nz {
        for i in 0..m.nx {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            step.normal_y(i, k, &mut line)?;
        }
    }
    m.restore_span(step.v);
    if let Some(data) = corrections {
        // The k and ω production cap uses the *original* SST viscosity.
        // Fold the realizability limiter into the shared strain argument.
        for (c, t) in step.cells.iter_mut().zip(data) {
            c.strain2 *= t.scale;
        }
    }
    step.budget.finish(m.rho, dt, corrections.is_some())
}
