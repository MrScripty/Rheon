//! Add one equal and opposite correction per internal X face. X rows
//! have equal volumes even on a graded Y grid. Work in the unpublished
//! scalar fields until all donors and corrections have been evaluated.
use super::{Axis, Error, Ledger, MAX_VOXEL_AXIS_CELLS, Transport, finite};

fn correction(up: f64, q: f64, down: f64, c: f64, retained: f64) -> f64 {
    let back = q - up;
    let forward = down - q;
    if back.is_sign_positive() != forward.is_sign_positive() {
        return 0.;
    }
    let slope = back.abs().min(forward.abs()).copysign(forward);
    // The transported face trace is halfway along the unswept part
    // of the donor cell. Bound its change using both adjacent jumps.
    // The receiver keeps at least half its imported donor weight.
    // At the source, each of at most two exports may redirect half
    // the remaining weight towards the upstream sample. This includes
    // all transverse outflow and explicit diffusion in the bound.
    0.5 * (c * (1. - c)).min(retained) * slope
}

impl Transport<'_> {
    pub(super) fn limited_x(
        &self,
        next: &mut [Vec<f64>; 2],
        ledger: &mut [Ledger; 2],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let m = self.mesh;
        let mut courant = 0_f64;
        let mut retained = [0.; MAX_VOXEL_AXIS_CELLS];
        for z in 0..m.nz {
            for y in 0..m.ny {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let first = m.step.filter(|s| y < s.height).map_or(0, |s| s.lip);
                let start = m.grid.cell_unchecked([0, y, z]);
                for (a, log) in ledger.iter_mut().enumerate() {
                    let old = &self.old[a][start..start + m.nx];
                    let row = &mut next[a][start..start + m.nx];
                    for x in first..m.nx {
                        let (loss, gain) = self.explicit([x, y, z], a, log)?;
                        courant = courant.max(loss);
                        if courant <= 1. {
                            retained[x] = 1. - loss;
                            row[x] = finite(retained[x] * old[x] + gain)?;
                        }
                    }
                    // Keep scanning all loss coefficients on rejection.
                    if courant > 1. {
                        continue;
                    }
                    let face = m.grid.face_unchecked(Axis::X, [0, y, z]);
                    for x in first + 1..m.nx {
                        let u = self.velocity[0][face + x];
                        let (up, src, dst) = if u > 0. && x > first + 1 {
                            (x - 2, x - 1, x)
                        } else if u < 0. && x + 1 < m.nx {
                            (x + 1, x, x - 1)
                        } else {
                            // No extrapolation past the step or an opening.
                            continue;
                        };
                        let c = self.dt * u.abs() / m.dx;
                        let change = correction(old[up], old[src], old[dst], c, retained[src]);
                        row[src] = finite(row[src] - change)?;
                        row[dst] = finite(row[dst] + change)?;
                    }
                }
            }
        }
        if courant > 1. {
            return Err(Error::Courant {
                actual: courant,
                limit: 1.,
            });
        }
        Ok(courant)
    }
}
