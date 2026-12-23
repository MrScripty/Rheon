use crate::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, RefinedCutCells, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use std::f64::consts::TAU;

const N: usize = 8;
const H: f64 = 1. / N as f64;
const MU: f64 = 1. / 256.;
const LIMIT: usize = 8 << 20;

// Purely tangential, divergence free and constant in X. The true interface
// shear is zero. Y and Z transports cancel on the centered MAC stencil.
fn wave(h: f64) -> impl Fn(Axis, [f64; 3]) -> f64 {
    let a = 0.5 * TAU * h;
    move |axis, [_, y, z]| {
        let speed = (a.sin() / a) * (TAU * (y + z) + 0.37).sin();
        match axis {
            Axis::X => 0.,
            Axis::Y => speed,
            Axis::Z => -speed,
        }
    }
}

// Fourier response of the interface. At a fine axial offset ±H/4 the
// two cell averages have a relative phase ±theta/4. A centered slope
// gives the coarse interpolant a quadrature component of ±sin(theta)/4.
// Summing both planes and tangents cancels the halves from averaging
// squared sinusoids and from the even/odd split.
fn predicted_loss(midpoint: f64) -> f64 {
    let theta = TAU * H;
    let a = theta / 4.;
    let fine = a.sin() / a;
    let coarse = (2. * a).sin() / (2. * a);
    let square = |gain: f64| {
        (coarse * gain - fine * a.cos()).powi(2)
            + (coarse * gain * theta.sin() / 4. - fine * a.sin()).powi(2)
    };
    MU * (square(1.) + square(midpoint)) / (0.75 * H)
}

fn measured_loss(cubic: bool) -> f64 {
    let fluid = MaterialProperties::new(1., MU).unwrap();
    let mut parent = VoxelMaterialSimulation::new_with_physics(
        GridGeometry::new([N as u64; 3], [H; 3], [0.; 3]).unwrap(),
        MaterialPair::new(fluid, fluid),
        &[1.; N * N * N],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 500,
            },
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
    )
    .unwrap();
    parent.initialize_periodic_velocity(wave(H)).unwrap();
    let mut flow =
        RefinedCutCells::new_periodic(parent, [N / 4, 0, 0], [3 * N / 4, N, N], 0, wave(0.5 * H))
            .unwrap();
    flow.enable_two_way();
    flow.enable_viscous_coupling().unwrap();
    if cubic {
        flow.enable_cubic_interface_shear().unwrap();
    }
    let (step, energy) = flow
        .step_with_periodic_energy(1. / 4096., |_| false)
        .unwrap();
    let viscous = step.interface_viscosity.unwrap();
    assert!(viscous.kinetic_after_j < viscous.kinetic_before_j);
    assert!(viscous.work_error_w <= viscous.work_budget_w);
    assert!(viscous.identity_error_j <= viscous.arithmetic_budget_j);
    for (a, b) in energy
        .transported
        .momentum_ns
        .into_iter()
        .zip(energy.diffused.momentum_ns)
    {
        assert!((a - b).abs() < 1e-14);
    }
    viscous.shear_dissipation_w
}

#[test]
fn midpoint_response_across_both_periodic_seams() {
    let linear = measured_loss(false);
    let cubic = measured_loss(true);
    let cosine = (0.5 * TAU * H).cos();
    assert!(
        (linear - predicted_loss(cosine)).abs() < 1e-14,
        "{linear:e}"
    );
    // Cubic half-step frequency response in terms of the linear response.
    let gain = cosine * (3. - cosine * cosine) * 0.5;
    assert!((cubic - predicted_loss(gain)).abs() < 1e-14, "{cubic:e}");
    assert!(cubic < 0.2 * linear);
}
