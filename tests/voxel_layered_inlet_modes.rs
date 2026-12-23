//! Persistent, zero-mean perturbation of the prescribed U profile above a step.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile, ScalarTransport, XRegion},
    },
};

const NX: usize = 8;
const NY: usize = 6;
const NZ: usize = 6;
const STEP: Ledge = Ledge { lip: 3, height: 2 };
const REGION: XRegion = XRegion {
    start: 4,
    end: 7,
    top: 5,
};
const Y: [f64; NY + 1] = [0., 0.02, 0.06, 0.075, 0.15, 0.25, 0.28];
const MEAN: [f64; NY] = [0., 0., 0.5, 0.875, 1., 0.625];
// One sine wave sampled at cell centres. The mean square is exactly 1/2.
const WAVE: [f64; NZ] = [0.5, 1., 0.5, -0.5, -1., -0.5];
const AMPLITUDE: f64 = 1. / 32.;
const DX: f64 = 0.125;
const DZ: f64 = 0.0625;
const RHO: f64 = 1.5;
const DT: f64 = 0.001;

fn flow(amplitude: f64, shift: usize, limited: bool) -> Flow {
    let u = std::array::from_fn::<_, { NY * NZ }, _>(|p| {
        MEAN[p % NY] * (1. + amplitude * WAVE[(p / NY + shift) % NZ])
    });
    let scalars = std::array::from_fn::<_, { NY * NZ }, _>(|p| SstInflow {
        k: 0.001 * (1 + p % NY) as f64,
        omega: 12. + (p % NY) as f64,
    });
    let mut f = Flow::new_with_backward_step(
        Duct {
            nx: NX,
            nz: NZ,
            dx: DX,
            dz: DZ,
            y: &Y,
            fluid: MaterialProperties::new(RHO, 0.00015).unwrap(),
            free_lid: false,
            developed: false,
            backflow: scalars[0],
        },
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &scalars,
            pressure_drop_per_m: 0.,
        },
        STEP,
        4 << 20,
    )
    .unwrap();
    if limited {
        f.enable_limited_momentum().unwrap();
        f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
    }
    f.enable_x_balance(&[REGION]).unwrap();
    f
}

#[track_caller]
fn near(x: f64, y: f64) {
    assert!((x - y).abs() < 5e-13 * (1. + y.abs()), "{x:e} versus {y:e}");
}

#[test]
fn modulated_profile_keeps_discharge_but_increases_momentum_and_peak_courant() {
    for limited in [false, true] {
        let base = flow(0., 0, limited);
        let mut f = flow(AMPLITUDE, 0, limited);
        assert_eq!(base.allocated_bytes(), f.allocated_bytes());
        assert_eq!(base.turbulence(), f.turbulence());
        let mean = base.inlet_flux(1.).unwrap();
        let flux = f.inlet_flux(1.).unwrap();
        near(flux.volume_m3_s, mean.volume_m3_s);
        near(flux.mass_kg_s, mean.mass_kg_s);
        near(flux.turbulent_energy_w, mean.turbulent_energy_w);
        near(flux.omega_m3_s2, mean.omega_m3_s2);
        near(flux.displacement_m, mean.displacement_m);
        let factor = 1. + AMPLITUDE.powi(2) / 2.;
        near(flux.momentum_x_n, mean.momentum_x_n * factor);

        // X outlet half cells set the bound. This interval is below the
        // limit for the mean and exceeds it only at the fastest panel.
        let dt = 0.5 * DX / (1. + AMPLITUDE / 2.);
        let Error::Courant { actual, .. } = f.advance(dt, 1e-10, || false).unwrap_err() else {
            panic!("expected rejection at peak U");
        };
        near(actual, 2. * dt * (1. + AMPLITUDE) / DX);
        assert!(f.report().is_none());
        assert_eq!(flux, f.inlet_flux(1.).unwrap());

        // Initially U is constant along X. Both axial fluxes through
        // the downstream region must transport the same second moment.
        let report = f.advance(DT, 1e-10, || false).unwrap();
        near(report.advection.courant, 2. * DT * (1. + AMPLITUDE) / DX);
        // No outlet reversal initially. The reported scalar changes
        // are volume means over only the wet part of the duct.
        let volume = DX * DZ * NZ as f64 * (NX as f64 * Y[NY] - STEP.lip as f64 * Y[STEP.height]);
        near(
            report.turbulence.k.inflow * volume,
            DT * flux.turbulent_energy_w / RHO,
        );
        near(
            report.turbulence.omega.inflow * volume,
            DT * flux.omega_m3_s2,
        );
        let second: f64 = (STEP.height..REGION.top)
            .map(|j| (Y[j + 1] - Y[j]) * MEAN[j].powi(2))
            .sum();
        let impulse = RHO * DT * DZ * NZ as f64 * second * factor;
        let [left, right] = f.x_balance(REGION).unwrap().advective_ns;
        near(left, impulse);
        near(right, -impulse);
    }
}

// A change of phase by one full cell must translate every computed
// field, including pressure and the W face on the periodic seam.
fn translated(original: &[f64], shifted: &[f64], size: usize) {
    for (i, &v) in shifted.iter().enumerate() {
        near(v, original[(i + size) % (size * NZ)]);
    }
}

#[test]
fn inlet_survives_projection_and_translates_across_the_periodic_seam() {
    for limited in [false, true] {
        let [mut a, mut b] = [0, 1].map(|shift| flow(AMPLITUDE, shift, limited));
        let flux = a.inlet_flux(1.).unwrap();
        // Replacing a prescribed mode by its mean is invalid even when
        // the proposed initial field is solenoidal and has the same flux.
        assert_eq!(
            a.initialize_velocity(1e-10, |axis, [_, j, _]| if axis == Axis::X {
                MEAN[j]
            } else {
                0.
            }),
            Err(Error::InvalidSettings)
        );
        for _ in 0..4 {
            for f in [&mut a, &mut b] {
                let report = f.advance(DT, 1e-10, || false).unwrap();
                near(report.max_divergence_per_s, 0.);
                near(f.x_balance(REGION).unwrap().residual_ns(), 0.);
                let w = f.velocity(Axis::Z);
                assert_eq!(&w[..NX * NY], &w[NX * NY * NZ..]);
            }
            assert_eq!(a.inlet_flux(1.).unwrap(), flux);
            let mut outlet = 0.;
            for (k, wave) in WAVE.into_iter().enumerate() {
                for j in 0..NY {
                    let start = (NX + 1) * (j + NY * k);
                    assert_eq!(
                        a.velocity(Axis::X)[start],
                        MEAN[j] * (1. + AMPLITUDE * wave)
                    );
                    outlet += DZ * (Y[j + 1] - Y[j]) * a.velocity(Axis::X)[start + NX];
                }
            }
            near(outlet, flux.volume_m3_s);
            translated(a.pressure(), b.pressure(), NX * NY);
            for (x, y) in a.turbulence().into_iter().zip(b.turbulence()) {
                translated(x, y, NX * NY);
            }
            translated(a.velocity(Axis::X), b.velocity(Axis::X), (NX + 1) * NY);
            translated(a.velocity(Axis::Y), b.velocity(Axis::Y), NX * (NY + 1));
            translated(a.velocity(Axis::Z), b.velocity(Axis::Z), NX * NY);
        }
        assert!(a.velocity(Axis::Z).iter().any(|w| w.abs() > 1e-9));
    }
}
