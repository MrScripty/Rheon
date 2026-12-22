//! Hardware check for one full-length axis near the memory of a 24 GB device.
use super::*;
use std::time::Instant;

#[test]
#[ignore = "requires CUDA, 15 GB of free device memory and 9 GB of host memory"]
fn cuda_multigrid_solves_160_million_cells_across_the_largest_axis() {
    let [nx, ny, nz] = [MAX_GRID_AXIS, 400, 400];
    let n = nx * ny * nz;
    // Unit cubes have fixed pressure at both X ends and are periodic in Y and
    // Z. The smooth, transverse and grid-scale modes exercise every level.
    let wave = |modes: usize, i: usize, n: usize| {
        (std::f64::consts::TAU * modes as f64 * (i as f64 + 0.5) / n as f64).cos()
    };
    let table = |modes, n| (0..n).map(|i| wave(modes, i, n)).collect::<Vec<_>>();
    let (x, y, z) = (table(1, nx), table(3, ny), table(200, nz));
    let exact = |i: usize, j: usize, k: usize| x[i] + 0.5 * y[j] * z[k];
    let mut diagonal = vec![6.0; n];
    let mut fixed = vec![0.0; n];
    let mut lower = vec![1.0; n];
    let ones = vec![1.0; n];
    let mut rhs = vec![0.0; n];
    for (row, values) in rhs.chunks_exact_mut(nx).enumerate() {
        let (j, k) = (row % ny, row / ny);
        let first = row * nx;
        diagonal[first] = 7.0;
        diagonal[first + nx - 1] = 7.0;
        fixed[first] = 2.0;
        fixed[first + nx - 1] = 2.0;
        lower[first] = 0.0;
        for (i, value) in values.iter_mut().enumerate() {
            let p = exact(i, j, k);
            *value = 4.0 * p
                - exact(i, (j + ny - 1) % ny, k)
                - exact(i, (j + 1) % ny, k)
                - exact(i, j, (k + nz - 1) % nz)
                - exact(i, j, (k + 1) % nz);
            *value += if i == 0 {
                2.0 * p
            } else {
                p - exact(i - 1, j, k)
            };
            *value += if i + 1 == nx {
                2.0 * p
            } else {
                p - exact(i + 1, j, k)
            };
        }
    }
    let start_norm = rhs.iter().map(|v| v * v).sum::<f64>().sqrt();
    let mut workspace = Workspace::with_multigrid([nx, ny, nz]).unwrap();
    let start = Instant::now();
    let mut solve = workspace
        .begin(
            Stencil {
                diagonal: &diagonal,
                dirichlet: &fixed,
                lower: [&lower, &ones, &ones],
            },
            &rhs,
        )
        .unwrap();
    let upload = start.elapsed();
    let mut iterations = 0;
    loop {
        iterations += 1;
        if solve.advance().unwrap() <= 1e-10 * start_norm {
            break;
        }
        assert!(iterations < 200);
        solve.continue_with(None).unwrap();
    }
    let elapsed = start.elapsed() - upload;
    solve.read(&mut rhs).unwrap();
    let mut error = 0.0_f64;
    for (index, &p) in rhs.iter().enumerate() {
        let (i, j, k) = (index % nx, index / nx % ny, index / (nx * ny));
        error = error.max((p - exact(i, j, k)).abs());
    }
    eprintln!(
        "{nx} × {ny} × {nz}: {iterations} iterations in {elapsed:?} after {upload:?} upload, \
         max error {error:.2e}"
    );
    assert!(error < 1e-5, "{error}");
}
