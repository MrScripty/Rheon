//! Public limited-momentum checks with independent transport and integral targets.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, MomentumTransport, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile},
    },
};
use std::f64::consts::TAU;

const NY: usize = 4;
const Y: [f64; NY + 1] = [0., 0.125, 0.375, 0.875, 1.];
const DX: f64 = 0.25;
const RHO: f64 = 1.5;
const LIMIT: usize = 8 << 20;
const TOL: f64 = 1e-9;
const LAMINAR: SstInflow = SstInflow { k: 0., omega: 10. };

fn duct(nx: usize, nz: usize, nu: f64) -> Duct<'static> {
    Duct {
        nx,
        nz,
        dx: DX,
        dz: 1. / nz as f64,
        y: &Y,
        fluid: MaterialProperties::new(RHO, RHO * nu).unwrap(),
        free_lid: true,
        developed: false,
        backflow: LAMINAR,
    }
}

#[track_caller]
fn near(actual: f64, expected: f64, tol: f64) {
    assert!(
        (actual - expected).abs() <= tol,
        "{actual:e} versus {expected:e}, tolerance {tol:e}"
    );
}

// A discrete circulation around a single XY corner. Its four discharges
// cancel cell by cell, including on unequal layers. At small amplitude
// the nonlinear self-advection is O(A²), so the leading solution is a
// passive wave translated around the periodic span by uniform W.
const A: f64 = 1. / 1_048_576.;

fn wave(samples: &[f64], speed: f64) -> Flow {
    let nz = samples.len();
    let mut f = Flow::new(
        duct(4, nz, 2e-13),
        Profile {
            u: &vec![0.; NY * nz],
            v: &vec![0.; (NY + 1) * nz],
            w: &vec![speed; NY * nz],
            scalars: &vec![LAMINAR; NY * nz],
            pressure_drop_per_m: 0.,
        },
        LIMIT,
    )
    .unwrap();
    f.initialize_velocity(TOL, |axis, [i, j, k]| match (axis, i, j) {
        (Axis::X, 2, 1) | (Axis::Y, 2, 2) => A * samples[k],
        (Axis::X, 2, 2) => -0.5 * A * samples[k],
        (Axis::Y, 1, 2) => -A * samples[k],
        (Axis::Z, _, _) => speed,
        _ => 0.,
    })
    .unwrap();
    f
}

fn circulation(f: &Flow, k: usize) -> [f64; 4] {
    let i = 2 + 5 * (1 + NY * k);
    let j = 1 + 4 * (2 + (NY + 1) * k);
    let u = f.velocity(Axis::X);
    let v = f.velocity(Axis::Y);
    [u[i], -2. * u[i + 5], -v[j], v[j + 1]].map(|x| x / A)
}

fn smooth_error(nz: usize, limited: bool) -> f64 {
    let phase = |k: usize| TAU * (k as f64 + 0.5) / nz as f64;
    let samples: Vec<_> = (0..nz).map(|k| phase(k).sin()).collect();
    let mut f = wave(&samples, 1.);
    if limited {
        f.enable_limited_momentum().unwrap();
    }
    // Same final time and spanwise Courant number at every resolution.
    let dt = 0.25 / nz as f64;
    for _ in 0..nz / 2 {
        f.advance(dt, TOL, || false).unwrap();
    }
    near(f.report().unwrap().time_s, 0.125, 1e-15);
    let mut error = 0.;
    for k in 0..nz {
        let target = (phase(k) - TAU / 8.).sin();
        for sample in circulation(&f, k) {
            error += (sample - target).abs();
        }
    }
    error / (4 * nz) as f64
}

#[test]
fn translated_periodic_wave_converges_faster_than_donor_transport() {
    let e = [12, 24, 48].map(|n| smooth_error(n, true));
    let baseline = [12, 24, 48].map(|n| smooth_error(n, false));
    for ((n, limited), donor) in [12, 24, 48].into_iter().zip(e).zip(baseline) {
        eprintln!("span samples {n}, mean absolute error donor {donor:e}, limited {limited:e}");
    }
    let donor = baseline[2];
    // Allow order reduction at limited extrema. First order alone
    // gives only a factor of about two when halving the mesh width.
    assert!(e[0] > 3. * e[1] && e[1] > 3. * e[2], "mean errors {e:?}");
    assert!(
        e[2] < 0.003 && 8. * e[2] < donor,
        "mean errors {e:?}, donor {donor}"
    );
}

#[test]
fn periodic_jump_and_monotone_ramp_remain_bounded_at_high_courant_number() {
    // The changes in slope at the end of this ramp expose an extra
    // extremum if the full linear correction is used at Courant 7/8.
    let pulse = [
        1., 1., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.3, 0.4, 0.9,
    ];
    let nz = pulse.len();
    for speed in [-1., 1.] {
        let mut f = wave(&pulse, speed);
        f.enable_limited_momentum().unwrap();
        let mut previous = [2.; 4];
        for _ in 0..8 {
            let r = f.advance(0.875 / nz as f64, TOL, || false).unwrap();
            near(r.advection.courant, 0.875, 1e-5);
            for (d, old) in previous.iter_mut().enumerate() {
                let mut last = circulation(&f, nz - 1)[d];
                let (mut variation, mut total) = (0., 0.);
                for k in 0..nz {
                    let q = circulation(&f, k)[d];
                    // Account for O(A) corrections to the normalized wave.
                    assert!((-1e-5..=1.00001).contains(&q), "extremum {q}");
                    variation += (last - q).abs();
                    total += q;
                    last = q;
                }
                assert!(
                    variation <= *old + 1e-5,
                    "total variation {old} to {variation}"
                );
                *old = variation;
                near(total, pulse.iter().sum(), 1e-4);
            }
        }
    }
}

#[test]
fn stage_averaged_advection_terms_predict_transverse_energy_change() {
    // A compact W pulse independent of Z moves in uniform axial flow.
    // It stays away from both openings and exactly preserves continuity.
    const NX: usize = 16;
    const NZ: usize = 4;
    let mut f = Flow::new(
        duct(NX, NZ, 2e-13),
        Profile {
            u: &[1.; NY * NZ],
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[LAMINAR; NY * NZ],
            pressure_drop_per_m: 0.,
        },
        LIMIT,
    )
    .unwrap();
    f.initialize_velocity(TOL, |axis, [i, j, _]| match axis {
        Axis::X => 1.,
        Axis::Y => 0.,
        Axis::Z => (1. - (i as f64 - 7.).abs() / 4.).max(0.) * (j + 1) as f64 / 4.,
    })
    .unwrap();
    let energy = |f: &Flow| {
        let mut total = 0.;
        for k in 0..NZ {
            for j in 0..NY {
                let offset = NX * (j + NY * k);
                let row = &f.velocity(Axis::Z)[offset..offset + NX];
                total += (Y[j + 1] - Y[j]) * row.iter().map(|w| w * w).sum::<f64>();
            }
        }
        0.5 * RHO * DX * total / NZ as f64
    };
    let before = energy(&f);
    f.enable_limited_momentum().unwrap();
    let a = f.advance(0.0625, TOL, || false).unwrap().advection;
    assert!(a.reconstruction_work_j > 1e-5 && a.rk_mixing_loss_j > 1e-5);
    near(a.kinetic_transport_j, 0., 1e-15);
    let change = a.kinetic_transport_j + a.divergence_work_j - a.donor_dissipation_j
        + a.reconstruction_work_j
        + a.explicit_increment_j
        - a.rk_mixing_loss_j;
    // Viscous changes are bounded here by the small positive viscosity.
    near(energy(&f) - before, change, 1e-10);
    assert!(change < 0.);
}

const NX: usize = 6;
const NZ: usize = 7;
const LIP: usize = 2;
const DZ: f64 = 1. / NZ as f64;
const DT: f64 = 0.003;

fn step(limit: usize) -> Flow {
    let u = std::array::from_fn::<_, { NY * NZ }, _>(|m| {
        if m % NY == 0 {
            0.
        } else {
            0.4 + 0.03 * (m % NY) as f64 + 0.1 * (TAU * (m / NY) as f64 / NZ as f64).sin()
        }
    });
    let mut f = Flow::new_with_backward_step(
        duct(NX, NZ, 0.001),
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &u.map(|x| 0.4 * x),
            scalars: &[SstInflow {
                k: 0.015,
                omega: 12.,
            }; NY * NZ],
            pressure_drop_per_m: 0.12,
        },
        Ledge {
            lip: LIP,
            height: 1,
        },
        limit,
    )
    .unwrap();
    f.initialize_velocity(TOL, |axis, [i, j, k]| match axis {
        Axis::X => u[j + NY * k],
        Axis::Z if j != 0 || i >= LIP => 0.1 + 0.04 * i as f64,
        _ => 0.,
    })
    .unwrap();
    f
}

fn momentum(f: &Flow) -> [f64; 3] {
    let mut p = [0.; 3];
    for k in 0..NZ {
        for j in 0..NY {
            let half = 0.5 * RHO * DX * DZ * (Y[j + 1] - Y[j]);
            for i in (if j == 0 { LIP } else { 0 })..NX {
                let x = i + (NX + 1) * (j + NY * k);
                let y = i + NX * (j + (NY + 1) * k);
                let z = i + NX * (j + NY * k);
                // Half of each wet cell contributes to each of its two
                // faces. Fixed inlet momentum cancels between states.
                for (d, (a, left, right)) in [
                    (Axis::X, x, x + 1),
                    (Axis::Y, y, y + NX),
                    (Axis::Z, z, z + NX * NY),
                ]
                .into_iter()
                .enumerate()
                {
                    let v = f.velocity(a);
                    p[d] += half * (v[left] + v[right]);
                }
            }
        }
    }
    p
}

#[test]
fn free_momentum_closes_on_a_three_dimensional_step() {
    let mut f = step(LIMIT);
    f.enable_limited_momentum().unwrap();
    for _ in 0..5 {
        let before = momentum(&f);
        let r = f.advance(DT, TOL, || false).unwrap();
        let after = momentum(&f);
        let mut pressure = [0.; 3];
        for k in 0..NZ {
            let p = |i, j| f.pressure()[i + NX * (j + NY * k)];
            for j in 0..NY {
                // Every wet strip starts at the inlet or the riser and
                // ends at the same zero-pressure outlet.
                pressure[0] += DZ * (Y[j + 1] - Y[j]) * p(if j == 0 { LIP } else { 0 }, j);
            }
            for i in 0..NX {
                pressure[1] += DX * DZ * (p(i, usize::from(i < LIP)) - p(i, NY - 1));
            }
        }
        assert!(r.advection.reconstruction_work_j > 0. && r.advection.rk_mixing_loss_j > 0.);
        assert!(r.turbulence.k.after > 0. && r.step_load.is_some());
        for d in 0..3 {
            near(
                after[d] - before[d],
                r.advection.impulse[d] + r.stress.free_impulse_ns[d] + DT * pressure[d],
                2e-14,
            );
        }
    }
}

fn same(a: &Flow, b: &Flow) {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.turbulence(), b.turbulence());
    assert_eq!(a.report(), b.report());
    assert_eq!(a.momentum_transport(), b.momentum_transport());
}

#[test]
fn workspace_is_charged_once_and_failed_steps_replay_exactly() {
    let mut reference = step(LIMIT);
    let base = reference.allocated_bytes();
    assert_eq!(reference.momentum_transport(), MomentumTransport::DonorCell);
    reference.enable_limited_momentum().unwrap();
    let total = reference.allocated_bytes();
    assert!(total > base);
    let mut short = step(total - 1);
    assert!(
        matches!(short.enable_limited_momentum(),Err(Error::BufferLimit{required,limit}) if required==total && limit==total-1)
    );
    assert_eq!(short.allocated_bytes(), base);
    same(&short, &step(LIMIT));
    short.advance(DT, TOL, || false).unwrap();
    assert_eq!(short.enable_limited_momentum(), Err(Error::InvalidSettings));

    let mut trial = step(total);
    for _ in 0..2 {
        trial.enable_limited_momentum().unwrap();
        assert_eq!(trial.allocated_bytes(), total);
        assert_eq!(trial.momentum_transport(), MomentumTransport::LimitedLinear);
    }
    assert!(matches!(
        trial.advance(2., TOL, || false),
        Err(Error::Courant { .. })
    ));
    same(&trial, &reference);
    for f in [&mut reference, &mut trial] {
        f.advance(DT, TOL, || false).unwrap();
    }
    assert_eq!(trial.enable_limited_momentum(), Err(Error::InvalidSettings));
    same(&trial, &reference);

    let mut polls = 0;
    let mut accepted = step(total);
    accepted.enable_limited_momentum().unwrap();
    accepted.advance(DT, TOL, || false).unwrap();
    reference
        .advance(DT, TOL, || {
            polls += 1;
            false
        })
        .unwrap();
    for stop in [1, polls / 2, polls] {
        let mut count = 0;
        assert_eq!(
            trial.advance(DT, TOL, || {
                count += 1;
                count == stop
            }),
            Err(Error::Cancelled)
        );
        same(&trial, &accepted);
    }
    trial.advance(DT, TOL, || false).unwrap();
    same(&trial, &reference);
    assert_eq!(trial.allocated_bytes(), total);
}
