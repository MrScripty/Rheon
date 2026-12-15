//! Exact MAC aperture averages for a manufactured accelerating slip flow.
//! The unit cube contains the cut-bracket.obj extrusion, shifted only in X.
use rheon::{Axis, CutCellGeometry};

// The centred polynomial has max |f| ≈ 0.0033973 and max |f'| ≈ 0.096222.
// This fixed normalization gives a peak component near 0.981 m/s².
const SCALE: f64 = 3000.;

// Use the same grid incidence convention as cut geometry. This makes the
// normal velocity exactly zero at coincident wall and MAC planes.
fn plane(m: f64, h: f64) -> f64 {
    let q = m / h;
    if (q - q.round()).abs() <= 16. * f64::EPSILON * q.abs().max(1.) {
        q.round() * h
    } else {
        m
    }
}

#[derive(Clone, Copy)]
struct Factor([f64; 5]);

impl Factor {
    fn new(shift: f64, h: f64) -> Self {
        Self([0., 0.21 + shift, 0.42 + shift, 0.79 + shift, 1.].map(|r| plane(r, h)))
    }

    fn at(self, x: f64) -> f64 {
        self.0.into_iter().map(|r| x - r).product()
    }

    // Integrate the derivative exactly. At a root one endpoint vanishes.
    // Else use the product divided difference to avoid subtracting nearly
    // equal streamfunction values across a short segment.
    fn change(self, lo: f64, hi: f64) -> f64 {
        if hi <= lo {
            return 0.;
        }
        if self.0.contains(&lo) || self.0.contains(&hi) {
            return self.at(hi) - self.at(lo);
        }
        let mut product = 1.;
        let mut divided = 0.;
        for r in self.0 {
            divided = divided * (hi - r) + product;
            product *= lo - r;
        }
        (hi - lo) * divided
    }
}

/// At time t the velocity is t (∂ψ/∂y, −∂ψ/∂x, 0) for ψ = SCALE f(x)g(y).
/// Each component is the signed average over its open MAC face in m/s.
/// All exterior faces, solid faces and Z velocities are zero.
pub fn target(cut: &CutCellGeometry, shift_m: f64, time_s: f64) -> [Vec<f64>; 3] {
    let grid = cut.geometry();
    let h = grid.spacing();
    let factors = [Factor::new(shift_m, h[0]), Factor::new(0., h[1])];
    let [bottom, top] = [0.28, 0.72].map(|z| plane(z, h[2]));
    let mut velocity = [Axis::X, Axis::Y, Axis::Z].map(|axis| vec![0.; grid.face_len(axis)]);
    if time_s == 0. {
        return velocity;
    }
    for (d, axis, sign) in [(0, Axis::X, 1.), (1, Axis::Y, -1.)] {
        let t = 1 - d;
        let normal = factors[d];
        let tangent = factors[t];
        let [nx, ny, _] = grid.face_counts(axis);
        // Only two cross sections occur in Z. Precompute both horizontal
        // integrals once and reuse them for every layer.
        let mut section = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                let p = [i, j];
                let x = p[d] as f64 * h[d];
                let a = p[t] as f64 * h[t];
                let b = (p[t] + 1) as f64 * h[t];
                let scale = sign * SCALE * time_s * normal.at(x);
                let full = tangent.change(a, b);
                // The two arms touch at their common seam. A slice in
                // either direction meets one contiguous solid interval.
                // Integrate its wet complement directly, including thin gaps.
                let open = if normal.0[1] < x && x < normal.0[3] {
                    let end = if x < normal.0[2] {
                        tangent.0[3]
                    } else {
                        tangent.0[2]
                    };
                    tangent.change(a, b.min(tangent.0[1])) + tangent.change(a.max(end), b)
                } else {
                    full
                };
                section.push((scale * full, scale * open));
            }
        }
        let areas = cut.open_areas(axis).chunks_exact(nx * ny);
        let layers = velocity[d].chunks_exact_mut(nx * ny);
        for (k, (layer, apertures)) in layers.zip(areas).enumerate() {
            let lo = k as f64 * h[2];
            let hi = (k + 1) as f64 * h[2];
            let outside = (hi.min(bottom) - lo).max(0.) + (hi - lo.max(top)).max(0.);
            let inside = (hi.min(top) - lo.max(bottom)).max(0.);
            for ((v, &area), &(full, open)) in layer.iter_mut().zip(apertures).zip(&section) {
                if area > 0. {
                    *v = (outside * full + inside * open) / area;
                }
            }
        }
    }
    velocity
}

#[cfg(test)]
mod tests {
    use super::*;
    use rheon::{CollisionMesh, GridGeometry, MeshPolicy, mesh_import::import_mesh};
    use std::path::Path;

    const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

    fn bracket(n: usize, shift: f64) -> CutCellGeometry {
        let grid = GridGeometry::new([n as u64; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
        let mut obj = import_mesh(&path, Default::default()).unwrap();
        for point in &mut obj.vertices {
            point[0] += shift;
        }
        let mesh =
            CollisionMesh::new(obj.vertices, obj.triangles, MeshPolicy::TwoSidedSurface).unwrap();
        CutCellGeometry::from_closed_mesh(&grid, &mesh, 64 << 20).unwrap()
    }

    // Differentiate the product at a point and use three-point Gauss
    // quadrature, exact for the resulting quartic. Subtract the two solid
    // rectangles from the full face independently of open-area clipping.
    fn flux(d: usize, p: [usize; 3], h: f64, shift: f64, time: f64) -> f64 {
        let t = 1 - d;
        let x = p[d] as f64 * h;
        let a = p[t] as f64 * h;
        let z = p[2] as f64 * h;
        let roots = [
            [0., 0.21 + shift, 0.42 + shift, 0.79 + shift, 1.],
            [0., 0.21, 0.42, 0.79, 1.],
        ];
        let normal = roots[d].iter().map(|r| x - r).product::<f64>();
        let derivative = |y: f64| {
            (0..5)
                .map(|i| {
                    (0..5)
                        .filter(|&k| i != k)
                        .map(|k| y - roots[t][k])
                        .product::<f64>()
                })
                .sum::<f64>()
        };
        let integral = |lo: f64, hi: f64| {
            let mid = (lo + hi) / 2.;
            let delta = (hi - lo) * (3_f64 / 5.).sqrt() / 2.;
            (hi - lo)
                * (5. * derivative(mid - delta)
                    + 8. * derivative(mid)
                    + 5. * derivative(mid + delta))
                / 18.
        };
        let mut value = h * integral(a, a + h);
        let height = ((z + h).min(0.72) - z.max(0.28)).max(0.);
        for arm in [
            [(0.21 + shift, 0.79 + shift), (0.21, 0.42)],
            [(0.21 + shift, 0.42 + shift), (0.42, 0.79)],
        ] {
            let lo = a.max(arm[t].0);
            let hi = (a + h).min(arm[t].1);
            if x >= arm[d].0 && x <= arm[d].1 && hi > lo {
                value -= height * integral(lo, hi);
            }
        }
        [3000., -3000.][d] * time * normal * value
    }

    #[test]
    fn area_weighted_velocity_matches_integrated_flow_and_closes_each_cell() {
        let time = 0.375;
        // The last two placements put the front or tip on a grid plane.
        for (n, offset) in [(32, 0.), (24, 0.125), (32, 0.28), (32, -0.28)] {
            let h = 1. / n as f64;
            let shift = offset * h;
            let cut = bracket(n, shift);
            let grid = cut.geometry();
            let velocity = target(&cut, shift, time);
            let mut partial = [0; 2];
            let mut peak = 0_f64;
            let tolerance = 2e-13 * time * h * h;
            for (d, axis) in AXES.into_iter().enumerate() {
                let [nx, ny, _] = grid.face_counts(axis);
                assert_eq!(velocity[d].len(), grid.face_len(axis));
                for (i, &v) in velocity[d].iter().enumerate() {
                    let p = [i % nx, i / nx % ny, i / (nx * ny)];
                    let area = cut.open_areas(axis)[i];
                    if d == 2 || p[d] == 0 || p[d] == n || area == 0. {
                        assert_eq!(v, 0.);
                        continue;
                    }
                    if area < 0.999 * h * h {
                        partial[d] += 1;
                    }
                    peak = peak.max(v.abs() / time);
                    let exact = flux(d, p, h, shift, time);
                    assert!(
                        (v * area - exact).abs() < tolerance,
                        "{axis:?} {p:?} {offset}"
                    );
                }
            }
            assert!(partial.into_iter().all(|count| count > 0));
            assert!((0.4..1.4).contains(&peak), "peak acceleration {peak}");
            for (i, &wet) in cut.fluid_volumes().iter().enumerate() {
                if wet == 0. {
                    continue;
                }
                let p = [i % n, i / n % n, i / (n * n)];
                let mut outflow = 0.;
                for (d, axis) in AXES.into_iter().enumerate() {
                    let flow = |q| {
                        let f = grid.face_index(axis, q).unwrap();
                        cut.open_areas(axis)[f] * velocity[d][f]
                    };
                    let mut high = p;
                    high[d] += 1;
                    outflow += flow(high) - flow(p);
                }
                assert!(
                    outflow.abs() < tolerance,
                    "cell {p:?} shift {shift} net {outflow}"
                );
            }
        }
    }

    #[test]
    fn starts_at_rest_and_preserves_zero_normal_speed_on_incident_wall_planes() {
        let cut = bracket(32, 0.28 / 32.);
        let rest = target(&cut, 0.28 / 32., 0.);
        assert!(rest.iter().flatten().all(|&x| x == 0.));
        let moving = target(&cut, 0.28 / 32., 1.);
        // The upstream wall is at X=7/32. Its plane also runs through
        // fully open faces above and below the extrusion.
        for k in 0..32 {
            for j in 0..32 {
                let f = cut.geometry().face_index(Axis::X, [7, j, k]).unwrap();
                assert_eq!(moving[0][f], 0.);
            }
        }
    }
}
