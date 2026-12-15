//! Exact unsteady Stokes field with compact support on a finite plate.
//! Only the viscosity step is under test. The analytical acceleration
//! is applied separately and included in the independent momentum audit.
use super::{
    Axis, LIMIT, MU, MaterialViscosityWorkspace, RHO, TOP, VoxelMaterialState, empty_plate,
};

const HALF: f64 = 0.25;
const HEIGHT: f64 = 0.375;
const SPEED: f64 = 5.;
const RATE: f64 = 1.;
const END: f64 = 0.0125;
const PHASES: [f64; 4] = [0., 1. / 64., 0.5, 7. / 8.];

fn window(r: f64) -> [f64; 4] {
    let b = 1. - r * r;
    [
        b.powi(4),
        -8. * r * b.powi(3),
        -8. * b * b * (1. - 7. * r * r),
        48. * r * b * (3. - 7. * r * r),
    ]
}

// u = curl (0,0,psi), psi = U H F(s) G(x) G(z) exp(-rate t).
// Return one component of u and its acceleration source at time zero.
fn field(axis: Axis, [x, y, z]: [f64; 3]) -> (f64, f64) {
    let s = (y - TOP) / HEIGHT;
    let r = (x - 0.5) / HALF;
    let q = (z - 0.5) / HALF;
    if !(0.0..=1.0).contains(&s) || r.abs() >= 1. || q.abs() >= 1. {
        return (0., 0.);
    }
    let b = 1. - s;
    let f = s * s * b.powi(4);
    let df = 2. * s * b.powi(3) * (1. - 3. * s);
    let ddf = 2. * b * b * (1. - 10. * s + 15. * s * s);
    let dddf = -24. * b * (1. - 5. * s + 5. * s * s);
    let [g, dg, ddg, dddg] = window(r);
    let [j, _, ddj, _] = window(q);
    let (scale, v, vyy, w, wxx) = match axis {
        Axis::X => (SPEED, df, dddf, g, ddg),
        Axis::Y => (-SPEED * HEIGHT / HALF, f, ddf, dg, dddg),
        Axis::Z => return (0., 0.),
    };
    let velocity = scale * v * w * j;
    let laplacian = scale * (vyy * w * j / HEIGHT.powi(2) + v * (wxx * j + w * ddj) / HALF.powi(2));
    (velocity, -RATE * velocity - MU / RHO * laplacian)
}

struct Face {
    index: usize,
    mass: f64,
    initial: f64,
    source: f64,
}

fn initialize(state: &mut VoxelMaterialState) -> [Vec<Face>; 3] {
    let grid = state.geometry().clone();
    let [nx, ny, nz] = grid.counts();
    Axis::ALL.map(|axis| {
        let d = axis.index();
        let mut faces = Vec::new();
        // The high periodic seam is a copy of the low one.
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    if !state.face_active(axis, p) {
                        continue;
                    }
                    let index = grid.face_unchecked(axis, p);
                    let (u, source) = field(axis, grid.face_position(axis, p).unwrap());
                    let mut low = p;
                    low[d] = (p[d] + grid.counts()[d] - 1) % grid.counts()[d];
                    let wet = state.cut_cell_geometry().unwrap().fluid_volumes();
                    let mass =
                        0.5 * RHO * (wet[grid.cell_unchecked(low)] + wet[grid.cell_unchecked(p)]);
                    state.velocity[d][index] = u;
                    faces.push(Face {
                        index,
                        mass,
                        initial: u,
                        source,
                    });
                }
            }
        }
        state
            .periodic
            .copy_seam(&grid, axis, &mut state.velocity[d]);
        faces
    })
}

fn momentum(state: &VoxelMaterialState, faces: &[Vec<Face>; 3]) -> [f64; 3] {
    Axis::ALL.map(|a| {
        faces[a.index()]
            .iter()
            .map(|f| f.mass * state.velocity(a)[f.index])
            .sum()
    })
}

// A constrained normal face can exchange momentum through the normal
// strain of its wet neighbour. These terms are separate from cut shear.
fn normal_force(state: &VoxelMaterialState) -> [f64; 3] {
    normal_force_with_mu(state, MU)
}

fn normal_force_with_mu(state: &VoxelMaterialState, mu: f64) -> [f64; 3] {
    let g = state.geometry();
    let [nx, ny, nz] = g.counts();
    let mut force = [0.; 3];
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let p = [i, j, k];
                let wet = state.cut_cell_geometry().unwrap().fluid_volumes()[g.cell_unchecked(p)];
                if wet == 0. {
                    continue;
                }
                for axis in Axis::ALL {
                    let d = axis.index();
                    let mut q = p;
                    q[d] += 1;
                    if axis != Axis::Y && q[d] == g.counts()[d] {
                        q[d] = 0;
                    }
                    let lo = state.face_active(axis, p);
                    let hi = state.face_active(axis, q);
                    if lo == hi {
                        continue;
                    }
                    let u = state.velocity(axis)[g.face_unchecked(axis, if lo { p } else { q })];
                    force[d] -= 2. * mu * wet * u / g.spacing()[d].powi(2);
                }
            }
        }
    }
    force
}

// Compare at active MAC coordinates in the mass norm. Restricting the
// refinement to Y leaves a contribution from the fixed X and Z spacing.
fn velocity_error(state: &VoxelMaterialState, faces: &[Vec<Face>; 3]) -> f64 {
    let decay = (-RATE * END).exp();
    let mut error = 0.;
    let mut reference = 0.;
    for axis in Axis::ALL {
        for f in &faces[axis.index()] {
            let exact = f.initial * decay;
            error += f.mass * (state.velocity(axis)[f.index] - exact).powi(2);
            reference += f.mass * exact * exact;
        }
    }
    (error / reference).sqrt()
}

fn exact_impulse() -> f64 {
    // F''(0)=2, integral of G on [-1,1] = 256/315.
    let force = 2. * MU * SPEED / HEIGHT * (HALF * 256. / 315.).powi(2);
    force * (-(-RATE * END).exp_m1()) / RATE
}

struct PlateResult {
    impulse_error: f64,
    velocity_error: f64,
    steps: usize,
}

fn compare(n: usize, phase: f64, planar: bool) -> PlateResult {
    let mut state = empty_plate(n, phase);
    state.planar_wall_traction = planar;
    let grid = state.geometry().clone();
    let faces = initialize(&mut state);
    let mut ws = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
    let bound = ws.assemble(&state, || false).unwrap();
    assert!(bound.is_finite() && bound > 0.);
    let steps = (bound * END / 0.8).ceil().max(4.) as usize;
    assert!(steps <= 16);
    let dt = END / steps as f64;
    let before = momentum(&state, &faces);
    let mut wall = [0.; 3];
    let mut source = [0.; 3];
    let mut patch = [0.; 3];
    let mut normal = [0.; 3];
    let mut work_residual = 0_f64;
    for step in 0..steps {
        for (sum, f) in normal.iter_mut().zip(normal_force(&state)) {
            *sum += dt * f;
        }
        for row in state.cut_wall_shear_pa() {
            let (w, tau) = row.unwrap();
            let [x, y, z] = w.area_vector_m2;
            let area = x.hypot(y).hypot(z);
            for (sum, traction) in patch.iter_mut().zip(tau) {
                *sum += dt * area * traction;
            }
        }
        let previous = state.velocity.clone();
        let report = ws.apply(&mut state, dt, || false).unwrap();
        assert_eq!(report.prescribed_work_j, 0.);
        assert!(
            report.work_error <= report.work_budget
                && report.identity_error <= report.arithmetic_budget
        );
        // Recover viscous work from the actual change of face momenta
        // before adding the acceleration source. Stationary walls do no work.
        let mut work = 0.;
        let factor = dt * (-RATE * step as f64 * dt).exp();
        for axis in Axis::ALL {
            let d = axis.index();
            wall[d] += dt * report.wall_reaction.force_n[d];
            for f in &faces[d] {
                let old = previous[d][f.index];
                work += f.mass * old * (state.velocity[d][f.index] - old);
                let delta = factor * f.source;
                state.velocity[d][f.index] += delta;
                source[d] += f.mass * delta;
            }
            state
                .periodic
                .copy_seam(&grid, axis, &mut state.velocity[d]);
        }
        let imbalance = (work + dt * report.dissipation).abs();
        assert!(work < 0. && imbalance < 1e-13);
        work_residual = work_residual.max(imbalance);
    }
    let after = momentum(&state, &faces);
    let mut residual = 0_f64;
    for d in 0..3 {
        let imbalance = after[d] - before[d] + wall[d] - source[d] - normal[d];
        assert!(
            imbalance.abs() < 1e-13 && (wall[d] - patch[d]).abs() < 1e-13,
            "axis={d} momentum={imbalance:e} wall={wall:?} patch={patch:?} normal={normal:?}"
        );
        residual = residual.max(imbalance.abs());
    }
    let exact = exact_impulse();
    let error = wall[0] / exact - 1.;
    let source_error = source[0] / exact - 1.;
    let velocity = velocity_error(&state, &faces);
    eprintln!(
        "PLATE n={n} phase={phase} planar={planar} steps={steps} impulse={:.9e} exact={exact:.9e} relative={error:.7e} source={source_error:.7e} transverse={:.8e} residual={residual:.3e} normal={:.3e} work_J={work_residual:.3e} velocity={velocity:.7e}",
        wall[0],
        wall[1].hypot(wall[2]),
        normal[0]
    );
    assert!(wall[1].hypot(wall[2]) < 1e-13);
    assert!(source_error.abs() < 0.32);
    PlateResult {
        impulse_error: error.abs(),
        velocity_error: velocity,
        steps,
    }
}

fn check_offsets(n: usize, limits: [f64; 4], planar_limits: [f64; 4]) -> [f64; 4] {
    std::array::from_fn(|i| {
        let phase = PHASES[i];
        let standard = compare(n, phase, false);
        let planar = compare(n, phase, true);
        assert_eq!(standard.steps, planar.steps);
        assert!(
            standard.impulse_error < limits[i] && planar.impulse_error < planar_limits[i],
            "n={n} phase={phase} impulse errors {} and {}",
            standard.impulse_error,
            planar.impulse_error
        );
        assert!(
            planar.impulse_error < 0.6 * standard.impulse_error
                && planar.velocity_error < standard.velocity_error,
            "n={n} phase={phase} insufficient improvement in impulse or velocity"
        );
        planar.impulse_error
    })
}

fn check_refinement(coarse: [f64; 4], fine: [f64; 4]) {
    for ((phase, a), b) in PHASES.into_iter().zip(coarse).zip(fine) {
        assert!(b < 0.7 * a, "phase={phase} coarse={a} fine={b}");
    }
}

#[test]
fn evolved_plate_impulse() {
    // Fixture regression limits for the original and opt-in operators.
    let coarse = check_offsets(16, [0.44, 0.91, 0.74, 0.53], [0.20, 0.21, 0.41, 0.27]);
    let medium = check_offsets(32, [0.22, 0.61, 0.46, 0.29], [0.065, 0.065, 0.11, 0.10]);
    check_refinement(coarse, medium);
}

#[test]
#[ignore = "extended 16 x 64 x 16 transient sweep"]
fn evolved_plate_impulse_fine() {
    let medium = PHASES.map(|phase| compare(32, phase, true).impulse_error);
    let fine = check_offsets(64, [0.09, 0.41, 0.31, 0.16], [0.03, 0.025, 0.01, 0.065]);
    check_refinement(medium, fine);
}

mod coupled;
