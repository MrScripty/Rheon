//! The transport substep is independent of the subsequent SST sources.
use super::*;

fn row(n: usize, u: f64) -> Fixture {
    let mut f = Fixture::new();
    let dx = 1. / n as f64;
    f.mesh.grid = GridGeometry::new([n as u64, 4, 4], [dx, 0.25, 0.5], [0.; 3]).unwrap();
    f.mesh.dx = dx;
    f.mesh.nx = n;
    f.velocity = faces(&f.mesh.grid).unwrap();
    f.velocity[0].fill(u);
    f.cells = vec![Cell::default(); n * 16];
    f.old = [vec![0.; n * 16], vec![1.; n * 16]];
    f.next = [vec![f64::NAN; n * 16], vec![f64::NAN; n * 16]];
    f.inlet.backflow = SstInflow { k: 0., omega: 1. };
    f.inlet.scalars.fill(f.inlet.backflow);
    f
}

fn transport(f: &mut Fixture, dt: f64, method: ScalarTransport) -> f64 {
    let mut log = [Ledger::default(), Ledger::default()];
    let t = Transport {
        mesh: &f.mesh,
        inlet: &f.inlet,
        velocity: &f.velocity,
        cells: &f.cells,
        old: &f.old,
        dt,
    };
    if method == ScalarTransport::LimitedX {
        return t.limited_x(&mut f.next, &mut log, &mut || false).unwrap();
    }
    let mut c = 0_f64;
    for z in 0..4 {
        for y in 0..4 {
            for x in 0..f.mesh.nx {
                let p = [x, y, z];
                let i = f.mesh.grid.cell_unchecked(p);
                for (a, ledger) in log.iter_mut().enumerate() {
                    let (loss, gain) = t.explicit(p, a, ledger).unwrap();
                    c = c.max(loss);
                    f.next[a][i] = (1. - loss) * f.old[a][i] + gain;
                }
            }
        }
    }
    c
}

// Integral of the compact pulse 64 t³ (1−t)³ on [0,1]. Its physical
// width is 1/4. Use the same physical displacement on both grids.
fn pulse(x: f64, h: f64, shift: f64) -> f64 {
    let integral = |pos: f64| {
        let t = (4. * (pos - 0.375 - shift)).clamp(0., 1.);
        16. * t.powi(4) * (0.25 + t * (-0.6 + t * (0.5 - t / 7.)))
    };
    (integral(x + h) - integral(x)) / h
}

fn translate(n: usize, u: f64, method: ScalarTransport) -> f64 {
    let mut f = row(n, u);
    let dx = f.mesh.dx;
    for (i, q) in f.old[0].iter_mut().enumerate() {
        *q = pulse((i % n) as f64 * dx, dx, 0.);
    }
    let total = f.old[0][..n].iter().sum::<f64>();
    for _ in 0..n / 4 {
        close(transport(&mut f, dx / 2., method), 0.5);
        for r in f.next[0].chunks_exact(n) {
            close(r.iter().sum(), total);
            assert!(r.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        assert!(f.next[1].iter().all(|v| *v == 1.));
        std::mem::swap(&mut f.next, &mut f.old);
    }
    (dx * f.old[0][..n]
        .iter()
        .enumerate()
        .map(|(i, q)| (q - pulse(i as f64 * dx, dx, u / 8.)).powi(2))
        .sum::<f64>())
    .sqrt()
}

#[test]
fn translated_pulse_keeps_inventory_and_bounds_and_converges_in_both_directions() {
    for u in [-1., 1.] {
        let mut last = [f64::INFINITY; 2];
        for n in [32, 64, 128] {
            let donor = translate(n, u, ScalarTransport::DonorCell);
            let limited = translate(n, u, ScalarTransport::LimitedX);
            eprintln!("u={u}, n={n}, donor={donor:e}, limited={limited:e}");
            assert!(limited < donor && donor < last[0] && limited < last[1]);
            last = [donor, limited];
        }
    }
}

#[test]
fn transverse_losses_limit_the_reconstruction_and_do_not_change_the_courant_gate() {
    // dx=1/4, dt=1/8. Export half in X and 7/16 in Z.
    // The last incoming X pulse is a step, so only the first ramp
    // has nonzero slope. Its limited transfer is (1/16) / 2.
    for u in [-1., 1.] {
        let mut f = row(4, u);
        f.velocity[2].fill(1.75);
        for (a, field) in f.old.iter_mut().enumerate() {
            for r in field.as_chunks_mut::<4>().0 {
                r.copy_from_slice(&[0., 1., 3., 3.]);
                for q in &mut *r {
                    *q += a as f64;
                }
                if u < 0. {
                    r.reverse();
                }
            }
        }
        close(
            transport(&mut f, 0.125, ScalarTransport::LimitedX),
            15. / 16.,
        );
        for (a, field) in f.next.iter().enumerate() {
            for r in field.as_chunks::<4>().0 {
                for (x, q) in [0., 0.5 - 1. / 32., 2. + 1. / 32., 3.]
                    .into_iter()
                    .enumerate()
                {
                    close(r[if u > 0. { x } else { 3 - x }], q + a as f64);
                }
            }
        }
        f.cells.last_mut().unwrap().diffusion[1] = 1.;
        let reject = |f: &mut Fixture, s| f.run(0.25, s, &mut || false).unwrap_err();
        let actual = reject(&mut f, ScalarTransport::LimitedX);
        assert!(matches!(actual,Error::Courant{actual,..} if actual>2.));
        assert_eq!(actual, reject(&mut f, ScalarTransport::DonorCell));
    }
}

#[test]
fn opposing_exports_use_one_old_donor_and_do_not_access_dry_values() {
    let mut f = row(8, 0.);
    f.mesh.step = Some(super::super::super::Ledge { lip: 2, height: 2 });
    let start = f.mesh.grid.cell_unchecked([0, 0, 0]);
    f.old[0][start..start + 8].copy_from_slice(&[f64::NAN, f64::NAN, 1., 2., 5., 2., 3., 4.]);
    let u = &mut f.velocity[0][..9];
    u[2] = f64::NAN;
    u[3] = 0.25;
    u[6] = -0.25;
    u[7] = 0.5;
    let dt = f.mesh.dx;
    transport(&mut f, dt, ScalarTransport::LimitedX);
    // Adjacent to the riser the first wet donor only uses its own
    // value. The last two transfers both export from cell 6.
    let q = &f.next[0][start..start + 8];
    close(q[2], 0.75 - 2. * f.mesh.nu / f.mesh.dx);
    close(q[3], 2.25);
    close(q[5], 2. + 0.75 - 3. / 32.);
    close(q[6], 0.75 + 3. / 32. - 0.125);
    close(q[7], 4. + 1.5 + 0.125);
}
