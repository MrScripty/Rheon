//! Coupled QCR on the graded grid. All fixtures use SI units.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, MomentumTransport, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile, TopOpening, XRegion},
    },
};

const NX: usize = 8;
const NY: usize = 7;
const NZ: usize = 5;
const Y: [f64; NY + 1] = [0., 0.025, 0.08, 0.17, 0.31, 0.5, 0.73, 1.];
const DX: f64 = 0.125;
const DZ: f64 = 0.2;
const RHO: f64 = 1.625;
const DT: f64 = 0.002;
const TOL: f64 = 1e-10;
const LIMIT: usize = 2 << 20;
const STEP: Ledge = Ledge { lip: 2, height: 2 };
const REGION: XRegion = XRegion {
    start: 4,
    end: 6,
    top: 4,
};
const PLANES: [usize; 3] = [REGION.start, REGION.start + 1, REGION.end];
const INLET: SstInflow = SstInflow {
    k: 0.015,
    omega: 23.,
};
const A: f64 = 0.5;
const B: f64 = 1.;

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Step,
    Developed,
    Top,
    Affine,
}

fn flow(case: Case, q: SstInflow, limit: usize) -> Flow {
    let nu = if case == Case::Affine { 1e-7 } else { 0.001 };
    let duct = Duct {
        nx: NX,
        nz: NZ,
        dx: DX,
        dz: DZ,
        y: &Y,
        fluid: MaterialProperties::new(RHO, RHO * nu).unwrap(),
        free_lid: matches!(case, Case::Top | Case::Affine),
        developed: case == Case::Developed,
        backflow: q,
    };
    let solid = |i, j| case == Case::Step && i < STEP.lip && j < STEP.height;
    let inlet = |j: usize, k: usize| {
        let y = 0.5 * (Y[j] + Y[j + 1]);
        if solid(0, j) {
            0.
        } else if case == Case::Affine {
            B * y
        } else {
            0.3 + 0.5 * y + 0.07 * (k as f64).sin()
        }
    };
    let u: [_; NY * NZ] = std::array::from_fn(|p| inlet(p % NY, p / NY));
    let profile = Profile {
        u: &u,
        v: &[0.; (NY + 1) * NZ],
        w: &[0.; NY * NZ],
        scalars: &[q; NY * NZ],
        pressure_drop_per_m: 0.13,
    };
    let mut f = match case {
        Case::Step => Flow::new_with_backward_step(duct, profile, STEP, limit),
        Case::Developed => Flow::new(duct, profile, limit),
        Case::Top | Case::Affine => Flow::new_with_pressure_top(
            duct,
            profile,
            TopOpening {
                backflow: q,
                tangential: Some([0.1, -0.2]),
            },
            limit,
        ),
    }
    .unwrap();
    // Each plane has du/dx = -dv/dy. W varies in X and Y only.
    f.initialize_velocity(TOL, |axis, [i, j, k]| {
        let slope = match case {
            Case::Top => [-0.2, 0.3, 0.1, -0.1, 0.2][k % NZ],
            Case::Affine => A,
            _ => 0.,
        };
        match axis {
            Axis::X => inlet(j, k) + slope * i as f64 * DX,
            Axis::Y => -slope * Y[j],
            Axis::Z if case != Case::Affine && !solid(i, j) => 0.03 * i as f64 - 0.04 * j as f64,
            Axis::Z => 0.,
        }
    })
    .unwrap();
    f.enable_x_balance(&[
        REGION,
        XRegion {
            top: REGION.top - 1,
            ..REGION
        },
    ])
    .unwrap();
    f.enable_xy_shear(&PLANES).unwrap();
    f
}

#[track_caller]
fn near(value: f64, expected: f64, scale: f64) {
    assert!(
        (value - expected).abs() <= 5e-13 * scale,
        "{value:e} vs {expected:e} at scale {scale:e}"
    );
}

#[test]
fn affine_extension_and_shear_apply_the_expected_signed_stresses() {
    // For U=Ax+By and V=-Ay, G is constant on every interior stencil.
    // QCR's xy block is traceless with eigenvalues ±hypot(qxx,qxy).
    let norm = (2. * A * A + B * B).sqrt();
    let qxx = 2. * A - 0.6 * B * B / norm;
    let qxy = B + 1.2 * A * B / norm;
    let k = 1e-7;
    for omega in [1., 8.] {
        // Small k and molecular viscosity keep SST's nu_t=k/omega at the
        // sampled heights. Only the first case needs realizability scaling.
        let scale = (2. * omega / (3. * qxx.hypot(qxy))).min(1.);
        let nu_t = scale * k / omega;
        let mut f = flow(Case::Affine, SstInflow { k, omega }, LIMIT);
        f.enable_quadratic_stress().unwrap();
        f.advance(DT, TOL, || false).unwrap();
        let j = REGION.top;
        for i in PLANES {
            let s = f.xy_shear([i, j, 0]).unwrap();
            near(s.nu_t_m2_s, nu_t, k);
            near(
                s.modeled_pa,
                RHO * nu_t * (s.du_dy_s + s.dv_dx_s + qxy - B),
                RHO * k,
            );
        }
        // Subtract nested regions to isolate one interior layer. Normal
        // stresses use the old slope on both faces of each section.
        let high = f.x_balance(REGION).unwrap();
        let low = f
            .x_balance(XRegion {
                top: j - 1,
                ..REGION
            })
            .unwrap();
        let area = (Y[j] - Y[j - 1]) * DZ * NZ as f64;
        let impulse = DT * area * RHO * (2. * 1e-7 * A + nu_t * qxx);
        for (side, sign) in [-1., 1.].into_iter().enumerate() {
            near(
                high.normal_ns[side] - low.normal_ns[side],
                sign * impulse,
                impulse,
            );
        }
        let report = f.quadratic_report().unwrap();
        assert_eq!(report.limited_cells > 0, scale < 1.);
        assert!(report.min_scale > 0. && report.min_scale <= scale + 1e-13);
        let t = f.report().unwrap().turbulence;
        near(
            t.strain_production,
            t.bulk_work - t.molecular_bulk_work,
            t.bulk_work,
        );
    }
}

#[test]
fn split_correction_work_decreases_quadratically_at_release() {
    // The skew correction does zero work on its initial strain. Changing to
    // the split strain adds O(dt) power, hence O(dt²) work per interval.
    let work = [DT, DT / 2., DT / 4.].map(|dt| {
        let mut f = flow(Case::Top, INLET, LIMIT);
        f.enable_quadratic_stress().unwrap();
        f.advance(dt, TOL, || false).unwrap();
        let report = f.quadratic_report().unwrap();
        near(report.frozen_loss_j, 0., report.absolute_work_j);
        report.energy.correction_loss_j
    });
    for pair in work.windows(2) {
        assert!((3.8..4.2).contains(&(pair[0] / pair[1])), "{work:?}");
    }
}

// Sum kinetic energy on primal cells. Each cell contributes half of its
// mass to each adjoining face, excluding the fixed inlet. All remaining
// controlled velocities are zero, including faces belonging to the step.
fn kinetic(f: &Flow) -> f64 {
    let [u, v, w] = [Axis::X, Axis::Y, Axis::Z].map(|a| f.velocity(a));
    let mut total = 0.;
    for k in 0..NZ {
        for j in 0..NY {
            let mass = RHO * DX * DZ * (Y[j + 1] - Y[j]);
            for i in 0..NX {
                let x = i + (NX + 1) * (j + NY * k);
                let y = i + NX * (j + (NY + 1) * k);
                let z = i + NX * (j + NY * k);
                let left = if i == 0 { 0. } else { u[x] };
                total += 0.25
                    * mass
                    * [left, u[x + 1], v[y], v[y + NX], w[z], w[z + NX * NY]]
                        .into_iter()
                        .map(|s| s * s)
                        .sum::<f64>();
            }
        }
    }
    total
}

fn check_interval(f: &Flow, before: f64, case: Case) {
    let after = kinetic(f);
    let r = f.report().unwrap();
    let q = f.quadratic_report().unwrap();
    let e = q.energy;
    let solid = if case == Case::Step {
        STEP.lip * STEP.height
    } else {
        0
    };
    assert_eq!(q.cells, (NX * NY - solid) * NZ);
    assert!(q.absolute_work_j > 0.);
    near(q.frozen_loss_j, 0., q.absolute_work_j);
    near(e.initial_j, before, before);
    near(e.final_j, after, after);
    near(e.change_j, after - before, before + after);
    for defect in [
        e.advection_residual_j,
        e.predictor_residual_j,
        e.stress_residual_j,
        e.projection_residual_j,
        e.residual_j,
    ] {
        near(defect, 0., before + after);
    }
    let t = r.turbulence;
    near(
        t.strain_production,
        t.bulk_work - t.molecular_bulk_work,
        t.bulk_work,
    );
    assert!(t.k.production > 0. && t.k.production <= t.strain_production * (1. + 1e-12));
    assert!(t.omega.production > 0.);
    let w = f.velocity(Axis::Z);
    let plane = NX * NY;
    assert_eq!(&w[..plane], &w[NZ * plane..]);

    // Integrate the accepted edge diagnostics over the region's top.
    // A purely linear turbulent viscosity cannot give the extra shear.
    let mut modeled = 0.;
    let mut molecular = 0.;
    let mut extra = 0.;
    for k in 0..NZ {
        for i in PLANES {
            let s = f.xy_shear([i, REGION.top, k]).unwrap();
            near(s.total_pa, s.molecular_pa + s.modeled_pa, 1.);
            let linear = RHO * s.nu_t_m2_s * (s.du_dy_s + s.dv_dx_s);
            extra += (s.modeled_pa - linear).abs();
            let weight = if i == REGION.start || i == REGION.end {
                0.5
            } else {
                1.
            };
            modeled += weight * s.modeled_pa;
            molecular += weight * s.molecular_pa;
        }
    }
    assert!(extra > 1e-9);
    let b = f.x_balance(REGION).unwrap();
    near(b.top_modeled_ns, DT * DX * DZ * modeled, DT * DX * DZ);
    near(b.top_molecular_ns, DT * DX * DZ * molecular, DT * DX * DZ);
    near(b.residual_ns(), 0., b.before_ns.abs() + b.after_ns.abs());
}

#[test]
fn quadratic_stress_changes_the_flow_and_closes_work_and_momentum_in_3d() {
    for case in [Case::Step, Case::Developed, Case::Top] {
        let mut reference = flow(case, INLET, LIMIT);
        let mut f = flow(case, INLET, LIMIT);
        if case != Case::Developed {
            reference.enable_limited_momentum().unwrap();
            f.enable_limited_momentum().unwrap();
        }
        f.enable_quadratic_stress().unwrap();
        let bytes = f.allocated_bytes();
        for _ in 0..3 {
            let before = kinetic(&f);
            f.advance(DT, TOL, || false).unwrap();
            check_interval(&f, before, case);
            reference.advance(DT, TOL, || false).unwrap();
            assert!(reference.quadratic_report().is_none());
            let difference = |a: &[f64], b: &[f64]| {
                a.iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).abs())
                    .fold(0., f64::max)
            };
            assert!(difference(f.velocity(Axis::X), reference.velocity(Axis::X)) > 1e-9);
            assert!(difference(f.pressure(), reference.pressure()) > 1e-9);
            assert_eq!(f.allocated_bytes(), bytes);
        }
        assert_ne!(f.turbulence()[0], reference.turbulence()[0]);
        assert_ne!(f.turbulence()[1], reference.turbulence()[1]);
    }
}

fn same_flow(a: &Flow, b: &Flow) {
    assert_eq!(a.report(), b.report());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.turbulence(), b.turbulence());
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
    assert_eq!(a.x_balance(REGION), b.x_balance(REGION));
    for k in 0..NZ {
        for i in PLANES {
            assert_eq!(
                a.xy_shear([i, REGION.top, k]),
                b.xy_shear([i, REGION.top, k])
            );
        }
    }
}

#[test]
fn zero_turbulent_energy_preserves_the_molecular_solution() {
    let make = || flow(Case::Step, SstInflow { k: 0., ..INLET }, LIMIT);
    let mut reference = make();
    let mut trial = make();
    trial.enable_quadratic_stress().unwrap();
    reference.advance(DT, TOL, || false).unwrap();
    trial.advance(DT, TOL, || false).unwrap();
    same_flow(&trial, &reference);
    let q = trial.quadratic_report().unwrap();
    assert_eq!(q.limited_cells, 0);
    assert_eq!(q.min_scale, 1.);
    assert_eq!(q.absolute_work_j, 0.);
    assert_eq!(q.energy.correction_loss_j, 0.);
}

#[test]
fn optional_workspaces_share_one_budget_in_either_order() {
    let make = |limit| flow(Case::Step, INLET, limit);
    let mut first = make(LIMIT);
    assert!(!first.quadratic_stress_enabled());
    assert!(first.quadratic_report().is_none());
    let base = first.allocated_bytes();
    first.enable_quadratic_stress().unwrap();
    let coupled_only = first.allocated_bytes();
    assert!(coupled_only > base && first.quadratic_stress_enabled());
    first.enable_quadratic_stress().unwrap();
    assert_eq!(first.allocated_bytes(), coupled_only);
    first.enable_limited_momentum().unwrap();
    let total = first.allocated_bytes();
    assert!(total > coupled_only);

    let mut second = make(total);
    second.enable_limited_momentum().unwrap();
    let limited_only = second.allocated_bytes();
    second.enable_quadratic_stress().unwrap();
    assert_eq!(second.allocated_bytes(), total);
    for f in [&mut first, &mut second] {
        assert_eq!(f.quadratic_report(), None);
        f.advance(DT, TOL, || false).unwrap();
        assert_eq!(f.enable_quadratic_stress(), Err(Error::InvalidSettings));
        assert!(f.quadratic_stress_enabled());
    }
    same_flow(&first, &second);
    assert_eq!(first.quadratic_report(), second.quadratic_report());

    let mut linear = make(total - 1);
    linear.enable_limited_momentum().unwrap();
    assert_eq!(
        linear.enable_quadratic_stress(),
        Err(Error::BufferLimit {
            required: total,
            limit: total - 1,
        })
    );
    assert_eq!(linear.allocated_bytes(), limited_only);
    assert!(!linear.quadratic_stress_enabled());
    assert_eq!(
        linear.momentum_transport(),
        MomentumTransport::LimitedLinear
    );
    linear.advance(DT, TOL, || false).unwrap();
    assert!(linear.quadratic_report().is_none());
    assert_eq!(
        linear.enable_quadratic_stress(),
        Err(Error::InvalidSettings)
    );

    let mut donor = make(total - 1);
    donor.enable_quadratic_stress().unwrap();
    assert_eq!(
        donor.enable_limited_momentum(),
        Err(Error::BufferLimit {
            required: total,
            limit: total - 1,
        })
    );
    assert_eq!(donor.allocated_bytes(), coupled_only);
    assert!(donor.quadratic_stress_enabled());
    assert_eq!(donor.momentum_transport(), MomentumTransport::DonorCell);
    donor.advance(DT, TOL, || false).unwrap();
    assert!(donor.quadratic_report().is_some());
}

#[test]
fn failed_intervals_preserve_published_fields_and_the_next_accepted_solution() {
    let make = || {
        let mut f = flow(Case::Step, INLET, LIMIT);
        f.enable_quadratic_stress().unwrap();
        f.enable_limited_momentum().unwrap();
        f
    };
    let mut trial = make();
    let mut reference = make();
    let bytes = trial.allocated_bytes();
    let same = |a: &Flow, b: &Flow| {
        same_flow(a, b);
        assert_eq!(a.quadratic_report(), b.quadratic_report());
        assert_eq!(a.allocated_bytes(), bytes);
    };
    // Learn completed poll counts on an uninterrupted trajectory. Include
    // the first interval, when publishing a report early would expose Some.
    let mut uninterrupted = make();
    for _ in 0..2 {
        let mut polls = 0;
        uninterrupted
            .advance(DT, TOL, || {
                polls += 1;
                false
            })
            .unwrap();
        assert!(polls > 2);
        for cancel_at in [1, polls / 2, polls] {
            let mut n = 0;
            assert_eq!(
                trial.advance(DT, TOL, || {
                    n += 1;
                    n == cancel_at
                }),
                Err(Error::Cancelled)
            );
            same(&trial, &reference);
        }
        assert!(matches!(
            trial.advance(1., TOL, || false),
            Err(Error::Courant { .. })
        ));
        same(&trial, &reference);
        assert!(
            matches!(trial.advance(DT, 0., || false), Err(Error::Divergence { actual, limit: 0. }) if actual > 0.)
        );
        same(&trial, &reference);
        trial.quadratic_balance(|| false).unwrap();
        same(&trial, &reference);
        trial.advance(DT, TOL, || false).unwrap();
        reference.advance(DT, TOL, || false).unwrap();
        same(&trial, &uninterrupted);
    }
}

#[test]
fn scaled_strain_feeds_both_production_rates_before_the_sst_cap() {
    // The short-time limit has known MAC slopes. A missing mixed row at
    // a wall or opening contributes zero. Average its slope when forming
    // the tensor and its square when distributing the strain work.
    let q = SstInflow { k: 1e-7, omega: 1. };
    let mut f = flow(Case::Affine, q, LIMIT);
    f.enable_quadratic_stress().unwrap();
    let mut expected = [0.; 3];
    let mut reduced = 0;
    let mut viscosity = [[0.; NX]; NY];
    for (j, row) in viscosity.iter_mut().enumerate() {
        for (i, applied) in row.iter_mut().enumerate() {
            let sample = f.sst_point([i, j, 0]).unwrap();
            let terms = rheon::voxel_material::sst::evaluate(&sample).unwrap();
            let nx = if i == 0 || i + 1 == NX { 1. } else { 2. };
            let ny = if j == 0 || j + 1 == NY { 1. } else { 2. };
            let share = nx * ny / 4.;
            let b = B * share;
            let norm = (2. * A * A + b * b).sqrt();
            let normal = 2. * A - 0.6 * b * b / norm;
            let shear = b + 1.2 * A * b / norm;
            let radius = normal.hypot(shear) * terms.nu_t;
            let retained = (2. * q.k / (3. * radius)).min(1.);
            reduced += usize::from(retained < 1.);
            *applied = retained * terms.nu_t;
        }
    }
    // Four cells share each XY edge. Gradients are common, but differing
    // limiter factors give different shares of the harmonic stress work.
    let total = |i: usize, j: usize| 1e-7 + viscosity[j][i];
    let mut strain = [[4. * A * A; NX]; NY];
    for y in 1..NY {
        for x in 1..NX {
            let cells = [(x - 1, y - 1), (x, y - 1), (x - 1, y), (x, y)];
            let resistance = cells
                .iter()
                .map(|&(i, j)| (Y[j + 1] - Y[j]) / total(i, j))
                .sum::<f64>();
            let edge = 2. * (Y[y + 1] - Y[y - 1]) / resistance;
            for (i, j) in cells {
                strain[j][i] += edge * B * B / (4. * total(i, j));
            }
        }
    }
    for j in 0..NY {
        for i in 0..NX {
            let sample = f.sst_point([i, j, 0]).unwrap();
            let terms = rheon::voxel_material::sst::evaluate(&sample).unwrap();
            let power = viscosity[j][i] * strain[j][i];
            let capped = power.min(0.9 * q.k * q.omega);
            let gamma = terms.f1 * (5. / 9.) + (1. - terms.f1) * 0.44;
            let weight = (Y[j + 1] - Y[j]) / NX as f64;
            expected[0] += weight * power;
            expected[1] += weight * capped;
            expected[2] += weight * gamma * capped / terms.nu_t;
        }
    }
    assert!(reduced > 0);
    let dt = 1e-9;
    let t = f.advance(dt, TOL, || false).unwrap().turbulence;
    assert_eq!(f.quadratic_report().unwrap().limited_cells, reduced * NZ);
    let sources = [t.strain_production, t.k.production, t.omega.production];
    for (sum, rate) in sources.into_iter().zip(expected) {
        let error = (sum / dt - rate).abs() / rate;
        assert!(
            error < 1e-7,
            "source rate {} vs {rate} (relative error {error})",
            sum / dt
        );
    }
}

#[test]
fn velocity_pressure_and_both_scalars_converge_at_a_common_time() {
    fn solve(substeps: usize) -> Flow {
        let mut f = flow(Case::Step, INLET, LIMIT);
        f.enable_limited_momentum().unwrap();
        f.enable_quadratic_stress().unwrap();
        let dt = 0.015625 / substeps as f64;
        for _ in 0..substeps {
            f.advance(dt, TOL, || false).unwrap();
        }
        assert_eq!(f.report().unwrap().time_s, 0.015625);
        f
    }
    let states = [8, 16, 32, 64, 128].map(solve);
    for field in 0..6 {
        let values = |f: &Flow| {
            match field {
                0..=2 => f.velocity([Axis::X, Axis::Y, Axis::Z][field]),
                3 => f.pressure(),
                _ => f.turbulence()[field - 4],
            }
            .to_vec()
        };
        let errors: Vec<_> = states
            .windows(2)
            .map(|pair| {
                values(&pair[0])
                    .into_iter()
                    .zip(values(&pair[1]))
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f64>()
                    .sqrt()
            })
            .collect();
        eprintln!("field {field} successive differences {errors:?}");
        assert!(errors[1] < errors[0]);
        // Check first order on both finer triples after startup transients.
        for pair in errors[1..].windows(2) {
            let ratio = pair[1] / pair[0];
            assert!(
                (0.35..0.65).contains(&ratio),
                "field {field} differences {errors:?}"
            );
        }
    }
}
