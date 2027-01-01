//! Distance from the surface of a body, on a grid that moves with it, and the
//! open parts of squares that follow from it.
use crate::{CollisionMesh, parallel::for_each_row_of};

/// Spacing of the exact distances that the values far away lie between.
const BLOCK: usize = 8;
/// Cells around the surface with exact distances.
const BAND: f64 = 4.;
/// Limit of the values of a body.
const MOST: f64 = 3e7;

/// Distances are positive in the fluid. They are exact near the surface.
pub(super) struct Shape {
    pub low: [f64; 3],
    pub h: f64,
    pub n: [usize; 3],
    pub values: Vec<f32>,
}

impl Shape {
    /// Values with a spacing of `h`, or more for a large body.
    pub fn new(mesh: &CollisionMesh, h: f64) -> Self {
        let (a, b) = mesh.bounds();
        let count = |h: f64| (0..3).map(|d| (b[d] - a[d]) / h + 8.).product::<f64>();
        let h = h * (count(h) / MOST).cbrt().max(1.);
        let low = a.map(|a| a - 3. * h);
        let n: [usize; 3] = std::array::from_fn(|d| ((b[d] - a[d]) / h).ceil() as usize + 7);
        let mut shape = Self {
            low,
            h,
            n,
            values: vec![0.; n.iter().product()],
        };
        let spans = Spans::new(mesh, low, h, n);
        let place = |c: [usize; 3]| std::array::from_fn::<_, 3, _>(|d| low[d] + c[d] as f64 * h);
        let blocks = n.map(|n| n.div_ceil(BLOCK) + 1);
        let layer = blocks[0] * blocks[1];
        let mut far = vec![0.; layer * blocks[2]];
        for_each_row_of(&mut far, blocks[0], |row, out| {
            for (i, v) in out.iter_mut().enumerate() {
                let c = [i, row % blocks[1], row / blocks[1]].map(|c| c * BLOCK);
                *v = mesh.nearest_surface_sq(place(c), f64::INFINITY).sqrt();
            }
        });
        let reach = (BAND + 3f64.sqrt() * BLOCK as f64) * h;
        for_each_row_of(&mut shape.values, n[0], |row, out| {
            let (j, k) = (row % n[1], row / n[1]);
            for (i, v) in out.iter_mut().enumerate() {
                let c = [i, j, k];
                let base = c.map(|c| c / BLOCK);
                let part = c.map(|c| (c % BLOCK) as f64 / BLOCK as f64);
                let (mut size, mut near) = (0., f64::INFINITY);
                for t in 0..8 {
                    let high = [t & 1, t >> 1 & 1, t >> 2];
                    let weight = |d: usize| if high[d] == 1 { part[d] } else { 1. - part[d] };
                    let at = base[0] + high[0];
                    let at = at + blocks[0] * (base[1] + high[1]);
                    let value = far[at + layer * (base[2] + high[2])];
                    size += (0..3).map(weight).product::<f64>() * value;
                    near = near.min(value);
                }
                if near < reach {
                    // The surface is at most this far away.
                    let most = near + 2. * 3f64.sqrt() * BLOCK as f64 * h;
                    size = mesh.nearest_surface_sq(place(c), most * most).sqrt();
                }
                let sign = if spans.inside(i, j, k) { -1. } else { 1. };
                *v = (sign * size) as f32;
            }
        });
        shape
    }

    /// Distance of a point from the surface, in the frame of the body.
    pub fn distance(&self, x: [f64; 3]) -> f64 {
        let mut base = [0; 3];
        let mut part = [0.; 3];
        let mut beyond = 0.;
        for d in 0..3 {
            let y = (x[d] - self.low[d]) / self.h;
            let inner = y.clamp(0., (self.n[d] - 1) as f64);
            beyond += (y - inner) * (y - inner);
            base[d] = (inner as usize).min(self.n[d] - 2);
            part[d] = inner - base[d] as f64;
        }
        let [nx, ny, _] = self.n;
        let q = base[0] + nx * (base[1] + ny * base[2]);
        let along = |q: usize| {
            let [a, b] = [self.values[q], self.values[q + 1]].map(f64::from);
            a + part[0] * (b - a)
        };
        let across = |q: usize| {
            let [a, b] = [along(q), along(q + nx)];
            a + part[1] * (b - a)
        };
        let [a, b] = [across(q), across(q + nx * ny)];
        a + part[2] * (b - a) + self.h * beyond.sqrt()
    }

    /// Ends of the body along each axis.
    pub fn bounds(&self) -> [[f64; 2]; 3] {
        std::array::from_fn(|d| {
            let high = self.low[d] + (self.n[d] - 4) as f64 * self.h;
            [self.low[d] + 3. * self.h, high]
        })
    }
}

/// Parts of the rows along X that lie inside of a closed surface.
struct Spans {
    n: [usize; 3],
    low: f64,
    h: f64,
    /// Places where a row enters (1) or leaves (-1) the body.
    rows: Vec<Vec<(f64, i8)>>,
}

impl Spans {
    fn new(mesh: &CollisionMesh, low: [f64; 3], h: f64, n: [usize; 3]) -> Self {
        let mut rows = vec![Vec::new(); n[1] * n[2]];
        // A tiny shift keeps the rows away from edges between triangles.
        let shift = [3.1e-7 * h, 7.3e-7 * h];
        for t in mesh.triangles() {
            let v = t.map(|i| {
                let v = mesh.vertices()[i];
                [v[0], v[1] - low[1] - shift[0], v[2] - low[2] - shift[1]]
            });
            let range = |d: usize| {
                let all = v.map(|v| v[d] / h);
                let first = all.iter().fold(f64::MAX, |m, v| m.min(*v)).ceil().max(0.);
                let last = all.iter().fold(f64::MIN, |m, v| m.max(*v)).floor();
                first as usize..((last + 1.).max(0.) as usize).min(n[d])
            };
            let twice = |a: [f64; 3], b: [f64; 3], y: f64, z: f64| {
                (a[1] - y) * (b[2] - z) - (a[2] - z) * (b[1] - y)
            };
            for k in range(2) {
                for j in range(1) {
                    let (y, z) = (j as f64 * h, k as f64 * h);
                    let w = [0, 1, 2].map(|i| twice(v[(i + 1) % 3], v[(i + 2) % 3], y, z));
                    let all = |sign: f64| w.iter().all(|w| sign * w > 0.);
                    if all(1.) || all(-1.) {
                        let sum: f64 = w.iter().sum();
                        let x = (0..3).map(|i| w[i] * v[i][0]).sum::<f64>() / sum;
                        // The normal points out of the body.
                        rows[j + n[1] * k].push((x, if sum < 0. { 1 } else { -1 }));
                    }
                }
            }
        }
        for row in &mut rows {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        Self {
            n,
            low: low[0],
            h,
            rows,
        }
    }

    fn inside(&self, i: usize, j: usize, k: usize) -> bool {
        let x = self.low + i as f64 * self.h;
        let row = self.rows[j + self.n[1] * k].iter();
        let before = row.take_while(|c| c.0 < x);
        before.map(|c| i32::from(c.1)).sum::<i32>() != 0
    }
}

/// Positive part of a triangle for values at its corners.
fn triangle(v: [f64; 3]) -> f64 {
    let positive = v.iter().filter(|&&v| v > 0.).count();
    let alone = |v: [f64; 3], sign: f64| {
        let k = usize::from(sign * v[1] > 0.) + 2 * usize::from(sign * v[2] > 0.);
        let [a, b, c] = [v[k], v[(k + 1) % 3], v[(k + 2) % 3]];
        a * a / ((a - b) * (a - c))
    };
    match positive {
        0 => 0.,
        1 => alone(v, 1.),
        2 => {
            // A value of zero has no negative part.
            if v.contains(&0.) {
                1.
            } else {
                1. - alone(v, -1.)
            }
        }
        _ => 1.,
    }
}

/// Positive part of a square. The corners follow each other around it.
pub(super) fn square(v: [f64; 4]) -> f64 {
    if v.iter().all(|&v| v > 0.) {
        return 1.;
    }
    if v.iter().all(|&v| v <= 0.) {
        return 0.;
    }
    let middle = 0.25 * v.iter().sum::<f64>();
    let parts = (0..4).map(|k| triangle([v[k], v[(k + 1) % 4], middle]));
    0.25 * parts.sum::<f64>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_cut_exact_parts_of_squares() {
        for (n, a) in [([1., 0.], 0.3), ([0.2, 0.3], 0.31), ([0.6, -0.2], 0.1)] {
            let value = |x: f64, y: f64| n[0] * x + n[1] * y - a;
            const N: usize = 200;
            let at = |i: usize| (i as f64 + 0.5) / N as f64;
            let all = (0..N * N).filter(|i| value(at(i % N), at(i / N)) > 0.);
            let whole = all.count() as f64 / (N * N) as f64;
            let corners = [(0., 0.), (1., 0.), (1., 1.), (0., 1.)];
            let part = square(corners.map(|(x, y)| value(x, y)));
            assert!((part - whole).abs() < 5e-3, "{part} for {whole}");
        }
    }

    #[test]
    fn a_sphere_has_its_distances() {
        let mesh = super::super::tests::sphere();
        let shape = Shape::new(&mesh, 0.02);
        for x in [[0.55, 0., 0.], [0.3, 0.3, 0.3], [-0.1, 0.4, 0.2]] {
            let exact = x.iter().map(|x| x * x).sum::<f64>().sqrt() - 0.5;
            let found = shape.distance(x);
            // The flat facets lie up to 0.005 inside of the sphere.
            assert!((found - exact).abs() < 6e-3, "{found} for {exact}");
        }
        // Values far away lie between distances on a wider grid.
        let far = shape.distance([2., 0., 0.]);
        assert!((far - 1.5).abs() < 0.05, "{far}");
        let inner = shape.distance([0.02, 0.01, 0.]);
        assert!((-0.5..-0.3).contains(&inner), "{inner}");
    }
}
