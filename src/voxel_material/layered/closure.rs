//! Freeze SST coefficients before transport, then use the strain rows of
//! the momentum update for both scalar production rates.
use super::{Cell, Error, Fields, LayeredSstSimulation, Mesh, divide, sst};
use crate::{Axis, voxel_material::acceleration::Total};

// Distances are measured from a wet centre. Above and downstream
// of the lip the nearest point on the step is its corner.
fn distance(m: &Mesh, i: usize, j: usize) -> f64 {
    let half = 0.5 * m.h[j];
    let y = m.y[j] + half;
    let below = match m.step {
        None => y,
        Some(s) if i < s.lip => (m.y[j] - m.y[s.height]) + half,
        Some(s) => {
            let x = ((i - s.lip) as f64 + 0.5) * m.dx;
            if j < s.height {
                x.min(y)
            } else {
                y.min(x.hypot((m.y[j] - m.y[s.height]) + half))
            }
        }
    };
    if m.free_lid {
        below
    } else {
        below.min((m.y[m.ny] - m.y[j + 1]) + half)
    }
}

fn gradient(
    m: &Mesh,
    [i, j, k]: [usize; 3],
    at: impl Fn([usize; 3]) -> f64,
    walls: [f64; 3],
) -> [f64; 3] {
    let c = at([i, j, k]);
    let right = at([(i + 1).min(m.nx - 1), j, k]);
    let x = if i > 0 && m.solid([i - 1, j, k]) {
        0.5 * (c - walls[2]) / (0.5 * m.dx) + 0.5 * (right - c) / m.dx
    } else {
        (right - at([i.saturating_sub(1), j, k])) / (2. * m.dx)
    };
    let lo = if j == m.floor(i) {
        (c - walls[0]) / (0.5 * m.h[j])
    } else {
        (c - at([i, j - 1, k])) / m.spacing_y(j)
    };
    let hi = if j + 1 < m.ny {
        (at([i, j + 1, k]) - c) / m.spacing_y(j + 1)
    } else if m.free_lid {
        0.
    } else {
        (walls[1] - c) / (0.5 * m.h[j])
    };
    let z = (at([i, j, (k + 1) % m.nz]) - at([i, j, (k + m.nz - 1) % m.nz])) / (2. * m.dz);
    [x, 0.5 * lo + 0.5 * hi, z]
}

// The same accepted-field stencil supplies point diagnostics and the
// whole-grid freeze. Resolve the wall boundary values once per sweep.
pub(super) struct Stencil<'a> {
    mesh: &'a Mesh,
    fields: &'a Fields,
    base: f64,
    upper: f64,
    raised: [f64; 2],
}

impl<'a> Stencil<'a> {
    pub(super) fn new(m: &'a Mesh, fields: &'a Fields) -> Result<Self, Error> {
        let wall =
            |j: usize| sst::wall_omega(m.nu, 0.5 * m.h[j]).map_err(|_| Error::ArithmeticFailure);
        let upper = if m.free_lid { 0. } else { wall(m.ny - 1)? };
        let raised = if let Some(s) = m.step {
            [
                wall(s.height)?,
                sst::wall_omega(m.nu, 0.5 * m.dx).map_err(|_| Error::ArithmeticFailure)?,
            ]
        } else {
            [0.; 2]
        };
        let base = wall(0)?;
        Ok(Self {
            mesh: m,
            fields,
            base,
            upper,
            raised,
        })
    }

    pub(super) fn point(&self, p: [usize; 3]) -> sst::SstPoint {
        let m = self.mesh;
        let old = self.fields;
        let [i, j, _] = p;
        let d = distance(m, i, j);
        let walls = [
            if m.floor(i) == 0 {
                self.base
            } else {
                self.raised[0]
            },
            self.upper,
            self.raised[1],
        ];
        let c = m.grid.cell_unchecked(p);
        let omega = old.q[1][c];
        let velocity_gradient = Axis::ALL.map(|axis| {
            let a = axis.index();
            let pair = |q: [usize; 3]| {
                let mut r = q;
                r[a] += 1;
                [q, r].map(|pos| old.velocity[a][m.grid.face_unchecked(axis, pos)])
            };
            let mut row = gradient(
                m,
                p,
                |q| {
                    let [l, h] = pair(q);
                    0.5 * l + 0.5 * h
                },
                [0.; 3],
            );
            let [l, h] = pair(p);
            row[a] = (h - l) / [m.dx, m.h[j], m.dz][a];
            row
        });
        let scalar =
            |a: usize, trace| gradient(m, p, |q| old.q[a][m.grid.cell_unchecked(q)], trace);
        sst::SstPoint {
            nu: m.nu,
            density: m.rho,
            wall_distance: d,
            k: old.q[0][c],
            omega,
            velocity_gradient,
            grad_k: scalar(0, [0.; 3]),
            grad_omega: scalar(1, walls),
        }
    }
}

impl LayeredSstSimulation {
    /// SST inputs at a fluid cell `[i, j, k]` of the current accepted state,
    /// including the initial state. Uses the same physical wall distances
    /// and MAC gradients as the next coefficient freeze. The pointwise SST
    /// production differs from the interval's discrete strain work.
    ///
    /// # Errors
    /// Returns InvalidSettings for a solid cell or out-of-range index and
    /// ArithmeticFailure for an unrepresentable wall value or gradient.
    pub fn sst_point(&self, cell: [usize; 3]) -> Result<sst::SstPoint, Error> {
        let m = &self.mesh;
        if m.grid.cell_index(cell).is_none() || m.solid(cell) {
            return Err(Error::InvalidSettings);
        }
        let point = Stencil::new(m, &self.current)?.point(cell);
        if !point.wall_distance.is_finite()
            || !point
                .velocity_gradient
                .iter()
                .flatten()
                .chain(&point.grad_k)
                .chain(&point.grad_omega)
                .all(|value| value.is_finite())
        {
            return Err(Error::ArithmeticFailure);
        }
        Ok(point)
    }
}

pub(super) fn evaluate(
    m: &Mesh,
    old: &Fields,
    cells: &mut [Cell],
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), Error> {
    let stencil = Stencil::new(m, old)?;
    for k in 0..m.nz {
        for j in 0..m.ny {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            for i in 0..m.nx {
                let p = [i, j, k];
                if m.solid(p) {
                    continue;
                }
                let point = stencil.point(p);
                let (t, production, _) =
                    sst::evaluate_source(&point).map_err(|_| Error::ArithmeticFailure)?;
                let c = m.grid.cell_unchecked(p);
                cells[c] = Cell {
                    nu_t: t.nu_t,
                    diffusion: [t.k_diffusivity, t.omega_diffusivity],
                    production,
                    omega_sink: divide(t.omega_destruction, point.omega)?,
                    cross: t.cross_diffusion,
                    strain2: 0.,
                };
            }
        }
    }
    Ok(())
}

pub(super) fn production(m: &Mesh, cells: &[Cell], dt: f64) -> Result<f64, Error> {
    let mut sum = Total::default();
    for (row, chunk) in cells.chunks_exact(m.nx).enumerate() {
        let weight = m.h[row % m.ny] * m.dx * m.dz;
        for c in chunk {
            sum.add(weight * c.production.nu_t * c.strain2);
        }
    }
    divide(dt * sum.result()?, m.volume())
}

#[cfg(test)]
mod tests;
