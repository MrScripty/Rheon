//! Independent integration checks for physical rather than logical volumes.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Profile},
    },
};
const Y: [f64; 7] = [0., 0.003, 0.017, 0.079, 0.12, 0.18, 0.2];
const RHO: f64 = 1.75;
const NU: f64 = 0.001;
const NX: usize = 7;
const NY: usize = 6;
const NZ: usize = 5;
const DX: f64 = 0.12;
const DZ: f64 = 0.05;
const BACK: SstInflow = SstInflow { k: 0., omega: 23. };

fn duct(developed: bool, free_lid: bool) -> Duct<'static> {
    Duct {
        nx: NX,
        nz: NZ,
        dx: DX,
        dz: DZ,
        y: &Y,
        fluid: MaterialProperties::new(RHO, RHO * NU).unwrap(),
        backflow: BACK,
        developed,
        free_lid,
    }
}

fn mixed(developed: bool, free_lid: bool, limit: usize) -> Result<Flow, Error> {
    let u: Vec<_> = (0..NY * NZ)
        .map(|a| 0.36 + 0.09 * (a as f64).cos())
        .collect();
    let scalars: Vec<_> = u
        .iter()
        .map(|&x| SstInflow {
            k: 0.2 * x * x,
            omega: 10. + x,
        })
        .collect();
    let v: Vec<_> = (0..(NY + 1) * NZ)
        .map(|a| {
            if a % (NY + 1) == 0 || a % (NY + 1) == NY {
                0.
            } else {
                (a as f64).cos() * 0.04
            }
        })
        .collect();
    let w: Vec<_> = u.iter().map(|&x| 0.5 - x).collect();
    Flow::new(
        duct(developed, free_lid),
        Profile {
            u: &u,
            v: &v,
            w: &w,
            scalars: &scalars,
            pressure_drop_per_m: 0.23,
        },
        limit,
    )
}

fn near(x: f64, y: f64, tol: f64) {
    assert!((x - y).abs() <= tol, "{x} versus {y}, tolerance {tol}");
}

fn span_profile(speeds: [f64; NZ]) -> Flow {
    let u: [_; NY * NZ] = std::array::from_fn(|a| speeds[a / NY]);
    Flow::new(
        duct(false, false),
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.17; NY * NZ],
            scalars: &[BACK; NY * NZ],
            pressure_drop_per_m: 0.,
        },
        1 << 20,
    )
    .unwrap()
}

#[test]
fn inlet_flux_keeps_signed_thickness_from_fast_and_stationary_panels() {
    // These equal-width strips have mean U = 0.8 and mean U² = 1.125.
    // At Uref = 1 the two thicknesses have opposite signs.
    let f = span_profile([0., 0.25, 0.75, 1., 2.]);
    let area = Y[NY] * DZ * NZ as f64;
    for reference in [0.5, 1., 2.] {
        let b = f.inlet_flux(reference).unwrap();
        near(b.area_m2, area, 1e-16);
        near(b.volume_m3_s, 0.8 * area, 1e-16);
        near(b.mass_kg_s, RHO * 0.8 * area, 1e-16);
        near(b.momentum_x_n, RHO * 1.125 * area, 1e-16);
        near(b.displacement_m, Y[NY] * (1. - 0.8 / reference), 2e-16);
        near(
            b.momentum_thickness_m,
            Y[NY] * (0.8 - 1.125 / reference) / reference,
            3e-16,
        );
    }
    let still = span_profile([0.; NZ]).inlet_flux(1.).unwrap();
    near(still.area_m2, area, 1e-16);
    near(still.displacement_m, Y[NY], 1e-16);
    assert_eq!(still.momentum_thickness_m, 0.);
    assert_eq!(still.volume_m3_s, 0.);
    assert_eq!(still.omega_m3_s2, 0.);
}

#[test]
fn inlet_flux_resolves_a_small_momentum_deficit_at_unit_mean_speed() {
    // The signed displacement cancels. Only the negative variance term
    // survives in the momentum thickness, below one ulp of the depth.
    let d = 2_f64.powi(-27);
    let f = span_profile([1. - d, 1. + d, 1. - d, 1. + d, 1.]);
    let b = f.inlet_flux(1.).unwrap();
    near(b.displacement_m, 0., 2e-24);
    near(b.momentum_thickness_m, -0.8 * Y[NY] * d * d, 2e-24);
}

#[test]
fn inlet_flux_distinguishes_invalid_reference_from_overflow() {
    let f = mixed(false, false, 1 << 20).unwrap();
    for speed in [0., -1., f64::from_bits(1), f64::NAN, f64::INFINITY] {
        assert_eq!(f.inlet_flux(speed).err(), Some(Error::InvalidSettings));
    }
    // A normal but tiny reference overflows the dimensionless second
    // moment. A large uniform speed overflows the dimensional momentum.
    assert_eq!(
        f.inlet_flux(f64::MIN_POSITIVE).err(),
        Some(Error::ArithmeticFailure)
    );
    let fast = span_profile([1e200; NZ]);
    assert_eq!(fast.inlet_flux(1e200).err(), Some(Error::ArithmeticFailure));
}

#[test]
fn one_wall_channel_balances_every_shear_link_and_wall_power() {
    // In the solution of the discrete momentum equation, the shear
    // per unit density at any Y face equals a (height - face position).
    let a = 0.04;
    let height = Y[NY];
    let mut u = [0.; NY * NZ];
    for row in u.chunks_mut(NY) {
        let mut previous = 0.;
        let mut speed = 0.;
        for j in 0..NY {
            let center = 0.5 * (Y[j] + Y[j + 1]);
            speed += a * (height - Y[j]) * (center - previous) / NU;
            row[j] = speed;
            previous = center;
        }
    }
    let mut flow = Flow::new(
        duct(true, true),
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[BACK; NY * NZ],
            pressure_drop_per_m: RHO * a,
        },
        1 << 20,
    )
    .unwrap();
    let dt = 0.02;
    let area = DX * DZ * (NX * NZ) as f64;
    let power = RHO * a * area * (0..NY).map(|j| (Y[j + 1] - Y[j]) * u[j]).sum::<f64>();
    for _ in 0..8 {
        let r = flow.advance(dt, 1e-10, || false).unwrap();
        near(r.stress.wall_force_n[0][0], a * height * RHO * area, 1e-15);
        assert_eq!(r.stress.wall_force_n[1], [0.; 3]);
        near(
            r.stress.bulk_loss_j + r.stress.wall_loss_j,
            dt * power,
            1e-16,
        );
        assert_eq!(r.turbulence.k.after, 0.);
        for (row, &target) in flow.velocity(Axis::X).chunks(NX + 1).zip(&u) {
            for &speed in row {
                near(speed, target, 2e-13);
            }
        }
    }
}

fn momentum(flow: &Flow) -> [f64; 3] {
    let mut sum = [0.; 3];
    for k in 0..NZ {
        for j in 0..NY {
            let h = Y[j + 1] - Y[j];
            for i in 0..NX {
                let u = flow.velocity(Axis::X)[(NX + 1) * (j + NY * k) + i + 1];
                let v = flow.velocity(Axis::Y)[NX * (j + (NY + 1) * k) + i];
                let w = flow.velocity(Axis::Z)[NX * (j + NY * k) + i];
                sum[0] += u * h * if i + 1 == NX { 0.5 } else { 1. };
                if j > 0 {
                    sum[1] += v * (Y[j + 1] - Y[j - 1]) * 0.5;
                }
                sum[2] += w * h;
            }
        }
    }
    sum.map(|x| x * RHO * DX * DZ)
}

#[test]
fn total_force_includes_pressure_at_both_walls_and_the_openings() {
    for developed in [false, true] {
        for free in [false, true] {
            let mut flow = mixed(developed, free, 1 << 20).unwrap();
            let dt = 0.001;
            for _ in 0..16 {
                let before = momentum(&flow);
                let r = flow.advance(dt, 1e-9, || false).unwrap();
                let after = momentum(&flow);
                let p = flow.pressure();
                let mut pressure = [0.; 3];
                for k in 0..NZ {
                    let base = k * NX * NY;
                    for j in 0..NY {
                        pressure[0] += p[base + j * NX] * (Y[j + 1] - Y[j]) * DZ;
                    }
                    for i in 0..NX {
                        pressure[1] += (p[base + i] - p[base + i + NX * (NY - 1)]) * DX * DZ;
                    }
                }
                for d in 0..3 {
                    let target =
                        r.advection.impulse[d] + r.stress.free_impulse_ns[d] + dt * pressure[d];
                    near(after[d] - before[d], target, 3e-16);
                }
                let t = r.turbulence;
                near(
                    t.bulk_work - t.molecular_bulk_work,
                    t.strain_production,
                    t.bulk_work * 2e-13,
                );
                assert!(t.strain_production > 0.);
                assert!(t.k.defect < 1e-15 && t.omega.defect < 1e-10);
            }
            for axis in [Axis::Y, Axis::Z] {
                assert!(flow.velocity(axis).iter().any(|v| v.abs() > 1e-6));
            }
            let w = flow.velocity(Axis::Z);
            assert_eq!(&w[0..NX * NY], &w[NX * NY * NZ..]);
        }
    }
}

fn same(a: &Flow, b: &Flow) {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
    assert_eq!(a.turbulence(), b.turbulence());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.report(), b.report());
}

#[test]
fn failure_at_final_poll_or_divergence_check_does_not_publish() {
    let mut control = mixed(true, false, 1 << 20).unwrap();
    let bytes = control.allocated_bytes();
    assert!(
        matches!(mixed(true,false,bytes-1),Err(Error::BufferLimit{required,..}) if required==bytes)
    );
    let mut flow = mixed(true, false, bytes).unwrap();
    for run in [&mut flow, &mut control] {
        run.advance(0.001, 1e-10, || false).unwrap();
    }
    assert!(matches!(
        flow.advance(1., 1e-10, || false),
        Err(Error::Courant { .. })
    ));
    assert!(matches!(
        flow.advance(0.001, 0., || false),
        Err(Error::Divergence { .. })
    ));
    same(&flow, &control);
    let mut polls = 0;
    control
        .advance(0.001, 1e-10, || {
            polls += 1;
            false
        })
        .unwrap();
    let mut reference = mixed(true, false, bytes).unwrap();
    reference.advance(0.001, 1e-10, || false).unwrap();
    assert_eq!(
        flow.advance(0.001, 1e-10, || {
            polls -= 1;
            polls == 0
        }),
        Err(Error::Cancelled)
    );
    same(&flow, &reference);
    flow.advance(0.001, 1e-10, || false).unwrap();
    same(&flow, &control);
}

#[test]
fn rejects_inverted_layers_and_invalid_opening_traces() {
    let mut duct = duct(false, false);
    let mut profile = Profile {
        u: &[1.; NY * NZ],
        v: &[0.; (NY + 1) * NZ],
        w: &[0.; NY * NZ],
        scalars: &[BACK; NY * NZ],
        pressure_drop_per_m: 0.,
    };
    duct.y = &[0., 0.1, 0.098, 0.12, 0.14, 0.16, 0.2];
    assert!(matches!(
        Flow::new(duct, profile, 1 << 20),
        Err(Error::InvalidSettings)
    ));
    duct.y = &Y;
    profile = Profile {
        u: &[1.; NY * NZ],
        v: &[0.1; (NY + 1) * NZ],
        w: &[0.; NY * NZ],
        scalars: &[BACK; NY * NZ],
        pressure_drop_per_m: 0.,
    };
    assert!(matches!(
        Flow::new(duct, profile, 1 << 20),
        Err(Error::InvalidSettings)
    ));
}

#[test]
fn combined_explicit_momentum_bound_rejects_individually_safe_terms() {
    // U = 0.4 gives a maximum donor weight 0.8 on the half outlet cell.
    // The horizontal stress bound adds 0.32. Both pass separately.
    let mut case = duct(true, false);
    case.dx = 1.;
    case.dz = 1.;
    case.fluid = MaterialProperties::new(1., 0.04).unwrap();
    let mut flow = Flow::new(
        case,
        Profile {
            u: &[0.4; NY * NZ],
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[BACK; NY * NZ],
            pressure_drop_per_m: 0.,
        },
        1 << 20,
    )
    .unwrap();
    let Err(Error::Courant { actual, limit }) = flow.advance(1., 1e-10, || false) else {
        panic!("combined explicit margin should reject this step")
    };
    near(actual, 1.12, 1e-14);
    assert_eq!(limit, 1.);
    assert_eq!(flow.report(), None);
    flow.advance(0.5, 1e-10, || false).unwrap();
}

#[test]
fn open_top_requires_valid_reservoir_and_compatible_wall_settings() {
    use rheon::voxel_material::layered::TopOpening;
    let make = |case, top| {
        Flow::new_with_pressure_top(
            case,
            Profile {
                u: &[0.4; NY * NZ],
                v: &[0.; (NY + 1) * NZ],
                w: &[0.; NY * NZ],
                scalars: &[BACK; NY * NZ],
                pressure_drop_per_m: 0.,
            },
            top,
            1 << 20,
        )
    };
    let case = duct(false, true);
    let top = TopOpening {
        backflow: BACK,
        tangential: None,
    };
    let bad = TopOpening {
        tangential: Some([f64::NAN, 1.]),
        ..top
    };
    let zero = TopOpening {
        backflow: SstInflow { k: 0., omega: 0. },
        ..top
    };
    for (d, r) in [
        (duct(true, true), top),
        (duct(false, false), top),
        (case, bad),
        (case, zero),
    ] {
        assert!(matches!(make(d, r), Err(Error::InvalidSettings)));
    }
    assert_eq!(make(case, top).unwrap().report(), None);
}

#[test]
fn three_dimensional_seed_checks_each_constraint_before_publication() {
    let mut flow = mixed(false, true, 1 << 20).unwrap();
    let initial = mixed(false, true, 1 << 20).unwrap();
    let sample = |a, p: [usize; 3]| {
        let [i, j, k] = p;
        match a {
            Axis::X => initial.velocity(a)[(NX + 1) * (j + NY * k) + i],
            Axis::Y => 0.,
            Axis::Z => 0.02 * (j + 1) as f64,
        }
    };
    for (axis, bad) in [
        (Axis::X, [0, NY - 1, NZ - 1]),
        (Axis::Y, [0, 0, 0]),
        (Axis::Y, [0, NY, 0]),
        (Axis::Z, [NX - 1, NY - 1, NZ]),
    ] {
        assert_eq!(
            flow.initialize_velocity(1e-7, |a, p| if axis == a && p == bad {
                0.8
            } else {
                sample(a, p)
            }),
            Err(Error::InvalidSettings)
        );
        same(&flow, &initial);
    }
    assert!(matches!(
        flow.initialize_velocity(1e-10, |a, p| if a == Axis::X && p[0] == NX {
            0.8
        } else {
            sample(a, p)
        }),
        Err(Error::Divergence { .. })
    ));
    assert!(
        flow.initialize_velocity(1e-10, |_, _| f64::INFINITY)
            .is_err()
    );
    assert!(flow.initialize_velocity(f64::NAN, sample).is_err());
    same(&flow, &initial);
    assert_eq!(flow.initialize_velocity(0., sample), Ok(0.));
    assert_ne!(flow.velocity(Axis::Z), initial.velocity(Axis::Z));
    let mut control = mixed(false, true, 1 << 20).unwrap();
    control.initialize_velocity(0., sample).unwrap();
    for run in [&mut flow, &mut control] {
        run.advance(0.001, 1e-10, || false).unwrap();
    }
    assert_eq!(
        flow.initialize_velocity(1e-8, sample),
        Err(Error::InvalidSettings)
    );
    same(&flow, &control);
}
