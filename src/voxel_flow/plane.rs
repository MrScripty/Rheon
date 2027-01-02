//! Plane that divides a unit cube into water and air.

/// Water fills `n · x <= a` inside of the cube. The sizes of `n` add up to 1.
/// With `n = 0` the sign of `a` tells whether the cube is full.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Plane {
    pub n: [f64; 3],
    pub a: f64,
}

/// Fractions closer than this to 0 or 1 have no plane.
pub(super) const PURE: f64 = 1e-8;

fn sorted(mut m: [f64; 3]) -> [f64; 3] {
    m.sort_by(f64::total_cmp);
    // A tiny slope changes nothing but the rounding.
    if m[0] < 1e-7 {
        m[0] = 0.;
    }
    let sum: f64 = m.iter().sum();
    m.map(|m| m / sum)
}

/// Part of the unit cube with `m · x <= a`, for `m >= 0` with a sum of 1.
/// Follows Scardovelli and Zaleski, J. Comput. Phys. 164 (2000).
fn below(m: [f64; 3], a: f64) -> f64 {
    if a <= 0. {
        return 0.;
    }
    if a >= 1. {
        return 1.;
    }
    let [m1, m2, m3] = sorted(m);
    let b = a.min(1. - a);
    let m12 = m1 + m2;
    let cube = |v: f64| v * v * v;
    let part = if b < m1 {
        cube(b) / (6. * m1 * m2 * m3)
    } else if b < m2 {
        let first = m1 * m1 / (6. * m2 * m3);
        b * (b - m1) / (2. * m2 * m3) + first
    } else if b < m12.min(m3) {
        let sum = cube(b) - cube(b - m1) - cube(b - m2);
        if m1 == 0. {
            // The limit of no slope along the first axis.
            (2. * b - m2) / (2. * m3)
        } else {
            sum / (6. * m1 * m2 * m3)
        }
    } else if m12 <= m3 {
        (2. * b - m12) / (2. * m3)
    } else {
        (cube(b) - cube(b - m1) - cube(b - m2) - cube(b - m3)) / (6. * m1 * m2 * m3)
    };
    if a > 0.5 { 1. - part } else { part }
}

/// Inverse of [below].
fn offset(m: [f64; 3], part: f64) -> f64 {
    let v = part.min(1. - part).max(0.);
    let [m1, m2, m3] = sorted(m);
    let m12 = m1 + m2;
    let product = m1 * m2 * m3;
    let v1 = m1 * m1 / (6. * m2 * m3).max(1e-50);
    let v2 = v1 + (m2 - m1) / (2. * m3);
    let root = |a: [f64; 4]| {
        // The middle root of a cubic with three real ones.
        let [a0, a1, a2] = [a[0] / a[3], a[1] / a[3], a[2] / a[3]];
        let p = a1 / 3. - a2 * a2 / 9.;
        let q = (a1 * a2 - 3. * a0) / 6. - a2 * a2 * a2 / 27.;
        let size = (-p).max(0.).sqrt();
        let angle = (q / (size * size * size)).clamp(-1., 1.).acos() / 3.;
        size * (3f64.sqrt() * angle.sin() - angle.cos()) - a2 / 3.
    };
    let cube = |v: f64| v * v * v;
    let v3 = if m12 <= m3 {
        m12 / (2. * m3)
    } else {
        (m3 * m3 * (3. * m12 - m3) + m1 * m1 * (m1 - 3. * m3) + m2 * m2 * (m2 - 3. * m3))
            / (6. * product).max(1e-50)
    };
    let a = if v < v1 {
        (6. * product * v).cbrt()
    } else if v < v2 {
        0.5 * (m1 + (m1 * m1 + 8. * m2 * m3 * (v - v1)).sqrt())
    } else if v < v3 {
        let sum = cube(m1) + cube(m2) - 6. * product * v;
        root([sum, -3. * (m1 * m1 + m2 * m2), 3. * m12, -1.])
    } else if m12 <= m3 {
        m3 * v + 0.5 * m12
    } else {
        let sum = cube(m1) + cube(m2) + cube(m3) - 6. * product * v;
        root([sum, -3. * (m1 * m1 + m2 * m2 + m3 * m3), 3., -2.])
    };
    if part > 0.5 { 1. - a } else { a }
}

impl Plane {
    /// Plane with a normal that points out of the water. Its length does not
    /// matter.
    pub fn new(normal: [f64; 3], part: f64) -> Self {
        let sum: f64 = normal.iter().map(|n| n.abs()).sum();
        if part <= PURE || part >= 1. - PURE || sum <= 0. {
            let a = if part > 0.5 { 1. } else { -1. };
            return Self { n: [0.; 3], a };
        }
        let n = normal.map(|n| n / sum);
        // Mirror the axes along which the water lies at the high end.
        let mirrored: f64 = n.iter().map(|n| n.min(0.)).sum();
        let a = offset(n.map(f64::abs), part) + mirrored;
        Self { n, a }
    }

    /// Water in parts of a box inside of the cube.
    pub fn share(&self, low: [f64; 3], size: [f64; 3]) -> f64 {
        let (mut a, mut sum, mut m) = (self.a, 0., [0.; 3]);
        for d in 0..3 {
            let slope = self.n[d] * size[d];
            a -= self.n[d] * low[d] + slope.min(0.);
            m[d] = slope.abs();
            sum += m[d];
        }
        if sum <= 1e-14 {
            return if a >= 0. { 1. } else { 0. };
        }
        below(m.map(|m| m / sum), a / sum)
    }

    /// Point of the plane closest to the center of the cube.
    pub fn foot(&self) -> [f64; 3] {
        let square: f64 = self.n.iter().map(|n| n * n).sum();
        let sum: f64 = self.n.iter().sum();
        if square == 0. {
            return [0.5; 3];
        }
        let step = (self.a - 0.5 * sum) / square;
        self.n.map(|n| 0.5 + step * n)
    }
}

/// Normal out of the water from the fractions of the cells around, with X as
/// the fastest index. Exact for most planes. Follows the mixed scheme of
/// Aulisa et al., J. Comput. Phys. 225 (2007).
pub(super) fn normal(f: &[f64; 27]) -> [f64; 3] {
    let at = |c: [usize; 3]| f[c[0] + 3 * c[1] + 9 * c[2]];
    let mut best = ([0.; 3], 0.);
    let length = |n: [f64; 3]| n.iter().map(|n| n.abs()).sum::<f64>();
    for d in 0..3 {
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        let column = |i: usize, j: usize| {
            let cell = |k: usize| {
                let mut c = [0; 3];
                (c[d], c[a], c[b]) = (k, i, j);
                at(c)
            };
            cell(0) + cell(1) + cell(2)
        };
        let layer = |k: usize| {
            let cell = |i: usize, j: usize| {
                let mut c = [1; 3];
                (c[d], c[a], c[b]) = (k, i, j);
                at(c)
            };
            cell(0, 1) + cell(2, 1) + cell(1, 0) + cell(1, 2) + cell(1, 1)
        };
        let mut n = [0.; 3];
        n[d] = if layer(0) > layer(2) { 1. } else { -1. };
        n[a] = 0.5 * (column(0, 1) - column(2, 1));
        n[b] = 0.5 * (column(1, 0) - column(1, 2));
        let sum = length(n);
        if 1. / sum > best.1 {
            best = (n.map(|n| n / sum), 1. / sum);
        }
    }
    // Differences of weighted layers.
    let mut n = [0.; 3];
    for (k, f) in f.iter().enumerate() {
        let c = [k % 3, k / 3 % 3, k / 9];
        for d in 0..3 {
            let weight: f64 = (0..3)
                .filter(|&e| e != d)
                .map(|e| if c[e] == 1 { 2. } else { 1. })
                .product();
            n[d] += weight * f * (1. - c[d] as f64);
        }
    }
    let sum = length(n);
    if sum > 0. {
        let n = n.map(|n| n / sum);
        let most = n.iter().fold(0., |m: f64, n| m.max(n.abs()));
        // Both are equally good at the upright edges of a tank. Rounding must
        // not decide then.
        if best.1 > most + 1e-6 {
            return n;
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Water below a plane from many points.
    fn count(p: &Plane, low: [f64; 3], size: [f64; 3]) -> f64 {
        const N: usize = 40;
        let mut inside = 0;
        for k in 0..N * N * N {
            let c = [k % N, k / N % N, k / (N * N)];
            let x: [f64; 3] =
                std::array::from_fn(|d| low[d] + size[d] * (c[d] as f64 + 0.5) / N as f64);
            inside += usize::from((0..3).map(|d| p.n[d] * x[d]).sum::<f64>() <= p.a);
        }
        inside as f64 / (N * N * N) as f64
    }

    #[test]
    fn a_plane_cuts_off_the_given_part() {
        let normals = [
            [1., 0., 0.],
            [0., -1., 0.],
            [0.3, 0., -0.7],
            [0.5, 0.5, 0.],
            [1., 1., 1.],
            [-0.1, 0.3, 0.6],
            [0.45, -0.35, 0.2],
            [1e-5, 1., -2e-4],
            [1e-9, 0.4, 0.6],
        ];
        for n in normals {
            for part in [1e-6, 0.01, 0.1, 0.3, 0.5, 0.6, 0.85, 0.999] {
                let p = Plane::new(n, part);
                let whole = p.share([0.; 3], [1.; 3]);
                assert!((whole - part).abs() < 1e-9, "{n:?} {part}: {whole}");
                let (low, size) = ([0.25, 0., 0.5], [0.5, 1., 0.25]);
                let (got, points) = (p.share(low, size), count(&p, low, size));
                assert!((got - points).abs() < 0.03, "{n:?} {part}: {got} {points}");
            }
        }
    }

    #[test]
    fn halves_of_a_cube_add_up() {
        let p = Plane::new([0.2, -0.5, 0.3], 0.37);
        for d in 0..3 {
            let mut size = [1.; 3];
            size[d] = 0.5;
            let mut high = [0.; 3];
            high[d] = 0.5;
            let sum = p.share([0.; 3], size) + p.share(high, size);
            assert!((0.5 * sum - 0.37).abs() < 1e-12);
        }
    }

    #[test]
    fn the_normal_of_a_plane_is_exact() {
        for n in [[0., 0., 1.], [0.2, -0.1, 0.7], [0.6, 0.3, -0.1]] {
            let p = Plane::new(n, 0.5);
            let f = std::array::from_fn(|k| {
                let c = [k % 3, k / 3 % 3, k / 9];
                p.share(c.map(|c| c as f64 - 1.), [1.; 3])
            });
            let got = normal(&f);
            for d in 0..3 {
                assert!((got[d] - p.n[d]).abs() < 0.01, "{n:?} {got:?}");
            }
        }
    }
}
