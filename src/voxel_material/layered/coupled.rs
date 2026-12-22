//! QCR2000 at the same discrete strain locations as the MAC stress.
//! Average incident shear rows to each wet cell. The volume adjoint of
//! this map distributes the commutator back to the *same* shear rows.
//! Consequently its old-velocity work vanishes even on unequal layers.
use super::{
    Axis, Cell, Error, Fields, KineticBalance, LayeredSstSimulation, Mesh, Velocity, buffer,
    capacity, check_limit, checked, faces, payload, sst,
};

/// Additional diagnostics for an accepted quadratic interval. Work and
/// losses in the kinetic balance use the actual split momentum update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadraticReport {
    pub energy: KineticBalance,
    /// Number of fluid cells in the coefficient freeze.
    pub cells: usize,
    /// Cells with a reduced turbulent viscosity for stress and production.
    pub limited_cells: usize,
    /// Mixed stress rows limited by the edge energy bound. Indexed by
    /// missing axis in YZ, XZ, XY order. Each periodic row counts once.
    pub limited_edges: [usize; 3],
    /// Smallest retained fraction of the turbulent deviator.
    pub min_scale: f64,
    /// Signed work removed by the commutator on old MAC velocities.
    /// Vanishes to roundoff even with active realizability limits.
    pub frozen_loss_j: f64,
    /// Sum of absolute old-state contributions to frozen_loss_j.
    pub absolute_work_j: f64,
}

/// Specific stress in m²/s². Shears indexed by the missing axis.
#[derive(Clone, Copy, Default)]
pub(super) struct Correction {
    pub normal: [f64; 3],
    shear: [f64; 3],
    pub scale: f64,
}

pub(super) struct Workspace {
    pub correction: Vec<Correction>,
    pub scratch: Velocity,
    pub report: Option<QuadraticReport>,
}

impl LayeredSstSimulation {
    /// Enable the experimental, lagged quadratic stress and kinetic work
    /// audit before the first accepted interval. Uses one velocity field
    /// and one stress tensor with a limiter per cell. A failed request
    /// leaves the solver and its reported memory use unchanged.
    pub fn enable_quadratic_stress(&mut self) -> Result<(), Error> {
        if self.report.is_some() {
            return Err(Error::InvalidSettings);
        }
        if self.coupled.is_some() {
            return Ok(());
        }
        let budget = |n: usize, face_bytes| {
            let bytes = n
                .checked_mul(size_of::<Correction>())
                .and_then(|v| v.checked_add(face_bytes))
                .and_then(|v| v.checked_add(self.bytes))
                .ok_or(Error::CapacityOverflow)?;
            check_limit(bytes, self.memory_limit)?;
            Ok::<_, Error>(bytes)
        };
        let grid = &self.mesh.grid;
        budget(grid.cell_len(), payload(0, 1, grid)?)?;
        let scratch = faces(grid)?;
        let correction = buffer(grid.cell_len())?;
        let bytes = budget(correction.capacity(), capacity(scratch.iter())?)?;
        self.coupled = Some(Workspace {
            correction,
            scratch,
            report: None,
        });
        self.bytes = bytes;
        Ok(())
    }

    /// By default the solver uses its original linear stress.
    pub fn quadratic_stress_enabled(&self) -> bool {
        self.coupled.is_some()
    }

    /// The last accepted quadratic interval, independent of any subsequent
    /// failed trial or frozen-field diagnostic.
    pub fn quadratic_report(&self) -> Option<QuadraticReport> {
        self.coupled.as_ref()?.report
    }
}

// For a t-b mixed row, p is the edge at the two high indices. At a
// developed end the cross slope is zero and the edge has half volume.
// Missing wall rows carry molecular traction only. They contribute zero.
fn mixed<const T: usize, const B: usize>(m: &Mesh, u: &Velocity, cell: [usize; 3]) -> [f64; 2] {
    let mut slopes = [0.; 2];
    for dt in 0..2 {
        for db in 0..2 {
            let mut p = cell;
            p[T] += dt;
            p[B] += db;
            p[2] %= m.nz;
            let [i, j, _] = p;
            let end = T == 0 && (i == 0 || i == m.nx);
            if end && !m.developed {
                continue;
            }
            if B == 1 {
                let col = if T == 0 { i.saturating_sub(1) } else { i };
                if j == m.ny || j <= m.floor(col) {
                    continue;
                }
            } else if m.blocked(Axis::X, p) {
                continue;
            }
            let difference = |a: usize, d: usize| {
                let mut lo = p;
                lo[d] = if d == 2 {
                    (p[2] + m.nz - 1) % m.nz
                } else {
                    p[d] - 1
                };
                let index = |x| m.grid.face_unchecked(Axis::ALL[a], x);
                let distance = match d {
                    0 => m.dx,
                    1 => m.spacing_y(j),
                    _ => m.dz,
                };
                (u[a][index(p)] - u[a][index(lo)]) / distance
            };
            slopes[0] += 0.25 * difference(T, B);
            if !end {
                slopes[1] += 0.25 * difference(B, T);
            }
        }
    }
    slopes
}

fn gradient(m: &Mesh, u: &Velocity, p: [usize; 3]) -> [[f64; 3]; 3] {
    let [xx, yy, zz] = Axis::ALL.map(|a| {
        let d = a.index();
        let mut hi = p;
        hi[d] += 1;
        let index = |x| m.grid.face_unchecked(a, x);
        (u[d][index(hi)] - u[d][index(p)]) / [m.dx, m.h[p[1]], m.dz][d]
    });
    let [xy, yx] = mixed::<0, 1>(m, u, p);
    let [xz, zx] = mixed::<0, 2>(m, u, p);
    let [zy, yz] = mixed::<2, 1>(m, u, p);
    [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]]
}

impl Correction {
    fn from_gradient(g: [[f64; 3]; 3], k: f64, nu: f64) -> Result<Self, Error> {
        let q = sst::reynolds_stress(sst::ReynoldsLaw::Qcr2000, g, k, nu)
            .map_err(|_| Error::ArithmeticFailure)?;
        // The scaled linear part is already in the implicit MAC operator.
        // Keep just the additional mean stress (opposite covariance sign).
        let mut delta = Self {
            scale: q.scale,
            ..Self::default()
        };
        for a in 0..3 {
            let (b, c) = ((a + 1) % 3, (a + 2) % 3);
            let dev = (2. / 3.) * ((g[a][a] - g[b][b]) + (g[a][a] - g[c][c]));
            delta.normal[a] = checked(q.scale * (-q.raw_deviator[a][a] - nu * dev))?;
            delta.shear[a] = checked(q.scale * (-q.raw_deviator[b][c] - nu * (g[b][c] + g[c][b])))?;
        }
        Ok(delta)
    }
}

// The edge receives a quarter of each cell volume. At an end the two
// repeated index pairs each receive an eighth. Normalize by edge volume.
pub(super) fn edge(
    m: &Mesh,
    data: &[Correction],
    energy: &[f64],
    ids: [usize; 4],
    missing: usize,
) -> (f64, f64) {
    let average = |[a, b, c, d]: [f64; 4]| {
        if missing == 1 {
            return 0.25 * (a + b + c + d);
        }
        let height = |i: usize| m.h[(i / m.nx) % m.ny];
        let (lo, hi) = (height(ids[0]), height(ids[2]));
        0.5 * (lo * (a + b) + hi * (c + d)) / (lo + hi)
    };
    (
        average(ids.map(|i| data[i].shear[missing])),
        average(ids.map(|i| energy[i])),
    )
}

pub(super) struct Limits {
    pub cells: usize,
    pub limited: usize,
    pub minimum: f64,
}

pub(super) fn freeze(
    m: &Mesh,
    old: &Fields,
    cells: &mut [Cell],
    data: &mut [Correction],
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Limits, Error> {
    let mut count = Limits {
        cells: 0,
        limited: 0,
        minimum: 1.,
    };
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
                let c = m.grid.cell_unchecked(p);
                let g = gradient(m, &old.velocity, p);
                let t = Correction::from_gradient(g, old.q[0][c], cells[c].nu_t)?;
                data[c] = t;
                cells[c].nu_t = checked(cells[c].nu_t * t.scale)?;
                count.minimum = count.minimum.min(t.scale);
                count.limited += usize::from(t.scale < 1.);
                count.cells += 1;
            }
        }
    }
    Ok(count)
}
