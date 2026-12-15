use super::*;
use crate::voxel_material::layered::Ledge;

fn stepped(dx: f64) -> Fixture {
    let mut run = Fixture::new();
    run.mesh.step = Some(Ledge { lip: 2, height: 2 });
    run.mesh.dx = dx;
    run.mesh.grid = GridGeometry::new([4; 3], [dx, 0.25, 0.5], [0.; 3]).unwrap();
    run.mesh.h = vec![0.125, 0.25, 0.25, 0.375];
    run.mesh.y = vec![0., 0.125, 0.375, 0.625, 1.];
    let g = &run.mesh.grid;
    run.old[0].fill(3.);
    for z in 0..4 {
        for j in 0..2 {
            for x in 0..2 {
                let i = g.cell_unchecked([x, j, z]);
                run.old[0][i] = 0.;
                run.old[1][i] = 0.;
                run.cells[i] = Cell::default();
            }
        }
    }
    run
}

#[test]
fn shortened_columns_and_riser_close_each_wet_row_and_the_wet_volume_budget() {
    let mut run = stepped(1.);
    let dt = 0.25;
    let g = &run.mesh.grid;
    for z in 0..4 {
        for j in 0..2 {
            // Any read of a velocity behind a wall would contaminate
            // the donor balance. The physical stream is above the step.
            run.velocity[0][g.face_unchecked(Axis::X, [2, j, z])] = f64::NAN;
            run.velocity[1][g.face_unchecked(Axis::Y, [j, 2, z])] = f64::NAN;
        }
        for j in 2..4 {
            for x in 0..=4 {
                run.velocity[0][g.face_unchecked(Axis::X, [x, j, z])] = 0.25;
            }
        }
    }
    run.inlet.scalars.fill(SstInflow { k: 1., omega: 10. });
    let report = run.step(dt).unwrap();
    // The fluid occupies 2 full and 2 shortened columns in each Z plane.
    let wet = 4. * (2. + 2. * 0.625);
    let flow = dt * 0.25 * 0.625 * 4. / wet;
    let h = &run.mesh.h;
    for (a, log) in [report.k, report.omega].into_iter().enumerate() {
        let before = [3., 8.][a];
        let supply = [1., 10.][a];
        let sink = [0.72, 0.][a];
        let mut walls = 0.;
        let mut after = 0.;
        for z in 0..4 {
            for x in 0..4 {
                let floor = if x < 2 { 2 } else { 0 };
                let q = |j| run.next[a][run.mesh.grid.cell_unchecked([x, j, z])];
                for j in 0..floor {
                    assert_eq!(q(j), 0.);
                }
                for j in floor..4 {
                    let value = q(j);
                    let mut wall = 0.;
                    if x == 2 && j < 2 {
                        // Explicit riser uses its own half-width 0.5
                        // and the old sample, including the lower corner.
                        wall += 0.02 * h[j] * ([0., 32.][a] - before);
                    }
                    if j == floor || j == 3 {
                        let trace = [0., 8. / (0.5 * h[j]).powi(2)][a];
                        wall += 0.02 / h[j] * (trace - value);
                    }
                    let mut rate = wall - h[j] * sink * value;
                    if x == 0 {
                        rate += 0.25 * h[j] * (supply - before);
                    }
                    let inward = |k: usize| 0.04 * (q(k) - value) / (h[j] + h[k]);
                    if j > floor {
                        rate += inward(j - 1);
                    }
                    if j < 3 {
                        rate += inward(j + 1);
                    }
                    close(h[j] * (value - before), dt * rate);
                    walls += dt * wall;
                    after += h[j] * value;
                }
            }
        }
        close(log.before, before);
        close(log.after, after / wet);
        close(log.wall, walls / wet);
        close(log.destruction, dt * sink * after / wet);
        close(log.inflow, flow * supply);
        close(log.outflow, flow * before);
        assert!(log.defect < 1e-12);
    }
}

#[test]
fn riser_half_cell_diffusion_controls_the_explicit_limit_with_zero_k() {
    let mut run = stepped(0.125);
    run.old[0].fill(0.);
    for c in &mut run.cells {
        if c.diffusion[0] > 0. {
            c.diffusion = [0.01; 2];
        }
    }
    // At the riser 3ν/dx² + 2ν/dz² = 2. Other wet cells see at most 1.36.
    let ok = run.step(0.375).unwrap();
    close(ok.courant, 0.75);
    assert_eq!(ok.k, ChannelSstBalance::default());
    assert!(run.next[0].iter().all(|&q| q == 0.));
    let Err(Error::Courant { actual, limit }) = run.step(0.625) else {
        panic!("expected riser diffusion CFL failure");
    };
    close(actual, 1.25);
    close(limit, 1.);
}
