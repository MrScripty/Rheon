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

/// Water below air in a tank with an open top.
fn tank_iterations([nx, ny, nz]: [usize; 3]) -> usize {
    let n = nx * ny * nz;
    let stride = [1, nx, nx * ny];
    let cell = |i: usize| [i % nx, i / nx % ny, i / (nx * ny)];
    let density = |j: usize| if 2 * j < ny { 1000.0 } else { 1.2 };
    let mut diagonal = vec![0.0; n];
    let mut fixed = vec![0.0; n];
    let mut lower = [vec![0.0; n], vec![0.0; n], vec![0.0; n]];
    let mut rhs = vec![0.0; n];
    for i in 0..n {
        let p = cell(i);
        for d in 0..3 {
            if p[d] > 0 {
                let below = density(p[1] - usize::from(d == 1));
                let w = 2.0 / (density(p[1]) + below);
                lower[d][i] = w;
                diagonal[i] += w;
                diagonal[i - stride[d]] += w;
            }
        }
        if p[1] + 1 == ny {
            fixed[i] = 2.0 / density(p[1]);
            diagonal[i] += fixed[i];
        }
        rhs[i] = (p[0] as f64 / nx as f64 - 0.4) * (p[2] as f64 / nz as f64 - 0.3);
    }
    let norm = rhs.iter().map(|v| v * v).sum::<f64>().sqrt();
    let mut workspace = Workspace::with_multigrid([nx, ny, nz]).unwrap();
    let mut solve = workspace
        .begin(
            Stencil {
                diagonal: &diagonal,
                dirichlet: &fixed,
                lower: [&lower[0], &lower[1], &lower[2]],
            },
            &rhs,
        )
        .unwrap();
    for iteration in 1..200 {
        if solve.advance().unwrap() <= 1e-9 * norm {
            return iteration;
        }
        solve.continue_with(None).unwrap();
    }
    panic!("no convergence");
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn cuda_iterations_stay_low_on_a_large_grid() {
    let [small, large, thin] = [[64; 3], [256, 128, 128], [1000, 16, 16]].map(tank_iterations);
    eprintln!("{small}, {large} and {thin} iterations");
    assert!(large <= small, "{small} to {large}");
}
