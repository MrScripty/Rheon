//! A positive semidefinite Reynolds covariance with trace 2k requires
//! |R_ab| ≤ (R_aa + R_bb)/2 ≤ k. Check the actual mixed momentum rows,
//! including fields whose opposing slopes vanish in the cell average.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow,
        layered::{Duct, LayeredSstSimulation as Flow, Profile, XRegion},
    },
};

const NX: usize = 8;
const NY: usize = 12;
const DX: f64 = 0.125;
const DZ: f64 = 0.25;
// Separate the two wall traces far enough for the SST wall-gradient
// limiter to remain inactive at the alternating interior XZ rows.
const XZ_HEIGHT: f64 = 4.;
const RHO: f64 = 1.625;
const NU: f64 = 1e-5;
const K: f64 = 0.01;
const DT: f64 = 1e-5;
const REGION: XRegion = XRegion {
    start: 3,
    end: 5,
    top: 6,
};

fn alternating(i: usize) -> f64 {
    (i % 2) as f64
}

fn duct(
    nz: usize,
    y: &[f64; NY + 1],
    u: [f64; NY],
    energy: [f64; NY],
    nu: f64,
    drive: f64,
) -> Flow {
    let q = energy.map(|k| SstInflow { k, omega: 1. });
    let mut f = Flow::new(
        Duct {
            nx: NX,
            nz,
            dx: DX,
            dz: DZ,
            y,
            fluid: MaterialProperties::new(RHO, RHO * nu).unwrap(),
            free_lid: false,
            developed: true,
            backflow: q[0],
        },
        Profile {
            u: &u.repeat(nz),
            v: &vec![0.; (NY + 1) * nz],
            w: &vec![0.; NY * nz],
            scalars: &q.repeat(nz),
            pressure_drop_per_m: drive,
        },
        2 << 20,
    )
    .unwrap();
    f.enable_xy_shear(&[3, 4, 5]).unwrap();
    f.enable_x_balance(&[REGION]).unwrap();
    f
}

fn check_work(f: &Flow, axis: usize) {
    let r = f.report().unwrap();
    let q = f.quadratic_report().unwrap();
    let e = q.energy;
    assert!(q.limited_edges[axis] > 0);
    let scale = e.initial_j + e.final_j + e.predictor_increment_j;
    for residual in [
        e.advection_residual_j,
        e.predictor_residual_j,
        e.stress_residual_j,
        e.projection_residual_j,
        e.residual_j,
    ] {
        assert!(
            residual.abs() <= 2e-12 * scale,
            "energy residual {residual} at {scale} J"
        );
    }
    assert!(q.frozen_loss_j.abs() <= 2e-12 * (q.absolute_work_j + r.stress.bulk_loss_j));
    let t = r.turbulence;
    let modeled = t.bulk_work - t.molecular_bulk_work;
    assert!((modeled - t.strain_production).abs() < 2e-12 * t.bulk_work);
    assert!(t.k.production > 0. && t.k.production <= t.strain_production * (1. + 2e-12));
    assert!(t.omega.production > 0.);
}

#[test]
fn unresolved_xy_slopes_are_bounded_at_each_refinement() {
    for h in [0.25, 0.125, 0.0625] {
        let y = std::array::from_fn(|j| j as f64 * h);
        let build = || duct(1, &y, std::array::from_fn(alternating), [K; NY], NU, 0.);
        let mut linear = build();
        let mut qcr = build();
        qcr.enable_quadratic_stress().unwrap();
        let p = [4, 6, 0];
        assert_eq!(qcr.sst_point(p).unwrap().velocity_gradient, [[0.; 3]; 3]);
        linear.advance(DT, 1e-10, || false).unwrap();
        qcr.advance(DT, 1e-10, || false).unwrap();
        // In the unmodified linear case νt=k/ω at the two interior
        // layers. The old slopes have magnitude 1/h and opposite signs.
        let unbounded = linear.xy_shear(p).unwrap();
        assert!((unbounded.modeled_pa - RHO * K * unbounded.du_dy_s).abs() < 1e-12);
        assert!(unbounded.modeled_pa < -0.99 * RHO * K / h);
        let s = qcr.xy_shear(p).unwrap();
        assert!((s.modeled_pa + RHO * K).abs() < 1e-12);
        assert!((s.total_pa - s.molecular_pa - s.modeled_pa).abs() < 1e-12);
        let b = qcr.x_balance(REGION).unwrap();
        let expected = -DT * RHO * K * (REGION.end - REGION.start) as f64 * DX * DZ;
        assert!((b.top_modeled_ns - expected).abs() < 1e-11 * expected.abs());
        assert!(b.residual_ns().abs() < 1e-13);
        check_work(&qcr, 2);
    }
}

#[test]
fn xy_uses_old_energy_and_incident_volumes_with_strong_layer_contrast() {
    // A 3:1 pair of heights has the same centre spacing at every edge.
    // Reversing the correlation between energy and layer height changes
    // the correct bound while leaving the unweighted mean unchanged.
    let mut y = [0.; NY + 1];
    for j in 0..NY {
        y[j + 1] = y[j] + (1. + 2. * alternating(j)) / 1024.;
    }
    for reverse in [false, true] {
        let k = std::array::from_fn(|j| if (j % 2 == 0) ^ reverse { 1e-7 } else { 1e-4 });
        let mut f = duct(1, &y, std::array::from_fn(alternating), k, NU, 0.);
        f.enable_quadratic_stress().unwrap();
        f.advance(1e-7, 1e-9, || false).unwrap();
        for j in 1..NY {
            let lo = y[j] - y[j - 1];
            let hi = y[j + 1] - y[j];
            let bound = RHO * (lo * k[j - 1] + hi * k[j]) / (lo + hi);
            let s = f.xy_shear([4, j, 0]).unwrap();
            assert!(s.modeled_pa.abs() <= bound * (1. + 1e-12));
            if (3..NY - 2).contains(&j) {
                assert!((s.modeled_pa - bound.copysign(s.du_dy_s)).abs() <= 1e-12 * bound);
            }
        }
        check_work(&f, 2);
    }
}

#[test]
fn startup_shear_generated_only_during_the_implicit_solve_is_limited() {
    // Uniform pressure forcing accelerates the core. The no-slip wall
    // retards the first layer. The old gradient is zero everywhere.
    let y = std::array::from_fn(|j| j as f64 * DX);
    let mut f = duct(1, &y, [0.; NY], [K; NY], 0.01, 2000. * RHO);
    f.enable_quadratic_stress().unwrap();
    f.advance(0.01, 1e-9, || false).unwrap();
    let s = f.xy_shear([4, 1, 0]).unwrap();
    assert!(s.du_dy_s > 1.);
    assert!((s.modeled_pa - RHO * K).abs() < 1e-12);
    assert_eq!(f.quadratic_report().unwrap().limited_cells, 0);
    check_work(&f, 2);
}

#[test]
fn mixed_gradients_preserve_the_commutator_on_saturated_rows() {
    let y = std::array::from_fn(|j| j as f64 * DX);
    let u = std::array::from_fn(|j| alternating(j) + 0.01 * j as f64);
    let mut f = duct(4, &y, u, [K; NY], NU, 0.);
    // A discrete streamfunction gives spanwise variation at zero divergence.
    // The two slopes of W generate a nonzero XY quadratic correction.
    let psi = |i: usize, k: usize| 0.001 * i as f64 * [0., 1., 0., -1.][k % 4];
    f.initialize_velocity(1e-10, |axis, [i, j, k]| match axis {
        Axis::X => u[j] + (psi(i, k + 1) - psi(i, k)) / DZ,
        Axis::Y => 0.,
        Axis::Z => 0.05 * i as f64 + 0.025 * j as f64 - (psi(i + 1, k) - psi(i, k)) / DX,
    })
    .unwrap();
    f.enable_quadratic_stress().unwrap();
    f.advance(DT, 1e-10, || false).unwrap();
    check_work(&f, 2);
    let q = f.quadratic_report().unwrap();
    assert!(q.absolute_work_j > 1e-12);
    assert!(q.frozen_loss_j.abs() <= 2e-12 * q.absolute_work_j);
    for k in 0..4 {
        for j in 3..NY - 2 {
            let s = f.xy_shear([4, j, k]).unwrap();
            let dissipative = RHO * s.nu_t_m2_s * (s.du_dy_s + s.dv_dx_s);
            assert!((s.modeled_pa.abs() - RHO * K).abs() < 1e-12);
            assert!((s.modeled_pa - dissipative).abs() > 1e-6);
        }
    }
}

fn transverse(nz: usize, along_x: bool) -> Flow {
    let height = if along_x { XZ_HEIGHT } else { DX };
    let y = std::array::from_fn(|j| j as f64 * height);
    let mut f = duct(nz, &y, [0.; NY], [K; NY], NU, 0.);
    f.initialize_velocity(1e-10, |a, [i, j, _]| {
        if a == Axis::Z {
            alternating(if along_x { i } else { j })
        } else {
            0.
        }
    })
    .unwrap();
    f.enable_quadratic_stress().unwrap();
    f.advance(DT, 1e-10, || false).unwrap();
    f
}

fn transverse_pair(along_x: bool) -> [Flow; 2] {
    // Cloning a single periodic plane must count each physical row once.
    let flows = [1, 4].map(|nz| transverse(nz, along_x));
    let single = flows[0].quadratic_report().unwrap().limited_edges;
    let repeated = flows[1].quadratic_report().unwrap().limited_edges;
    assert_eq!(repeated, single.map(|count| count * 4));
    flows
}

#[test]
fn yz_shear_recovered_from_the_spanwise_momentum_update() {
    for f in transverse_pair(false) {
        // W is independent of Z. Its advection and pressure force vanish
        // and only the YZ rows transfer W between adjacent layers.
        let w = |j| f.velocity(Axis::Z)[NX * j + NX / 2];
        let mut shear = 2. * NU * w(0) / DX;
        for j in 1..NY {
            shear += (w(j - 1) - alternating(j - 1)) * DX / DT;
            let modeled = shear - NU * (w(j) - w(j - 1)) / DX;
            assert!(modeled.abs() <= K + 1e-10);
            if (3..NY - 2).contains(&j) {
                assert!((modeled - K.copysign(w(j) - w(j - 1))).abs() < 1e-10);
            }
        }
        check_work(&f, 0);
    }
}

#[test]
fn xz_shear_recovered_from_whole_column_impulses_and_wall_reactions() {
    for f in transverse_pair(true) {
        // Sum across Y to cancel the internal implicit YZ stresses.
        // The end XZ slope vanishes, so only the two molecular wall
        // reactions and the interior XZ stresses change each column's W.
        let mut integrated = 0.;
        for i in 0..NX - 1 {
            let w = |j| f.velocity(Axis::Z)[NX * j + i];
            let change = (0..NY)
                .map(|j| XZ_HEIGHT * (w(j) - alternating(i)) / DT)
                .sum::<f64>();
            let walls = 2. * NU * (w(0) + w(NY - 1)) / XZ_HEIGHT;
            integrated += DX * (change + walls);
            let slope = (alternating(i + 1) - alternating(i)) / DX;
            let modeled = integrated / (NY as f64 * XZ_HEIGHT) - NU * slope;
            assert!(modeled.abs() <= K + 1e-10);
            if (2..NX - 2).contains(&i) {
                assert!((modeled - K.copysign(slope)).abs() < 1e-10);
            }
        }
        check_work(&f, 1);
    }
}
