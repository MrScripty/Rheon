//! Flat-wall test of a change of tangential resolution. No pressure
//! projection or advection. Only the upper X columns change treatment.
use super::*;
use crate::voxel_material::{
    VoxelMaterialError, WallStripFootprint, viscosity::cut::reconstruction::alignment::plate_grid,
};

const CAP: usize = 2_000_000_000;
const VISCOSITY: f64 = 0.001;
const DEPTH: f64 = 1. / 128.;
const RAMP: f64 = 0.006;

#[derive(Clone, Copy)]
struct Case {
    n: usize,
    lateral: usize,
    wet: f64,
    steps: usize,
    // 0 across the stream, 2 along it. Half-open band in 32nds of a metre.
    axis: usize,
    width: usize,
    // Zero means the explicit planar wall on the affected columns.
    reduced: usize,
}

impl Case {
    fn full(&self, pair: WallStripFootprint) -> bool {
        if pair.normal != Axis::Y || !pair.positive || pair.tangent != Axis::X {
            return true;
        }
        let [a, b] = pair.centers_m;
        let offset = (a[self.axis] + b[self.axis] - 1.) * 32.;
        let width = self.width as f64;
        !(-width..width).contains(&offset)
    }

    fn plate(&self, minimum: Option<usize>) -> Plate {
        let make = || plate_grid(self.n, self.lateral, 1. - self.wet, CAP);
        let mut trial = make();
        let mut accepted = make();
        let fluid = MaterialProperties::new(1., VISCOSITY).unwrap();
        trial.materials = MaterialPair::new(fluid, fluid);
        accepted.materials = trial.materials;
        // For the wet-cell study hold the number of layers per voxel
        // fixed as the normal grid density increases.
        let split = if minimum.is_some() { 16 } else { 2048 / self.n };
        let select = |p| self.full(p);
        let (wall, start, next, _) = if self.reduced == 0 {
            WallStrips::selected_to_depth(&trial, split, DEPTH, CAP, select)
        } else if let Some(m) = minimum {
            WallStrips::graded_to_depth_with_minimum(
                &trial,
                split,
                self.reduced,
                DEPTH,
                m,
                CAP,
                select,
            )
        } else {
            WallStrips::graded_to_depth(&trial, split, self.reduced, DEPTH, CAP, select)
        }
        .unwrap();
        let ws = MaterialViscosityWorkspace::new(trial.geometry(), CAP).unwrap();
        trial.planar_wall_traction = true;
        trial.strips = Some(next);
        accepted.strips = Some(start);
        Plate {
            trial,
            accepted,
            ws,
            wall,
        }
    }
}

fn momentum_vector(s: &VoxelMaterialState) -> [f64; 3] {
    let g = s.geometry();
    let counts = g.counts();
    let wet = s.cut_cell_geometry().unwrap().fluid_volumes();
    Axis::ALL.map(|axis| {
        let d = axis.index();
        let mut total = balance::Momentum::default();
        for k in 0..counts[2] {
            for j in 0..counts[1] {
                for i in 0..counts[0] {
                    let p = [i, j, k];
                    if s.face_active(axis, p) {
                        let mut lo = p;
                        lo[d] = (p[d] + counts[d] - 1) % counts[d];
                        let mass = 0.5 * (wet[g.cell_unchecked(p)] + wet[g.cell_unchecked(lo)]);
                        total.add(mass * s.velocity(axis)[g.face_unchecked(axis, p)]);
                    }
                }
            }
        }
        total.total()
    })
}

#[derive(Clone, Default)]
struct Row {
    shear: f64,
    end: f64,
    area: f64,
    share: f64,
    speed: f64,
    cross: [f64; 2],
    gradient: [f64; 2],
}

fn samples(plate: &Plate, axis: usize) -> Vec<Row> {
    let s = &plate.trial;
    let g = s.geometry();
    let [l, n, _] = g.counts();
    let start = 3 * l / 8;
    let mut rows = vec![Row::default(); l / 4];
    for (patch, applied) in s.cut_wall_shear_pa().zip(plate.wall.interval_shear()) {
        let (wall, endpoint) = patch.unwrap();
        if !central_square(wall.centroid_m) {
            continue;
        }
        let p = [wall.cell % l, wall.cell / l % n, wall.cell / (l * n)];
        assert_eq!(p[1], n / 2);
        let row = &mut rows[p[axis] - start];
        let area = wall.area_vector_m2[1];
        assert!(area > 0.);
        row.area += area;
        row.shear += applied[0] * area;
        row.end += endpoint[0] * area;
        row.share += area * s.strips.as_ref().unwrap().fraction(wall.cell)[0];
    }
    for (i, row) in rows.iter_mut().enumerate() {
        assert!((row.area - 0.25 / l as f64).abs() < 1e-14);
        row.shear /= row.area;
        row.end /= row.area;
        row.share /= row.area;
        for j in start..start + l / 4 {
            let [x, z] = if axis == 0 {
                [start + i, j]
            } else {
                [j, start + i]
            };
            let u = |x, y, z| s.velocity(Axis::X)[g.face_unchecked(Axis::X, [x, y, z])];
            let y = n / 2;
            row.speed += 0.5 * (u(x, y, z) + u(x + 1, y, z)) / (l / 4) as f64;
            for k in y..y + 4 {
                let a = u(x, k, z);
                row.gradient[0] = row.gradient[0].max((u(x + 1, k, z) - a).abs() * l as f64);
                row.gradient[1] = row.gradient[1].max((u(x, k, z + 1) - a).abs() * l as f64);
                for dir in [Axis::Y, Axis::Z] {
                    let d = dir.index();
                    for side in [0, 1] {
                        let mut q = [x, k, z];
                        q[d] += side;
                        let speed = s.velocity(dir)[g.face_unchecked(dir, q)];
                        row.cross[d - 1] = row.cross[d - 1].max(speed.abs());
                    }
                }
            }
        }
    }
    rows
}

fn speed(t: f64) -> f64 {
    let a = (t / RAMP).min(1.);
    0.1 * a * a * (3. - 2. * a)
}

fn run(c: Case, emit: bool) -> (f64, f64) {
    advance(c, None, emit).unwrap()
}

fn advance(c: Case, minimum: Option<usize>, emit: bool) -> Result<(f64, f64), VoxelMaterialError> {
    let Case {
        n,
        lateral,
        wet,
        steps,
        axis,
        width,
        reduced,
    } = c;
    let mut p = c.plate(minimum);
    let mut key = format!("{n},{lateral},{wet},{steps},{axis},{width},{reduced}");
    let (sample, total) = if let Some(m) = minimum {
        key = format!("{key},{m}");
        ("WET", "WORK")
    } else {
        ("BAND", "BUDGET")
    };
    let mut stability = 0_f64;
    let upper = UpperFluid::new(&p.trial, true);
    let dt = 2. * RAMP / steps as f64;
    let mut balance = Balance::default();
    let mut impulse = 0.;
    let mut peak: f64 = 0.;
    for step in 1..=steps {
        let t = (step - 1) as f64 * dt;
        let start = speed(t);
        let end = speed(step as f64 * dt);
        let mean = (start + 4. * speed(t + 0.5 * dt) + end) / 6.;
        let m = mean - start;
        upper.accelerate(&mut p.trial, m, &mut balance);
        let normal = normal_force_with_mu(&p.trial, VISCOSITY);
        if step > 1 {
            std::mem::swap(&mut p.accepted.strips, &mut p.trial.strips);
        }
        // Reproduce the velocity frame and both collocation nodes of the
        // integrated inlet predictor, using the exact imposed acceleration.
        let report = p.wall.apply_with_source(
            &mut p.ws,
            &p.accepted,
            &mut p.trial,
            dt,
            || false,
            |_, _, _, _| {},
            Some(&|d, f| {
                if d == 0 && f / (lateral + 1) % n >= n / 2 {
                    Ok((-m, [2. * m, 4. * (end - start) - 6. * m]))
                } else {
                    Ok((0., [0.; 2]))
                }
            }),
        );
        if let Err(VoxelMaterialError::ViscousStability { number }) = &report {
            assert_eq!(step, 1);
            if minimum.is_some() && emit {
                eprintln!("LIMIT {key},{number}");
            }
        }
        let report = report?;
        stability = stability.max(dt * report.spectral_bound);
        assert!(report.identity_error <= report.arithmetic_budget);
        assert!(report.dissipation >= 0. && report.implicit_damping_j >= 0.);
        balance.advance(dt, &report, normal);
        upper.accelerate(&mut p.trial, end - mean, &mut balance);
        for (i, r) in samples(&p, axis).into_iter().enumerate() {
            impulse += dt * r.shear * r.area / AREA;
            peak = peak.max(r.cross[0]).max(r.cross[1]);
            if emit {
                eprintln!(
                    "{sample} {key},{step},{i},{},{},{},{},{},{},{},{},{}",
                    r.area,
                    r.share,
                    r.shear,
                    r.end,
                    r.speed,
                    r.cross[0],
                    r.cross[1],
                    r.gradient[0],
                    r.gradient[1]
                );
            }
        }
    }
    let residual = balance.finish(momentum_vector(&p.trial));
    if emit {
        let work = minimum.map_or_else(String::new, |_| {
            format!(",{stability},{}", balance.kick_work)
        });
        eprintln!(
            "{total} {key},{},{},{},{},{impulse},{residual},{},{},{},{},{},{}{work}",
            p.wall.columns(),
            p.wall.excluded(),
            p.wall.reduced_columns(),
            p.wall.profile_scalars(),
            balance.work_error,
            balance.loss,
            balance.damping,
            balance.correction,
            balance.source_work,
            balance.reset_work
        );
    }
    Ok((impulse, peak))
}

#[test]
fn uniform_ramp_resolves_a_central_band() {
    let base = Case {
        n: 64,
        lateral: 32,
        wet: 1.,
        steps: 12,
        axis: 2,
        width: 0,
        reduced: 0,
    };
    let full = run(base, false);
    let ordinary = run(Case { width: 32, ..base }, false);
    let band = run(Case { width: 4, ..base }, false);
    let graded = run(
        Case {
            width: 4,
            reduced: 8,
            ..base
        },
        false,
    );
    let scale = 0.1 * (VISCOSITY / (std::f64::consts::PI * RAMP)).sqrt();
    let exact = RAMP * scale * (48. + 64. * (2. - 2_f64.sqrt())) / 35.;
    assert!(ordinary.0 < band.0 && band.0 < graded.0);
    assert!((graded.0 / exact - 1.).abs() < (band.0 / exact - 1.).abs());
    assert!((full.0 / exact - 1.).abs() < 0.1);
    assert!(graded.1 < 1e-6);
}

#[test]
#[ignore = "emit the plate band resolution and orientation study"]
fn transition_sweep() {
    // Separate groups can be run on independent workers.
    let group = std::env::var("RHEON_PLATE_GROUP").ok();
    for (n, lateral, steps) in [(64, 32, 24), (128, 32, 24), (64, 64, 24), (128, 32, 48)] {
        let key = format!("{n}-{lateral}-{steps}");
        if group.as_ref().is_some_and(|g| g != &key) {
            continue;
        }
        for wet in [1., 0.5, 0.16, 0.88] {
            for axis in [0, 2] {
                let mut cases = vec![(0, 0), (32, 0), (2, 0), (4, 0), (4, 4), (4, 8)];
                if lateral == 32 && steps == 24 {
                    cases.extend([(2, 8), (4, 2), (32, 8)]);
                }
                for (width, reduced) in cases {
                    run(
                        Case {
                            n,
                            lateral,
                            wet,
                            steps,
                            axis,
                            width,
                            reduced,
                        },
                        true,
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "finite plate with fixed counts per voxel and a first wet layer minimum"]
fn wet_sweep() {
    // At the same clock and placement the first-layer count must not
    // affect stability of the explicit rows. Retry all grades together.
    let group = std::env::var("RHEON_PLATE_GROUP").ok();
    for (n, axis, steps) in [
        (64, 0, 24),
        (128, 0, 24),
        (192, 0, 24),
        (256, 0, 24),
        (128, 2, 24),
        (128, 0, 48),
    ] {
        let key = format!("{n}-{axis}-{steps}");
        if group.as_ref().is_some_and(|g| g != &key) {
            continue;
        }
        for percent in [100, 88, 50, 32, 16, 8, 4, 2] {
            // Only clocks already stable at 24 steps get a separate
            // time refinement control. Thinner cases retry below.
            if steps == 48 && percent < 16 {
                continue;
            }
            if let Ok(filter) = std::env::var("RHEON_WET_PERCENT")
                && percent != filter.parse::<i32>().unwrap()
            {
                continue;
            }
            let wet = percent as f64 / 100.;
            let mut c = Case {
                n,
                lateral: 32,
                wet,
                steps,
                axis,
                width: 4,
                reduced: 8,
            };
            let mut grades = vec![(8, 1), (8, 2), (8, 3), (8, 4)];
            if n == 128 && axis == 0 && steps == 24 {
                grades.extend([(2, 1), (2, 2), (4, 1), (4, 2), (4, 3), (4, 4)]);
            }
            // Retain rejected clocks. Stop at 0.125 ms on the thin slivers.
            loop {
                let mut rejected = None;
                for &(split, m) in &grades {
                    c.reduced = split;
                    let number = match advance(c, Some(m), true) {
                        Ok(_) => None,
                        Err(VoxelMaterialError::ViscousStability { number }) => Some(number),
                        Err(e) => panic!("{key} {wet} {split} {m} {e:?}"),
                    };
                    assert_eq!(*rejected.get_or_insert(number), number);
                }
                if rejected == Some(None) || c.steps >= 96 {
                    break;
                }
                c.steps *= 2;
            }
        }
    }
}

#[test]
#[ignore = "probe thin plate cells down to 1/65536 of a normal voxel"]
fn sliver_sweep() {
    let filter = std::env::var("RHEON_SLIVER_BITS").ok();
    for bits in [6, 8, 10, 12, 14, 16] {
        if filter.as_ref().is_some_and(|g| g != &bits.to_string()) {
            continue;
        }
        let c = Case {
            n: 128,
            lateral: 32,
            steps: 24,
            axis: 0,
            width: 4,
            reduced: 8,
            wet: 2_f64.powi(-bits),
        };
        for minimum in 1..=4 {
            match advance(c, Some(minimum), true) {
                Ok(_) | Err(VoxelMaterialError::ViscousStability { .. }) => (),
                Err(e) => panic!("first wet fraction 2^-{bits}, minimum {minimum}, {e:?}"),
            }
        }
    }
}
