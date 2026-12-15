//! Zero-pressure-gradient laminar flow. The similarity coordinate is
//! η = y / √(νx/U∞), with f(0) = f′(0) = 0 and f′(∞) = 1.
use rheon::Axis;

const WALL_CURVATURE: f64 = 0.332_057_336_215;
const STEP: f64 = 0.125;
const INTERVALS: usize = 96; // Beyond η = 12 the velocity is uniform to 11 places.
type Series = [f64; 13];

// Horner evaluation of f and its first two derivatives.
fn evaluate(series: &Series, offset: f64) -> [f64; 3] {
    let [mut f, mut u, mut shear] = [0.; 3];
    for &c in series.iter().rev() {
        shear = shear * offset + 2. * u;
        u = u * offset + f;
        f = f * offset + c;
    }
    [f, u, shear]
}

pub(super) struct Blasius {
    nu: f64,
    speed: f64,
    curve: Vec<Series>,
    displacement: f64,
}

impl Blasius {
    pub(super) fn new(nu: f64, speed: f64) -> Self {
        // Integrate once with local Taylor series. The coefficient of
        // degree n−3 in f‴ = −f f″/2 determines the next coefficient of f.
        let mut curve = Vec::with_capacity(INTERVALS);
        let mut state = [0., 0., WALL_CURVATURE];
        for _ in 0..INTERVALS {
            let mut a = Series::default();
            a[..3].copy_from_slice(&[state[0], state[1], 0.5 * state[2]]);
            for n in 3..a.len() {
                let product: f64 = (2..n)
                    .map(|i| a[n - 1 - i] * a[i] * (i * (i - 1)) as f64)
                    .sum();
                a[n] = -0.5 * product / (n * (n - 1) * (n - 2)) as f64;
            }
            state = evaluate(&a, STEP);
            curve.push(a);
        }
        let displacement = INTERVALS as f64 * STEP - state[0];
        Self {
            nu,
            speed,
            curve,
            displacement,
        }
    }

    // Return f, f′ and ηf′−f. Continue the streamfunction linearly in
    // the outer flow so its displacement remains finite as x tends to 0.
    fn profile(&self, eta: f64) -> [f64; 3] {
        let i = (eta / STEP) as usize;
        if let Some(a) = self.curve.get(i) {
            let [f, u, _] = evaluate(a, eta - i as f64 * STEP);
            [f, u, eta * u - f]
        } else {
            [eta - self.displacement, 1., self.displacement]
        }
    }

    /// Streamfunction per unit span in m²/s, including its limit at x = 0.
    pub(super) fn psi(&self, x: f64, y: f64) -> f64 {
        if x == 0. {
            return self.speed * y;
        }
        let scale = (self.nu * x / self.speed).sqrt();
        self.speed * scale * self.profile(y / scale)[0]
    }

    /// Point velocity in m/s downstream of the leading edge (x > 0).
    pub(super) fn velocity(&self, x: f64, y: f64) -> [f64; 2] {
        let scale = (self.nu * x / self.speed).sqrt();
        let [_, u, v] = self.profile(y / scale);
        [self.speed * u, 0.5 * self.speed * scale / x * v]
    }

    /// Face averages from shared corner values cancel in the discrete
    /// divergence. Use identical corner coordinates on adjacent cells.
    pub(super) fn face(
        &self,
        axis: Axis,
        [i, j, _]: [usize; 3],
        origin: f64,
        dx: f64,
        dy: f64,
    ) -> f64 {
        let x = origin + i as f64 * dx;
        let y = j as f64 * dy;
        match axis {
            Axis::X if x == 0. => self.speed,
            Axis::X => (self.psi(x, (j + 1) as f64 * dy) - self.psi(x, y)) / dy,
            Axis::Y => (self.psi(x, y) - self.psi(origin + (i + 1) as f64 * dx, y)) / dx,
            Axis::Z => 0.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_velocity_and_flux_match_independently_normalized_profile() {
        // tools/plate_laminar.py solves the unit-curvature problem with
        // RK4, then scales to unit speed. Sample between Taylor nodes.
        let flow = Blasius::new(4e-4, 2.);
        let x = 0.5;
        let y = 1.137 * 0.01;
        let [u, v] = flow.velocity(x, y);
        assert!((flow.psi(x, y) / 0.02 - 0.213_770_625_939).abs() < 1e-10);
        assert!((u / 2. - 0.373_758_629_012).abs() < 1e-10);
        assert!((v / 0.02 - 0.211_192_935_248).abs() < 1e-10);
        assert_eq!(flow.velocity(x, 0.), [0., 0.]);
        let [u, v] = flow.velocity(x, 0.3);
        assert_eq!(u, 2.);
        assert!((v / 0.02 - 1.720_787_657_52).abs() < 1e-10);
    }

    #[test]
    fn face_values_include_the_displacement_flux() {
        let flow = Blasius::new(4e-4, 2.);
        let face = |axis, i, j| flow.face(axis, [i, j, 0], 0.5, 0.25, 0.01);
        let displacement = |x: f64| 1.720_787_657_52 * (4e-4 * x / 2.).sqrt();
        let flux = (0..20).map(|j| face(Axis::X, 0, j) * 0.01).sum::<f64>();
        assert!((flux - 2. * (0.2 - displacement(0.5))).abs() < 1e-11);
        let outflow = face(Axis::Y, 0, 20) * 0.25;
        assert!((outflow - 2. * (displacement(0.75) - displacement(0.5))).abs() < 1e-11);
    }

    #[test]
    fn staggered_field_conserves_volume_with_either_inlet() {
        let flow = Blasius::new(4e-5, 1.);
        let dx = 1. / 48.;
        let dy = 0.08 / 72.;
        for origin in [0., 0.25] {
            let face = |axis, i, j| flow.face(axis, [i, j, 1], origin, dx, dy);
            if origin == 0. {
                assert!((0..72).all(|j| face(Axis::X, 0, j) == 1.));
            }
            for i in 0..36 {
                assert_eq!(face(Axis::Y, i, 0), 0.);
                for j in 0..72 {
                    let du = face(Axis::X, i + 1, j) - face(Axis::X, i, j);
                    let dv = face(Axis::Y, i, j + 1) - face(Axis::Y, i, j);
                    assert!((du / dx + dv / dy).abs() < 1e-11);
                }
            }
        }
    }
}
