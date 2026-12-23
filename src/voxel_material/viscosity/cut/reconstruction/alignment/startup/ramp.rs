//! Exercise the actual wall and bulk scatter on the uniform-flow control
//! in tools/bracket_layer.py. A manufactured acceleration changes only
//! the far-field speed. The evolution of wall-normal structure is viscous.
use super::{Axis, LIMIT, MaterialViscosityWorkspace, empty_plate, impose_profile, traction};
use crate::voxel_material::{MaterialPair, MaterialProperties};

const DT: f64 = 0.001;
const SPEED: f64 = 0.1;

fn speed(t: f64) -> f64 {
    let s = (t / 0.006).min(1.);
    SPEED * s * s * (3. - 2. * s)
}

fn means(n: usize, wet: f64, planar: bool) -> [f64; 2] {
    let mut state = empty_plate(n, 1. - wet);
    let fluid = MaterialProperties::new(1., 0.001).unwrap();
    state.materials = MaterialPair::new(fluid, fluid);
    state.planar_wall_traction = planar;
    let grid = state.geometry().clone();
    let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
    let mut column = vec![0.; n / 2];
    let mut result = [0.; 2];
    for interval in 0..12 {
        let time = interval as f64 * DT;
        // Simpson's rule is exact because no step crosses the ramp end.
        let a = speed(time);
        let b = speed(time + DT);
        let mean = (a + 4. * speed(time + 0.5 * DT) + b) / 6.;
        for value in &mut column {
            *value += mean - a;
        }
        impose_profile(&mut state, &column);
        let shear = traction(&state);
        let report = workspace.apply(&mut state, DT, || false).unwrap();
        assert!(report.work_error <= report.work_budget);
        assert!(report.identity_error <= report.arithmetic_budget);
        let mut lost = 0.;
        let mut energy = 0.;
        for (i, v) in column.iter_mut().enumerate() {
            let p = [8, n / 2 + i, 8];
            let after = state.velocity[0][grid.face_unchecked(Axis::X, p)];
            let mass = if i == 0 { wet } else { 1. } / n as f64;
            lost += mass * (*v - after);
            energy += mass * (after * after - *v * *v);
            // Restore the accepted end velocity after the viscous update.
            *v = after + (b - mean);
        }
        assert!((lost - DT * shear).abs() < 1e-14 && energy <= 0.);
        result[interval / 6] += shear / 6.;
    }
    result
}

// Expected Pa from the separate unit-area rows in bracket_layer.Column.
// This is a dimensional-reduction check. The analytical Stokes solution
// measures the discretization error, which can be much larger.
fn check(n: usize, wet: f64, planar: bool, expected: [f64; 2]) {
    let observed = means(n, wet, planar);
    for (value, target) in observed.into_iter().zip(expected) {
        assert!(
            (value - target).abs() < 1e-12,
            "n={n} wet={wet} planar={planar} measured={value:e} reduced={target:e}"
        );
    }
}

#[test]
fn integrated_ramp_recovers_the_reduced_viscous_column() {
    check(16, 0.25, false, [0.001066183433265, 0.002129335894288]);
    check(16, 0.25, true, [0.001979068052174, 0.003946328490473]);
}

#[test]
#[ignore = "bracket underside and cap positions at two normal resolutions"]
fn bracket_layer_at_fixed_and_changing_alignment() {
    for (n, wet, full, planar) in [
        (
            96,
            0.16,
            [0.007140421169151, 0.013501863330458],
            [0.011373018216216, 0.020419089681435],
        ),
        (
            96,
            0.88,
            [0.003447970621931, 0.006717010202002],
            [0.013453000024370, 0.023791481126467],
        ),
        (
            128,
            0.16,
            [0.009387948388118, 0.017043786772484],
            [0.014760932234738, 0.024531460006755],
        ),
        (
            128,
            0.88,
            [0.004566882635232, 0.008734461406088],
            [0.017397228432152, 0.028131740025571],
        ),
        (
            128,
            0.84,
            [0.004701029674447, 0.008978529480391],
            [0.017903388349698, 0.028949452185606],
        ),
    ] {
        check(n, wet, false, full);
        check(n, wet, true, planar);
    }
}
