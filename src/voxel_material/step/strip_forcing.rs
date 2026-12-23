//! Borrow already accepted pressure or the provisional inlet sample to
//! predict the acceleration history seen by the implicit wall layers.
use super::{
    Axis, MomentumTransport, VoxelMaterialError as Error, VoxelMaterialSimulation as Simulation,
    VoxelMaterialState as State, checked, divide, multiply,
};

impl Simulation {
    /// Predict body and pressure acceleration during each wall-strip
    /// solve. Requires stationary wall strips and non-incremental momentum.
    /// Call once before the first step. No extra field is allocated.
    ///
    /// Uses the previous interval pressure when available. While an
    /// integrated inlet ramp is active, its projected mean velocity
    /// change supplies the acceleration instead. Skip pressure from
    /// the last ramp interval on the first hold step. Without a pressure
    /// history or during that ramp, only periodic directions or opposing
    /// equal-pressure openings predict gravity. The final projection and body
    /// forces still supply the complete physical impulse.
    pub fn enable_wall_strip_forcing(&mut self) -> Result<(), Error> {
        if self.state.generation() != 0
            || self.momentum_transport() == MomentumTransport::Incremental
            || self.uses_wall_strip_forcing()
        {
            return Err(Error::UnsupportedWallStrips);
        }
        self.strips
            .as_mut()
            .ok_or(Error::UnsupportedWallStrips)?
            .forcing = true;
        Ok(())
    }

    /// Whether the wall layers use the acceleration predictor.
    pub fn uses_wall_strip_forcing(&self) -> bool {
        self.strips.as_ref().is_some_and(|s| s.forcing)
    }
}

// Ratio of endpoint change to interval-mean change of the smooth inlet.
// With q the fraction still ramping and x in [0,1] on the active span,
// integrate p' and (1-q*x)p' by Simpson quadrature. Both are at most
// cubic. Positive terms avoid subtracting nearly equal endpoint speeds.
fn end_ratio(t: f64, dt: f64, duration: f64) -> Result<f64, Error> {
    let span = (duration - t).min(dt);
    let q = span / dt;
    let rate = |x: f64| ((t + x * span) / duration) * (((duration - t) - x * span) / duration);
    let [a, b, c] = [0., 0.5, 1.].map(rate);
    let mean = a + 4. * (1. - 0.5 * q) * b + (1. - q) * c;
    divide(a + 4. * b + c, mean)
}

pub(super) struct Predictor<'a> {
    start: &'a State,
    ramp: Option<(&'a State, f64)>,
    pressure: Option<&'a [f64]>,
    gravity: [f64; 3],
    dt: f64,
}

impl<'a> Predictor<'a> {
    pub(super) fn new(
        start: &'a State,
        sample: Option<&'a State>,
        duration: Option<f64>,
        previous_start: Option<f64>,
        gravity: [f64; 3],
        dt: f64,
    ) -> Result<Self, Error> {
        let ramp = match sample {
            Some(s) => Some((
                s,
                end_ratio(start.time, dt, duration.ok_or(Error::InvalidInletRamp)?)?,
            )),
            None => None,
        };
        // The pressure from the last ramp interval includes maintaining
        // the change in prescribed speed. Reusing it just after the ramp
        // would continue accelerating the wall layers for one extra step.
        let first_hold = duration
            .zip(previous_start)
            .is_some_and(|(end, t)| t < end && start.time >= end);
        let pressure = if first_hold || ramp.is_some() {
            None
        } else {
            start.pressure()
        };
        // In a sealed vessel gravity is a potential force. Predicting
        // it without the matching pressure creates false shear from rest.
        // Retain it without pressure history only when a hydrostatic
        // pressure drop in this direction is ruled out by the boundaries.
        let gravity = if pressure.is_none() {
            std::array::from_fn(|d| {
                let [lo, hi] = start.open.0[d].map(|f| f.and_then(|face| face.pressure()));
                if start.periodic.0[d] || (lo.is_some() && lo == hi) {
                    gravity[d]
                } else {
                    0.
                }
            })
        } else {
            gravity
        };
        Ok(Self {
            start,
            ramp,
            pressure,
            gravity,
            dt,
        })
    }

    pub(super) fn stages(&self, d: usize, face: usize) -> Result<(f64, [f64; 2]), Error> {
        let start = self.start;
        let body = multiply(self.dt, self.gravity[d])?;
        if let Some((sample, ratio)) = self.ramp {
            // Move to the starting velocity. For the inviscid stages,
            // enforce both the known mean change m and endpoint ratio*m:
            // A^-1 [(4-ratio)m/3, ratio*m] = [2m, (4 ratio - 6)m].
            let m = checked(sample.velocity[d][face] - start.velocity[d][face])?;
            return Ok((
                -m,
                [
                    checked(body + 2. * m)?,
                    checked(body + (4. * ratio - 6.) * m)?,
                ],
            ));
        }
        let Some(p) = self.pressure else {
            return Ok((0., [body; 2]));
        };
        // All primary faces are interior, on a stationary single-fluid
        // mesh. Match the pressure correction's distance and density,
        // including on partial faces. Aperture belongs in the flux.
        let grid = &start.grid;
        let [nx, ny, _] = grid.face_counts(Axis::ALL[d]);
        let hi = [face % nx, face / nx % ny, face / nx / ny];
        let mut lo = hi;
        lo[d] = start.periodic.previous(d, hi[d], grid.counts()[d]);
        let right = grid.cell_unchecked(hi);
        let rho = start.materials.density(start.liquid_fraction[right]);
        let jump = checked(p[right] - p[grid.cell_unchecked(lo)])?;
        let gradient = divide(jump, multiply(rho, grid.spacing()[d])?)?;
        let change = checked(body - multiply(self.dt, gradient)?)?;
        Ok((0., [change; 2]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrated_ramp_predicts_the_imposed_endpoint_and_mean() {
        let speed = |x: f64| {
            let s = x.min(1.);
            s * s * (3. - 2. * s)
        };
        let integral = |x: f64| {
            let s = x.min(1.);
            s.powi(3) * (1. - 0.5 * s) + (x - s)
        };
        for (start, dt) in [
            (0., 0.125),
            (0.125, 0.125),
            (0.5, 0.5),
            (0.75, 0.5),
            (0., 1.5),
        ] {
            let ratio = end_ratio(start, dt, 1.).unwrap();
            let mean = (integral(start + dt) - integral(start)) / dt - speed(start);
            let end = speed(start + dt) - speed(start);
            assert!((ratio * mean - end).abs() < 2e-15);
            let [first, last] = [2. * mean, (4. * ratio - 6.) * mean];
            let v = (5. * first - last) / 12.;
            let w = 0.75 * first + 0.25 * last;
            assert!((w - end).abs() < 2e-15);
            assert!((0.75 * v + 0.25 * w - mean).abs() < 2e-15);
        }
        let r = end_ratio(1_f64.next_down(), 0.1, 1.).unwrap();
        assert!((r - 1.).abs() < 1e-14);
    }
}
