//! Exercise the same signed multi-axis update as the single-grid owner.
//! Keep every velocity and profile between intervals. Only the body
//! acceleration is prescribed. No projection or transport in this test.
use super::super::{AREA, central_square};
use super::*;
use crate::voxel_material::{
    MaterialPair, MaterialProperties, ViscosityReport, viscosity::WallStrips,
};
mod balance;
mod density;
mod depth;
mod forced;
mod layers;
mod transition;
use balance::{Balance, UpperFluid};

struct Plate {
    trial: VoxelMaterialState,
    accepted: VoxelMaterialState,
    ws: MaterialViscosityWorkspace,
    wall: WallStrips,
}

impl Plate {
    fn new(n: usize, wet: f64, split: usize, ramp: bool, depth: Option<f64>) -> Self {
        let trial = empty_plate(n, 1. - wet);
        let accepted = empty_plate(n, 1. - wet);
        Self::from_states(trial, accepted, split, ramp, depth, LIMIT)
    }

    fn from_states(
        mut trial: VoxelMaterialState,
        mut accepted: VoxelMaterialState,
        split: usize,
        ramp: bool,
        depth: Option<f64>,
        limit: usize,
    ) -> Self {
        if ramp {
            let fluid = MaterialProperties::new(1., 0.001).unwrap();
            trial.materials = MaterialPair::new(fluid, fluid);
        }
        let (wall, start, next, _) = match depth {
            None => WallStrips::new(&trial, false, split, limit),
            Some(m) => WallStrips::to_depth(&trial, false, split, m, limit),
        }
        .unwrap();
        trial.planar_wall_traction = true;
        trial.strips = Some(next);
        accepted.strips = Some(start);
        let ws = MaterialViscosityWorkspace::new(trial.geometry(), limit).unwrap();
        Self {
            trial,
            accepted,
            ws,
            wall,
        }
    }

    fn advance(&mut self, dt: f64) -> ViscosityReport {
        self.advance_with(dt, None)
    }

    fn advance_with(&mut self, dt: f64, source: Option<forced::Stages<'_>>) -> ViscosityReport {
        // All MAC data live in trial throughout this test. The previous
        // fine history and generation are the only accepted inputs.
        if self.accepted.generation > 0 {
            std::mem::swap(&mut self.accepted.strips, &mut self.trial.strips);
        }
        let r = if let Some(source) = source {
            self.wall
                .apply_forced(
                    &mut self.ws,
                    &self.accepted,
                    &mut self.trial,
                    dt,
                    || false,
                    |_, _, _, _| {},
                    &|d, f| Ok(source.increments(d, f)),
                )
                .unwrap()
        } else {
            let r = self
                .wall
                .apply(
                    &mut self.ws,
                    &self.accepted,
                    &mut self.trial,
                    dt,
                    || false,
                    |_, _, _, _| {},
                )
                .unwrap();
            assert_eq!(r.strip_source_work_j, 0.);
            assert_eq!(r.strip_reset_work_j, 0.);
            assert_eq!(r.prescribed_work_j, 0.);
            r
        };
        assert!(r.kinetic_after - r.kinetic_before - r.prescribed_work_j <= r.arithmetic_budget);
        assert!(r.identity_error <= r.arithmetic_budget && r.identity_error < 1e-12);
        assert!(r.implicit_damping_j >= 0. && r.explicit_correction_j >= 0.);
        assert!(r.dissipation >= 0.);
        self.accepted.generation += 1;
        r
    }

    fn central(&self) -> (f64, f64) {
        let mut shear = 0.;
        let mut endpoint = 0.;
        let mut covered = 0.;
        for (item, applied) in self
            .trial
            .cut_wall_shear_pa()
            .zip(self.wall.interval_shear())
        {
            let (wall, v) = item.unwrap();
            if central_square(wall.centroid_m) {
                let a = wall.area_vector_m2[1];
                shear += applied[0] * a;
                endpoint += v[0] * a;
                covered += a;
            }
        }
        assert!((covered - AREA).abs() < 1e-13);
        (shear / AREA, endpoint / AREA)
    }
}

fn startup(n: usize, wet: f64, split: usize, steps: usize, ramp: bool) -> [f64; 3] {
    let [first, second, end, _] = startup_at(n, wet, split, steps, ramp, None);
    [first, second, end]
}

fn startup_at(
    n: usize,
    wet: f64,
    split: usize,
    steps: usize,
    ramp: bool,
    depth: Option<f64>,
) -> [f64; 4] {
    let p = Plate::new(n, wet, split, ramp, depth);
    startup_on(p, n, wet, split, steps, ramp, depth)
}

fn startup_on(
    mut p: Plate,
    n: usize,
    wet: f64,
    split: usize,
    steps: usize,
    ramp: bool,
    depth: Option<f64>,
) -> [f64; 4] {
    let mut balance = Balance::default();
    let fluid = UpperFluid::new(&p.trial, ramp);
    let dt = if ramp { 0.012 } else { END } / steps as f64;
    if !ramp {
        fluid.accelerate(&mut p.trial, 1., &mut balance);
    }
    let mut result = [0.; 4];
    let speed = |t: f64| {
        let s = (t / 0.006).min(1.);
        if ramp {
            0.1 * s * s * (3. - 2. * s)
        } else {
            0.
        }
    };
    for i in 0..steps {
        let t = i as f64 * dt;
        let a = speed(t);
        let b = speed(t + dt);
        let mean = (a + 4. * speed(t + 0.5 * dt) + b) / 6.;
        fluid.accelerate(&mut p.trial, mean - a, &mut balance);
        let normal = fluid.normal(&p.trial);
        let r = p.advance(dt);
        balance.advance(dt, &r, normal);
        fluid.accelerate(&mut p.trial, b - mean, &mut balance);
        let (applied, endpoint) = p.central();
        result[usize::from(ramp && i >= steps / 2)] += applied * dt;
        result[2] = endpoint;
        if ramp && i + 1 == steps / 2 {
            result[3] = endpoint;
        }
    }
    let residual = balance.finish(fluid.momentum(&p.trial));
    let scale = 0.1 * (0.001 / (std::f64::consts::PI * 0.006)).sqrt();
    let tau = MU / (std::f64::consts::PI * MU / RHO * END).sqrt();
    let errors = if ramp {
        [
            result[0] / (0.006 * scale * 48. / 35.) - 1.,
            result[1] / (0.006 * scale * 64. * (2. - 2_f64.sqrt()) / 35.) - 1.,
            // Integral of 6s(1-s)/sqrt(2-s) for s in [0,1].
            result[2] / (scale * 12. * (6. - 4. * 2_f64.sqrt()) / 5.) - 1.,
            // Integral of 6s sqrt(1-s) for s in [0,1].
            result[3] / (scale * 8. / 5.) - 1.,
        ]
    } else {
        [
            result[0] / (2. * END * tau) - 1.,
            0.,
            result[2] / tau - 1.,
            0.,
        ]
    };
    let case = if ramp { "ramp" } else { "impulse" };
    eprintln!(
        "COUPLED {case},{n},{wet},{split},{steps},{},{},{},{},{},{},{},{},{},{},{},{},{residual},{}",
        result[0],
        result[1],
        result[2],
        errors[0],
        errors[1],
        errors[2],
        balance.loss,
        balance.damping,
        balance.work_error,
        depth.unwrap_or(0.),
        result[3],
        errors[3],
        balance.impulse[0],
    );
    errors
}

#[test]
fn finite_plate_with_shallow_cuts() {
    for wet in [1. / 256., 0.5, 1.] {
        let [ramp, hold, end] = startup(16, wet, 16, 12, true);
        assert!(ramp.abs() < 0.35 && hold.abs() < 0.15 && end.abs() < 0.17);
        let [impulse, _, end] = startup(16, wet, 16, 12, false);
        assert!(impulse.abs() < 0.012 && end.abs() < 0.003);
    }
}

#[test]
#[ignore = "finite plate with all tangential components at normal spacings 1/64 and 1/128 m"]
fn finite_plate_without_symmetry_reset() {
    for n in [64, 128] {
        for wet in [1. / 256., 1. / 64., 0.16, 0.88, 1.] {
            let (impulse, velocity) = compact(n, wet, 24);
            let (load_limit, speed_limit) = if n == 64 {
                (0.15, 0.02)
            } else {
                (0.065, 0.012)
            };
            assert!(impulse.abs() < load_limit && velocity < speed_limit);
            for steps in [12, 24] {
                let [ramp, hold, end] = startup(n, wet, 32, steps, true);
                assert!(ramp.abs() < 0.04 && hold.abs() < 0.05 && end.abs() < 0.08);
                let [impulse, _, end] = startup(n, wet, 32, 4 * steps, false);
                assert!(impulse.abs() < 0.08 && end.abs() < 0.12);
            }
        }
    }
}

// Exercise mixed derivatives and the edge of the strip region with the
// same compact divergence-free field and force as the planar comparison.
// Include the reaction at constrained normal faces separately.
fn compact(n: usize, wet: f64, steps: usize) -> (f64, f64) {
    let (load, velocity, ..) = compact_at(n, wet, steps, None, false);
    (load, velocity)
}

fn endpoint_force(state: &VoxelMaterialState) -> f64 {
    state
        .cut_wall_shear_pa()
        .map(|item| {
            let (w, v) = item.unwrap();
            let [x, y, z] = w.area_vector_m2;
            x.hypot(y).hypot(z) * v[0]
        })
        .sum()
}

fn compact_at(
    n: usize,
    wet: f64,
    steps: usize,
    depth: Option<f64>,
    average: bool,
) -> (f64, f64, f64, f64) {
    let p = Plate::new(n, wet, 32, false, depth);
    compact_on(p, n, wet, steps, depth, average)
}

fn compact_on(
    p: Plate,
    n: usize,
    wet: f64,
    steps: usize,
    depth: Option<f64>,
    average: bool,
) -> (f64, f64, f64, f64) {
    drive(p, n, wet, steps, depth, average, false)
}

fn drive(
    mut p: Plate,
    n: usize,
    wet: f64,
    steps: usize,
    depth: Option<f64>,
    average: bool,
    staged: bool,
) -> (f64, f64, f64, f64) {
    let mut faces = initialize(&mut p.trial);
    if average {
        depth::wet_average(&mut p.trial, &mut faces[0]);
    }
    let field = staged.then(|| forced::sources(&p.trial, &faces));
    let mut balance = Balance::initial(&faces);
    let mut peak_momentum = 0_f64;
    let dt = END / steps as f64;
    let mut before_kick = 0.;
    for step in 0..steps {
        let normal = normal_force(&p.trial);
        let factor = (-RATE * step as f64 * dt).exp() * (-(-RATE * dt).exp_m1()) / RATE;
        let stages = field
            .as_ref()
            .map(|src| forced::Stages::new(src, step, dt, factor));
        let report = p.advance_with(dt, stages);
        balance.advance(dt, &report, normal);
        if step + 1 == steps {
            before_kick = endpoint_force(&p.trial);
        }
        let state = &mut p.trial;
        let mut kinetic_change = 0.;
        for axis in Axis::ALL {
            let d = axis.index();
            for f in &faces[d] {
                let u = &mut state.velocity[d][f.index];
                let old = *u;
                balance.kick(d, f.mass, u, factor * f.source);
                if staged {
                    kinetic_change += 0.5 * f.mass * (*u * *u - old * old);
                }
            }
            state
                .periodic
                .copy_seam(&state.grid, axis, &mut state.velocity[d]);
        }
        if staged {
            peak_momentum = peak_momentum.max(balance.finish(momentum(state, &faces)));
            balance.check_energy(report.kinetic_after + kinetic_change);
        }
    }
    let residual = balance
        .finish(momentum(&p.trial, &faces))
        .max(peak_momentum);
    assert!(residual < 1e-13);
    let impulse = balance.impulse;
    assert!(impulse[1].hypot(impulse[2]) < 1e-13);
    let error = impulse[0] / exact_impulse() - 1.;
    let velocity = velocity_error(&p.trial, &faces);
    let force = endpoint_force(&p.trial);
    // Same target at t=END. The pre-kick force isolates the effect of the
    // last acceleration increment and is not a second accepted endpoint.
    let exact = exact_impulse() * RATE / (RATE * END).exp_m1();
    let endpoint = force / exact - 1.;
    let pre = before_kick / exact - 1.;
    if staged {
        let lateral = p.trial.geometry().counts()[0];
        assert!(balance.source_work.is_finite() && balance.reset_work.is_finite());
        if wet >= 0.5 {
            assert_ne!(balance.source_work, 0.);
            assert_ne!(balance.reset_work, 0.);
        }
        assert!(
            error.is_finite() && velocity.is_finite() && endpoint.is_finite() && pre.is_finite()
        );
        eprintln!(
            "FORCED {n},{lateral},{wet},{steps},{},{average},{error},{velocity},{endpoint},{pre},{},{force},{before_kick},{residual},{},{},{},{},{},{},{}",
            depth.unwrap(),
            impulse[0],
            balance.work_error,
            balance.loss,
            balance.damping,
            balance.source_work,
            balance.reset_work,
            balance.kick_work,
            balance.correction,
        );
    } else {
        eprintln!(
            "COMPACT {n},{wet},{steps},{error},{velocity},{},{average},{endpoint},{},{force},{residual},{},{},{},{pre},{before_kick}",
            depth.unwrap_or(0.),
            impulse[0],
            balance.work_error,
            balance.loss,
            balance.damping
        );
    }
    (error, velocity, endpoint, pre)
}

#[test]
fn compact_plate_with_mixed_derivatives() {
    for wet in [1. / 256., 0.5, 1.] {
        let (impulse, velocity) = compact(32, wet, 8);
        assert!(impulse.abs() < 0.45 && velocity < 0.11);
    }
}
