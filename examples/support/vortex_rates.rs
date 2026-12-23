//! Initial MAC face integrals for the periodic translating Taylor–Green vortex.
use rheon::Axis;
use std::f64::consts::{PI, TAU};

const AMPLITUDE: f64 = 0.5;
const NU: f64 = 1. / 256.;

/// Mean normal velocity (m/s), then signed acceleration (m/s²) from
/// advection, viscous stress and pressure at t = 0. The face centre and
/// common X/Y spacing are in metres. The flow is independent of Z.
pub fn rates(axis: Axis, [x, y, _]: [f64; 3], h: f64, speed: f64) -> [f64; 4] {
    let (sx, cx) = (TAU * x + 0.37).sin_cos();
    let (sy, cy) = (TAU * y + 0.23).sin_cos();
    let averaged = AMPLITUDE * (PI * h).sin() / (PI * h);
    let (mean, fluctuation, dx, normal) = match axis {
        Axis::X => (speed, averaged * sx * cy, TAU * averaged * cx * cy, sx * cx),
        Axis::Y => (0., -averaged * cx * sy, TAU * averaged * sx * sy, sy * cy),
        Axis::Z => return [0.; 4],
    };
    // The nonlinear term is constant across this face and cancels the
    // pressure acceleration. Averaging its two factors separately would
    // incorrectly attenuate it by a squared sinc.
    let pressure = TAU * AMPLITUDE.powi(2) * normal;
    let advection = -speed * dx - pressure;
    let viscosity = -2. * TAU.powi(2) * NU * fluctuation;
    [mean + fluctuation, advection, viscosity, pressure]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Integrate the pointwise equations without simplifying u·∇u.
    // The off-diagonal strain is zero, leaving only the normal stress.
    fn point(axis: Axis, [x, y, _]: [f64; 3], speed: f64) -> [f64; 4] {
        let x = TAU * x + 0.37;
        let y = TAU * y + 0.23;
        let u = speed + 0.5 * x.sin() * y.cos();
        let v = -0.5 * x.cos() * y.sin();
        let ux = PI * x.cos() * y.cos();
        let uy = -PI * x.sin() * y.sin();
        let (value, dx, dy, second, phase) = match axis {
            Axis::X => (u, ux, uy, -TAU * PI * x.sin() * y.cos(), x),
            Axis::Y => (v, -uy, -ux, TAU * PI * x.cos() * y.sin(), y),
            Axis::Z => return [0.; 4],
        };
        [
            value,
            -u * dx - v * dy,
            2. * second / 256.,
            PI * (2. * phase).sin() / 4.,
        ]
    }

    #[test]
    fn face_rates_match_eight_point_gauss_legendre() {
        let nodes = [
            (0.1834346424956498, 0.362683783378362),
            (0.525532409916329, 0.3137066458778873),
            (0.7966664774136267, 0.2223810344533745),
            (0.9602898564975363, 0.1012285362903763),
        ];
        for speed in [-0.25, 0., 0.25] {
            for h in [1. / 8., 1. / 24., 1. / 128.] {
                for (axis, t) in [(Axis::X, 1), (Axis::Y, 0), (Axis::Z, 0)] {
                    for center in [[0.25, 0.375, 0.], [0.75, 0.875, 0.2], [0.13, 0.32, 0.1]] {
                        let mut integral = [0.; 4];
                        for (node, weight) in nodes {
                            for sign in [-1., 1.] {
                                let mut p = center;
                                p[t] += sign * node * h / 2.;
                                for (sum, value) in integral.iter_mut().zip(point(axis, p, speed)) {
                                    *sum += 0.5 * weight * value;
                                }
                            }
                        }
                        let exact = rates(axis, center, h, speed);
                        for (a, b) in exact.into_iter().zip(integral) {
                            assert!((a - b).abs() < 4e-15, "{axis:?} {center:?} {a} vs {b}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn velocity_and_total_acceleration_have_zero_mac_divergence() {
        for n in [8, 24, 64] {
            let h = 1. / n as f64;
            for speed in [-0.25, 0., 0.25] {
                let face = |axis, x, y| {
                    let [u, a, v, p] = rates(axis, [x, y, 0.], h, speed);
                    [u, a + v + p]
                };
                for i in 0..n {
                    for j in 0..n {
                        let x = i as f64 * h;
                        let y = j as f64 * h;
                        let left = face(Axis::X, x, y + h / 2.);
                        let right = face(Axis::X, x + h, y + h / 2.);
                        let bottom = face(Axis::Y, x + h / 2., y);
                        let top = face(Axis::Y, x + h / 2., y + h);
                        for k in 0..2 {
                            let div = ((right[k] - left[k]) + (top[k] - bottom[k])) / h;
                            assert!(div.abs() < 3e-13, "n={n} U={speed} cell {i} {j} div={div}");
                        }
                    }
                }
            }
        }
    }
}
