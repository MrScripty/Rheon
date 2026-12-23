//! One-interval V and W inlet traces on a graded, periodic mesh.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{
            Duct, InletTangents, LayeredSstSimulation as Flow, Ledge, Profile, ScalarTransport,
            TopOpening, XRegion,
        },
    },
};

const NY: usize = 6;
const NZ: usize = 4;
const Y: [f64; NY + 1] = [0., 0.02, 0.06, 0.075, 0.15, 0.25, 0.28];
const STEP: Ledge = Ledge { lip: 2, height: 2 };
const REGION: XRegion = XRegion {
    start: 3,
    end: 6,
    top: 4,
};
const U: f64 = 0.625;
const RHO: f64 = 1.5;
const DZ: f64 = 0.125;
const DT: f64 = 0.001;
const TOL: f64 = 1e-10;
const STILL: InletTangents<'static> = InletTangents {
    v: &[0.; (NY + 1) * NZ],
    w: &[0.; NY * NZ],
};

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Wall,
    Slip,
    Step,
    Open,
}

fn flow(case: Case, traces: InletTangents<'_>, limited: bool) -> Result<Flow, Error> {
    let duct = Duct {
        nx: 7,
        nz: NZ,
        dx: 0.125,
        dz: DZ,
        y: &Y,
        fluid: MaterialProperties::new(RHO, 0.00015)?,
        free_lid: matches!(case, Case::Slip | Case::Open),
        developed: false,
        backflow: SstInflow {
            k: 0.002,
            omega: 8.,
        },
    };
    let u: [_; NY * NZ] = std::array::from_fn(|p| {
        if case == Case::Step && p % NY < STEP.height {
            0.
        } else {
            U
        }
    });
    let profile = Profile {
        u: &u,
        v: traces.v,
        w: traces.w,
        scalars: &[duct.backflow; NY * NZ],
        pressure_drop_per_m: 0.,
    };
    let limit = 2 << 20;
    let mut f = match case {
        Case::Step => Flow::new_with_backward_step(duct, profile, STEP, limit),
        Case::Open => Flow::new_with_pressure_top(
            duct,
            profile,
            TopOpening {
                backflow: duct.backflow,
                tangential: Some([0.1, -0.2]),
            },
            limit,
        ),
        _ => Flow::new(duct, profile, limit),
    }?;
    if limited {
        f.enable_limited_momentum()?;
        f.set_scalar_transport(ScalarTransport::LimitedX)?;
    }
    f.enable_x_balance(&[REGION])?;
    f.enable_xy_shear(&[REGION.start])?;
    Ok(f)
}

fn same(a: &Flow, b: &Flow) {
    assert_eq!(a.allocated_bytes(), b.allocated_bytes());
    assert_eq!(a.report(), b.report());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.turbulence(), b.turbulence());
    assert_eq!(a.inlet_flux(1.), b.inlet_flux(1.));
    assert_eq!(a.x_balance(REGION), b.x_balance(REGION));
    assert_eq!(
        a.xy_shear([REGION.start, 2, 1]),
        b.xy_shear([REGION.start, 2, 1])
    );
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
}

#[test]
fn each_stage_uses_the_trial_trace_and_the_next_ordinary_step_uses_the_original() {
    for limited in [false, true] {
        for case in [Case::Wall, Case::Step, Case::Open] {
            let mut v = [0.; (NY + 1) * NZ];
            let mut w = [0.; NY * NZ];
            let floor = if case == Case::Step { STEP.height } else { 0 };
            let mut area_v = 0.;
            let mut area_w = 0.;
            let mut energy = 0.;
            for k in 0..NZ {
                for j in floor..NY {
                    let b = 0.01 * (j as f64 - 2. * k as f64 + 1.);
                    w[j + NY * k] = b;
                    let dy = Y[j + 1] - Y[j];
                    area_w += dy * b;
                    energy += dy * b * b;
                    if j + 1 == NY && case != Case::Open {
                        continue;
                    }
                    let a = -0.02 * (1 + j + k) as f64;
                    v[j + 1 + (NY + 1) * k] = a;
                    // V dual faces span two half layers, one at an opening.
                    let width = 0.5 * (Y[(j + 2).min(NY)] - Y[j]);
                    area_v += width * a;
                    energy += width * a * a;
                }
            }
            let traces = InletTangents { v: &v, w: &w };
            let mut trial = flow(case, STILL, limited).unwrap();
            let mut fixed = flow(case, traces, limited).unwrap();
            let flux = trial.inlet_flux(U).unwrap();
            let bytes = trial.allocated_bytes();
            // Initially only the inlet supplies transverse momentum,
            // and the outlet sees zero V and W throughout both stages.
            let report = trial
                .advance_with_tangents(DT, TOL, traces, || false)
                .unwrap();
            let scale = RHO * DT * U * DZ;
            let [x, y, z] = report.advection.impulse;
            assert!(x.abs() < 1e-17);
            assert!((y - scale * area_v).abs() < 1e-17);
            assert!((z - scale * area_w).abs() < 1e-17);
            assert!((report.advection.kinetic_transport_j - 0.5 * scale * energy).abs() < 1e-17);
            fixed.advance(DT, TOL, || false).unwrap();
            same(&trial, &fixed);
            trial.advance(DT, TOL, || false).unwrap();
            fixed
                .advance_with_tangents(DT, TOL, STILL, || false)
                .unwrap();
            same(&trial, &fixed);
            assert_eq!(trial.inlet_flux(U).unwrap(), flux);
            assert_eq!(trial.allocated_bytes(), bytes);
        }
    }
}

#[test]
fn rejected_or_cancelled_tangents_preserve_the_last_acceptance_and_retry() {
    let mut w = [0.; NY * NZ];
    w[STEP.height] = -0.4;
    let pulse = InletTangents { w: &w, ..STILL };
    for limited in [false, true] {
        let [mut trial, mut reference, mut probe] = [(); 3].map(|_| {
            let mut f = flow(Case::Step, STILL, limited).unwrap();
            f.advance(DT, TOL, || false).unwrap();
            f
        });
        let mut polls = 0;
        probe
            .advance_with_tangents(DT, TOL, pulse, || {
                polls += 1;
                false
            })
            .unwrap();
        assert_eq!(
            trial.advance_with_tangents(DT, TOL, pulse, || {
                polls -= 1;
                polls == 0
            }),
            Err(Error::Cancelled)
        );
        same(&trial, &reference);
        assert!(matches!(
            trial.advance_with_tangents(1., TOL, pulse, || false),
            Err(Error::Courant { .. })
        ));
        same(&trial, &reference);
        trial.advance(DT, TOL, || false).unwrap();
        reference.advance(DT, TOL, || false).unwrap();
        same(&trial, &reference);
        assert_ne!(trial.velocity(Axis::Z), probe.velocity(Axis::Z));
    }
}

#[test]
fn invalid_samples_match_constructor_errors_before_any_trial_work() {
    fn reject(case: Case, traces: InletTangents<'_>, error: Error) {
        assert_eq!(flow(case, traces, false).err().as_ref(), Some(&error));
        let mut f = flow(case, STILL, false).unwrap();
        assert_eq!(
            f.advance_with_tangents(DT, TOL, traces, || panic!("unexpected trial work")),
            Err(error)
        );
        same(&f, &flow(case, STILL, false).unwrap());
    }
    reject(
        Case::Wall,
        InletTangents {
            v: &STILL.v[1..],
            ..STILL
        },
        Error::LengthMismatch,
    );
    reject(
        Case::Open,
        InletTangents {
            w: &[0.; NY * (NZ + 1)],
            ..STILL
        },
        Error::LengthMismatch,
    );
    for (case, j, value) in [
        (Case::Open, 0, 1.),
        (Case::Wall, NY, 1.),
        (Case::Slip, NY, 1.),
        (Case::Step, 1, -1.),
        (Case::Step, STEP.height, -1.),
        (Case::Open, NY, f64::NAN),
    ] {
        let mut v = [0.; (NY + 1) * NZ];
        v[j + (NY + 1) * (NZ - 1)] = value;
        reject(
            case,
            InletTangents { v: &v, ..STILL },
            Error::InvalidSettings,
        );
    }
    for (j, value) in [(STEP.height - 1, 1.), (NY - 1, f64::INFINITY)] {
        let mut w = [0.; NY * NZ];
        w[j + NY * (NZ - 1)] = value;
        reject(
            Case::Step,
            InletTangents { w: &w, ..STILL },
            Error::InvalidSettings,
        );
    }
}
