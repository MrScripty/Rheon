//! Check the public SST point against an analytic solenoidal MAC field.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredSstSimulation as Flow, Profile},
        sst,
    },
};

const NX: usize = 6;
const NY: usize = 5;
const NZ: usize = 4;
const DX: f64 = 0.125;
const DZ: f64 = 0.25;
const Y: [f64; NY + 1] = [0., 0.0625, 0.1875, 0.375, 0.5, 1.];
const MODE: [f64; NZ] = [0., 1., 0., -1.];

fn centre(j: usize) -> f64 {
    0.5 * (Y[j] + Y[j + 1])
}

// Add the discrete curl of ψ = x² y(1−y) to a Y,Z-dependent through-flow.
// The face differences below are exact for this quadratic streamfunction.
fn speed(axis: Axis, [i, j, k]: [usize; 3]) -> f64 {
    let x = DX * i as f64;
    match axis {
        Axis::X => 0.75 + centre(j) / 8. + MODE[k] / 4. + x * x * (1. - 2. * centre(j)),
        Axis::Y => -(2. * x + DX) * Y[j] * (1. - Y[j]),
        Axis::Z => 0.5 * x - centre(j),
    }
}

fn flow(overflow: bool) -> Flow {
    let u: [_; NY * NZ] = std::array::from_fn(|p| {
        if overflow {
            f64::MAX
        } else {
            speed(Axis::X, [0, p % NY, p / NY])
        }
    });
    let q: [_; NY * NZ] = std::array::from_fn(|p| SstInflow {
        k: (2. + centre(p % NY) + MODE[p / NY]) / 128.,
        omega: 8. + 2. * centre(p % NY) - MODE[p / NY],
    });
    let mut f = Flow::new(
        Duct {
            nx: NX,
            nz: NZ,
            dx: DX,
            dz: DZ,
            y: &Y,
            fluid: MaterialProperties::new(1.5, 0.00015).unwrap(),
            free_lid: true,
            developed: false,
            backflow: q[0],
        },
        Profile {
            u: &u,
            v: &[0.; (NY + 1) * NZ],
            w: &[0.; NY * NZ],
            scalars: &q,
            pressure_drop_per_m: 0.,
        },
        2 << 20,
    )
    .unwrap();
    if !overflow {
        f.initialize_velocity(0., speed).unwrap();
    }
    f
}

#[test]
fn graded_mac_gradients_recover_the_curl_and_periodic_derivatives() {
    let f = flow(false);
    let [i, j, k] = [2, 2, 0];
    let p: sst::SstPoint = f.sst_point([i, j, k]).unwrap();
    let x = DX * i as f64;
    let y = centre(j);
    assert_eq!(p.density, 1.5);
    assert_eq!(p.nu, 0.00015 / 1.5);
    assert_eq!(p.wall_distance, y);
    assert_eq!(p.k, (2. + y) / 128.);
    assert_eq!(p.omega, 8. + 2. * y);
    assert_eq!(p.grad_k, [0., 1. / 128., 1. / (128. * DZ)]);
    assert_eq!(p.grad_omega, [0., 2., -1. / DZ]);
    let ux = (2. * x + DX) * (1. - 2. * y);
    let uy = 0.125 - x * x - (x + DX).powi(2);
    let vx = -Y[j] * (1. - Y[j]) - Y[j + 1] * (1. - Y[j + 1]);
    assert_eq!(
        p.velocity_gradient,
        [[ux, uy, 0.25 / DZ], [vx, -ux, 0.], [0.5, -1., 0.]]
    );
    assert!(sst::evaluate(&p).unwrap().nu_t > 0.);
    let lid = f.sst_point([NX - 1, NY - 1, NZ - 1]).unwrap();
    assert_eq!(lid.wall_distance, centre(NY - 1));
    assert_eq!(lid.grad_k[1], 0.5 / 128.);
}

#[test]
fn reads_follow_only_accepted_fields_and_leave_the_next_step_identical() {
    let [mut observed, mut reference] = [false; 2].map(flow);
    let bytes = observed.allocated_bytes();
    let cell = [2, 2, 1];
    let c = cell[0] + NX * (cell[1] + NY * cell[2]);
    let initial = observed.sst_point(cell).unwrap();
    let dt = 0.001;
    for _ in 0..2 {
        let r = reference.advance(dt, 1e-10, || false).unwrap();
        assert_eq!(observed.advance(dt, 1e-10, || false).unwrap(), r);
        let p = observed.sst_point(cell).unwrap();
        assert_ne!(p.k, initial.k);
        assert_eq!(p.k, reference.turbulence()[0][c]);
        assert_eq!(p.omega, reference.turbulence()[1][c]);
        let face = c + cell[1] + NY * cell[2];
        let u = reference.velocity(Axis::X);
        assert_eq!(p.velocity_gradient[0][0], (u[face + 1] - u[face]) / DX);
        assert!(matches!(
            observed.advance(1., 1e-10, || false),
            Err(Error::Courant { .. })
        ));
        let after = observed.sst_point(cell).unwrap();
        assert_eq!(after.k, p.k);
        assert_eq!(after.omega, p.omega);
        assert_eq!(after.velocity_gradient, p.velocity_gradient);
        assert_eq!(after.grad_k, p.grad_k);
        assert_eq!(after.grad_omega, p.grad_omega);
        assert_eq!(observed.report(), Some(r));
        assert_eq!(observed.allocated_bytes(), bytes);
    }
}

#[test]
fn invalid_indices_and_unrepresentable_gradients_return_errors() {
    let f = flow(true);
    for p in [[NX, 0, 0], [0, NY, 0], [0, 0, NZ], [usize::MAX; 3]] {
        assert_eq!(f.sst_point(p).unwrap_err(), Error::InvalidSettings);
    }
    assert_eq!(
        f.sst_point([0, 0, 0]).unwrap_err(),
        Error::ArithmeticFailure
    );
}
