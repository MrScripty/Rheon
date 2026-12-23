//! Test one 2:1 interface tile without a projection or pressure iteration.
use super::{super::slopes, stencil};
use crate::{
    Axis, GridGeometry,
    voxel_material::{MaterialPair, MaterialProperties, VoxelMaterialState as State},
};

const N: [usize; 3] = [4, 5, 6];
const H: [f64; 3] = [0.125, 0.375, 0.21875];
const RHO: f64 = 2.75;
const SPEED: [f64; 4] = [0.375, -1.25, 2.5, 0.625];

fn parent(periodic: [bool; 3]) -> State {
    let grid = GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap();
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let liquid = vec![1.; grid.cell_len()];
    State::new_with_periodic_axes(
        grid,
        MaterialPair::new(fluid, fluid),
        &liquid,
        periodic,
        1 << 20,
    )
    .unwrap()
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 5e-14,
        "got {actual:e}, expected {expected:e}"
    );
}

// Physical offsets of the four fine face centres relative to the tile.
fn offsets(d: usize) -> [[f64; 3]; 4] {
    let a = (d + 1) % 3;
    let b = (d + 2) % 3;
    [[-1., -1.], [1., -1.], [-1., 1.], [1., 1.]].map(|[x, y]| {
        let mut r = [0.; 3];
        r[a] = x * H[a] / 4.;
        r[b] = y * H[b] / 4.;
        r
    })
}

fn deviations(slope: [f64; 3], d: usize) -> [f64; 4] {
    let a = slope[(d + 1) % 3];
    let b = slope[(d + 2) % 3];
    [-a - b, a - b, -a + b, a + b]
}

#[test]
fn constant_and_affine_traces_preserve_tile_mean_flux_and_normal_momentum() {
    let state = parent([false; 3]);
    let grid = state.geometry();
    let center = |q: [usize; 3]| std::array::from_fn(|t| (q[t] as f64 + 0.5) * H[t]);
    for gradient in [[0.; 3], [1.5, -0.75, 2.25]] {
        let field = |x: [f64; 3]| 7. + gradient[0] * x[0] + gradient[1] * x[1] + gradient[2] * x[2];
        let pressure: Vec<_> = (0..grid.cell_len())
            .map(|i| field(center([i % N[0], i / N[0] % N[1], i / (N[0] * N[1])])))
            .collect();
        for q in [[1, 2, 3], [0; 3], N.map(|v| v - 1), [0, 4, 2]] {
            let slope = slopes(&state, &pressure, q).unwrap();
            let p = pressure[grid.cell_index(q).unwrap()];
            for d in 0..3 {
                let area = H[(d + 1) % 3] * H[(d + 2) % 3] / 4.;
                let fine_half_mass = RHO * area * H[d] / 4.;
                let mut flux = 0.;
                let mut momentum = 0.;
                for (r, delta) in offsets(d).into_iter().zip(deviations(slope, d)) {
                    let x = std::array::from_fn(|t| center(q)[t] + r[t]);
                    close(p + delta, field(x));
                    // Apply only the pressure variation over a 1/32 s step.
                    let du = -area * delta / (32. * fine_half_mass);
                    flux += area * du;
                    momentum += fine_half_mass * du;
                }
                close(flux, 0.);
                close(momentum, 0.);
            }
        }
    }
}

#[test]
fn endpoint_slopes_sample_the_opposite_end_only_on_periodic_axes() {
    // A ramp alone cannot distinguish a centred slope from a one-sided
    // one. Put an independent pressure sample beyond the periodic seam.
    for periodic in [[true, false, true], [false, true, false]] {
        let state = parent(periodic);
        let grid = state.geometry();
        for (t, wrapped) in periodic.into_iter().enumerate() {
            for (end, inward, opposite, sign) in
                [(0, 1, N[t] - 1, 1.), (N[t] - 1, N[t] - 2, 0, -1.)]
            {
                let cell = |j| {
                    let mut q = [1; 3];
                    q[t] = j;
                    q
                };
                let mut p = vec![0.; grid.cell_len()];
                p[grid.cell_index(cell(inward)).unwrap()] = 4.;
                p[grid.cell_index(cell(opposite)).unwrap()] = 16.;
                let slope = slopes(&state, &p, cell(end)).unwrap();
                close(slope[t], sign * if wrapped { -1.5 } else { 1. });
            }
        }
    }
}

// Integrate the emitted velocities as physical fluxes on coarse control
// volumes. A periodic link is owned by its low-plane face exactly once.
fn rates(state: &State, q: [usize; 3], axis: Axis, sign: f64, speed: [f64; 4]) -> Vec<f64> {
    let grid = state.geometry();
    let d = axis.index();
    let area = H[(d + 1) % 3] * H[(d + 2) % 3];
    let mut out = vec![0.; grid.cell_len()];
    let mut momentum = [0.; 3];
    stencil(state, q, axis, sign, speed, |tangent, face, u| {
        let t = tangent.index();
        assert_ne!(t, d);
        assert!(face[t] < N[t] && (face[t] != 0 || state.periodic_axes()[t]));
        let mut left = face;
        left[t] = (face[t] + N[t] - 1) % N[t];
        assert!(q == left || q == face, "nonlocal face {face:?} for {q:?}");
        let rate = H[(t + 1) % 3] * H[(t + 2) % 3] * u;
        out[grid.cell_index(left).unwrap()] += rate;
        out[grid.cell_index(face).unwrap()] -= rate;
        momentum[t] += RHO * grid.cell_volume() * u;
        Ok(())
    })
    .unwrap();
    close(out.iter().sum(), 0.);
    // The coarse momentum must equal the signed first moment of the
    // fine mass flow, including where only one tangential link exists.
    for (t, actual) in momentum.into_iter().enumerate() {
        let moment = offsets(d)
            .into_iter()
            .zip(speed)
            .map(|(r, u)| r[t] * u)
            .sum::<f64>();
        close(actual, sign * RHO * area * moment / 4.);
    }
    out
}

#[test]
fn transpose_pairs_arbitrary_pressure_with_fine_work_at_walls_and_periodic_seams() {
    for periodic in [[false; 3], [true; 3], [true, false, true]] {
        let state = parent(periodic);
        let mut p = vec![0.; state.geometry().cell_len()];
        for axis in Axis::ALL {
            let d = axis.index();
            let a = (d + 1) % 3;
            let b = (d + 2) % 3;
            let area = H[a] * H[b];
            for sign in [-1., 1.] {
                for i in [0, 1, N[a] - 1] {
                    for j in [0, 2, N[b] - 1] {
                        let mut q = [2; 3];
                        q[a] = i;
                        q[b] = j;
                        let out = rates(&state, q, axis, sign, SPEED);
                        // Start with a non-affine pressure. Then isolate
                        // every cell coefficient to rule out cancellations.
                        for (k, v) in p.iter_mut().enumerate() {
                            *v = ((37 * k * k + 17 * k + 9) % 127) as f64 / 16. - 3.;
                        }
                        let verify = |p: &[f64]| {
                            let trace = deviations(slopes(&state, p, q).unwrap(), d);
                            let fine_work = trace
                                .into_iter()
                                .zip(SPEED)
                                .map(|(v, u)| v * u)
                                .sum::<f64>();
                            let coarse_work =
                                out.iter().zip(p).map(|(rate, v)| rate * v).sum::<f64>();
                            close(coarse_work, -sign * area * fine_work / 4.);
                        };
                        verify(&p);
                        p.fill(0.);
                        for k in 0..p.len() {
                            p[k] = 1.;
                            verify(&p);
                            p[k] = 0.;
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn mean_and_checkerboard_do_not_enter_the_transpose() {
    let state = parent([false, true, false]);
    for axis in Axis::ALL {
        let q = [0, 4, 1];
        let baseline = rates(&state, q, axis, 1., SPEED);
        for mode in [[4096.; 4], [1., -1., -1., 1.]] {
            let shifted = std::array::from_fn(|k| SPEED[k] + mode[k]);
            let other = rates(&state, q, axis, 1., shifted);
            for (&first, second) in baseline.iter().zip(other) {
                close(first, second);
            }
        }
    }
}

#[test]
fn removing_periodic_row_means_preserves_each_difference_and_pressure_work() {
    let state = parent([true; 3]);
    let grid = state.geometry();
    for d in 0..3 {
        let mut block = super::WallBlock {
            low: [0; 3],
            high: N,
        };
        block.low[d] = 1;
        block.high[d] = N[d] - 1;
        let mut velocity = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| 0.375 + ((i * 13) % 23) as f64 / 32.)
                .collect::<Vec<_>>()
        });
        let raw = velocity.clone();
        super::remove_row_means(&state, block, &mut velocity).unwrap();
        for (t, axis) in Axis::ALL.into_iter().enumerate() {
            if t == d {
                assert_eq!(raw[t], velocity[t]);
                continue;
            }
            let other = 3 - t - d;
            for plane in 0..N[d] {
                for j in 0..N[other] {
                    let face = |i| {
                        let mut p = [0; 3];
                        p[d] = plane;
                        p[t] = i;
                        p[other] = j;
                        grid.face_index(axis, p).unwrap()
                    };
                    let mut mean = 0.;
                    let mut work = 0.;
                    for i in 0..N[t] {
                        let k = face(i);
                        if plane != 0 && plane != N[d] - 1 {
                            assert_eq!(velocity[t][k], raw[t][k]);
                            continue;
                        }
                        let next = face((i + 1) % N[t]);
                        close(velocity[t][next] - velocity[t][k], raw[t][next] - raw[t][k]);
                        mean += velocity[t][k];
                        let pressure = |i: usize| ((i * i + 3 * j + i) % 17) as f64 / 8.;
                        let jump = pressure(i) - pressure((i + N[t] - 1) % N[t]);
                        work += (velocity[t][k] - raw[t][k]) * jump;
                    }
                    close(mean, 0.);
                    close(work, 0.);
                }
            }
        }
    }
}
