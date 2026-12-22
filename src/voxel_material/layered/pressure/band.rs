//! Direct solve on the wet XY cross-section of a backward step.
//! The Z transform gives one symmetric positive definite system per
//! frequency. Real sine and cosine partners use the same factorization.
use super::{Basis, Error, Mesh, allocate, divide, finite, multiply};
use crate::voxel_material::{checked, layered::Ledge};

pub(super) struct Band {
    step: Ledge,
    h: Vec<f64>,
    rhs: Vec<f64>,
    factors: Vec<f64>,
    ready: usize,
}

// Pack just the wet cells, with the shorter axis varying fastest. The
// number of skipped cells is a prefix rectangle because the step starts
// at (0,0). Both positive-direction neighbours of a wet cell are wet
// whenever present. Their offsets lie in 1..=min(nx,ny).
fn row(m: &Mesh, s: Ledge, i: usize, j: usize) -> usize {
    if m.nx <= m.ny {
        j * m.nx + i - s.lip * (j + 1).min(s.height)
    } else {
        i * m.ny + j - s.height * (i + 1).min(s.lip)
    }
}

fn visit(m: &Mesh, s: Ledge, mut f: impl FnMut(usize, usize)) {
    for j in 0..m.ny {
        let start = if j < s.height { s.lip } else { 0 };
        for i in start..m.nx {
            f(row(m, s, i, j), j * m.nx + i);
        }
    }
}

impl Band {
    pub(super) fn len(m: &Mesh, s: Ledge) -> Result<usize, Error> {
        if s.lip == 0
            || s.lip > m.nx - 2
            || s.height == 0
            || s.height > m.ny - 2
            || m.top.is_some()
            || m.developed
        {
            return Err(Error::InvalidSettings);
        }
        // The factor grows with the square of the shorter side, so it can
        // exceed 32 bits. The caller checks the conversion to bytes.
        let wet = m.nx * m.ny - s.lip * s.height;
        let stride = 1 + m.nx.min(m.ny);
        wet.checked_mul(stride)
            .and_then(|n| n.checked_mul(m.nz / 2 + 1))
            .and_then(|n| n.checked_add(m.ny + wet))
            .ok_or(Error::CapacityOverflow)
    }

    pub(super) fn new(m: &Mesh, step: Ledge) -> Result<Self, Error> {
        let count = Self::len(m, step)?;
        let wet = m.nx * m.ny - step.lip * step.height;
        let mut h = allocate(m.ny)?;
        h.copy_from_slice(&m.h);
        Ok(Self {
            step,
            h,
            rhs: allocate(wet)?,
            factors: allocate(count - m.ny - wet)?,
            ready: 0,
        })
    }

    pub(super) fn capacity(&self) -> usize {
        self.h.capacity() + self.rhs.capacity() + self.factors.capacity()
    }

    pub(super) fn matches(&self, m: &Mesh) -> bool {
        m.step == Some(self.step) && self.h == m.h && m.top.is_none() && !m.developed
    }

    pub(super) fn inverse(
        &mut self,
        m: &Mesh,
        z: &Basis,
        p: &mut [f64],
        tmp: &mut [f64],
        poll: &mut impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let plane = m.nx * m.ny;
        let size = (1 + m.nx.min(m.ny)) * self.rhs.len();
        z.transform(p, tmp, plane, false, poll)?;
        let mut modes = tmp.chunks_exact_mut(plane);
        let groups = z.eigenvalues().chunk_by(|a, b| a == b);
        for (index, same) in groups.enumerate() {
            poll()?;
            let block = self
                .factors
                .get_mut(index * size..(index + 1) * size)
                .ok_or(Error::GeometryMismatch)?;
            // Defer expensive work until cancellation can be polled.
            // An interrupted block will be reassembled from scratch.
            if index == self.ready {
                factor(m, self.step, same[0], block, poll)?;
                self.ready += 1;
            }
            for _ in same {
                let mode = modes.next().ok_or(Error::GeometryMismatch)?;
                visit(m, self.step, |r, c| self.rhs[r] = mode[c]);
                solve(block, &mut self.rhs, poll)?;
                visit(m, self.step, |r, c| mode[c] = self.rhs[r]);
            }
        }
        z.transform(tmp, p, plane, true, poll)
    }
}

// Before elimination a row stores its conductance to zero (slot 0),
// then positive conductances to later rows. Interior faces enter once.
// The periodic mode contributes h*ez to ground, the outlet face 2h*dz/dx.
fn factor(
    m: &Mesh,
    step: Ledge,
    ez: f64,
    block: &mut [f64],
    poll: &mut impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    let stride = 1 + m.nx.min(m.ny);
    let area = multiply(m.dx, m.dz)?;
    let x_scale = divide(m.dz, m.dx)?;
    for j in 0..m.ny {
        poll()?;
        let x = multiply(x_scale, m.h[j])?;
        let ground = multiply(ez, m.h[j])?;
        let y = if j + 1 < m.ny {
            divide(area, m.spacing_y(j + 1))?
        } else {
            0.
        };
        let start = if j < step.height { step.lip } else { 0 };
        for i in start..m.nx {
            let r = row(m, step, i, j);
            let entries = &mut block[r * stride..(r + 1) * stride];
            entries.fill(0.);
            entries[0] = ground;
            if i + 1 < m.nx {
                entries[row(m, step, i + 1, j) - r] = x;
            } else {
                entries[0] += 2. * x;
            }
            if j + 1 < m.ny {
                entries[row(m, step, i, j + 1) - r] = y;
            }
        }
    }
    // Banded LDLᵀ via star-mesh elimination. Removing pivot i adds
    // g_ij*g_ik/D_i between every pair of remaining neighbours, including
    // ground. All updates are additions, so a thin layer cannot cancel
    // the small grounding term in the Schur complement.
    let n = block.len() / stride;
    for i in 0..n {
        if i % 32 == 0 {
            poll()?;
        }
        let (pivot, remaining) = block[i * stride..].split_at_mut(stride);
        let count = (n - i - 1).min(stride - 1);
        let inverse = divide(1., checked(pivot[..=count].iter().sum())?)?;
        for (j, next) in remaining.chunks_exact_mut(stride).take(count).enumerate() {
            let weight = pivot[j + 1] * inverse;
            pivot[j + 1] = weight;
            if weight == 0. {
                continue;
            }
            next[0] += weight * pivot[0];
            let links = &pivot[j + 2..count + 1];
            for (g, &link) in next[1..].iter_mut().zip(links) {
                *g += weight * link;
            }
        }
        pivot[0] = inverse;
    }
    Ok(())
}

// Store D⁻¹ and the positive weights -L_ji in row i. The forward sweep
// sends source terms to neighbours before applying D⁻¹ to this row.
fn solve(
    factors: &[f64],
    rhs: &mut [f64],
    poll: &mut impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    let stride = factors.len() / rhs.len();
    for (i, row) in factors.chunks_exact(stride).enumerate() {
        if i % 1024 == 0 {
            poll()?;
        }
        let source = rhs[i];
        for (next, &weight) in rhs[i + 1..].iter_mut().zip(&row[1..]) {
            *next += source * weight;
        }
        rhs[i] = source * row[0];
    }
    for (i, row) in factors.chunks_exact(stride).enumerate().rev() {
        if i % 1024 == 0 {
            poll()?;
        }
        let mut value = rhs[i];
        for (&next, &weight) in rhs[i + 1..].iter().zip(&row[1..]) {
            value += next * weight;
        }
        rhs[i] = finite(value)?;
    }
    Ok(())
}
