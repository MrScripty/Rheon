//! Retain every MAC speed and strip mode during a 6 ms smooth ramp
//! followed by a 6 ms hold. Only viscosity and acceleration act here.
use super::*;
use crate::voxel_material::{
    VoxelMaterialError as Error, coordinate,
    viscosity::cut::{endpoint_shear, reconstruction::alignment::plate_grid},
};

const CAP: usize = 256 << 20;
const RAMP: f64 = 0.006;
const VISCOSITY: f64 = 0.001;
const DEPTH: f64 = 1. / 128.;
const METHODS: [&str; 7] = [
    "ordinary",
    "planar",
    "average",
    "strips",
    "short",
    "taper",
    "long-taper",
];

struct Fixture {
    base: VoxelMaterialState,
    wet: f64,
    upper: UpperFluid,
    patches: Vec<(usize, f64)>,
}

impl Fixture {
    fn new(n: usize, lateral: usize, wet: f64) -> Self {
        let mut base = plate_grid(n, lateral, 1. - wet, CAP);
        let fluid = MaterialProperties::new(1., VISCOSITY).unwrap();
        base.materials = MaterialPair::new(fluid, fluid);
        let cut = base.cut_cell_geometry().unwrap();
        let patches: Vec<_> = cut
            .walls()
            .iter()
            .enumerate()
            .filter(|(_, wall)| central_square(wall.centroid_m))
            .map(|(i, wall)| {
                assert_eq!(coordinate(base.geometry(), wall.cell)[1], n / 2);
                let fraction = cut.fluid_volumes()[wall.cell] / base.geometry().cell_volume();
                assert!((fraction - wet).abs() < 1e-12);
                (i, wall.area_vector_m2[1] / AREA)
            })
            .collect();
        assert!((patches.iter().map(|&(_, w)| w).sum::<f64>() - 1.).abs() < 1e-12);
        let upper = UpperFluid::new(&base, true);
        Self {
            base,
            wet,
            upper,
            patches,
        }
    }

    fn shear(&self, s: &VoxelMaterialState, interval: Option<&[[f64; 3]]>) -> f64 {
        let cut = s.cut_cell_geometry().unwrap();
        self.patches
            .iter()
            .map(|&(i, weight)| {
                let tau = match interval {
                    Some(values) => values[i][0],
                    None => endpoint_shear(s, cut, &cut.walls()[i]).unwrap().0[0],
                };
                weight * tau
            })
            .sum()
    }
}

// Average both adjacent X faces over each parent footprint. Retain the
// largest absolute Y or Z face speed anywhere in the three layers.
fn profile(s: &VoxelMaterialState) -> ([f64; 3], f64) {
    let g = s.geometry();
    let [lateral, n, _] = g.counts();
    let centre = 3 * lateral / 8..5 * lateral / 8;
    let mut transverse = 0_f64;
    let u = std::array::from_fn(|layer| {
        let mut sum = 0.;
        for x in centre.clone() {
            for z in centre.clone() {
                for axis in Axis::ALL {
                    for side in 0..2 {
                        let mut p = [x, n / 2 + layer, z];
                        p[axis.index()] += side;
                        let v = s.velocity(axis)[g.face_unchecked(axis, p)];
                        if axis == Axis::X {
                            sum += 0.5 * v;
                        } else {
                            transverse = transverse.max(v.abs());
                        }
                    }
                }
            }
        }
        sum / centre.len().pow(2) as f64
    });
    (u, transverse)
}

// A cell of density one contributes half its mass to each of its two
// faces per component. Fixed faces have zero speed. This sums periodic
// half masses on their own side and checks all three momentum components.
fn momentum_xyz(s: &VoxelMaterialState) -> [f64; 3] {
    let grid = s.geometry();
    let mut totals = [balance::Momentum::default(); 3];
    for (i, &v) in s
        .cut_cell_geometry()
        .unwrap()
        .fluid_volumes()
        .iter()
        .enumerate()
    {
        let p = coordinate(grid, i);
        for axis in Axis::ALL {
            let d = axis.index();
            let mut high = p;
            high[d] += 1;
            let u = s.velocity(axis);
            totals[d].add(
                0.5 * v * (u[grid.face_unchecked(axis, p)] + u[grid.face_unchecked(axis, high)]),
            );
        }
    }
    totals.map(balance::Momentum::total)
}

fn speed(t: f64) -> f64 {
    let s = (t / RAMP).min(1.);
    0.1 * s * s * (3. - 2. * s)
}

struct Row {
    applied: f64,
    endpoint: f64,
    u: [f64; 3],
    transverse: f64,
    stability: f64,
}

fn run(case: &Fixture, steps: usize, method: &str, emit: bool) -> Result<Vec<Row>, Error> {
    let mut state = case.base.transport_sample(CAP)?;
    let [lateral, n, _] = state.geometry().counts();
    let key = format!("{n},{lateral},{},{steps},{method}", case.wet);
    state.planar_wall_traction = method != "ordinary";
    state.averaged_wall_traction = method == "average";
    let mut strips = if matches!(method, "strips" | "short" | "taper" | "long-taper") {
        let mut history = case.base.transport_sample(CAP)?;
        let depth = if matches!(method, "short" | "taper") {
            DEPTH / 2.
        } else {
            DEPTH
        };
        let split = 2048 / n;
        let (wall, start, next, _) = if matches!(method, "taper" | "long-taper") {
            WallStrips::tapered_to_depth(&state, split, depth, CAP)?
        } else {
            WallStrips::to_depth(&state, true, split, depth, CAP)?
        };
        history.strips = Some(start);
        state.strips = Some(next);
        for &(i, _) in &case.patches {
            let cell = state.cut_cell_geometry().unwrap().walls()[i].cell;
            assert_eq!(state.strips.as_ref().unwrap().fraction(cell)[0], 1.);
        }
        Some((wall, history))
    } else {
        None
    };
    let mut ws = MaterialViscosityWorkspace::new(state.geometry(), CAP)?;
    let mut balance = Balance::default();
    let dt = 2. * RAMP / steps as f64;
    let mut rows = Vec::with_capacity(steps);
    let mut peak = 0_f64;
    for step in 1..=steps {
        let t = (step - 1) as f64 * dt;
        let start = speed(t);
        let end = speed(step as f64 * dt);
        let mean = (start + 4. * speed(t + 0.5 * dt) + end) / 6.;
        let m = mean - start;
        case.upper.accelerate(&mut state, m, &mut balance);
        let normal = normal_force_with_mu(&state, VISCOSITY);
        let (report, applied) = if let Some((wall, history)) = &mut strips {
            if step > 1 {
                std::mem::swap(&mut state.strips, &mut history.strips);
            }
            // Undo the mean-frame kick for the two implicit stages. Their
            // 3:1 quadrature integrates to the same end-start impulse.
            let r = wall.apply_with_source(
                &mut ws,
                history,
                &mut state,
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
            (r, case.shear(&state, Some(wall.interval_shear())))
        } else {
            let shear = case.shear(&state, None);
            (ws.apply(&mut state, dt, || false), shear)
        };
        if let Err(Error::ViscousStability { number }) = &report {
            assert_eq!(step, 1);
            if emit {
                eprintln!("LAYER_LIMIT {key},{number}");
            }
        }
        let report = report?;
        assert!(report.identity_error <= report.arithmetic_budget);
        assert!(report.dissipation >= 0. && report.implicit_damping_j >= 0.);
        balance.advance(dt, &report, normal);
        case.upper.accelerate(&mut state, end - mean, &mut balance);
        let endpoint = case.shear(&state, None);
        let (u, transverse) = profile(&state);
        let stability = dt * report.spectral_bound;
        peak = peak.max(stability);
        let row = Row {
            applied,
            endpoint,
            u,
            transverse,
            stability,
        };
        if emit {
            row.print(&key, step);
        }
        rows.push(row);
    }
    let residual = balance.finish(momentum_xyz(&state));
    if emit {
        let scalars = strips
            .as_ref()
            .map_or(0, |(wall, _)| wall.profile_scalars());
        eprintln!(
            "LAYER_SUM {key},{peak},{residual},{},{},{},{},{},{},{},{scalars}",
            balance.work_error,
            balance.loss,
            balance.damping,
            balance.correction,
            balance.source_work,
            balance.reset_work,
            balance.kick_work
        );
    }
    Ok(rows)
}

impl Row {
    fn print(&self, key: &str, step: usize) {
        let [u0, u1, u2] = self.u;
        eprintln!(
            "LAYER {key},{step},{},{},{u0},{u1},{u2},{},{}",
            self.applied, self.endpoint, self.transverse, self.stability
        );
    }
}

#[test]
fn three_parent_speeds_and_interval_shear_follow_the_ramp() {
    let fixture = Fixture::new(64, 16, 0.5);
    let steps = 4;
    for method in METHODS {
        let rows = run(&fixture, steps, method, false).unwrap();
        assert_eq!(rows.len(), steps);
        for r in &rows {
            assert!(r.stability > 0. && r.stability <= 1.);
            assert!(r.endpoint > 0. && r.applied > 0.);
            assert!(r.transverse < 1e-4);
            assert!(r.u.iter().all(|&v| v.is_finite() && v > 0. && v < 0.11));
        }
        if method == "ordinary" {
            // The initial kick is uniform. Only the first full cell
            // responds to the explicit secant load, one h from the wall.
            let r = &rows[0];
            let h = 1. / 64.;
            let dt = 2. * RAMP / steps as f64;
            let mean = 0.1 * 3. / 16.;
            let load = VISCOSITY * mean / h;
            let u = 0.05 - dt * load / h;
            assert!((r.applied - load).abs() < 1e-13);
            assert!((r.endpoint - VISCOSITY * u / h).abs() < 1e-13);
            for (actual, want) in r.u.into_iter().zip([0.05, u, 0.05]) {
                assert!((actual - want).abs() < 1e-13);
            }
        }
    }
}

#[test]
#[ignore = "release sweep of three parent layers over a finite plate"]
fn layer_sweep() {
    let filter = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|v| v.parse::<usize>().unwrap())
    };
    let density = filter("RHEON_LAYER_N");
    let percent = filter("RHEON_WET_PERCENT");
    let intervals = filter("RHEON_LAYER_STEPS");
    let method = std::env::var("RHEON_LAYER_METHOD").ok();
    let mut runs = 0;
    for n in [64, 128] {
        if density.is_some_and(|d| n != d) {
            continue;
        }
        for fraction in [100, 16, 50, 88] {
            if percent.is_some_and(|f| fraction != f) {
                continue;
            }
            let case = Fixture::new(n, 32, fraction as f64 / 100.);
            for steps in [24, 48] {
                if intervals.is_some_and(|s| steps != s) {
                    continue;
                }
                for name in METHODS {
                    if method.as_ref().is_some_and(|m| m != name) {
                        continue;
                    }
                    runs += 1;
                    match run(&case, steps, name, true) {
                        Ok(_) | Err(Error::ViscousStability { .. }) => {}
                        Err(e) => panic!("{n} {fraction} {steps} {name}: {e:?}"),
                    }
                }
            }
        }
    }
    assert!(runs > 0, "no matching layer sweep case");
}
