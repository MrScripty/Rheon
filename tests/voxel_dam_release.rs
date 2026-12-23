//! Initial acceleration of the 0.30 m square water column in the empty 3D dam.
//! The analytical solution has uniform atmospheric pressure outside the water.
//! Rheon has finite-density air in a closed tank, so refinement need not drive
//! differences to zero. No comparison with the later moving surface is implied.

use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        GeometricTank, MaterialPair, MaterialProperties, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialState,
    },
};
use std::f64::consts::PI;

const G: f64 = 9.81;
const L: f64 = 0.30;
const DT: f64 = 1. / 180.;
// Coordinates in sixths of L. Keep the rapidly varying toe (6, 0) out
// of the comparison. Center, two walls and four interior quadrants.
const PROBES: [[usize; 2]; 7] = [[3, 3], [0, 3], [3, 0], [1, 1], [5, 1], [1, 5], [5, 5]];

// With X=x/L, Y=y/L, P=p/(rho g L), incompressibility at rest gives
// Laplace(P)=0. The back and floor require P_X(0,Y)=0 and P_Y(X,0)=-1.
// On the released side and free top P=0. Subtract the harmonic correction
// to 1-Y which takes value 1-Y at X=1. Its cosine coefficients are
// 2 integral_0^1 (1-Y) cos(kY) dY = 2/k² at k=(n+1/2)pi.
// Differentiate termwise to get a/g=(-P_X,-1-P_Y). The hyperbolic ratios
// decay at least as fast as 2 exp(-k/6) over these probes.
fn ideal([i, j]: [usize; 2]) -> [f64; 3] {
    let (x, y) = (i as f64 / 6., j as f64 / 6.);
    let (mut ax, mut ay, mut p) = (0., 0., 1. - y);
    for n in 0..96 {
        let k = (n as f64 + 0.5) * PI;
        let (sin, cos) = (k * y).sin_cos();
        let c = 2. / (k * k.cosh());
        ax += c * cos * (k * x).sinh();
        ay -= c * sin * (k * x).cosh();
        p -= c * cos * (k * x).cosh() / k;
    }
    [ax, ay, p]
}

#[test]
fn the_ideal_vertical_acceleration_obeys_reflection_symmetry() {
    // w=-ay/g is harmonic, zero at the floor and one on the released side,
    // with homogeneous Neumann data at the back and top. The reflected
    // complement 1-w(1-Y,1-X) solves the same problem. In particular,
    // w=1/2 on X+Y=1, including the center.
    for i in 1..6 {
        for j in 1..6 {
            let combined = ideal([i, j])[1] + ideal([6 - j, 6 - i])[1];
            assert!((combined + 1.).abs() < 1e-13);
        }
    }
}

// Sample staggered velocities and cell pressure at a fixed vertex of the
// water cross section. Reflect tangential velocity evenly at a slip wall.
// At the floor use the known pressure derivative to reach the wall.
fn sample(s: &VoxelMaterialState, [i, j]: [usize; 2]) -> [f64; 3] {
    let grid = s.geometry();
    let [nx, _, nz] = grid.counts();
    let [x, y, z] = [i * nx / 24, j * nx / 24, nz / 2];
    let (xl, yl) = (x.saturating_sub(1), y.saturating_sub(1));
    let speed = |axis, u, v| {
        let face = |k| s.velocity(axis)[grid.face_index(axis, [u, v, k]).unwrap()];
        0.5 * (face(z - 1) + face(z))
    };
    let pressure = |u, v| {
        let cell = |k| s.pressure().unwrap()[grid.cell_index([u, v, k]).unwrap()];
        0.5 * (cell(z - 1) + cell(z))
    };
    let ax = (speed(Axis::X, x, yl) + speed(Axis::X, x, y)) / (2. * s.time() * G);
    let ay = (speed(Axis::Y, xl, y) + speed(Axis::Y, x, y)) / (2. * s.time() * G);
    let average = (pressure(xl, yl) + pressure(xl, y) + pressure(x, yl) + pressure(x, y)) / 4.;
    let floor = if y == 0 {
        grid.spacing()[1] / (2. * L)
    } else {
        0.
    };
    [
        ax,
        ay,
        average / (s.materials().liquid().density() * G * L) + floor,
    ]
}

fn check(nx: usize, pair: MaterialPair) -> [f64; 2] {
    let grid = GridGeometry::at_cell_density(
        [nx as u64, nx as u64 / 2, nx as u64 / 3],
        (nx * 5 / 6) as u32,
        [0.; 3],
    )
    .unwrap();
    let fraction = (0..grid.cell_len())
        .map(|i| f64::from(i % nx < nx / 4 && i / nx % (nx / 2) < nx / 4))
        .collect::<Vec<_>>();
    let config = VoxelMaterialConfig {
        gravity: [0., -G, 0.],
        memory_limit: 512 << 20,
        pressure: PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 1e-14,
            divergence_limit: 1e-7,
            max_iterations: 1600,
        },
    };
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        pair,
        &fraction,
        config,
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    tank.step(DT, |_| false).unwrap();
    let state = tank.state();
    assert_eq!(state.time(), DT);
    assert_eq!(state.liquid_fraction(), fraction);
    let (mut err_a, mut err_p) = (0., 0.);
    eprintln!("nx={nx} gas density {} kg/m³", pair.gas().density());
    // Compare pressure differences because the sealed solver sets a gauge.
    let reference = sample(state, PROBES[0])[2] - ideal(PROBES[0])[2];
    for probe in PROBES {
        let [ax, ay, p] = sample(state, probe);
        let [u, v, q] = ideal(probe);
        let accel = (ax - u).hypot(ay - v);
        let dp = p - reference - q;
        eprintln!(
            "{probe:?} a=({:.6},{:.6}) ideal=({:.6},{:.6}) error/g={:.6} dp/(rho*g*L)={:.6}",
            G * ax,
            G * ay,
            G * u,
            G * v,
            accel,
            dp
        );
        assert!(
            accel < 0.035 && dp.abs() < 0.01,
            "probe {probe:?} on grid {nx}"
        );
        err_a += accel * accel;
        err_p += dp * dp;
    }
    let n = PROBES.len() as f64;
    [(err_a / n).sqrt(), (err_p / (n - 1.)).sqrt()]
}

#[test]
fn gravity_accelerates_the_core_and_the_slip_walls_on_release() {
    let pair = MaterialPair::water_air();
    let errors = [24, 48, 72].map(|nx| check(nx, pair));
    eprintln!("RMS (acceleration/g, pressure/(rho*g*L)): {errors:?}");
    for (coarse, fine) in errors.iter().zip(&errors[1..]) {
        assert!(fine[0] < coarse[0] && fine[1] < coarse[1]);
    }
    assert!(errors[2][0] < 0.004 && errors[2][1] < 0.0015);
    // Reducing gas inertia should bring this fixed-grid comparison
    // closer to the zero external pressure limit. The gas remains occupied.
    let gas = MaterialProperties::new(pair.gas().density() / 10., pair.gas().viscosity()).unwrap();
    let light = check(72, MaterialPair::new(pair.liquid(), gas));
    eprintln!("Reduced gas density RMS {light:?}");
    assert!(light[0] < errors[2][0] && light[1] < errors[2][1]);
}
