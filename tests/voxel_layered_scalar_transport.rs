//! Reconstruct streamwise scalar transfers from the public wet-cell fields.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, MomentumTransport, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile, ScalarTransport},
    },
};

const NX: usize = 12;
const NY: usize = 6;
const NZ: usize = 4;
const LIP: usize = 3;
const H: usize = 2;
const Y: [f64; NY + 1] = [0., 0.0625, 0.15625, 0.28125, 0.46875, 0.59375, 0.65625];
const DX: f64 = 0.125;
const DZ: f64 = 0.1875;
const NU: f64 = 0.00025;
const DT: f64 = 1. / 64.;
const TOL: f64 = 1e-9;
const LIMIT: usize = 4 << 20;
const BACK: SstInflow = SstInflow {
    k: 0.004,
    omega: 7.,
};

fn cell(i: usize, j: usize, z: usize) -> usize {
    i + NX * (j + NY * z)
}

fn h(j: usize) -> f64 {
    Y[j + 1] - Y[j]
}

fn floor(i: usize) -> usize {
    if i < LIP { H } else { 0 }
}

fn profile(j: usize, z: usize) -> SstInflow {
    SstInflow {
        k: 0.001 + 0.0005 * (j + z) as f64 + if j >= H { 0.008 } else { 0. },
        omega: 4. + (j + z) as f64 + if j >= H { 6. } else { 0. },
    }
}

// The initial k and omega have Y and Z gradients but no X gradient.
// A solenoidal flow across the lip produces X gradients on the first
// advance, with both forward and reversed transfers and outlet backflow.
fn step(limit: usize) -> Flow {
    let u = std::array::from_fn::<_, { NY * NZ }, _>(|a| if a % NY < H { 0. } else { 0.75 });
    let scalars = std::array::from_fn::<_, { NY * NZ }, _>(|a| profile(a % NY, a / NY));
    let mut f = Flow::new_with_backward_step(
        Duct {
            nx: NX,
            nz: NZ,
            dx: DX,
            dz: DZ,
            y: &Y,
            fluid: MaterialProperties::new(1.5, 1.5 * NU).unwrap(),
            free_lid: false,
            developed: false,
            backflow: BACK,
        },
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &scalars,
            pressure_drop_per_m: 0.,
        },
        Ledge {
            lip: LIP,
            height: H,
        },
        limit,
    )
    .unwrap();
    let psi = |i: usize, j: usize| {
        if j == H {
            -(i.saturating_sub(LIP).pow(2) as f64) / 2048.
        } else {
            0.
        }
    };
    f.initialize_velocity(TOL, |a, [i, j, z]| match a {
        Axis::X => u[j + NY * z] + (psi(i, j + 1) - psi(i, j)) / h(j),
        Axis::Y => (psi(i, j) - psi(i + 1, j)) / DX,
        Axis::Z if j >= floor(i) => 0.0625,
        Axis::Z => 0.,
    })
    .unwrap();
    f
}

#[track_caller]
fn near(actual: f64, expected: f64) {
    let tolerance = 5e-15 + 2e-13 * expected.abs();
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual:e} vs {expected:e}, tolerance {tolerance:e}"
    );
}

fn same_state(a: &Flow, b: &Flow) {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.turbulence(), b.turbulence());
    assert_eq!(a.report(), b.report());
}

#[test]
fn independent_choice_uses_no_extra_heap_and_locks_on_acceptance() {
    let bytes = step(LIMIT).allocated_bytes();
    let mut f = step(bytes);
    assert_eq!(f.scalar_transport(), ScalarTransport::DonorCell);
    f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
    assert_eq!(f.scalar_transport(), ScalarTransport::LimitedX);
    assert_eq!(f.momentum_transport(), MomentumTransport::DonorCell);
    assert_eq!(f.allocated_bytes(), bytes);
    assert!(matches!(
        f.advance(DT, 0., || false),
        Err(Error::Divergence { .. })
    ));
    assert!(f.report().is_none());
    f.set_scalar_transport(ScalarTransport::DonorCell).unwrap();
    assert_eq!(f.scalar_transport(), ScalarTransport::DonorCell);
    f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
    f.advance(DT, TOL, || false).unwrap();
    assert_eq!(
        f.set_scalar_transport(ScalarTransport::DonorCell),
        Err(Error::InvalidSettings)
    );
    assert_eq!(f.scalar_transport(), ScalarTransport::LimitedX);
    assert_eq!(f.allocated_bytes(), bytes);
}

// Predict the extra signed transfer through an interior X section, in
// units of k times layer height. The measured Courant sum stays below
// 1/2 so no retained-mass cap can bind. A reversed face still uses the
// slope in increasing X, evaluated about the donor on the right.
fn extra_transfer(f: &Flow, face: usize, z: usize) -> f64 {
    let mut total = 0.;
    for j in floor(face - 1)..NY {
        let u = f.velocity(Axis::X)[face + (NX + 1) * (j + NY * z)];
        let center = if u < 0. { face } else { face - 1 };
        if center == 0 || center + 1 >= NX || j < floor(center - 1) {
            continue;
        }
        let k = |i| f.turbulence()[0][cell(i, j, z)];
        let left = k(center) - k(center - 1);
        let right = k(center + 1) - k(center);
        if left * right > 0. {
            let slope = left.abs().min(right.abs()).copysign(left);
            let c = DT * u.abs() / DX;
            total += h(j) * 0.5 * c * (1. - c) * slope;
        }
    }
    total
}

#[test]
fn second_interval_transfers_match_the_change_of_upstream_k_in_every_span_lane() {
    let mut donor = step(LIMIT);
    let mut limited = step(LIMIT);
    limited
        .set_scalar_transport(ScalarTransport::LimitedX)
        .unwrap();
    for f in [&mut donor, &mut limited] {
        f.advance(DT, TOL, || false).unwrap();
    }
    same_state(&donor, &limited);
    let omega = donor.turbulence()[1].to_vec();
    let transfers = std::array::from_fn::<_, { NX * NZ }, _>(|a| {
        let face = a % NX + 1;
        if face == NX {
            0.
        } else {
            extra_transfer(&donor, face, a / NX)
        }
    });
    assert!(transfers.iter().any(|t| t.abs() > 1e-10));
    let a = donor.advance(DT, TOL, || false).unwrap();
    let b = limited.advance(DT, TOL, || false).unwrap();
    assert_eq!(a.turbulence.courant, b.turbulence.courant);
    assert!(b.turbulence.courant < 0.5);
    assert_eq!(a.stress, b.stress);
    assert_eq!(a.advection, b.advection);
    for (n, threshold) in [1e-10, 1e-8].into_iter().enumerate() {
        let changed = donor.turbulence()[n]
            .iter()
            .zip(limited.turbulence()[n])
            .any(|(x, y)| (x - y).abs() > threshold);
        assert!(changed, "scalar {n} has no measurable correction");
    }
    for z in 0..NZ {
        let mut upstream = 0.;
        for i in 0..NX {
            // Recover the pre-diffusion k change. Interior Y fluxes
            // telescope in a column. Riser fluxes, production and all
            // explicit diffusion are identical for the common old state.
            for j in floor(i)..NY {
                let p = cell(i, j, z);
                let delta = limited.turbulence()[0][p] - donor.turbulence()[0][p];
                upstream += h(j) * (1. + DT * 0.09 * omega[p]) * delta;
                if j == floor(i) || j + 1 == NY {
                    upstream += DT * NU * delta / (0.5 * h(j));
                }
            }
            near(-upstream, transfers[i + NX * z]);
        }
    }
}

fn means(f: &Flow) -> [f64; 2] {
    let mut sum = [0.; 2];
    for z in 0..NZ {
        for j in 0..NY {
            for i in 0..NX {
                let [k, omega] = f.turbulence().map(|q| q[cell(i, j, z)]);
                if j < floor(i) {
                    assert_eq!([k, omega], [0.; 2]);
                } else {
                    assert!(k >= 0. && omega > 0.);
                    sum[0] += h(j) * k;
                    sum[1] += h(j) * omega;
                }
            }
        }
    }
    let depth = NZ as f64 * (NX as f64 * Y[NY] - LIP as f64 * Y[H]);
    sum.map(|q| q / depth)
}

#[test]
fn budgets_and_opening_fluxes_close_with_limited_momentum_and_a_reversed_outlet() {
    let mut f = step(LIMIT);
    f.enable_limited_momentum().unwrap();
    assert_eq!(f.scalar_transport(), ScalarTransport::DonorCell);
    let bytes = f.allocated_bytes();
    f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
    assert_eq!(f.momentum_transport(), MomentumTransport::LimitedLinear);
    let volume = DX * DZ * NZ as f64 * (NX as f64 * Y[NY] - LIP as f64 * Y[H]);
    for _ in 0..5 {
        let before = means(&f);
        let mut input = [0.; 2];
        let mut output = [0.; 2];
        let mut reversed = 0.;
        for z in 0..NZ {
            for j in 0..NY {
                let speed = |i: usize| f.velocity(Axis::X)[i + (NX + 1) * (j + NY * z)];
                let q = profile(j, z);
                let area = h(j) * DZ;
                let back = (-speed(NX)).max(0.);
                reversed += area * back;
                for (n, field) in f.turbulence().into_iter().enumerate() {
                    input[n] +=
                        area * (speed(0) * [q.k, q.omega][n] + back * [BACK.k, BACK.omega][n]);
                    output[n] += area * speed(NX).max(0.) * field[cell(NX - 1, j, z)];
                }
            }
        }
        assert!(reversed > 0.);
        let r = f.advance(DT, TOL, || false).unwrap().turbulence;
        let after = means(&f);
        for (n, b) in [r.k, r.omega].into_iter().enumerate() {
            near(b.before, before[n]);
            near(b.after, after[n]);
            near(b.inflow, DT * input[n] / volume);
            near(b.outflow, DT * output[n] / volume);
            let net = b.production - b.destruction
                + b.cross_diffusion
                + b.wall
                + DT * (input[n] - output[n]) / volume;
            near(after[n], before[n] + net);
            assert!(b.defect <= 1e-13 * b.before);
        }
        assert_eq!(f.allocated_bytes(), bytes);
    }
}

#[test]
fn cancelled_and_rejected_trials_can_be_replayed_exactly() {
    let mut trial = step(LIMIT);
    let mut control = step(LIMIT);
    for f in [&mut trial, &mut control] {
        f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
        for _ in 0..2 {
            f.advance(DT, TOL, || false).unwrap();
        }
    }
    assert!(matches!(
        trial.advance(1., TOL, || false),
        Err(Error::Courant { .. })
    ));
    assert!(matches!(
        trial.advance(DT, 0., || false),
        Err(Error::Divergence { .. })
    ));
    same_state(&trial, &control);
    let last = trial.report();
    let old = trial.turbulence().map(<[f64]>::to_vec);
    let mut polls = 0;
    control
        .advance(DT, TOL, || {
            polls += 1;
            false
        })
        .unwrap();
    assert_eq!(
        trial.advance(DT, TOL, || {
            polls -= 1;
            polls == 0
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(trial.report(), last);
    assert_eq!(trial.turbulence(), old.each_ref().map(Vec::as_slice));
    assert_eq!(trial.scalar_transport(), ScalarTransport::LimitedX);
    trial.advance(DT, TOL, || false).unwrap();
    same_state(&trial, &control);
}
