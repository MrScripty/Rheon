use super::*;
use crate::voxel_material::layered::Ledge;

const STEP: Ledge = Ledge { lip: 3, height: 2 };

// A solenoidal through-flow above the lip, with spanwise drift in all
// wet cells. Add the gradient of a prescribed 3D pressure only across
// free faces. Construct all data from public grid indices and face
// positions, independently of the wet row ordering and predictor.
fn manufactured(m: &Mesh) -> (Velocity, Velocity, Vec<f64>) {
    let g = &m.grid;
    let mut exact = faces(g).unwrap();
    let mut p = vec![0.; g.cell_len()];
    let center = |j: usize| 0.5 * (m.y[j] + m.y[j + 1]);
    let cell = |i, j, k| g.cell_index([i, j, k]).unwrap();
    let face = |a, i, j, k| g.face_index(a, [i, j, k]).unwrap();
    for k in 0..m.nz {
        for j in 0..m.ny {
            for i in 0..m.nx {
                if i < STEP.lip && j < STEP.height {
                    continue;
                }
                let phase = (2 * i + 3 * k) as f64;
                p[cell(i, j, k)] = (1.3 - 0.1 * i as f64) * (1. + 0.25 * phase.cos())
                    + 0.3 * center(j) * phase.sin();
                if j >= STEP.height {
                    let u = 0.6 + 0.02 * (k + 2 * j) as f64;
                    exact[0][face(Axis::X, i, j, k)] = u;
                    exact[0][face(Axis::X, i + 1, j, k)] = u;
                }
                exact[2][face(Axis::Z, i, j, k)] = 0.02 * i as f64 - 0.035 * j as f64;
            }
        }
    }
    m.restore_span(&mut exact);
    let mut trial = exact.clone();
    for k in 0..m.nz {
        for i in 0..m.nx {
            let floor = if i < STEP.lip { STEP.height } else { 0 };
            for j in floor..m.ny {
                let here = p[cell(i, j, k)];
                let dx = if i + 1 == m.nx {
                    -2. * here / m.dx
                } else {
                    (p[cell(i + 1, j, k)] - here) / m.dx
                };
                trial[0][face(Axis::X, i + 1, j, k)] += dx / RATE;
                if j > floor {
                    let dy = (here - p[cell(i, j - 1, k)]) / (center(j) - center(j - 1));
                    trial[1][face(Axis::Y, i, j, k)] += dy / RATE;
                }
                let behind = p[cell(i, j, (k + m.nz - 1) % m.nz)];
                trial[2][face(Axis::Z, i, j, k)] += (here - behind) / (RATE * m.dz);
            }
        }
    }
    m.restore_span(&mut trial);
    (trial, exact, p)
}

#[test]
fn wet_pressure_and_all_free_faces_recovered_with_either_band_ordering() {
    // The widest layer is solid upstream. The refinement must use a
    // different residual row on either side of the riser.
    for (span, widths) in [
        (6, &[0.65, 0.07, 0.002, 0.016, 0.11, 0.003][..]),
        (
            5,
            &[0.65, 0.07, 1e-6, 2e-6, 0.004, 0.05, 0.009, 0.035, 1e-5][..],
        ),
    ] {
        let mut m = mesh(span, widths);
        m.step = Some(STEP);
        let mut solver = Projection::new(&m, LIMIT).unwrap();
        let (mut v, expected, pressure) = manufactured(&m);
        let mut p = vec![f64::NAN; pressure.len()];
        let div = solver
            .project(&m, &mut v, &mut p, RATE, &mut || false)
            .unwrap();
        close(div, 0.);
        for (i, value) in p.into_iter().enumerate() {
            close(value, pressure[i]);
            if i % m.nx < STEP.lip && i / m.nx % m.ny < STEP.height {
                assert_eq!(value, 0.);
            }
        }
        for a in Axis::ALL {
            for (&x, &target) in v[a.index()].iter().zip(&expected[a.index()]) {
                close(x, target);
            }
        }
        for k in 0..m.nz {
            for i in 0..STEP.lip {
                assert_eq!(
                    v[1][m.grid.face_index(Axis::Y, [i, STEP.height, k]).unwrap()],
                    0.
                );
            }
            for j in 0..STEP.height {
                assert_eq!(
                    v[0][m.grid.face_index(Axis::X, [STEP.lip, j, k]).unwrap()],
                    0.
                );
            }
        }
    }
}

#[test]
fn step_cache_charged_before_allocation_and_reusable_after_cancellation() {
    let mut m = mesh(6, &[0.125; 6]);
    m.step = Some(STEP);
    let required = Projection::new(&m, LIMIT).unwrap().allocated_bytes();
    let wet = m.nx * m.ny - STEP.lip * STEP.height;
    let band = wet * (1 + m.ny) * (m.nz / 2 + 1);
    let expected = m.grid.cell_len() + Basis::len(m.nz) + m.ny + wet + band;
    assert_eq!(required, expected * size_of::<f64>());
    let limit = required - 1;
    assert_eq!(
        Projection::new(&m, limit).err(),
        Some(Error::BufferLimit { required, limit })
    );
    let mut solver = Projection::new(&m, required).unwrap();
    let (trial, _, expected_p) = manufactured(&m);
    let mut v = trial.clone();
    let mut p = vec![f64::NAN; expected_p.len()];
    for (a, point) in [
        (Axis::X, [STEP.lip, 0, 1]),
        (Axis::Y, [0, STEP.height, 1]),
        (Axis::Z, [0, 0, 1]),
    ] {
        let index = m.grid.face_index(a, point).unwrap();
        v[a.index()][index] = 0.5;
        assert_eq!(
            solver.project(&m, &mut v, &mut p, RATE, &mut || false),
            Err(Error::InvalidSettings)
        );
        v[a.index()][index] = 0.;
    }
    // Interrupt after assembling the first band, during elimination.
    let mut polls = 0;
    let result = solver.project(&m, &mut v, &mut p, RATE, &mut || {
        polls += 1;
        polls == m.nz + m.ny + 5
    });
    assert_eq!(result, Err(Error::Cancelled));
    let mut solve = |v: &mut Velocity, p: &mut [f64]| {
        let mut polls = 0;
        let div = solver
            .project(&m, v, p, RATE, &mut || {
                polls += 1;
                false
            })
            .unwrap();
        close(div, 0.);
        for (&value, &target) in p.iter().zip(&expected_p) {
            close(value, target);
        }
        polls
    };
    let first = solve(&mut v, &mut p);
    let mut again = trial;
    let second = solve(&mut again, &mut p);
    assert!(second < first);
    assert_eq!(v, again);
    assert_eq!(solver.allocated_bytes(), required);
    m.h[1] *= 2.;
    assert_eq!(
        solver.project(&m, &mut v, &mut p, RATE, &mut || false),
        Err(Error::GeometryMismatch)
    );
}
