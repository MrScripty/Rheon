//! Restrict the finite plate to translation symmetry at an interior face
//! for the large spacing / timestep sweep. The companion 3D tests compare
//! this reduction to the assembled CPU and CUDA updates.
use super::super::{patch_area, reconstruction::alignment::empty_plate, visit_terms};
use super::{Axis, Column, State, Strip, columns};
use crate::voxel_material::{MaterialPair, MaterialProperties};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Flow {
    Ramp,
    Impulse,
    GradedImpulse,
    Steady,
}
use Flow::*;

pub(super) fn fixture(n: usize, wet: f64, flow: Flow) -> State {
    let mut state = empty_plate(n, 1. - wet);
    if flow == Ramp {
        let fluid = MaterialProperties::new(1., 0.001).unwrap();
        state.materials = MaterialPair::new(fluid, fluid);
    }
    state.planar_wall_traction = true;
    state
}

pub(super) fn speed(t: f64) -> f64 {
    let s = (t / 0.006).min(1.);
    0.1 * s * s * (3. - 2. * s)
}

// Each original planar strain row samples two X faces at a given
// height. Both carry the same speed in the translation-symmetric mode.
struct Row {
    k: f64,
    weights: [f64; 3],
}

fn rows<const N: usize>(state: &State, col: &Column<N>) -> Vec<Row> {
    let cut = state.cut_cell_geometry().unwrap();
    let wall = &cut.walls()[col.patches[0][0]];
    let area = patch_area(wall).unwrap();
    let mut rows = Vec::new();
    visit_terms(state, cut, wall, area, |dofs, stiffness, terms| {
        if terms[0].0 == Axis::X {
            let mut weights = [0.; 3];
            for pair in dofs.as_chunks::<2>().0 {
                let i = col.faces.iter().position(|&f| f == pair[1].index).unwrap();
                weights[i] += pair[0].coefficient + pair[1].coefficient;
            }
            assert!((weights.iter().sum::<f64>() - 1.).abs() < 1e-13);
            rows.push(Row {
                k: stiffness / area,
                weights,
            });
        }
        Ok(())
    })
    .unwrap();
    assert!(!rows.is_empty());
    rows
}

struct Profile<const N: usize> {
    u: Vec<f64>,
    mass: Vec<f64>,
    height: f64,
    mu: f64,
    rho: f64,
    h: f64,
    wet: f64,
    wall: Vec<Row>,
    strip: Option<Strip<N>>,
}

#[derive(Default, Debug)]
pub(super) struct Window {
    pub(super) impulse: f64,
    pub(super) momentum: f64,
    pub(super) energy: f64,
    pub(super) loss: f64,
    pub(super) work: f64,
    pub(super) damping: f64,
    pub(super) explicit: f64,
    pub(super) kinetic_change: f64,
    pub(super) endpoint: f64,
    pub(super) bulk: f64,
}

impl<const N: usize> Profile<N> {
    fn new(state: &State, col: &Column<N>, flow: Flow, split: usize) -> Self {
        let [dx, h, dz] = state.grid.spacing();
        let n = state.grid.counts()[1] / 2;
        let rho = state.materials.density(1.);
        let mu = state.materials.viscosity(1.);
        let mut mass = vec![rho * h; n];
        mass[..N].copy_from_slice(&col.mass_kg.map(|m| m / (dx * dz)));
        let height = mass.iter().sum::<f64>() / rho;
        let mut s = Self {
            u: vec![
                if matches!(flow, Impulse | GradedImpulse) {
                    1.
                } else {
                    0.
                };
                n
            ],
            mass,
            height,
            mu,
            rho,
            h,
            wet: col.wet,
            wall: rows(state, col),
            strip: (split > 0).then(|| Strip::new(col, dx * dz, rho, mu, split)),
        };
        if flow == Steady {
            s.equilibrium();
        }
        s
    }

    // A constant pressure drop G per metre requires tau(y)=G(H-y)
    // at every face. Integrate from zero at the stationary wall. This
    // discrete equilibrium is independently checked against the continuous
    // mean speed and wall shear. It is not an iterative convergence test.
    fn equilibrium(&mut self) {
        let mut y = 0.;
        let mut u = 0.;
        let strip = self.strip.as_mut().unwrap();
        for l in &mut strip.layers {
            u += 0.2 * (self.height - y) * l.distance / self.mu;
            l.speed = u;
            y += l.width;
        }
        self.u[..N].copy_from_slice(&strip.restrict());
        for v in &mut self.u[N..] {
            u += 0.2 * (self.height - y) * self.h / self.mu;
            *v = u;
            y += self.h;
        }
        assert!((y - self.height).abs() < 1e-14);
    }

    fn totals(&self) -> (f64, f64) {
        let mut p = 0.;
        let mut k = 0.;
        let mut add = |m: f64, u: f64| {
            p += m * u;
            k += 0.5 * m * u * u;
        };
        let start = if let Some(strip) = &self.strip {
            for l in &strip.layers {
                add(self.rho * l.width, self.u[l.parent] + l.deviation);
            }
            N
        } else {
            0
        };
        for i in start..self.u.len() {
            add(self.mass[i], self.u[i]);
        }
        (p, k)
    }

    fn endpoint(&self) -> f64 {
        match &self.strip {
            Some(strip) => strip.shear(self.u[0]),
            None => self
                .wall
                .iter()
                .map(|r| r.k * super::dot(r.weights, self.u[..3].try_into().unwrap()))
                .sum(),
        }
    }

    fn step(&mut self, dt: f64, theta: f64, mean: f64, du: f64, stats: &mut Window) {
        let (p, k) = self.totals();
        let old = self.u.clone();
        let mut impulse = 0.;
        let mut loss = 0.;
        let mut damping = 0.;
        let mut applied = vec![0.; old.len()];
        let first = if self.strip.is_none() { 0 } else { N - 1 };
        for i in first..old.len() - 1 {
            let conductance = self.mu / self.h
                * if i == 0 {
                    2. * self.wet / (1. + self.wet)
                } else {
                    1.
                };
            let speed = old[i] - old[i + 1];
            let j = dt * conductance * speed;
            applied[i] -= j;
            applied[i + 1] += j;
            loss += j * speed;
        }
        if self.strip.is_none() {
            for row in &self.wall {
                let v = super::dot(row.weights, std::array::from_fn(|i| old[i] + mean));
                let j = dt * row.k * v;
                impulse += j;
                loss += j * v;
                for (a, w) in applied.iter_mut().zip(row.weights) {
                    *a -= j * w;
                }
            }
        }
        let delta = |i: usize| du + applied[i] / self.mass[i];
        if let Some(strip) = &mut self.strip {
            let r = strip
                .advance(
                    old[..N].try_into().unwrap(),
                    std::array::from_fn(delta),
                    [0.; N],
                    dt,
                    theta,
                )
                .unwrap();
            self.u[..N].copy_from_slice(&r.means);
            impulse = r.impulse;
            loss += r.dissipation;
            damping = r.damping;
        }
        let mut work = 0.;
        let mut explicit = 0.;
        let mut stored = 0.;
        for i in 0..old.len() {
            if self.strip.is_none() || i >= N {
                self.u[i] += delta(i);
                damping += (theta - 0.5) * self.mass[i] * delta(i).powi(2);
            }
            let change = self.u[i] - old[i];
            stored += self.mass[i] * self.u[i];
            work += self.mass[i] * du * (old[i] + theta * change);
            explicit +=
                applied[i] * (theta * change - if self.strip.is_none() { mean } else { 0. });
        }
        let (q, e) = self.totals();
        let momentum = (q - p + impulse - self.rho * self.height * du).abs();
        let energy = (e - k + loss + damping - work - explicit).abs();
        assert!((q - stored).abs() < 1e-13);
        assert!(
            momentum < 1e-13 && energy < 1e-13 && loss >= 0. && damping >= 0.,
            "momentum={momentum:e}, energy={energy:e}, loss={loss:e}, damping={damping:e}"
        );
        if du == 0. {
            assert!(e <= k + 1e-14);
        }
        stats.impulse += impulse;
        stats.momentum = stats.momentum.max(momentum);
        stats.energy = stats.energy.max(energy);
        stats.loss += loss;
        stats.work += work;
        stats.damping += damping;
        stats.explicit += explicit;
        stats.kinetic_change += e - k;
        stats.endpoint = self.endpoint();
        stats.bulk = q / (self.rho * self.height);
    }
}

// Hold the first nominal interval and the number of subsequent
// intervals fixed. Grading resolves the initial singularity locally
// in time. The first two solves use backward Euler in either case.
pub(super) struct Stage {
    pub dt: f64,
    pub theta: f64,
    pub du: f64,
    mean: f64,
    pub window: usize,
    pub end_window: bool,
}

pub(super) fn schedule(flow: Flow, split: usize, steps: usize) -> Vec<Stage> {
    let mut result = Vec::new();
    let dt = if flow == Ramp { 0.012 } else { 0.0125 } / steps as f64;
    for i in 0..steps {
        let stage = Stage {
            dt,
            theta: 0.5,
            du: 0.,
            mean: 0.,
            window: usize::from(flow == Ramp && i >= steps / 2),
            end_window: i + 1 == steps || (flow == Ramp && i + 1 == steps / 2),
        };
        match flow {
            Ramp => {
                let a = speed(i as f64 * dt);
                let b = speed((i + 1) as f64 * dt);
                let mid = speed((i as f64 + 0.5) * dt);
                result.push(Stage {
                    du: b - a,
                    mean: (a + 4. * mid + b) / 6. - a,
                    ..stage
                });
            }
            Impulse | GradedImpulse if i == 0 && split > 0 => {
                // Boundaries j³/32³ concentrate the shortest steps next to t=0.
                let count: usize = if flow == GradedImpulse { 32 } else { 1 };
                let unit = dt / count.pow(3) as f64;
                for _ in 0..2 {
                    result.push(Stage {
                        dt: unit / 2.,
                        theta: 1.,
                        ..stage
                    });
                }
                for j in 1..count {
                    result.push(Stage {
                        dt: ((j + 1).pow(3) - j.pow(3)) as f64 * unit,
                        ..stage
                    });
                }
            }
            Impulse | GradedImpulse => result.push(stage),
            Steady => result.push(Stage {
                du: dt * 0.2 / 2.,
                ..stage
            }),
        }
    }
    result
}

pub(super) fn run<const N: usize>(
    state: &State,
    col: &Column<N>,
    flow: Flow,
    split: usize,
    steps: usize,
) -> [Window; 2] {
    let mut profile = Profile::new(state, col, flow, split);
    let initial = profile.u.clone();
    let mut windows = [Window::default(), Window::default()];
    let mut elapsed = 0.;
    for s in schedule(flow, split, steps) {
        elapsed += s.dt;
        profile.step(s.dt, s.theta, s.mean, s.du, &mut windows[s.window]);
    }
    let expected = if flow == Ramp { 0.012 } else { 0.0125 };
    assert!((elapsed - expected).abs() < 1e-15);
    if flow == Steady {
        let w = &windows[0];
        assert!(
            initial
                .iter()
                .zip(&profile.u)
                .all(|(a, b)| (a - b).abs() < 1e-12)
        );
        assert!((w.endpoint - 0.2 * profile.height).abs() < 1e-12);
        assert!((w.work - w.loss).abs() < 1e-13 && w.explicit.abs() < 1e-13);
    }
    windows
}

pub(super) fn central<const N: usize>(state: &State) -> Column<N> {
    columns(state, Axis::Y, 1, Axis::X)
        .unwrap()
        .into_iter()
        .find(|c| c.origin == [8, state.grid.counts()[1] / 2, 8])
        .unwrap()
}

#[test]
#[ignore = "emit measurements for tools/wall_strip.py"]
fn plate_sweep() {
    eprintln!(
        "STRIP case,method,edge,wet,split,steps,mean_pa,endpoint_pa,bulk_m_s,momentum_error_pa_s,energy_error_j_m2"
    );
    eprintln!(
        "WORK case,method,edge,wet,split,steps,pressure_work_j_m2,dissipation_j_m2,damping_j_m2,explicit_correction_j_m2,kinetic_change_j_m2"
    );
    for n in [64, 96, 128] {
        for wet in [1. / 64., 0.16, 0.5, 0.84, 0.88, 1.] {
            for flow in [Ramp, Impulse, Steady] {
                let state = fixture(n, wet, flow);
                let col = central::<4>(&state);
                let times: &[usize] = match flow {
                    Ramp => &[12, 24, 48, 96],
                    Impulse | GradedImpulse => &[48, 96, 192],
                    Steady => &[48],
                };
                for split in [0, 1, 4, 8, 16, 32] {
                    if split == 0 && flow == Steady {
                        continue;
                    }
                    for &steps in times {
                        let rows = run(&state, &col, flow, split, steps);
                        let method = if split == 0 { "planar" } else { "strip" };
                        for (case, w) in match flow {
                            Ramp => vec![("ramp", &rows[0]), ("hold", &rows[1])],
                            Impulse | GradedImpulse => vec![("impulse", &rows[0])],
                            Steady => vec![("steady", &rows[0])],
                        } {
                            let mean = w.impulse / if flow == Ramp { 0.006 } else { 0.0125 };
                            eprintln!(
                                "STRIP {case},{method},{n},{wet},{split},{steps},{mean:.16e},{:.16e},{:.16e},{:.16e},{:.16e}",
                                w.endpoint, w.bulk, w.momentum, w.energy
                            );
                            eprintln!(
                                "WORK {case},{method},{n},{wet},{split},{steps},{:.16e},{:.16e},{:.16e},{:.16e},{:.16e}",
                                w.work, w.loss, w.damping, w.explicit, w.kinetic_change
                            );
                        }
                    }
                }
            }
        }
    }
}

// These thresholds describe measured controls, not an accuracy contract
// for arbitrary geometry. Exercise both the time and spatial errors.
#[test]
fn ramped_plate_across_cut_positions() {
    let scale = 0.1 * (0.001 / (std::f64::consts::PI * 0.006)).sqrt();
    let exact = [48. / 35., 64. * (2. - 2_f64.sqrt()) / 35.].map(|a| a * scale * 0.006);
    for wet in [1. / 64., 0.16, 0.5, 0.88, 1.] {
        let state = fixture(128, wet, Ramp);
        let col = central::<4>(&state);
        let old = run(&state, &col, Ramp, 0, 12);
        let local = run(&state, &col, Ramp, 32, 12);
        let fine = run(&state, &col, Ramp, 32, 96);
        assert!((local[0].impulse - exact[0]).abs() < (old[0].impulse - exact[0]).abs());
        for i in 0..2 {
            assert!((local[i].impulse / exact[i] - 1.).abs() < 0.0051);
            assert!((fine[i].impulse / exact[i] - 1.).abs() < 0.0016);
            assert!(local[i].loss > 0. && local[i].damping == 0.);
        }
        assert!(local[0].work > 0. && local[1].work == 0.);
    }
}

#[test]
fn pressure_work_and_steady_shear() {
    for wet in [0.16, 0.88, 1.] {
        let state = fixture(96, wet, Steady);
        let col = central::<4>(&state);
        let h = (47. + wet) / 96.;
        let shear = 0.2 * h;
        let bulk = shear * h / (3. * 0.02);
        let w = &run(&state, &col, Steady, 16, 48)[0];
        assert!((w.impulse / 0.0125 - shear).abs() < 1e-13);
        assert!((w.bulk / bulk - 1.).abs() < 0.00023);
        assert!((w.work / (0.0125 * shear * bulk) - 1.).abs() < 0.00023);
        assert!(w.kinetic_change.abs() < 1e-13);
    }
}

#[test]
fn impulsive_traction_and_loss() {
    let exact = 0.02 / (std::f64::consts::PI * 0.01 * 0.0125).sqrt();
    let impulse = 2. * exact * 0.0125;
    // Integrate mu (du/dy)^2 with u=erf(y/(2 sqrt(nu t))) on y>=0.
    let dissipation = impulse / 2_f64.sqrt();
    for wet in [1. / 64., 0.16, 0.88, 1.] {
        let state = fixture(128, wet, Impulse);
        let col = central::<4>(&state);
        let coarse = &run(&state, &col, Impulse, 32, 48)[0];
        let fine = &run(&state, &col, Impulse, 32, 192)[0];
        for w in [coarse, fine] {
            assert!((w.impulse / impulse - 1.).abs() < 0.004);
            assert!((w.endpoint / exact - 1.).abs() < 0.019);
            assert!(w.damping > 0. && w.work == 0.);
            assert!((-w.kinetic_change / dissipation - 1.).abs() < 0.01);
        }
        assert!(fine.damping < coarse.damping && fine.loss > coarse.loss);
    }
}

#[test]
fn transition_depth_for_the_impulsive_start() {
    let endpoint = 0.02 / (std::f64::consts::PI * 0.01 * 0.0125).sqrt();
    for wet in [1. / 64., 0.16, 0.88, 1.] {
        let state = fixture(128, wet, Impulse);
        let col = central::<7>(&state);
        for steps in [48, 96, 192] {
            let w = &run(&state, &col, Impulse, 32, steps)[0];
            eprintln!(
                "DEPTH {wet},{steps},{:.16e},{:.16e},{:.16e},{:.16e},{:.16e}",
                w.impulse / 0.0125,
                w.endpoint,
                w.loss,
                w.damping,
                w.kinetic_change
            );
            let graded = &run(&state, &col, GradedImpulse, 32, steps)[0];
            let loss = 2. * 0.0125 * endpoint / 2_f64.sqrt();
            eprintln!(
                "GRADED {wet},{steps},{:.16e},{:.16e},{:.16e},{:.16e},{:.16e}",
                graded.impulse / 0.0125,
                graded.endpoint,
                graded.loss,
                graded.damping,
                graded.kinetic_change
            );
            assert!((graded.loss - loss).abs() < (w.loss - loss).abs());
            // Even a small area under the curve can hide a wrong
            // endpoint sign in the smallest cut on a coarse clock.
            assert!((graded.endpoint / endpoint - 1.).abs() < 4e-5);
            assert!((graded.impulse / (2. * 0.0125 * endpoint) - 1.).abs() < 3e-5);
            assert!(graded.damping < w.damping && graded.damping < 1e-6 * loss);
            assert!((graded.loss / loss - 1.).abs() < 5e-5);
            if steps == 192 {
                assert!((w.endpoint / endpoint - 1.).abs() < 8e-5);
                assert!((w.impulse / (2. * 0.0125 * endpoint) - 1.).abs() < 3.2e-5);
            }
        }
    }
}
