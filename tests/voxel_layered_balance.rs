//! Integrate X momentum over primal cells using only public velocity and pressure.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile, XBalance, XRegion},
    },
};

const NX: usize = 18;
const NY: usize = 10;
const NZ: usize = 5;
const DX: f64 = 0.16;
const DZ: f64 = 0.11;
const Y: [f64; NY + 1] = [0., 0.08, 0.13, 0.19, 0.24, 0.39, 0.52, 0.61, 0.81, 0.96, 1.];
const RHO: f64 = 1.625;
const NU: f64 = 0.007;
const DT: f64 = 0.004;
const TOL: f64 = 1e-9;
const LIMIT: usize = 4 << 20;
const FULL: XRegion = XRegion {
    start: 4,
    end: 14,
    top: 5,
};

fn duct() -> Duct<'static> {
    Duct {
        nx: NX,
        nz: NZ,
        dx: DX,
        dz: DZ,
        y: &Y,
        fluid: MaterialProperties::new(RHO, NU * RHO).unwrap(),
        free_lid: false,
        developed: false,
        backflow: SstInflow { k: 0., omega: 256. },
    }
}

fn center(j: usize) -> f64 {
    (Y[j] + Y[j + 1]) / 2.
}

fn h(j: usize) -> f64 {
    Y[j + 1] - Y[j]
}

#[track_caller]
fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-14 * (1. + expected.abs()),
        "{actual:e} vs {expected:e}"
    );
}

const SLOPE: f64 = 0.72;
fn ramp(y: f64) -> f64 {
    0.23 + SLOPE * y
}

fn moving(eddy: f64) -> Flow {
    let inlet = std::array::from_fn::<_, { NY * NZ }, _>(|a| ramp(center(a % NY)));
    let mut q = duct().backflow;
    // Even at the walls, 0.31 omega exceeds the initial strain rate.
    // The first step thus uses nu_t = k / omega everywhere.
    q.k = eddy * q.omega;
    let mut f = Flow::new(
        duct(),
        Profile {
            u: &inlet,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[q; NY * NZ],
            pressure_drop_per_m: 0.17,
        },
        LIMIT,
    )
    .unwrap();
    // A streamfunction constant across interior Y faces changes only the
    // outer U rows. Both signs of V occur. The X profiles near the ends
    // of FULL are locally developed, with different flow below the cut.
    f.initialize_velocity(TOL, |axis, [i, j, k]| {
        let psi = |x: usize, y: usize| {
            if y == 0 || y == NY {
                return 0.;
            }
            let shape = match x {
                0..=6 => 0.,
                7 => 0.02,
                8 => -0.026,
                9 => -0.012,
                _ => 0.014,
            };
            shape * (1. + 0.06 * k as f64)
        };
        match axis {
            Axis::X => ramp(center(j)) + (psi(i, j + 1) - psi(i, j)) / h(j),
            Axis::Y => (psi(i, j) - psi(i + 1, j)) / DX,
            Axis::Z => 0.,
        }
    })
    .unwrap();
    f
}

fn u(f: &Flow, i: usize, j: usize, k: usize) -> f64 {
    f.velocity(Axis::X)[i + (NX + 1) * (j + NY * k)]
}

fn v(f: &Flow, i: usize, j: usize, k: usize) -> f64 {
    f.velocity(Axis::Y)[i + NX * (j + (NY + 1) * k)]
}

fn momentum(f: &Flow, r: XRegion) -> f64 {
    let mut sum = 0.;
    for k in 0..NZ {
        for j in 0..r.top {
            for i in r.start..r.end {
                sum += h(j) * (u(f, i, j, k) + u(f, i + 1, j, k)) / 2.;
            }
        }
    }
    RHO * DX * DZ * sum
}

fn check_storage(b: XBalance) {
    let axial = b
        .advective_ns
        .iter()
        .chain(&b.normal_ns)
        .chain(&b.pressure_ns)
        .sum::<f64>();
    let vertical = b.top_advection_ns + b.top_molecular_ns + b.top_modeled_ns + b.wall_ns;
    near(b.after_ns - b.before_ns, axial + vertical);
    near(b.residual_ns(), 0.);
    let mut perturbed = b;
    perturbed.wall_ns += 0.125;
    near(perturbed.residual_ns(), -0.125);
}

fn check_donor(old: &Flow, next: &Flow, r: XRegion, eddy: f64) {
    let b = next.x_balance(r).unwrap();
    check_storage(b);
    near(b.before_ns, momentum(old, r));
    near(b.after_ns, momentum(next, r));
    let mut advective = [0.; 2];
    let mut pressure = [0.; 2];
    let mut normal = [0.; 2];
    let (mut volume, mut transport, mut centered, mut strain, mut wall) = (0., 0., 0., 0., 0.);
    let j = r.top;
    for k in 0..NZ {
        let p = |f: &Flow, i, y| f.pressure()[i + NX * (y + NY * k)];
        // Undo only the pressure correction. The previous pressure
        // gradient entered before the implicit vertical stress solve.
        let implicit = |i: usize, y: usize| {
            let correction = |x| p(next, x, y) - p(old, x, y);
            u(next, i, y, k) + DT * (correction(i) - correction(i - 1)) / (RHO * DX)
        };
        for (side, i) in [r.start, r.end].into_iter().enumerate() {
            for y in 0..j {
                let area = [1., -1.][side] * h(y) * DZ;
                for c in [i - 1, i] {
                    let left = u(old, c, y, k);
                    let right = u(old, c + 1, y, k);
                    let speed = (left + right) / 2.;
                    let donor = if speed < 0. { right } else { left };
                    advective[side] += area * RHO * speed * donor / 2.;
                    pressure[side] += area * p(next, c, y) / 2.;
                    normal[side] -= area * RHO * (NU + eddy) * (right - left) / DX;
                }
            }
        }
        for cell in r.start..r.end {
            // Two half areas per primal cell transport X momentum.
            for i in [cell, cell + 1] {
                let left = v(old, i - 1, j, k);
                let right = v(old, i, j, k);
                let cross = (left + right) / 2.;
                let low = u(old, i, j - 1, k);
                let high = u(old, i, j, k);
                let spacing = center(j) - center(j - 1);
                volume += cross;
                transport -= cross * if cross < 0. { high } else { low };
                centered -= cross * (low + (high - low) * (Y[j] - center(j - 1)) / spacing);
                strain += (implicit(i, j) - implicit(i, j - 1)) / spacing + (right - left) / DX;
                wall -= implicit(i, 0) / center(0);
            }
        }
    }
    for side in 0..2 {
        near(b.advective_ns[side], DT * advective[side]);
        near(b.pressure_ns[side], DT * pressure[side]);
        near(b.normal_ns[side], DT * normal[side]);
    }
    let area_time = DX * DZ * DT / 2.;
    near(b.top_volume_m3, area_time * volume);
    near(b.top_advection_ns, RHO * area_time * transport);
    near(b.top_centered_ns, RHO * area_time * centered);
    near(b.top_molecular_ns, RHO * NU * area_time * strain);
    near(b.top_modeled_ns, RHO * eddy * area_time * strain);
    near(b.wall_ns, RHO * NU * area_time * wall);
}

#[test]
fn unsteady_donor_impulses_match_primal_cell_integrals_and_applied_stresses() {
    let regions = [
        FULL,
        XRegion {
            start: 6,
            end: 9,
            top: 3,
        },
        XRegion {
            start: 7,
            end: 8,
            top: 1,
        },
        XRegion {
            start: 1,
            end: NX - 1,
            top: NY - 1,
        },
    ];
    for (eddy, steps) in [(0., 3), (0.003, 1)] {
        let mut old = moving(eddy);
        let mut trial = moving(eddy);
        trial.enable_x_balance(&regions).unwrap();
        for _ in 0..steps {
            let report = trial.advance(DT, TOL, || false).unwrap();
            for region in regions {
                check_donor(&old, &trial, region, eddy);
            }
            assert_eq!(report, old.advance(DT, TOL, || false).unwrap());
            for a in [Axis::X, Axis::Y, Axis::Z] {
                assert_eq!(old.velocity(a), trial.velocity(a));
            }
        }
    }
}

#[test]
fn channel_pressure_drop_balances_wall_and_signed_top_shear_at_both_depths() {
    let dy = 0.125;
    let y = std::array::from_fn::<_, { NY + 1 }, _>(|j| j as f64 * dy);
    let height = y[NY];
    let gradient = 0.021;
    let u = std::array::from_fn::<_, { NY * NZ }, _>(|a| {
        let center = dy * ((a % NY) as f64 + 0.5);
        // The offset corrects the half-cell no-slip stencil. Every
        // face then has the exact Poiseuille shear G (H/2 - y).
        gradient * (center * (height - center) + dy * dy / 4.) / (2. * RHO * NU)
    });
    let regions = [2, NY - 2].map(|top| XRegion { top, ..FULL });
    let span = NZ as f64 * DZ;
    for limited in [false, true] {
        let mut flow = Flow::new(
            Duct {
                y: &y,
                developed: true,
                ..duct()
            },
            Profile {
                u: &u,
                v: &[0.; (NY + 1) * NZ],
                w: &[0.; NY * NZ],
                scalars: &[duct().backflow; NY * NZ],
                pressure_drop_per_m: gradient,
            },
            LIMIT,
        )
        .unwrap();
        flow.enable_x_balance(&regions).unwrap();
        if limited {
            flow.enable_limited_momentum().unwrap();
        }
        flow.advance(DT, TOL, || false).unwrap();
        for r in regions {
            let b = flow.x_balance(r).unwrap();
            let area = (r.end - r.start) as f64 * DX * span;
            let p = |i: usize| gradient * (NX - i) as f64 * DX;
            near(b.pressure_ns[0], p(r.start) * y[r.top] * span * DT);
            near(b.pressure_ns[1], -p(r.end) * y[r.top] * span * DT);
            near(b.wall_ns, -gradient * height / 2. * area * DT);
            near(
                b.top_molecular_ns,
                gradient * (height / 2. - y[r.top]) * area * DT,
            );
            near(b.after_ns, b.before_ns);
            check_storage(b);
        }
    }
}

#[test]
fn limited_top_transport_integrates_both_stages_of_a_translated_linear_profile() {
    let r = FULL;
    let mut f = moving(0.);
    f.enable_limited_momentum().unwrap();
    f.enable_x_balance(&[r]).unwrap();
    let mut first = 0.;
    let mut correction = 0.;
    let mut end_flux = [0.; 2];
    for k in 0..NZ {
        for (side, i) in [r.start, r.end].into_iter().enumerate() {
            // Both Euler stages retain the undisturbed end profiles.
            for j in 0..r.top {
                end_flux[side] += RHO * u(&f, i, j, k).powi(2) * h(j) * DZ * DT;
            }
        }
        for i in r.start..=r.end {
            let cross = (v(&f, i - 1, r.top, k) + v(&f, i, r.top, k)) / 2.;
            // Endpoints have zero V. The interior ramp translates by
            // V dt before the second stage, with the same slope.
            first -= RHO * DX * DZ * DT * cross * ramp(Y[r.top]);
            correction += RHO * DX * DZ * DT * DT * cross * cross * SLOPE / 2.;
        }
    }
    assert!(first > 0. && correction > 1e-9);
    f.advance(DT, TOL, || false).unwrap();
    let b = f.x_balance(r).unwrap();
    near(b.top_advection_ns, first + correction);
    near(b.top_centered_ns, first + correction);
    near(b.advective_ns[0], end_flux[0]);
    near(b.advective_ns[1], -end_flux[1]);
    check_storage(b);
}

const STEP: Ledge = Ledge { lip: 3, height: 4 };
const WAKE: [XRegion; 3] = [
    XRegion { end: 8, ..FULL },
    XRegion { start: 8, ..FULL },
    FULL,
];

fn step(limit: usize) -> Flow {
    let inlet = std::array::from_fn::<_, { NY * NZ }, _>(|a| {
        if a % NY < STEP.height {
            0.
        } else {
            ramp(center(a % NY))
        }
    });
    let mut f = Flow::new_with_backward_step(
        duct(),
        Profile {
            u: &inlet,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[SstInflow {
                k: 0.01,
                omega: 23.,
            }; NY * NZ],
            pressure_drop_per_m: 0.,
        },
        STEP,
        limit,
    )
    .unwrap();
    f.enable_limited_momentum().unwrap();
    f
}

#[test]
fn step_regions_require_a_wet_floor_and_both_buffers_to_fit() {
    let mut f = step(LIMIT);
    let base = f.allocated_bytes();
    for invalid in [
        XRegion { start: 0, ..FULL },
        XRegion {
            start: STEP.lip,
            ..FULL
        },
        XRegion {
            start: FULL.end,
            ..FULL
        },
        XRegion {
            end: FULL.start - 1,
            ..FULL
        },
        XRegion { end: NX, ..FULL },
        XRegion {
            end: usize::MAX,
            ..FULL
        },
        XRegion { top: 0, ..FULL },
        XRegion { top: NY, ..FULL },
        FULL,
    ] {
        assert_eq!(
            f.enable_x_balance(&[FULL, invalid]),
            Err(Error::InvalidSettings)
        );
    }
    assert_eq!(f.enable_x_balance(&[]), Err(Error::InvalidSettings));
    assert_eq!(f.allocated_bytes(), base);
    f.enable_x_balance(&WAKE).unwrap();
    let total = f.allocated_bytes();
    assert!(total >= base + 2 * WAKE.len() * size_of::<XBalance>());
    f.enable_x_balance(&WAKE).unwrap();
    assert_eq!(f.enable_x_balance(&[FULL]), Err(Error::InvalidSettings));
    assert_eq!(f.allocated_bytes(), total);
    let mut plain = step(total - 1);
    assert!(matches!(
        plain.enable_x_balance(&WAKE),
        Err(Error::BufferLimit { required, limit }) if required == total && limit == total - 1
    ));
    assert_eq!(plain.allocated_bytes(), base);
    assert_eq!(f.x_balance(FULL), None);
    let report = f.advance(DT, TOL, || false).unwrap();
    assert_eq!(report, plain.advance(DT, TOL, || false).unwrap());
    assert_eq!(plain.x_balance(FULL), None);
    assert_eq!(f.enable_x_balance(&WAKE), Err(Error::InvalidSettings));
    assert_eq!(plain.enable_x_balance(&WAKE), Err(Error::InvalidSettings));
    assert_eq!(f.x_balance(XRegion { top: 1, ..FULL }), None);
    assert_eq!(
        f.x_balance(XRegion {
            start: usize::MAX,
            ..FULL
        }),
        None
    );
    for r in WAKE {
        check_storage(f.x_balance(r).unwrap());
    }
}

#[test]
fn rejected_steps_and_last_poll_cancellation_preserve_every_wake_region() {
    let monitored = || {
        let mut f = step(LIMIT);
        f.enable_x_balance(&WAKE).unwrap();
        f.enable_xy_shear(&[8]).unwrap();
        f
    };
    let mut trial = monitored();
    let mut reference = monitored();
    let sample = |f: &Flow| WAKE.map(|r| f.x_balance(r).unwrap());
    let bytes = trial.allocated_bytes();
    assert!(matches!(
        trial.advance(DT, 0., || false),
        Err(Error::Divergence { .. })
    ));
    assert_eq!(trial.x_balance(FULL), None);
    trial.advance(DT, TOL, || false).unwrap();
    reference.advance(DT, TOL, || false).unwrap();
    let previous = sample(&trial);
    assert_eq!(previous, sample(&reference));
    let mut polls = 0;
    reference
        .advance(DT, TOL, || {
            polls += 1;
            false
        })
        .unwrap();
    assert_ne!(sample(&reference), previous);
    assert!(matches!(
        trial.advance(1., TOL, || false),
        Err(Error::Courant { .. })
    ));
    assert_eq!(sample(&trial), previous);
    assert!(matches!(
        trial.advance(DT, 0., || false),
        Err(Error::Divergence { .. })
    ));
    assert_eq!(sample(&trial), previous);
    assert_eq!(
        trial.advance(DT, TOL, || {
            polls -= 1;
            polls == 0
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(sample(&trial), previous);
    trial.advance(DT, TOL, || false).unwrap();
    assert_eq!(sample(&trial), sample(&reference));
    assert_eq!(trial.allocated_bytes(), bytes);
    let [left, right, whole] = sample(&trial);
    for b in [left, right, whole] {
        check_storage(b);
    }
    near(left.normal_ns[1], -right.normal_ns[0]);
    near(left.advective_ns[1], -right.advective_ns[0]);
    near(left.pressure_ns[1], -right.pressure_ns[0]);
    near(
        left.top_modeled_ns + right.top_modeled_ns,
        whole.top_modeled_ns,
    );
    near(left.wall_ns + right.wall_ns, whole.wall_ns);
}
