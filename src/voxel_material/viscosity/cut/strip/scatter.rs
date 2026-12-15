//! A 3D trial viscosity stage on the finite plate. Only top-side X
//! columns are partitioned. All other directions and the edge patches
//! retain the existing operator, including fallback to full cells.
use super::super::{MaterialViscosityWorkspace as Workspace, patch_area, visit_terms};
use super::{Axis, Column, State, Strip, columns, plate};
use crate::voxel_material::face_mass;

const LIMIT: usize = 64 << 20;
struct Line<const N: usize> {
    col: Column<N>,
    strip: Strip<N>,
    // Low/high Y velocities on each X-Y strain edge.
    normal: Vec<[usize; 2]>,
}

impl<const N: usize> Line<N> {
    fn new(state: &State, split: usize) -> Vec<Self> {
        let grid = &state.grid;
        let [dx, _, dz] = grid.spacing();
        let rho = state.materials.density(1.);
        let mu = state.materials.viscosity(1.);
        columns(state, Axis::Y, 1, Axis::X)
            .unwrap()
            .into_iter()
            .map(|col| {
                let strip = Strip::new(&col, dx * dz, rho, mu, split);
                let [x, y, z] = col.origin;
                let normal = (1..N)
                    .map(|i| [x - 1, x].map(|a| grid.face_unchecked(Axis::Y, [a, y + i, z])))
                    .collect();
                Self { col, strip, normal }
            })
            .collect()
    }

    // Remove the covered mixed shear rows. Both derivatives
    // and their transpose scatter must move to the fine representation.
    fn detach(&self, s: &State, ws: &mut Workspace) -> [f64; N] {
        let [dx, h, _] = s.grid.spacing();
        let mut cross = [0.; N];
        for (i, c) in cross[1..].iter_mut().enumerate() {
            let [a, b] = self.normal[i];
            let x = self.col.faces[i];
            let y = self.col.faces[i + 1];
            *c = (s.velocity[1][b] - s.velocity[1][a]) / dx;
            let g = (s.velocity[0][y] - s.velocity[0][x]) / h + *c;
            let f = self.col.wet;
            let harmonic = if i == 0 { 2. * f / (1. + f) } else { 1. };
            let j = self.strip.mu * s.grid.cell_volume() * harmonic * g;
            ws.ku[0][x] += j / h;
            ws.ku[0][y] -= j / h;
            ws.ku[1][a] += j / dx;
            ws.ku[1][b] -= j / dx;
            ws.dissipation -= j * g;
        }
        cross
    }

    fn energy(&self) -> f64 {
        let mut mean = [0.; N];
        let mut k = 0.;
        for l in &self.strip.layers {
            mean[l.parent] += l.width * l.deviation;
            k += 0.5 * self.strip.rho * l.width * l.deviation.powi(2);
        }
        assert!(mean.into_iter().all(|v| v.abs() < 1e-14));
        k
    }
}

fn detach_wall<const N: usize>(s: &State, ws: &mut Workspace, lines: &[Line<N>]) -> Vec<f64> {
    let cut = s.cut_cell_geometry().unwrap();
    let mut fraction = vec![0.; cut.walls().len()];
    for line in lines {
        for &id in line.col.patches.iter().flatten() {
            fraction[id] += 0.5;
            assert!(fraction[id] <= 1.);
        }
    }
    let mut force = vec![0.; fraction.len()];
    for (id, (item, share)) in s.cut_wall_shear_pa().zip(fraction).enumerate() {
        let (wall, shear) = item.unwrap();
        let area = patch_area(wall).unwrap();
        force[id] = area * shear[0] * (1. - share);
        if share == 0. {
            continue;
        }
        visit_terms(s, cut, wall, area, |dofs, k, terms| {
            assert_eq!(terms.len(), 1);
            if terms[0].0 == Axis::X {
                let v = dofs
                    .iter()
                    .map(|d| d.coefficient * s.velocity[0][d.index])
                    .sum::<f64>();
                ws.dissipation -= share * k * v * v;
                for d in dofs {
                    ws.ku[0][d.index] -= share * k * v * d.coefficient;
                }
            }
            Ok(())
        })
        .unwrap();
    }
    force
}

struct Result3d {
    loss: f64,
    force: Vec<f64>,
    shear: f64,
    error: f64,
    momentum: f64,
}

// This test deliberately starts with the ordinary bulk assembly on
// either backend. The old stability bound is retained for the explicit
// part. The remaining transverse increments are tested at small steps.
fn apply<const N: usize>(
    s: &mut State,
    ws: &mut Workspace,
    lines: &mut [Line<N>],
    dt: f64,
    du: f64,
    theta: f64,
) -> Result3d {
    let [dx, _, dz] = s.grid.spacing();
    let area = dx * dz;
    let bound = ws.assemble(s, || false).unwrap();
    assert!(bound * dt <= 1., "explicit number {}", bound * dt);
    // Preserve the normal strain reaction from blocked X faces.
    let blocked = ws.ku[0].iter().sum::<f64>() - ws.wall_reaction.force_n[0];
    let mut force = detach_wall(s, ws, lines);
    let mut normal = vec![0.; s.velocity[1].len()];
    let mut tangent = vec![0.; s.velocity[0].len()];
    let mut shear = 0.;
    let mut change = 0.;
    let mut local_loss = 0.;
    let mut damping = 0.;
    let cut = s.cut_cell_geometry().unwrap();
    for line in lines {
        let cross = line.detach(s, ws);
        let col = &line.col;
        let old = col.faces.map(|i| s.velocity[0][i]);
        let delta = std::array::from_fn(|i| du - dt * ws.ku[0][col.faces[i]] / col.mass_kg[i]);
        let before = line.energy();
        let r = line.strip.advance(old, delta, cross, dt, theta).unwrap();
        change += area * (line.energy() - before);
        local_loss += area * r.dissipation;
        // Only the unresolved part is additional to the MAC update.
        damping += area * r.damping;
        for i in 0..N {
            damping -= (theta - 0.5) * col.mass_kg[i] * (r.means[i] - old[i]).powi(2);
            tangent[col.faces[i]] = r.means[i] - old[i] - delta[i];
        }
        for ([a, b], value) in line
            .normal
            .iter()
            .copied()
            .zip(r.transverse.into_iter().skip(1))
        {
            normal[a] += area * value / dx;
            normal[b] -= area * value / dx;
        }
        for &id in col.patches.iter().flatten() {
            let piece = patch_area(&cut.walls()[id]).unwrap();
            force[id] += 0.5 * piece * r.impulse / dt;
        }
        if col.origin == [8, s.grid.counts()[1] / 2, 8] {
            shear = r.impulse / dt;
        }
    }

    let mut work = 0.;
    let mut correction = 0.;
    let mut momentum = 0.;
    let mut normal_impulse = 0.;
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, nz] = s.grid.face_counts(axis);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    let m = face_mass(s, &s.liquid_fraction, axis, p).unwrap();
                    if m == 0. {
                        continue;
                    }
                    let f = s.grid.face_unchecked(axis, p);
                    let old = s.velocity[d][f];
                    let bulk = -dt * ws.ku[d][f];
                    let external = if d == 0 { du } else { 0. };
                    let transverse = if d == 1 { normal[f] } else { 0. };
                    let local = if d == 0 { tangent[f] } else { 0. };
                    let new = old + external + (bulk + transverse) / m + local;
                    s.velocity[d][f] = new;
                    change += 0.5 * m * (new * new - old * old);
                    damping += (theta - 0.5) * m * (new - old).powi(2);
                    work += m * external * (old + theta * (new - old));
                    correction += theta * (new - old) * (bulk + transverse);
                    if d == 0 {
                        momentum += m * (new - old - external);
                    }
                    normal_impulse += transverse;
                }
            }
        }
        s.periodic.copy_seam(&s.grid, axis, &mut s.velocity[d]);
    }
    let loss = dt * ws.dissipation + local_loss;
    let error = (change + loss + damping - work - correction).abs();
    let momentum = (momentum + dt * (force.iter().sum::<f64>() + blocked)).abs();
    assert!(normal_impulse.abs() < 1e-14);
    assert!(damping >= -1e-14 && change <= work + 1e-13);
    assert!(
        loss >= 0. && error < 1e-13 && momentum < 1e-13,
        "loss={loss:e} energy={error:e} momentum={momentum:e}"
    );
    Result3d {
        loss,
        force,
        shear,
        error,
        momentum,
    }
}

fn workspace(s: &State, cuda: bool) -> Workspace {
    let ws = Workspace::new(&s.grid, LIMIT).unwrap();
    if cuda {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            let bytes =
                crate::voxel_material::VoxelMaterialSimulation::cuda_viscosity_device_bytes(
                    &s.grid,
                )
                .unwrap();
            assert!(bytes <= LIMIT);
            let mut device = ws;
            device.enable_cuda(bytes).unwrap();
            return device;
        }
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        panic!("CUDA unavailable in this build");
    }
    ws
}

fn evolve<const N: usize>(
    flow: plate::Flow,
    n: usize,
    wet: f64,
    steps: usize,
    split: usize,
    cuda: bool,
) -> [f64; 3] {
    let mut s = plate::fixture(n, wet, flow);
    let col = plate::central::<N>(&s);
    let reduced = plate::run(&s, &col, flow, split, steps);
    let mut lines = Line::<N>::new(&s, split);
    let mut ws = workspace(&s, cuda);
    let impulsive = matches!(flow, plate::Flow::Impulse | plate::Flow::GradedImpulse);
    let mut endpoint = 0.;
    let mut impulse = [0.; 2];
    let mut u = vec![if impulsive { 1. } else { 0. }; n / 2];
    for stage in plate::schedule(flow, split, steps) {
        // Restore translation symmetry and retain only the central
        // profile, including its fine-scale deviations, between updates.
        for axis in Axis::ALL {
            s.velocity[axis.index()].fill(0.);
        }
        let mid = lines
            .iter()
            .position(|l| l.col.origin == col.origin)
            .unwrap();
        let shape = lines[mid]
            .strip
            .layers
            .iter()
            .map(|l| l.deviation)
            .collect::<Vec<_>>();
        for l in &mut lines {
            for (layer, &v) in l.strip.layers.iter_mut().zip(&shape) {
                layer.deviation = v;
            }
        }
        for z in 0..16 {
            for (j, &v) in u.iter().enumerate() {
                for x in 0..=16 {
                    let f = s.grid.face_unchecked(Axis::X, [x, n / 2 + j, z]);
                    s.velocity[0][f] = v;
                }
            }
        }
        let r = apply(&mut s, &mut ws, &mut lines, stage.dt, stage.du, stage.theta);
        impulse[stage.window] += r.shear * stage.dt;
        for (j, v) in u.iter_mut().enumerate() {
            *v = s.velocity[0][s.grid.face_unchecked(Axis::X, [8, n / 2 + j, 8])];
        }
        if stage.end_window {
            let w = &reduced[stage.window];
            let bulk = (u[0] * wet + u[1..].iter().sum::<f64>()) / (wet + u.len() as f64 - 1.);
            endpoint = lines[mid].strip.shear(u[0]);
            assert!((endpoint - w.endpoint).abs() < 1e-12);
            assert!((bulk - w.bulk).abs() < 1e-13);
        }
    }
    for (value, w) in impulse.into_iter().zip(reduced) {
        assert!(
            (value - w.impulse).abs() < 1e-14,
            "measured {value}, expected {}",
            w.impulse
        );
    }
    [impulse[0], impulse[1], endpoint]
}

#[test]
fn central_profile_matches_the_finite_plate() {
    for wet in [0.16, 0.88, 1.] {
        evolve::<4>(plate::Flow::Ramp, 16, wet, 12, 8, false);
    }
}

fn uneven(cuda: bool) -> (State, Result3d) {
    let mut s = plate::fixture(24, 0.37, plate::Flow::Impulse);
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, nz] = s.grid.face_counts(axis);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    if s.face_active(axis, p) {
                        let f = s.grid.face_unchecked(axis, p);
                        s.velocity[d][f] = ((11 * f + 5 * d) % 29) as f64 / 29. - 0.5;
                    }
                }
            }
        }
        s.periodic.copy_seam(&s.grid, axis, &mut s.velocity[d]);
    }
    let mut lines = Line::<4>::new(&s, 8);
    let mut ws = workspace(&s, cuda);
    let mut step = |s: &mut State| apply(s, &mut ws, &mut lines, 0.0002, 0., 0.5);
    let first = step(&mut s);
    let r = step(&mut s);
    assert!(first.loss > r.loss && r.loss > 0.);
    assert!(first.shear != r.shear && r.error < 1e-13 && r.momentum < 1e-13);
    assert!(r.force.iter().any(|&f| f != 0.));
    (s, r)
}

#[test]
fn mixed_strain_work_and_patch_impulse() {
    uneven(false);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires a CUDA device"]
fn cpu_cuda_strip_parity() {
    let (s, a) = uneven(false);
    let (t, b) = uneven(true);
    let diff = |x: &[f64], y: &[f64]| {
        x.iter()
            .zip(y)
            .map(|(x, y)| (x - y).abs())
            .fold(0_f64, f64::max)
    };
    for d in 0..3 {
        assert!(diff(&s.velocity[d], &t.velocity[d]) < 1e-13);
    }
    assert!(diff(&a.force, &b.force) < 1e-13 && (a.loss - b.loss).abs() < 1e-13);
    for (n, wet) in [(96, 0.16), (128, 0.88)] {
        let cpu = evolve::<4>(plate::Flow::Ramp, n, wet, 12, 32, false);
        let gpu = evolve::<4>(plate::Flow::Ramp, n, wet, 12, 32, true);
        eprintln!("PLATE 3D n={n} wet={wet} CPU {cpu:?} CUDA {gpu:?}");
        assert!(diff(&cpu, &gpu) < 1e-14);
    }
    let cpu = evolve::<7>(plate::Flow::Impulse, 128, 0.16, 192, 32, false);
    let gpu = evolve::<7>(plate::Flow::Impulse, 128, 0.16, 192, 32, true);
    eprintln!("PLATE 3D impulse CPU {cpu:?} CUDA {gpu:?}");
    assert!(diff(&cpu, &gpu) < 1e-12);
    let cpu = evolve::<7>(plate::Flow::GradedImpulse, 128, 0.16, 48, 32, false);
    let gpu = evolve::<7>(plate::Flow::GradedImpulse, 128, 0.16, 48, 32, true);
    eprintln!("PLATE 3D graded CPU {cpu:?} CUDA {gpu:?}");
    assert!(diff(&cpu, &gpu) < 1e-12);
}
