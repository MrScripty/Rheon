//! A rotating truncated pyramid. The chosen query box intersects only
//! its sloping +X wall. Its open section and volume follow directly
//! from that plane, independently of mesh projection and quadrature.
use super::*;
use crate::cut_cell::swept::MeshSweep;

fn dot(a: Point, b: Point) -> f64 {
    (0..3).map(|d| a[d] * b[d]).sum()
}

fn cross(a: Point, b: Point) -> Point {
    array::from_fn(|d| {
        let (j, k) = ((d + 1) % 3, (d + 2) % 3);
        a[j] * b[k] - a[k] * b[j]
    })
}

fn rotate(point: Point, path: BodyMotion, t: f64) -> Point {
    let w = path.rotation_rad;
    let angle = dot(w, w).sqrt();
    let axis = w.map(|v| v / angle);
    let (s, c) = (angle * t).sin_cos();
    let tangent = cross(axis, point);
    array::from_fn(|d| point[d] * c + tangent[d] * s + axis[d] * dot(axis, point) * (1. - c))
}

fn tilted() -> (CutCellGeometry, CutCellGeometry, BodyMotion) {
    let path = BodyMotion {
        rotation_rad: [0.021, -0.013, 0.017],
        ..motion([0.03125, -0.03125, 0.0625])
    };
    let bot = square(2.25, 5.75);
    let top = square(2.75, 5.25);
    let old = pose(&bot, &top, |p| p, false);
    let new = pose(
        &bot,
        &top,
        |p| {
            let r = rotate(array::from_fn(|d| p[d] - path.pivot_m[d]), path, 1.);
            array::from_fn(|d| path.pivot_m[d] + r[d] + path.displacement_m[d])
        },
        false,
    );
    (old, new, path)
}

// In lattice coordinates relative to the pivot the wall is
// x+z/7 = 3/2. Rotate its physical normal, then solve for x.
fn wall_x(path: BodyMotion, t: f64, y: f64, z: f64) -> f64 {
    let n = rotate([1. / H[0], 0., 1. / (7. * H[2])], path, t);
    let right = 1.5 + t * dot(n, path.displacement_m) - n[1] * H[1] * y - n[2] * H[2] * z;
    let x = 4. + right / (n[0] * H[0]);
    assert!(x > 5.125 && x < 5.875);
    x
}

const CELL: Cell = [5, 4, 4];
const Z: f64 = 0.3125;

#[test]
fn rotating_sloping_wall_matches_direct_plane_sections() {
    let (old, new, path) = tilted();
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let measured = sweep
        .patch(
            window(Axis::Z, CELL, Z, [0.125; 3], [0.875, 0.75, 1.]),
            || false,
        )
        .unwrap();
    let section = |t| {
        cubic(0.125, 0.75, |y| {
            let x = wall_x(path, t, y, Z);
            let width = 5.875 - x;
            [
                width,
                width * 0.5 * (x + 5.875),
                width * (4. + y),
                width * t,
            ]
        })
    };
    // The section moments are quadratic or lower in y. Apply
    // composite Simpson quadrature only to the smooth time integral.
    let mut expected = [0.; 4];
    for i in 0..512 {
        let step = cubic(i as f64 / 512., (i + 1) as f64 / 512., section);
        for j in 0..4 {
            expected[j] += step[j];
        }
    }
    check(measured, Axis::Z, 4. + Z, expected);
}

#[test]
fn phase_and_rotating_wall_meet_inside_the_aperture() {
    use crate::cut_cell::swept::AperturePlane;
    let (old, new, path) = tilted();
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let patch = window(Axis::Z, CELL, Z, [0.125; 3], [0.875, 0.75, 1.]);
    let plane = AperturePlane {
        n: [1., 0., 1.],
        k: 0.375 + Z,
        travel: [0.125, 0., 0.125],
        at: Z,
    };
    let measured = sweep.phase(patch, plane, || false).unwrap();
    // x ≤ 5.375+t/4 catches a sloping wet edge. At fixed t the width
    // between the two lines is affine in y. Integrate its positive part
    // as a trapezoid or triangle, with no mesh or contact event queries.
    let section = |t| {
        let [a, b] = [0.125, 0.75].map(|y| wall_x(path, t, y, Z));
        let front = 5.375 + 0.25 * t;
        let lo = front - a.max(b);
        let hi = front - a.min(b);
        let selected = if hi <= 0. {
            0.
        } else if lo < 0. {
            0.5 * hi * hi / (hi - lo)
        } else {
            0.5 * (lo + hi)
        };
        [0.625 * selected, 0.625 * (5.875 - 0.5 * (a + b)), 0., 0.]
    };
    let mut expected = [0.; 2];
    const N: usize = 1 << 14;
    for i in 0..N {
        let step = cubic(i as f64 / N as f64, (i + 1) as f64 / N as f64, section);
        for d in 0..2 {
            expected[d] += step[d];
        }
    }
    for (got, want) in measured.into_iter().zip(expected) {
        close(got / (H[0] * H[1]), want);
    }
}

#[test]
fn patch_flux_balances_each_half_volume_and_recovers_every_parent_face() {
    let (old, new, path) = tilted();
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let grid = old.geometry();
    let full = MeshSweep::from_bodies(&old, &new, &[path], LIMIT, || false).unwrap();
    for (lo, hi) in [(0., Z), (Z, 1.)] {
        let mut flux = 0.;
        for axis in Axis::ALL {
            let d = axis.index();
            for high in [false, true] {
                let at = if d == 2 {
                    if high { hi } else { lo }
                } else {
                    f64::from(high)
                };
                let a = sweep
                    .patch(window(axis, CELL, at, [0., 0., lo], [1., 1., hi]), || false)
                    .unwrap();
                let local = array::from_fn(|k| {
                    a.centroid_m[k] - path.pivot_m[k] - path.displacement_m[k] * a.time_fraction
                });
                let speed = path.displacement_m[d] + cross(path.rotation_rad, local)[d];
                flux += if high { speed } else { -speed } * a.area_m2;
            }
        }
        let volume = |t| (hi - lo) * (6. - wall_x(path, t, 0.5, 0.5 * (lo + hi)));
        close(flux / grid.cell_volume(), volume(0.) - volume(1.));
    }
    for axis in Axis::ALL {
        let d = axis.index();
        for side in [0, 1] {
            let mut p = CELL;
            p[d] += side;
            let a = full.face(axis, grid.face_unchecked(axis, p)).unwrap();
            let mut lo = ZERO;
            let mut hi = FULL;
            lo[(d + 1) % 3] = Z;
            hi[(d + 1) % 3] = Z;
            let left = sweep
                .patch(window(axis, p, 0., ZERO, hi), || false)
                .unwrap();
            let right = sweep
                .patch(window(axis, p, 0., lo, FULL), || false)
                .unwrap();
            let moments = |x: SweptAperture| {
                let w = x.area_m2 / (grid.cell_volume() / H[d]);
                let [u, v, z] = x.centroid_m;
                [w, w * u, w * v, w * z, w * x.time_fraction]
            };
            let [all, b, c] = [a, left, right].map(moments);
            for j in 0..5 {
                close(all[j], b[j] + c[j]);
            }
        }
    }
}
