use super::super::TopOpening;
use super::*;
use crate::{
    GridGeometry,
    voxel_material::{SstInflow, faces},
};

mod ledge;
mod limited;

struct Fixture {
    mesh: Mesh,
    inlet: Inlet,
    velocity: Velocity,
    cells: Vec<Cell>,
    old: [Vec<f64>; 2],
    next: [Vec<f64>; 2],
}

impl Fixture {
    fn new() -> Self {
        // The first cell is 32 times thinner than the indexing grid suggests.
        let grid = GridGeometry::new([4; 3], [2., 0.25, 0.5], [0.; 3]).unwrap();
        let velocity = faces(&grid).unwrap();
        let mesh = Mesh {
            grid,
            h: vec![1. / 128., 15. / 128., 0.375, 0.5],
            y: vec![0., 1. / 128., 0.125, 0.5, 1.],
            dx: 2.,
            dz: 0.5,
            nx: 4,
            ny: 4,
            nz: 4,
            nu: 0.01,
            rho: 1.5,
            free_lid: false,
            top: None,
            developed: false,
            step: None,
        };
        let inlet = Inlet {
            v: vec![0.; 20],
            w: vec![0.; 16],
            scalars: (0..16)
                .map(|i| SstInflow {
                    k: 1. + (i % 4 + 10 * (i / 4)) as f64,
                    omega: 2. + i as f64,
                })
                .collect(),
            backflow: SstInflow { k: 17., omega: 33. },
        };
        Self {
            mesh,
            inlet,
            velocity,
            cells: vec![
                Cell {
                    diffusion: [0.02; 2],
                    ..Cell::default()
                };
                64
            ],
            old: [vec![1.; 64], vec![8.; 64]],
            next: [vec![f64::NAN; 64], vec![f64::NAN; 64]],
        }
    }

    fn top_exchange(k: f64) -> Self {
        let mut run = Self::new();
        run.mesh.h.reverse();
        run.mesh.y = vec![0., 0.5, 0.875, 127. / 128., 1.];
        run.mesh.free_lid = true;
        run.mesh.top = Some(TopOpening {
            backflow: SstInflow { k, omega: 75. },
            tangential: None,
        });
        // Two equal streams enter the thin layer from above and converge
        // on x=1. Only the upward exit sees the full outgoing rate.
        let grid = &run.mesh.grid;
        for x in [0, 2] {
            run.velocity[1][grid.face_unchecked(Axis::Y, [x, 4, 1])] = -1. / 128.;
        }
        run.velocity[0][grid.face_unchecked(Axis::X, [1, 3, 1])] = 2.;
        run.velocity[0][grid.face_unchecked(Axis::X, [2, 3, 1])] = -2.;
        run.velocity[1][grid.face_unchecked(Axis::Y, [1, 4, 1])] = 1. / 64.;
        run
    }

    fn step(&mut self, dt: f64) -> Result<ChannelSstReport, Error> {
        self.run(dt, ScalarTransport::DonorCell, &mut || false)
    }

    fn run(
        &mut self,
        dt: f64,
        method: ScalarTransport,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<ChannelSstReport, Error> {
        Transport {
            mesh: &self.mesh,
            inlet: &self.inlet,
            velocity: &self.velocity,
            cells: &self.cells,
            old: &self.old,
            dt,
        }
        .advance(&mut self.next, method, cancelled)
    }

    fn explicit(&self, p: [usize; 3], dt: f64) -> (f64, f64) {
        Transport {
            mesh: &self.mesh,
            inlet: &self.inlet,
            velocity: &self.velocity,
            cells: &self.cells,
            old: &self.old,
            dt,
        }
        .explicit(p, 0, &mut Ledger::default())
        .unwrap()
    }
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 2e-11 * (1. + expected.abs()),
        "{actual:e} vs {expected:e}"
    );
}

#[test]
fn graded_implicit_rows_match_fluxes_sources_and_wall_inventory() {
    let dt = 0.25;
    let (_, production, _) = sst::evaluate_source(&sst::SstPoint {
        nu: 0.01,
        density: 1.5,
        wall_distance: 0.01,
        k: 1.,
        omega: 8.,
        velocity_gradient: [[0.; 3]; 3],
        grad_k: [0.; 3],
        grad_omega: [0.; 3],
    })
    .unwrap();
    for free_lid in [false, true] {
        let mut run = Fixture::new();
        run.mesh.free_lid = free_lid;
        let cross = [-1., 0., 0.5, -0.2];
        for (i, cell) in run.cells.iter_mut().enumerate() {
            let j = i / 4 % 4;
            let d = 1. + j as f64;
            run.old[0][i] = d;
            *cell = Cell {
                production,
                strain2: 2.,
                cross: cross[j],
                omega_sink: 0.5,
                diffusion: [0.01 * d, 0.015 * d],
                ..Cell::default()
            };
        }
        let report = run.step(dt).unwrap();
        // Implicit Y diffusion alone would have wall weight > 80.
        close(report.courant, dt * 0.06 * (2. / 4. + 2. / 0.25));
        let h = &run.mesh.h;
        for (a, log) in [report.k, report.omega].into_iter().enumerate() {
            let q = |j: usize| run.next[a][4 * j];
            let wall = |j: usize| if a == 0 { 0. } else { 8. / (h[j] / 2.).powi(2) };
            // Signed physical flux towards the upper wall, independently
            // reconstructed at all five faces of one representative column.
            let mut flux = [0.; 5];
            flux[0] = 0.02 / h[0] * (wall(0) - q(0));
            if !free_lid {
                flux[4] = 0.02 / h[3] * (q(3) - wall(3));
            }
            for j in 1..4 {
                let d1 = run.cells[4 * (j - 1)].diffusion[a];
                let d2 = run.cells[4 * j].diffusion[a];
                let d = (h[j] * d1 + h[j - 1] * d2) / (h[j] + h[j - 1]);
                flux[j] = 2. * d * (q(j - 1) - q(j)) / (h[j] + h[j - 1]);
            }
            let source = [0.25, 10. / 9.][a];
            let sink = [0.72, 0.5][a];
            let mut mean = 0.;
            let mut signed = 0.;
            for j in 0..4 {
                let c = if a == 0 {
                    0.
                } else if cross[j] >= 0. {
                    cross[j]
                } else {
                    cross[j] * q(j) / 8.
                };
                let change = h[j] * (q(j) - run.old[a][4 * j]);
                close(
                    change,
                    dt * (flux[j] - flux[j + 1] + h[j] * (source - sink * q(j) + c)),
                );
                mean += h[j] * q(j);
                signed += h[j] * c;
            }
            close(log.after, mean);
            close(log.production, dt * source);
            close(log.destruction, dt * sink * mean);
            close(log.cross_diffusion, dt * signed);
            close(log.wall, dt * (flux[0] - flux[4]));
            assert_eq!((log.inflow, log.outflow), (0., 0.));
        }
    }
}

#[test]
fn profiles_backflow_and_periodic_seam_use_old_donors() {
    let dt = 0.25;
    let mut run = Fixture::new();
    run.mesh.developed = true;
    let grid = &run.mesh.grid;
    run.velocity[0].fill(1.);
    run.velocity[2].fill(0.25);
    for j in 0..4 {
        // Reverse the outlet at z=0. Redirect the extra incoming volume
        // to z=1 through a spanwise face, keeping every cell solenoidal.
        run.velocity[0][grid.face_unchecked(Axis::X, [4, j, 0])] = -1.;
        run.velocity[0][grid.face_unchecked(Axis::X, [4, j, 1])] = 3.;
        run.velocity[2][grid.face_unchecked(Axis::Z, [3, j, 1])] = 0.75;
        for x in 0..4 {
            for z in 0..4 {
                run.old[0][grid.cell_unchecked([x, j, z])] = (1 + x + 2 * j + 3 * z) as f64;
            }
        }
    }
    let (loss, gain) = run.explicit([0, 1, 0], dt);
    close(loss, dt * (0.5 + 0.5 + 0.005 + 2. * 0.08));
    close(
        gain,
        dt * (0.5 * 2. + 0.5 * 12. + 0.005 * 4. + 0.08 * (12. + 6.)),
    );
    let report = run.step(dt).unwrap();
    close(report.courant, dt * (1.5 + 0.5 + 0.005 + 2. * 0.08));
    let mut input = 0.;
    let mut export = 0.;
    for (j, &h) in run.mesh.h.iter().enumerate() {
        let y = j as f64;
        input += h * (4. * (1. + y) + 60. + 17.);
        export += h * (5. * (4. + 2. * y) + 3. * 3. + 6. + 9.);
    }
    close(report.k.inflow, dt * input / 32.);
    close(report.k.outflow, dt * export / 32.);
    close(
        report.omega.inflow,
        dt * (4. * 2. + 24. + 33. + 4. * (15. / 128. + 2. * 0.375 + 3. * 0.5)) / 32.,
    );
    close(report.omega.outflow, dt * 5. * 8. / 32.);
    assert!(report.k.defect < 1e-12);
    assert!(report.omega.defect < 1e-9);
}

#[test]
fn y_donor_uses_actual_receiving_volume_on_a_closed_loop() {
    let mut run = Fixture::new();
    let grid = &run.mesh.grid;
    for z in 0..4 {
        run.velocity[0][grid.face_unchecked(Axis::X, [2, 0, z])] = 2.;
        run.velocity[0][grid.face_unchecked(Axis::X, [2, 1, z])] = -2. / 15.;
        run.velocity[1][grid.face_unchecked(Axis::Y, [2, 1, z])] = 1. / 128.;
        run.velocity[1][grid.face_unchecked(Axis::Y, [1, 1, z])] = -1. / 128.;
        run.old[0][grid.cell_unchecked([2, 0, z])] = 3.;
    }
    let dt = 0.5;
    let (loss, gain) = run.explicit([2, 1, 1], dt);
    close(loss, dt * (1. / 15. + 0.17));
    close(gain, dt * (3. / 15. + 0.17));
    let result = run.step(dt).unwrap();
    close(result.courant, dt * 1.17);
    assert_eq!((result.k.inflow, result.k.outflow), (0., 0.));
    assert!(result.k.defect < 1e-12);
}

#[test]
fn top_exchange_uses_old_donors_and_only_the_bottom_wall() {
    let dt = 0.25;
    let mut run = Fixture::top_exchange(40.);
    let grid = &run.mesh.grid;
    for (x, k) in [3., 7., 5.].into_iter().enumerate() {
        run.old[0][grid.cell_unchecked([x, 3, 1])] = k;
    }
    run.old[1][grid.cell_unchecked([1, 3, 1])] = 11.;
    let (loss, gain) = run.explicit([2, 3, 1], dt);
    close(loss, dt * (1. + 0.17));
    close(gain, dt * (40. + 0.005 * (7. + 1.) + 0.16));
    let (loss, gain) = run.explicit([1, 3, 1], dt);
    close(loss, dt * (2. + 0.17));
    close(gain, dt * (3. + 5. + 0.005 * (3. + 5.) + 0.16));
    let report = run.step(dt).unwrap();
    close(report.courant, dt * 2.17);
    for (a, log) in [report.k, report.omega].into_iter().enumerate() {
        // One outgoing and two half-rate incoming faces of unit area,
        // total physical volume 16 and bottom wall distance 1/4.
        let exchanged = dt / 64. / 16.;
        close(log.inflow, exchanged * [40., 75.][a]);
        close(log.outflow, exchanged * [7., 11.][a]);
        let mut wall = 0.;
        for z in 0..4 {
            for x in 0..4 {
                let i = run.mesh.grid.cell_unchecked([x, 0, z]);
                wall += dt * 0.01 / 0.25 * ([0., 128.][a] - run.next[a][i]);
            }
        }
        close(log.wall, wall / 16.);
        assert!(log.defect < 1e-12);
    }
}

#[test]
fn top_exit_limits_the_step_even_with_zero_k() {
    let mut run = Fixture::top_exchange(0.);
    run.old[0].fill(0.);
    let report = run.step(0.25).unwrap();
    assert_eq!(report.k, ChannelSstBalance::default());
    assert!(run.next[0].iter().all(|&q| q == 0.));
    let Err(Error::Courant { actual, limit }) = run.step(0.5) else {
        panic!("expected top outflow CFL failure");
    };
    close(actual, 0.5 * 2.17);
    close(limit, 1.);
}

#[test]
fn zero_k_stays_zero_and_both_equations_limit_the_step() {
    let mut run = Fixture::new();
    run.old[0].fill(0.);
    let report = run.step(0.25).unwrap();
    assert_eq!(report.k, ChannelSstBalance::default());
    assert!(run.next[0].iter().all(|&q| q == 0.));
    for c in &mut run.cells {
        c.diffusion = [0.15, 0.25];
    }
    assert_eq!(
        run.step(1.),
        Err(Error::Courant {
            actual: 2.125,
            limit: 1.
        })
    );
    assert_eq!(run.step(0.), Err(Error::InvalidTimeStep));
    assert_eq!(
        run.run(0.25, ScalarTransport::DonorCell, &mut || true),
        Err(Error::Cancelled)
    );
}
