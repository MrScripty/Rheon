//! Hydrostatic head for a resolved layer on a cut grid.
//!
//! Pressure samples lie on the Cartesian lattice. Treating a wet-volume
//! fraction as a column height breaks equilibrium beside an obstruction.
//! Extend a resolved height over the blocked region for the vertical
//! pressure differences only. All physical inventories retain wet volumes.

mod surface;
use super::{
    Axis, Cell, Error, Layer, Point, ROUND_OFF, Result, State, fraction, neighbor, volume,
};
use crate::CutCellWall;
use crate::voxel_material::{checked, coordinate};

#[derive(Clone, Copy)]
pub(crate) struct PressureLayer {
    axis: Axis,
    gravity: f64,
    high: bool,
}

impl PressureLayer {
    pub(crate) fn new(state: &State, g: Point) -> Option<Self> {
        let cut = state.cut_cell_geometry()?;
        let mut active = Axis::ALL.into_iter().filter(|a| g[a.index()] != 0.);
        let axis = active.next()?;
        let gravity = g[axis.index()];
        let liquid = state.materials.liquid().density();
        let gas = state.materials.gas().density();
        if cut.is_fragmented()
            || active.next().is_some()
            || liquid == gas
            || state.periodic_axes()[axis.index()]
            || state.solid_frame().is_some()
            || !state.open_boundaries().is_empty()
            || cut.spanning_axis() == Some(axis)
        {
            return None;
        }
        Some(Self {
            axis,
            gravity,
            high: (gravity > 0.) == (liquid > gas),
        })
    }

    fn layer(self) -> Layer {
        Layer {
            d: self.axis.index(),
            high: self.high,
        }
    }

    // The operator uses the arithmetic average of two half-column
    // densities. Preserve that convention on each side of the cut.
    pub(crate) fn density(self, state: &State, axis: Axis, p: Cell, ordinary: f64) -> Result<f64> {
        if axis != self.axis || !state.interior_face(axis, p) {
            return Ok(ordinary);
        }
        let mut low = p;
        low[axis.index()] -= 1;
        if volume(state, p) == 1. && volume(state, low) == 1. {
            return Ok(ordinary);
        }
        let layer = self.layer();
        let rho = |f| state.materials.density(f);
        Ok(0.5 * rho(layer.extension(state, low)?) + 0.5 * rho(layer.extension(state, p)?))
    }

    // Ordinary extrapolation assumes pressure is linear in each cell.
    // Replace only its hydrostatic contribution with the integral of the
    // two piecewise-constant densities from the lower cell face to the
    // wall. Subtract the half-column already in the stored pressure.
    pub(crate) fn wall(
        self,
        state: &State,
        wall: &CutCellWall,
        pressure: &mut f64,
        moment: &mut Point,
    ) -> Result<()> {
        let grid = state.geometry();
        let p = coordinate(grid, wall.cell);
        let d = self.axis.index();
        let layer = self.layer();
        let h = layer.extension(state, p)?;
        if h > ROUND_OFF && h < 1. - ROUND_OFF && !layer.resolved(state, p) {
            return Ok(());
        }
        let rho = |f| state.materials.density(f);
        let base = rho(h);
        let mut sides = 0;
        let mut sum = 0.;
        for high in [false, true] {
            if let Some(q) = neighbor(state, p, d, high) {
                sum += 0.5 * base + 0.5 * rho(layer.extension(state, q)?);
                sides += 1;
            }
        }
        if sides == 0 {
            return Ok(());
        }
        let mean = sum / sides as f64;
        if mean == base && (h == 0. || h == 1.) {
            return Ok(());
        }
        let width = grid.spacing()[d];
        let center = grid.cell_position(p).ok_or(Error::GeometryMismatch)?;
        let eta = (0.5 + (wall.centroid_m[d] - center[d]) / width).clamp(0., 1.);
        let span = state.cut_cell_geometry().and_then(|c| c.spanning_axis());
        let half = if span.is_some() {
            (3. * wall.covariance_m2()[d][d]).sqrt() / width
        } else {
            0.
        };
        let covariance = wall.covariance_m2();
        let level = if self.high { 1. - h } else { h };
        let clipped = if span.is_none() && level > 0. && level < 1. && covariance[d][d] > 0. {
            surface::hinge(state, p, wall, d, level)?
        } else {
            None
        };
        let (water, slope, extra) = if let Some((cap, arm)) = clipped {
            if self.high {
                (cap, 0., arm)
            } else {
                (eta - cap, 1., arm.map(|x| -x))
            }
        } else {
            let (water, slope) = wall_moments(self.high, h, eta, half);
            (water, slope, [0.; 3])
        };
        let local = rho(0.) * (eta - 0.5) + (rho(1.) - rho(0.)) * (water - 0.5 * h);
        *pressure = checked(*pressure + self.gravity * width * (local - mean * (eta - 0.5)))?;
        for i in 0..3 {
            let linear = covariance[i][d] * (rho(slope) - mean);
            let interface = width * (rho(1.) - rho(0.)) * extra[i];
            moment[i] = checked(moment[i] + self.gravity * (linear + interface))?;
        }
        Ok(())
    }
}

// For a periodic prism the patch has a uniform distribution of vertical
// coordinates. Integrate both pressure and its first moment exactly.
// For a degenerate fragment retain the existing centroid quadrature.
fn wall_moments(high: bool, h: f64, eta: f64, half: f64) -> (f64, f64) {
    let level = if high { 1. - h } else { h };
    let (above, slope) = if eta + half <= level {
        (0., 0.)
    } else if eta - half >= level {
        (eta - level, 1.)
    } else {
        let t = (eta + half - level) / (2. * half);
        (half * t * t, t * t * (3. - 2. * t))
    };
    if high {
        (above, slope)
    } else {
        (eta - above, 1. - slope)
    }
}

impl Layer {
    // A pure cell may have all of its gas or liquid hidden by the solid.
    // Extend a height from connected transverse neighbors, integrating
    // it over the solid only. The wet part is always the measured phase.
    fn extension(&self, state: &State, p: Cell) -> Result<f64> {
        let f = fraction(state, p);
        let wet = volume(state, p);
        if wet == 1. || !self.resolved(state, p) {
            return Ok(f);
        }
        if f > ROUND_OFF && f < 1. - ROUND_OFF {
            return self.depth(state, p);
        }
        let mut heights = 0.;
        let mut weights = 0.;
        for a in 0..3 {
            if a == self.d {
                continue;
            }
            for high in [false, true] {
                let mut q = p;
                for k in 1..state.geometry().counts()[a] {
                    let Some(next) = neighbor(state, q, a, high) else {
                        break;
                    };
                    q = next;
                    let other = fraction(state, q);
                    let size = volume(state, q);
                    if (other - f).abs() <= ROUND_OFF && size < 1. {
                        continue;
                    }
                    if other > ROUND_OFF && other < 1. - ROUND_OFF && self.resolved(state, q) {
                        let weight = size / (k as f64).powi(2);
                        heights += weight * self.depth(state, q)?;
                        weights += weight;
                    }
                    break;
                }
            }
        }
        if weights == 0. {
            return Ok(f);
        }
        let u = (heights / weights).clamp(0., 1.);
        let hidden = (u - self.projected(state, p, u)?).clamp(0., 1. - wet);
        Ok((f * wet + hidden).clamp(0., 1.))
    }
}
