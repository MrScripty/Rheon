//! Hold the physical box, flow, forcing, time step, depth and alignment
//! fixed while refining the tangential axes together with the normal.
use super::*;
use crate::voxel_material::viscosity::cut::reconstruction::alignment::plate_grid;

fn run(n: usize, steps: usize) -> (f64, f64, f64, f64) {
    let wet = 1.;
    let limit = 2_000_000_000;
    let depth = Some(1. / 64.);
    let make = || plate_grid(n, n, 1. - wet, limit);
    let p = Plate::from_states(make(), make(), 32, false, depth, limit);
    let result = compact_on(p, n, wet, steps, depth, false);
    eprintln!(
        "DENSITY {n},{wet},{steps},{},{},{},{}",
        result.0, result.1, result.2, result.3
    );
    result
}

#[test]
#[ignore = "full 3D mesh refinement against the manufactured transient flow"]
fn all_axis_density_sweep() {
    // The exact force, impulse and velocity norm are independent of the grid.
    // A near-zero endpoint error can come from cancellation with the last
    // source increment, so only require convergence of the integrated load
    // and velocity here.
    let mut previous = (f64::INFINITY, f64::INFINITY);
    for n in [16, 24, 32, 48, 64] {
        let (load, norm, end, pre) = run(n, 48);
        assert!(load.abs() < previous.0 && norm < previous.1, "grid {n}");
        assert!(end > pre && end.is_finite() && pre.is_finite());
        previous = (load.abs(), norm);
    }
    assert!(previous.0 < 0.15 && previous.1 < 0.02);
}

#[test]
#[ignore = "three fine CPU grids through 128 cubed with a common smaller time step"]
fn fine_density_sweep() {
    // The 64^3 overlap also checks sensitivity to halving the time step.
    std::thread::scope(|scope| {
        let cases = [64, 96, 128].map(|n| scope.spawn(move || run(n, 96)));
        let mut previous = (f64::INFINITY, f64::INFINITY);
        for case in cases {
            let (load, norm, end, pre) = case.join().unwrap();
            assert!(load.is_finite() && norm.is_finite() && pre.is_finite() && end.is_finite());
            assert!(load.abs() < previous.0 && norm < previous.1);
            previous = (load.abs(), norm);
        }
        assert!(previous.0 < 0.07 && previous.1 < 0.01);
    });
}

#[test]
fn tiny_plate_response_scales_with_velocity() {
    // This exercises the mixed strain, uncovered wall fractions, torque
    // and interval diagnostics together, including a second step from
    // stored subnormal velocities. Quadratic energy is below f64 range.
    let solve = |amplitude: f64| {
        let mut plate = Plate::new(16, 1., 8, false, Some(1. / 64.));
        let mut balance = Balance::default();
        let upper = UpperFluid::new(&plate.trial, false);
        upper.accelerate(&mut plate.trial, amplitude, &mut balance);
        for _ in 0..2 {
            let r = plate.advance(0.0005);
            assert!(r.cut_wall_shear.unwrap().y_plus.is_some());
            assert!(r.identity_error <= r.arithmetic_budget);
        }
        plate.central()
    };
    let (force, endpoint) = solve(1.);
    let amplitude = f64::MIN_POSITIVE;
    let (actual, end) = solve(amplitude);
    assert!(actual > 0. && end > 0.);
    assert!((actual / amplitude - force).abs() < 1e-10);
    assert!((end / amplitude - endpoint).abs() < 1e-10);
}
