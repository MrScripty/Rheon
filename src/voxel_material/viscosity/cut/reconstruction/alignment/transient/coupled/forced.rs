//! Match the compact solution at fixed physical depth. The strip solve
//! receives the time-varying parent source at both collocation nodes.
//! The full MAC update still supplies the entire external impulse once.
use super::*;
use crate::voxel_material::viscosity::cut::reconstruction::alignment::plate_grid;

pub(super) struct Stages<'a> {
    field: &'a [Vec<f64>; 3],
    factors: [f64; 2],
}

impl<'a> Stages<'a> {
    pub(super) fn new(field: &'a [Vec<f64>; 3], step: usize, dt: f64, exact: f64) -> Self {
        let factors = [1. / 3., 1.].map(|node| dt * (-RATE * (step as f64 + node) * dt).exp());
        // Correct quadrature by a common shift. This preserves the stage
        // difference while matching the integrated impulse of the control.
        let shift = exact - (0.75 * factors[0] + 0.25 * factors[1]);
        Self {
            field,
            factors: factors.map(|f| f + shift),
        }
    }

    pub(super) fn increments(&self, d: usize, f: usize) -> [f64; 2] {
        self.factors.map(|a| a * self.field[d][f])
    }
}

pub(super) fn sources(state: &VoxelMaterialState, faces: &[Vec<Face>; 3]) -> [Vec<f64>; 3] {
    Axis::ALL.map(|axis| {
        let mut values = vec![0.; state.velocity(axis).len()];
        for f in &faces[axis.index()] {
            values[f.index] = f.source;
        }
        values
    })
}

fn run(n: usize, lateral: usize, wet: f64, steps: usize, average: bool) -> (f64, f64, f64, f64) {
    let limit = 2_000_000_000;
    let depth = Some(1. / 64.);
    let make = || plate_grid(n, lateral, 1. - wet, limit);
    let p = Plate::from_states(make(), make(), 32, false, depth, limit);
    drive(p, n, wet, steps, depth, average, true)
}

#[test]
fn adjusted_stage_quadrature_preserves_exact_source() {
    let field = [vec![1.], vec![-3.5], vec![0.]];
    for steps in [1, 8, 24, 48, 96] {
        let dt = END / steps as f64;
        let mut total = 0.;
        for step in 0..steps {
            let exact = (-RATE * step as f64 * dt).exp() * (-(-RATE * dt).exp_m1()) / RATE;
            let stages = Stages::new(&field, step, dt, exact);
            let [a, b] = stages.increments(1, 0);
            assert!(a < b && b < 0.);
            assert!((0.75 * a + 0.25 * b + 3.5 * exact).abs() < 8. * f64::EPSILON * exact);
            assert_eq!(stages.increments(2, 0), [0.; 2]);
            total += 0.75 * a + 0.25 * b;
        }
        assert!((total + 3.5 * (-(-RATE * END).exp_m1()) / RATE).abs() < 1e-15);
    }
}

#[test]
fn staged_compact_plate_and_split_control() {
    for wet in [0.16, 1.] {
        let split = compact_at(32, wet, 8, Some(1. / 64.), false);
        let forced = run(32, 16, wet, 8, false);
        // The final full-grid kick has identical shear response. The
        // profile immediately before it must account for the timing change.
        assert!(((split.2 - split.3) - (forced.2 - forced.3)).abs() < 1e-11);
        if wet == 1. {
            assert!(forced.2.abs() < split.2.abs());
        }
        assert!(forced.0.abs() < 0.5 && forced.1 < 0.11);
    }
}

fn cubic<const N: usize>(grids: [usize; N], steps: usize) {
    std::thread::scope(|scope| {
        let runs = grids.map(|n| scope.spawn(move || run(n, n, 1., steps, false)));
        let mut previous = (f64::INFINITY, f64::INFINITY);
        for (n, case) in grids.into_iter().zip(runs).rev() {
            let (impulse, velocity, end, _) = case.join().unwrap();
            assert!(
                impulse.abs() < previous.0 && velocity < previous.1,
                "grid {n}"
            );
            previous = (impulse.abs(), velocity);
            if n >= 64 {
                assert!(end.abs() < 0.15 && velocity < 0.02 && impulse.abs() < 0.15);
            }
            if n == 128 {
                assert!(end.abs() < 0.1 && velocity < 0.01 && impulse.abs() < 0.07);
            }
        }
    });
}

#[test]
#[ignore = "fine cubic grids with forcing inside the implicit wall stages"]
fn fine_stage_sweep() {
    cubic([128, 96, 64], 96);
}

#[test]
#[ignore = "coarse cubic grids with forcing inside the implicit wall stages"]
fn coarse_stage_sweep() {
    cubic([64, 48, 32, 24, 16], 48);
}

#[test]
#[ignore = "fixed tangential spacing with forcing inside the implicit wall stages"]
fn normal_stage_sweep() {
    std::thread::scope(|scope| {
        for n in [64, 96, 128] {
            for wet in [0.16, 0.88, 1.] {
                scope.spawn(move || {
                    let point = run(n, 16, wet, 24, false);
                    let mean = run(n, 16, wet, 24, true);
                    assert!(((point.2 - point.3) - (mean.2 - mean.3)).abs() < 1e-11);
                    for (load, norm, end, _) in [point, mean] {
                        assert!(load.abs() < 0.2 && norm < 0.04 && end.abs() < 0.2);
                    }
                });
            }
        }
    });
}
