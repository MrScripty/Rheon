//! Independent edge stresses and momentum fluxes from public MAC fields.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile, XyShear},
    },
};

const NX: usize = 6;
const NY: usize = 12;
const NZ: usize = 4;
const DX: f64 = 0.25;
const DZ: f64 = 0.125;
const Y: [f64; NY + 1] = [
    0., 0.03125, 0.0625, 0.109375, 0.1875, 0.3125, 0.5, 0.6875, 0.8125, 0.890625, 0.9375, 0.96875,
    1.,
];
const RHO: f64 = 1.625;
const NU: f64 = 0.002;
const DT: f64 = 0.003;
const TOL: f64 = 1e-9;
const LIMIT: usize = 4 << 20;
const BACK: SstInflow = SstInflow { k: 0., omega: 20. };
const SELECTED: [usize; 3] = [4, 1, 3];

fn duct(developed: bool) -> Duct<'static> {
    Duct {
        nx: NX,
        nz: NZ,
        dx: DX,
        dz: DZ,
        y: &Y,
        fluid: MaterialProperties::new(RHO, RHO * NU).unwrap(),
        free_lid: false,
        developed,
        backflow: BACK,
    }
}

fn h(j: usize) -> f64 {
    Y[j + 1] - Y[j]
}
fn center(j: usize) -> f64 {
    0.5 * (Y[j] + Y[j + 1])
}

#[track_caller]
fn near(actual: f64, expected: f64) {
    let tolerance = 2e-13 * (1. + expected.abs());
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual:e} versus {expected:e}"
    );
}

#[test]
fn developed_channel_shear_matches_drive_wall_reactions_and_strain_work() {
    // At this small drive, even the molecular wall slope is well below
    // 0.31 omega. The SST viscosity limiter cannot bind. Thus nu_t=k/omega
    // exactly for this first interval, varying symmetrically about the center.
    let drive = 0.001;
    let stress = |y: f64| RHO * drive * (0.5 - y);
    let eddy = |j: usize| 0.003 * (1. + j.min(NY - 1 - j).pow(2) as f64);
    let mut u = [0.; NY];
    u[0] = stress(0.) * center(0) / (RHO * NU);
    for j in 1..NY {
        // Two half-layer resistances in series for the target shear.
        let resistance = 0.5 * (h(j - 1) / (NU + eddy(j - 1)) + h(j) / (NU + eddy(j)));
        u[j] = u[j - 1] + stress(Y[j]) * resistance / RHO;
    }
    let scalars: Vec<_> = (0..NY)
        .map(|j| SstInflow {
            k: eddy(j) * BACK.omega,
            ..BACK
        })
        .collect();
    let mut f = Flow::new(
        duct(true),
        Profile {
            u: &u.repeat(NZ),
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &scalars.repeat(NZ),
            pressure_drop_per_m: RHO * drive,
        },
        LIMIT,
    )
    .unwrap();
    f.enable_xy_shear(&SELECTED).unwrap();
    let r = f.advance(DT, TOL, || false).unwrap();
    let area = DX * DZ * (NX * NZ) as f64;
    let mut bulk = 0.;
    let mut modeled = 0.;
    for j in 1..NY {
        let distance = center(j) - center(j - 1);
        let slope = (u[j] - u[j - 1]) / distance;
        let tau = stress(Y[j]);
        let viscosity =
            distance / (0.5 * h(j - 1) / (NU + eddy(j - 1)) + 0.5 * h(j) / (NU + eddy(j)));
        for i in SELECTED {
            for k in 0..NZ {
                let s = f.xy_shear([i, j, k]).unwrap();
                near(s.du_dy_s, slope);
                near(s.dv_dx_s, 0.);
                near(s.nu_t_m2_s, viscosity - NU);
                near(s.total_pa, tau);
                near(s.molecular_pa, RHO * NU * slope);
                near(s.modeled_pa, tau - RHO * NU * slope);
                near(s.advective_pa, 0.);
                near(s.centered_pa, 0.);
            }
        }
        // Every X section has the same stress, including the two end
        // half panels. Integrate one sampled plane over the full length.
        let s = f.xy_shear([1, j, 0]).unwrap();
        bulk += s.total_pa * s.du_dy_s * distance;
        modeled += s.modeled_pa * s.du_dy_s * distance;
    }
    for force in r.stress.wall_force_n {
        near(force[0], area * stress(0.));
    }
    near(r.stress.bulk_loss_j, bulk * area * DT);
    near(r.turbulence.strain_production, modeled * DT / RHO);
    let volume_flux_per_span = (0..NY).map(|j| h(j) * u[j]).sum::<f64>();
    near(
        r.stress.bulk_loss_j + r.stress.wall_loss_j,
        RHO * drive * volume_flux_per_span * area * DT,
    );
}

// An XY streamfunction constant over the interior Y faces. U is a
// prescribed ramp or jump there. V varies in X and Z, with both signs.
// Return flow in the outer layers closes the divergence exactly.
fn v(i: usize, k: usize) -> f64 {
    [1., 2., -1., -2., -1., 1.][i] * (1. + k as f64 / 8.) / 16.
}
const EDGE: usize = 5;
fn speed(j: usize, jump: bool) -> f64 {
    if jump {
        if j < EDGE { 0.25 } else { 0.75 }
    } else {
        0.25 + 0.5 * center(j)
    }
}

fn moving(jump: bool, limited: bool) -> Flow {
    let u = std::array::from_fn::<_, { NY * NZ }, _>(|i| speed(i % NY, jump));
    let mut f = Flow::new(
        duct(false),
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[BACK; NY * NZ],
            pressure_drop_per_m: 0.07,
        },
        LIMIT,
    )
    .unwrap();
    f.initialize_velocity(TOL, |a, [i, j, k]| match a {
        Axis::X => {
            let psi = -DX * (0..i).map(|x| v(x, k)).sum::<f64>();
            speed(j, jump)
                + if j == 0 {
                    psi / h(j)
                } else if j + 1 == NY {
                    -psi / h(j)
                } else {
                    0.
                }
        }
        Axis::Y if j > 0 && j < NY => v(i, k),
        _ => 0.,
    })
    .unwrap();
    f.enable_xy_shear(&[4, 1, 2]).unwrap();
    if limited {
        f.enable_limited_momentum().unwrap();
    }
    f
}

#[test]
fn measured_transport_resolves_flow_direction_physical_interpolation_and_both_stages() {
    for jump in [false, true] {
        for limited in [false, true] {
            let mut f = moving(jump, limited);
            f.advance(DT, TOL, || false).unwrap();
            for i in [1, 2, 4] {
                for k in 0..NZ {
                    let s = f.xy_shear([i, EDGE, k]).unwrap();
                    let cross = 0.5 * (v(i - 1, k) + v(i, k));
                    let low = speed(EDGE - 1, jump);
                    let high = speed(EDGE, jump);
                    let a = h(EDGE - 1) / (h(EDGE - 1) + h(EDGE));
                    let midpoint = low + a * (high - low);
                    let donor = if cross > 0. { low } else { high };
                    let (carried, centered) = if !limited {
                        (donor, midpoint)
                    } else if jump {
                        // Plateau on the donor side in both stages.
                        // Only the receiving sample changes after stage 1.
                        let (weight, width) = if cross > 0. {
                            (a, h(EDGE))
                        } else {
                            (1. - a, h(EDGE - 1))
                        };
                        (
                            donor,
                            midpoint - 0.5 * weight * DT * cross * (high - low) / width,
                        )
                    } else {
                        // The exact interior linear reconstruction shifts
                        // by -V dt dU/dy in the first Euler update.
                        let mean = 0.25 + 0.5 * Y[EDGE] - 0.5 * DT * cross * 0.5;
                        (mean, mean)
                    };
                    near(s.advective_pa, RHO * cross * carried);
                    near(s.centered_pa, RHO * cross * centered);
                }
            }
        }
    }
}

#[test]
fn pre_projection_shear_and_advective_flux_close_each_local_axial_impulse() {
    let mut f = moving(false, false);
    f.advance(DT, TOL, || false).unwrap();
    let mut correction_peak = 0_f64;
    for i in [1, 2, 4] {
        for k in 0..NZ {
            let u = |j: usize| f.velocity(Axis::X)[i + (NX + 1) * (j + NY * k)];
            let drive = |j: usize| {
                let c = i + NX * (j + NY * k);
                (f.pressure()[c - 1] - f.pressure()[c]) / DX
            };
            let implicit = |j| u(j) - DT * (drive(j) - 0.07) / RHO;
            for j in 2..NY - 2 {
                let low = f.xy_shear([i, j, k]).unwrap();
                let high = f.xy_shear([i, j + 1, k]).unwrap();
                let d = center(j) - center(j - 1);
                near(low.du_dy_s, (implicit(j) - implicit(j - 1)) / d);
                near(low.dv_dx_s, (v(i, k) - v(i - 1, k)) / DX);
                near(low.nu_t_m2_s, 0.);
                near(low.modeled_pa, 0.);
                near(low.total_pa, RHO * NU * (low.du_dy_s + low.dv_dx_s));
                correction_peak = correction_peak.max((low.du_dy_s - (u(j) - u(j - 1)) / d).abs());
                // Old U varies only in Y on these rows. Axial transport
                // cancels, and old normal and span stresses vanish.
                let change = RHO * h(j) * (u(j) - speed(j, false));
                let force = h(j) * drive(j) + high.total_pa - low.total_pa + low.advective_pa
                    - high.advective_pa;
                near(change, DT * force);
            }
        }
    }
    assert!(correction_peak > 1e-6);
}

fn stepped(limit: usize) -> Flow {
    let u = std::array::from_fn::<_, { NY * NZ }, _>(|i| {
        if i % NY < EDGE {
            0.
        } else {
            0.2 + 0.01 * i as f64
        }
    });
    let mut f = Flow::new_with_backward_step(
        duct(false),
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &[BACK; NY * NZ],
            pressure_drop_per_m: 0.,
        },
        Ledge {
            lip: 3,
            height: EDGE,
        },
        limit,
    )
    .unwrap();
    f.enable_limited_momentum().unwrap();
    f
}

fn same_fields(first: &Flow, second: &Flow) {
    for a in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(first.velocity(a), second.velocity(a));
    }
    assert_eq!(first.pressure(), second.pressure());
    assert_eq!(first.turbulence(), second.turbulence());
    assert_eq!(first.report(), second.report());
}

#[test]
fn storage_uses_the_original_limit_and_ignores_unavailable_edges() {
    let mut f = stepped(LIMIT);
    let base = f.allocated_bytes();
    for invalid in [&[][..], &[1, 1], &[0], &[NX], &[usize::MAX]] {
        assert_eq!(f.enable_xy_shear(invalid), Err(Error::InvalidSettings));
        assert_eq!(f.allocated_bytes(), base);
    }
    f.enable_xy_shear(&SELECTED).unwrap();
    let total = f.allocated_bytes();
    // Both accepted and trial records count towards the original cap.
    let wet_edges = (3 * (NY - 1) - 2 * EDGE) * NZ;
    assert!(total >= base + 2 * wet_edges * size_of::<XyShear>());
    assert!(f.xy_shear([1, EDGE + 1, 0]).is_none());
    f.enable_xy_shear(&SELECTED).unwrap();
    assert_eq!(f.allocated_bytes(), total);
    assert_eq!(f.enable_xy_shear(&[1, 3, 4]), Err(Error::InvalidSettings));
    let mut plain = stepped(total - 1);
    assert!(
        matches!(plain.enable_xy_shear(&SELECTED),Err(Error::BufferLimit{required,limit}) if required==total && limit==total-1)
    );
    assert_eq!(plain.allocated_bytes(), base);
    assert!(matches!(
        f.advance(DT, 0., || false),
        Err(Error::Divergence { .. })
    ));
    assert!(f.xy_shear([1, EDGE + 1, 0]).is_none());
    f.advance(DT, TOL, || false).unwrap();
    plain.advance(DT, TOL, || false).unwrap();
    same_fields(&f, &plain);
    assert!(plain.xy_shear([1, EDGE + 1, 0]).is_none());
    assert_eq!(f.enable_xy_shear(&SELECTED), Err(Error::InvalidSettings));
    assert_eq!(plain.enable_xy_shear(&[1]), Err(Error::InvalidSettings));
    for i in 0..=NX {
        for j in 0..=NY {
            for k in 0..=NZ {
                let valid =
                    SELECTED.contains(&i) && j > 0 && j < NY && k < NZ && (i > 3 || j > EDGE);
                assert_eq!(f.xy_shear([i, j, k]).is_some(), valid, "edge {i},{j},{k}");
            }
        }
    }
    for point in [
        [usize::MAX, 1, 0],
        [1, usize::MAX, 0],
        [1, EDGE + 1, usize::MAX],
    ] {
        assert!(f.xy_shear(point).is_none());
    }
}

#[test]
fn cancellation_and_failed_retries_retain_the_last_accepted_edge_values() {
    let mut trial = stepped(LIMIT);
    trial.enable_xy_shear(&SELECTED).unwrap();
    let bytes = trial.allocated_bytes();
    let mut control = stepped(bytes);
    control.enable_xy_shear(&SELECTED).unwrap();
    trial.advance(DT, TOL, || false).unwrap();
    control.advance(DT, TOL, || false).unwrap();
    let sample = |f: &Flow| SELECTED.map(|i| f.xy_shear([i, EDGE + 1, NZ - 1]).unwrap());
    let first = sample(&trial);
    let mut polls = 0;
    control
        .advance(DT, TOL, || {
            polls += 1;
            false
        })
        .unwrap();
    assert_ne!(sample(&control), first);
    assert!(matches!(
        trial.advance(1., TOL, || false),
        Err(Error::Courant { .. })
    ));
    assert_eq!(sample(&trial), first);
    assert!(matches!(
        trial.advance(DT, 0., || false),
        Err(Error::Divergence { .. })
    ));
    assert_eq!(sample(&trial), first);
    assert_eq!(
        trial.advance(DT, TOL, || {
            polls -= 1;
            polls == 0
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(sample(&trial), first);
    trial.advance(DT, TOL, || false).unwrap();
    same_fields(&trial, &control);
    assert_eq!(sample(&trial), sample(&control));
    assert_eq!(trial.allocated_bytes(), bytes);
}
