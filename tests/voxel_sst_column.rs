//! Independent finite-volume balances for the wall-normal SST column.
//! Only the constitutive law is shared with the solver.
use rheon::voxel_material::{
    ChannelForcing::{Acceleration, BulkSpeed},
    MaterialProperties, SstProduction, VoxelMaterialError as Error, sst,
    sst_column::{SstColumn, SstLayer},
};

const RHO: f64 = 1.75;
const NU: f64 = 0.0002;
const HEIGHT: f64 = 0.25;
const LIMIT: usize = 4 << 20;
const DT: f64 = 0.0125;
const FACES: [f64; 9] = [0., 0.004, 0.03, 0.069, 0.113, 0.173, 0.201, 0.242, HEIGHT];

fn initial() -> [SstLayer; 8] {
    let u = [0.025, 0.42, -0.1, 0.48, 0.69, -0.05, 0.1, 0.06];
    let k = [0.001, 0.002, 0.005, 0.003, 0.007, 0.002, 0.0015, 0.0009];
    let w = [22., 14., 9., 12., 17., 20., 22., 18.];
    std::array::from_fn(|i| SstLayer {
        u: u[i],
        k: k[i],
        omega: w[i],
    })
}

fn column(faces: &[f64], layers: &[SstLayer], limit: usize) -> Result<SstColumn, Error> {
    SstColumn::new(
        faces,
        layers,
        MaterialProperties::new(RHO, RHO * NU).unwrap(),
        SstProduction::StrainWork,
        limit,
    )
}

fn close(value: f64, expected: f64) {
    assert!(
        (value - expected).abs() < 2e-12 + 2e-10 * expected.abs(),
        "{value:e} vs {expected:e}"
    );
}

// Extend the list of cell centres with the physical wall traces.
fn slopes(q: &[SstLayer]) -> Vec<[f64; 3]> {
    let wall = |h: f64| SstLayer {
        u: 0.,
        k: 0.,
        omega: 800. * NU / (0.5 * h).powi(2),
    };
    let centres = FACES.windows(2).map(|p| 0.5 * (p[0] + p[1]));
    let mut samples = vec![(0., wall(FACES[1]))];
    samples.extend(centres.zip(q.iter().copied()));
    samples.push((HEIGHT, wall(HEIGHT - FACES[q.len() - 1])));
    samples
        .windows(2)
        .map(|pair| {
            let (left, a) = pair[0];
            let (right, b) = pair[1];
            [b.u - a.u, b.k - a.k, b.omega - a.omega].map(|delta| delta / (right - left))
        })
        .collect()
}

fn closure(old: &[SstLayer]) -> Vec<sst::SstTerms> {
    let slopes = slopes(old);
    old.iter()
        .enumerate()
        .map(|(i, q)| {
            let y = 0.5 * (FACES[i] + FACES[i + 1]);
            let gradient = |d: usize| 0.5 * (slopes[i][d] + slopes[i + 1][d]);
            sst::evaluate(&sst::SstPoint {
                nu: NU,
                density: RHO,
                k: q.k,
                omega: q.omega,
                wall_distance: y.min(HEIGHT - y),
                velocity_gradient: [[0., gradient(0), 0.], [0.; 3], [0.; 3]],
                grad_k: [0., gradient(1), 0.],
                grad_omega: [0., gradient(2), 0.],
            })
            .unwrap()
        })
        .collect()
}

#[test]
fn irregular_layers_share_fluxes_and_balance_signed_momentum_energy_and_both_scalars() {
    let old = initial();
    let mut flow = column(&FACES, &old, LIMIT).unwrap();
    let acceleration = -0.7;
    let r = flow.advance(DT, Acceleration(acceleration)).unwrap();
    assert_eq!(r.iterations, 1);
    close(r.acceleration_m_s2, acceleration);
    let q = flow.layers();
    let flux = flow.fluxes().unwrap();
    let eddy = flow.eddy_viscosity().unwrap();
    let t = closure(&old);
    assert!(t.iter().any(|v| v.cross_diffusion > 0.));
    assert!(t.iter().any(|v| v.cross_diffusion < 0.));
    let h: Vec<_> = FACES.windows(2).map(|p| p[1] - p[0]).collect();
    let slope = slopes(q);
    let mut strain = [0_f64; 8];
    let mut work = 0.;
    let mut molecular = 0.;
    assert_eq!(flux.len(), FACES.len());
    for (j, f) in flux.iter().enumerate() {
        let [du, dk, dw] = slope[j];
        let (distance, viscosity, diff_k, diff_w) = if j == 0 || j == q.len() {
            (0.5 * h[if j == 0 { 0 } else { j - 1 }], NU, NU, NU)
        } else {
            let (l, r) = (j - 1, j);
            let depth = h[l] + h[r];
            let mu = depth / (h[l] / (NU + t[l].nu_t) + h[r] / (NU + t[r].nu_t));
            for i in [l, r] {
                strain[i] += 0.5 * du.powi(2) * mu / (NU + t[i].nu_t);
            }
            let interp = |a, b| (h[r] * a + h[l] * b) / depth;
            (
                0.5 * depth,
                mu,
                interp(t[l].k_diffusivity, t[r].k_diffusivity),
                interp(t[l].omega_diffusivity, t[r].omega_diffusivity),
            )
        };
        close(f.shear_pa, RHO * viscosity * du);
        close(f.k_flux, -diff_k * dk);
        close(f.omega_flux, -diff_w * dw);
        work += distance * viscosity * du.powi(2);
        molecular += distance * NU * du.powi(2);
    }
    close(r.wall_shear_pa[0], flux[0].shear_pa);
    close(r.wall_shear_pa[1], -flux[q.len()].shear_pa);
    close(r.strain_work, work / HEIGHT);
    close(r.molecular_work, molecular / HEIGHT);
    close(r.uncapped_production, (work - molecular) / HEIGHT);

    let mut bulk = 0.;
    let mut change = 0.;
    let mut kinetic = 0.;
    let mut damping = 0.;
    let mut production = 0.;
    for i in 0..q.len() {
        let (a, b) = (old[i], q[i]);
        let (left, right) = (flux[i], flux[i + 1]);
        close(eddy[i], t[i].nu_t);
        let limited = strain[i].min(0.9 * a.omega * a.k / t[i].nu_t);
        let pk = limited * t[i].nu_t;
        let pw = limited * (t[i].f1 * (5. / 9.) + (1. - t[i].f1) * 0.44);
        let cross = t[i].cross_diffusion;
        let sk = pk - 0.09 * a.omega * b.k;
        let sw = pw - t[i].omega_destruction * b.omega / a.omega
            + cross.max(0.)
            + cross.min(0.) * b.omega / a.omega;
        close(
            h[i] * (b.u - a.u),
            DT * (h[i] * acceleration + (right.shear_pa - left.shear_pa) / RHO),
        );
        close(
            h[i] * (b.k - a.k),
            DT * (h[i] * sk + left.k_flux - right.k_flux),
        );
        close(
            h[i] * (b.omega - a.omega),
            DT * (h[i] * sw + left.omega_flux - right.omega_flux),
        );
        bulk += h[i] * b.u;
        change += h[i] * (b.u - a.u);
        kinetic += 0.5 * h[i] * (b.u.powi(2) - a.u.powi(2));
        damping += 0.5 * h[i] * (b.u - a.u).powi(2);
        production += h[i] * pk;
    }
    close(r.bulk_m_s, bulk / HEIGHT);
    close(r.k_production, production / HEIGHT);
    assert!(r.k_production > 0. && r.k_production < r.uncapped_production);
    close(
        change,
        DT * (HEIGHT * acceleration - r.wall_shear_pa.iter().sum::<f64>() / RHO),
    );
    // Testing the backward Euler momentum equation with the new speed
    // adds a positive squared increment to the change in kinetic energy.
    assert!(damping > 0.);
    close(kinetic + damping, DT * (acceleration * bulk - work));
}

#[test]
fn thin_wall_layers_remain_positive_far_beyond_the_explicit_diffusion_limit() {
    let faces = [
        0., 1e-7, 2e-6, 5e-5, 0.002, 0.03, 0.08, 0.2, 0.249999, HEIGHT,
    ];
    let old = [SstLayer {
        u: 0.,
        k: 0.002,
        omega: 8.,
    }; 9];
    let mut flow = column(&faces, &old, LIMIT).unwrap();
    let dt = 0.04;
    assert!(dt * NU / faces[1].powi(2) > 1e8);
    let r = flow.advance(dt, BulkSpeed(0.2)).unwrap();
    assert!(r.acceleration_m_s2 > 0.);
    let mut integral = 0.;
    for (p, q) in faces.windows(2).zip(flow.layers()) {
        assert!(q.k.is_finite() && q.k > 0. && q.omega.is_finite() && q.omega > 0.);
        integral += (p[1] - p[0]) * q.u;
    }
    close(integral / HEIGHT, 0.2);
    close(
        integral,
        dt * (HEIGHT * r.acceleration_m_s2 - r.wall_shear_pa.iter().sum::<f64>() / RHO),
    );
    close(r.uncapped_production, r.strain_work - r.molecular_work);
}

#[test]
fn laminar_steady_profile_has_the_discrete_wall_offset_and_quadratic_bulk_convergence() {
    let acceleration = 0.01;
    let exact_bulk = acceleration * HEIGHT.powi(2) / (12. * NU);
    let mut previous: Option<f64> = None;
    for n in [8, 16, 32] {
        let h = HEIGHT / n as f64;
        let faces: Vec<_> = (0..=n).map(|i| i as f64 * h).collect();
        let old = vec![
            SstLayer {
                u: 0.,
                k: 0.,
                omega: 10.
            };
            n
        ];
        let mut flow = column(&faces, &old, LIMIT).unwrap();
        let r = flow
            .equilibrate(Acceleration(acceleration), 1e-12, 2000, || false)
            .unwrap();
        assert!(r.relative_residual <= 1e-12);
        for (i, q) in flow.layers().iter().enumerate() {
            let y = h * (i as f64 + 0.5);
            // The half-cell wall difference adds a constant h²/4 to
            // the centre-sampled parabola, with exact interior curvature.
            close(
                q.u,
                acceleration * (y * (HEIGHT - y) + 0.25 * h * h) / (2. * NU),
            );
            assert_eq!(q.k, 0.);
        }
        for shear in r.wall_shear_pa {
            close(shear, RHO * acceleration * HEIGHT / 2.);
        }
        let error = r.bulk_m_s - exact_bulk;
        close(error, acceleration * h * h / (6. * NU));
        if let Some(coarser) = previous {
            assert!((coarser / error - 4.).abs() < 1e-6);
        }
        previous = Some(error);
    }
}

#[test]
fn cancelled_and_unconverged_iterations_preserve_all_published_diagnostics() {
    let mut flow = column(&FACES, &initial(), LIMIT).unwrap();
    assert!(flow.fluxes().is_none() && flow.eddy_viscosity().is_none());
    let report = flow.advance(DT, Acceleration(0.1)).unwrap();
    let before = flow.layers().to_vec();
    let flux = flow.fluxes().unwrap().to_vec();
    let eddy = flow.eddy_viscosity().unwrap().to_vec();
    let mut polls = 0;
    let forcing = BulkSpeed(-0.35);
    assert_eq!(
        flow.equilibrate(forcing, 1e-10, 1000, || {
            polls += 1;
            polls == 3
        }),
        Err(Error::Cancelled)
    );
    assert!(matches!(
        flow.equilibrate(forcing, 1e-10, 1, || false),
        Err(Error::UnconvergedSstColumn { iterations: 1, .. })
    ));
    assert_eq!(
        flow.advance(DT, Acceleration(f64::NAN)),
        Err(Error::InvalidSettings)
    );
    assert_eq!(flow.layers(), before);
    assert_eq!(flow.fluxes().unwrap(), flux);
    assert_eq!(flow.eddy_viscosity().unwrap(), eddy);
    assert_eq!(flow.report(), Some(report));
    let mut reference = column(&FACES, &before, LIMIT).unwrap();
    assert_eq!(
        flow.advance(DT, forcing).unwrap(),
        reference.advance(DT, forcing).unwrap()
    );
    assert_eq!(flow.layers(), reference.layers());
}

#[test]
fn invalid_partitions_scalars_and_solve_settings_fail_within_the_memory_limit() {
    let old = initial();
    let required = column(&FACES, &old, LIMIT).unwrap().allocated_bytes();
    let limit = required - 1;
    assert_eq!(
        column(&FACES, &old, limit).err(),
        Some(Error::BufferLimit { required, limit })
    );
    assert_eq!(
        column(&FACES, &old[1..], LIMIT).err(),
        Some(Error::LengthMismatch)
    );
    let inviscid = MaterialProperties::new(RHO, 0.).unwrap();
    assert_eq!(
        SstColumn::new(&FACES, &old, inviscid, SstProduction::StrainWork, LIMIT).err(),
        Some(Error::InvalidSettings)
    );
    for (i, bad) in [(0, 0.1), (3, FACES[2]), (4, f64::NAN)] {
        let mut faces = FACES;
        faces[i] = bad;
        assert_eq!(
            column(&faces, &old, LIMIT).err(),
            Some(Error::InvalidSettings)
        );
    }
    for (k, omega) in [(-0.1, 1.), (0., 0.), (f64::NAN, 1.)] {
        let mut layers = old;
        layers[1] = SstLayer { u: 0., k, omega };
        assert_eq!(
            column(&FACES, &layers, LIMIT).err(),
            Some(Error::InvalidSettings)
        );
    }
    let mut flow = column(&FACES, &old, required).unwrap();
    assert_eq!(flow.advance(0., BulkSpeed(1.)), Err(Error::InvalidTimeStep));
    for (tol, iters) in [(0., 100), (1., 100), (1e-6, 0)] {
        assert_eq!(
            flow.equilibrate(Acceleration(0.), tol, iters, || false),
            Err(Error::InvalidSettings)
        );
    }
    assert_eq!(flow.layers(), old);
    assert_eq!(flow.report(), None);
}

#[test]
fn unforced_steady_solution_has_no_remaining_energy_or_motion() {
    for drive in [Acceleration(0.), BulkSpeed(0.)] {
        let mut flow = column(&FACES, &initial(), LIMIT).unwrap();
        let r = flow.equilibrate(drive, 1e-9, 1000, || false).unwrap();
        assert_eq!(r.strain_work, 0.);
        assert_eq!(r.k_production, 0.);
        assert!(
            flow.layers()
                .iter()
                .all(|q| q.k == 0. && q.u == 0. && q.omega > 0.)
        );
    }
}

#[test]
fn decaying_sine_converges_in_speed_and_wall_traction_on_stretched_layers() {
    // Exact unforced laminar eigenmode in a unit gap. Keep Δt ∝ h²
    // to reveal the spatial order independently of implicit stability.
    let pi = std::f64::consts::PI;
    let nu = 0.1;
    let end = 0.25;
    let decay = (-nu * pi * pi * end).exp();
    let mut last = [f64::INFINITY; 2];
    for n in [8, 16, 32, 64] {
        let faces: Vec<_> = (0..=n)
            .map(|i| {
                let s = i as f64 / n as f64;
                s - 0.45 * (2. * pi * s).sin() / (2. * pi)
            })
            .collect();
        let initial: Vec<_> = faces
            .windows(2)
            .map(|p| SstLayer {
                u: ((pi * p[0]).cos() - (pi * p[1]).cos()) / (pi * (p[1] - p[0])),
                k: 0.,
                omega: 1.,
            })
            .collect();
        let mut flow = SstColumn::new(
            &faces,
            &initial,
            MaterialProperties::new(1., nu).unwrap(),
            SstProduction::StrainWork,
            LIMIT,
        )
        .unwrap();
        let steps = n * n / 16;
        for _ in 0..steps {
            let r = flow.advance(end / steps as f64, Acceleration(0.)).unwrap();
            assert!(r.relative_residual < 1e-11);
        }
        let du = initial
            .iter()
            .zip(flow.layers())
            .zip(faces.windows(2))
            .map(|((q, u), p)| (p[1] - p[0]) * (q.u * decay - u.u).powi(2))
            .sum::<f64>()
            .sqrt();
        let wall = flow.report().unwrap().wall_shear_pa;
        let error = [
            du,
            wall.map(|x| (x - nu * pi * decay).abs())
                .into_iter()
                .fold(0., f64::max),
        ];
        for (old, new) in last.into_iter().zip(error) {
            assert!(new < old / 3.3, "{n} {old} -> {new}");
        }
        last = error;
    }
    assert!(last[0] < 0.00025 && last[1] < 0.00025, "{last:?}");
}
