//! Quadratic stress diagnostics on finite-volume MAC fields in SI units.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{
            Duct, LayeredSstSimulation as Flow, Ledge, Profile, QuadraticBalance, ScalarTransport,
            TopOpening, XRegion,
        },
        sst::{self, ReynoldsLaw},
    },
};

const NX: usize = 7;
const NY: usize = 6;
const Y: [f64; NY + 1] = [0., 0.04, 0.09, 0.17, 0.39, 0.75, 1.];
const STEP: Ledge = Ledge { lip: 2, height: 2 };
const REGION: XRegion = XRegion {
    start: 3,
    end: 6,
    top: 4,
};
const DX: f64 = 0.125;
const SPAN: f64 = 0.75;
const RHO: f64 = 1.5;
const NU: f64 = 1e-7;
const K: f64 = 1e-7;
const LIMIT: usize = 2 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Shear(f64),
    Developed,
    Step,
    Opening,
}

fn flow(case: Case, nz: usize) -> Flow {
    let duct = Duct {
        nx: NX,
        nz,
        dx: DX,
        dz: SPAN / nz as f64,
        y: &Y,
        fluid: MaterialProperties::new(RHO, RHO * NU).unwrap(),
        free_lid: matches!(case, Case::Shear(_) | Case::Opening),
        developed: case == Case::Developed,
        backflow: SstInflow { k: K, omega: 1. },
    };
    let solid = |i, j| case == Case::Step && i < STEP.lip && j < STEP.height;
    let speed = |j: usize, k: usize| {
        if solid(0, j) {
            0.
        } else if let Case::Shear(rate) = case {
            rate * 0.5 * (Y[j] + Y[j + 1])
        } else {
            0.45 + 0.08 * j as f64 + 0.14 * (k as f64).sin()
        }
    };
    let profile = Profile {
        u: &(0..nz * NY)
            .map(|p| speed(p % NY, p / NY))
            .collect::<Vec<_>>(),
        v: &vec![0.; (NY + 1) * nz],
        w: &vec![0.; NY * nz],
        scalars: &vec![duct.backflow; NY * nz],
        pressure_drop_per_m: 0.,
    };
    let mut f = match case {
        Case::Step => Flow::new_with_backward_step(duct, profile, STEP, LIMIT),
        Case::Opening => Flow::new_with_pressure_top(
            duct,
            profile,
            TopOpening {
                backflow: duct.backflow,
                tangential: Some([0.2, -0.1]),
            },
            LIMIT,
        ),
        _ => Flow::new(duct, profile, LIMIT),
    }
    .unwrap();
    if !matches!(case, Case::Shear(_)) {
        // U is invariant in X and W in Z, so the field is solenoidal
        // even though both cross derivatives vary over the duct.
        f.initialize_velocity(0., |axis, [i, j, k]| match axis {
            Axis::X => speed(j, k),
            Axis::Z if !solid(i, j) => 0.07 * i as f64 - 0.04 * j as f64,
            _ => 0.,
        })
        .unwrap();
        f.enable_limited_momentum().unwrap();
        f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
    }
    f.enable_x_balance(&[REGION]).unwrap();
    f.enable_xy_shear(&[REGION.start]).unwrap();
    f
}

#[track_caller]
fn near(actual: f64, expected: f64, scale: f64) {
    assert!(
        (actual - expected).abs() <= 5e-13 * scale,
        "{actual:e} vs {expected:e} at {scale:e}"
    );
}

fn closure(b: &QuadraticBalance) {
    assert!(b.force_l1_n > 0. && b.power_l1_w > 0.);
    assert!(b.relief_w >= 0.);
    for d in 0..3 {
        near(
            b.free_force_n[d] + b.fixed_force_n[d] + b.wall_force_n[d],
            0.,
            b.force_l1_n,
        );
    }
    near(b.free_work_w + b.fixed_work_w, b.relief_w, b.power_l1_w);
}

#[test]
fn pure_shear_has_known_force_and_work_at_the_inlet_and_floor() {
    // U=y. Only the slip-lid cell has a half-strength gradient. The
    // selected ν and k keep νt=k/ω on every row. At full shear the
    // QCR deviator in XY is k [[0.6, -1], [-1, -0.6]], with eigenvalues
    // ±k√1.36. The half-strength top row needs no scaling.
    let cap = 2. / (3. * 1.36_f64.sqrt());
    let mut axial = 0.;
    let mut inlet_work = 0.;
    for j in 0..NY {
        let factor = if j == NY - 1 { 0.5 } else { cap };
        let force = -0.6 * RHO * K * factor * SPAN * (Y[j + 1] - Y[j]);
        axial += force;
        inlet_work += force * 0.5 * (Y[j] + Y[j + 1]);
    }
    let mass_per_height = RHO * SPAN * DX * NX as f64;
    let wall = -mass_per_height * K * (1. - cap);
    let relief = -wall * Y[NY - 1];
    let normal = 0.6 * mass_per_height * K * (cap - 0.5);
    // In addition to axial traction, the fixed X- faces own half of the
    // first column's tangential force and half of its shear work.
    let fraction = 0.5 / NX as f64;
    for nz in [1, 4] {
        let b = flow(Case::Shear(1.), nz)
            .quadratic_balance(|| false)
            .unwrap();
        closure(&b);
        assert_eq!(b.cells, NX * NY * nz);
        assert_eq!(b.limited_cells, NX * (NY - 1) * nz);
        near(b.min_scale, cap, 1.);
        near(b.relief_w, relief, relief);
        near(b.fixed_work_w, inlet_work + fraction * relief, relief);
        near(b.wall_force_n[0], wall, K);
        near(b.fixed_force_n[0], axial - fraction * wall, K);
        near(b.fixed_force_n[1], normal, K);
        assert_eq!(b.wall_force_n[1], 0.);
        assert_eq!(b.wall_force_n[2], 0.);
        assert_eq!(b.fixed_force_n[2], 0.);
    }
}

#[test]
fn unscaled_rotation_transfers_work_without_net_production() {
    let b = flow(Case::Shear(0.25), 4)
        .quadratic_balance(|| false)
        .unwrap();
    closure(&b);
    assert_eq!(b.limited_cells, 0);
    assert_eq!(b.min_scale, 1.);
    assert_eq!(b.relief_w, 0.);
    assert!(b.fixed_work_w < 0. && b.free_work_w > 0.);
    let rest = flow(Case::Shear(0.), 1)
        .quadratic_balance(|| false)
        .unwrap();
    assert_eq!(rest.force_l1_n, 0.);
    assert_eq!(rest.power_l1_w, 0.);
    assert_eq!(rest.relief_w, 0.);
}

fn integrate(f: &Flow, case: Case, nz: usize, b: &QuadraticBalance) {
    let mut cells = 0;
    let mut limited = 0;
    let mut minimum = 1_f64;
    let mut relief = 0.;
    for k in 0..nz {
        for j in 0..NY {
            let mass = RHO * DX * (SPAN / nz as f64) * (Y[j + 1] - Y[j]);
            for i in 0..NX {
                if case == Case::Step && i < STEP.lip && j < STEP.height {
                    continue;
                }
                let p = f.sst_point([i, j, k]).unwrap();
                let nu_t = sst::evaluate(&p).unwrap().nu_t;
                let g = p.velocity_gradient;
                let q = sst::reynolds_stress(ReynoldsLaw::Qcr2000, g, p.k, nu_t).unwrap();
                let mean = (g[0][0] + g[1][1] + g[2][2]) / 3.;
                let strain = (0..3).map(|d| 2. * (g[d][d] - mean).powi(2)).sum::<f64>()
                    + (g[0][1] + g[1][0]).powi(2)
                    + (g[0][2] + g[2][0]).powi(2)
                    + (g[1][2] + g[2][1]).powi(2);
                relief += mass * (1. - q.scale) * nu_t * strain;
                minimum = minimum.min(q.scale);
                cells += 1;
                limited += usize::from(q.scale < 1.);
            }
        }
    }
    assert!(limited > 0);
    assert_eq!((b.cells, b.limited_cells), (cells, limited));
    near(b.min_scale, minimum, 1.);
    near(b.relief_w, relief, relief);
    closure(b);
}

fn same(a: &Flow, b: &Flow) {
    assert_eq!(a.allocated_bytes(), b.allocated_bytes());
    assert_eq!(a.report(), b.report());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.turbulence(), b.turbulence());
    assert_eq!(a.inlet_flux(1.), b.inlet_flux(1.));
    assert_eq!(a.x_balance(REGION), b.x_balance(REGION));
    assert_eq!(
        a.xy_shear([REGION.start, 2, 0]),
        b.xy_shear([REGION.start, 2, 0])
    );
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
}

#[test]
fn complete_and_cancelled_probes_preserve_every_accepted_field_and_subsequent_step() {
    for case in [Case::Developed, Case::Step, Case::Opening] {
        for nz in [1, 5] {
            let mut observed = flow(case, nz);
            let mut reference = flow(case, nz);
            for _ in 0..2 {
                let mut polls = 0;
                let b = observed
                    .quadratic_balance(|| {
                        polls += 1;
                        false
                    })
                    .unwrap();
                assert!(polls > 1);
                integrate(&observed, case, nz, &b);
                same(&observed, &reference);
                for cancel_at in [1, polls / 2, polls] {
                    let mut count = 0;
                    let result = observed.quadratic_balance(|| {
                        count += 1;
                        count == cancel_at
                    });
                    assert!(matches!(result, Err(Error::Cancelled)));
                    same(&observed, &reference);
                }
                let expected = reference.advance(0.001, 1e-10, || false).unwrap();
                assert_eq!(observed.advance(0.001, 1e-10, || false).unwrap(), expected);
                same(&observed, &reference);
            }
        }
    }
}
