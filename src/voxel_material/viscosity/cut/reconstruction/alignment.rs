//! Translate the grid through a fixed planar surface. Sample a known
//! unsteady profile directly to isolate the wall stencil from the rest
//! of the domain and from time integration error.
use super::super::{MaterialViscosityWorkspace, cubic::estimate, sample};
use super::{Axis, CutCellGeometry, VoxelMaterialState, reconstruct};
use crate::{
    CollisionMesh, GridGeometry, MeshPolicy,
    solid_mask::OccupiedSolid,
    voxel_material::{MaterialPair, MaterialProperties},
};
use std::f64::consts::PI;

mod planar;
mod startup;
mod transient;

const LIMIT: usize = 32 << 20;
const TOP: f64 = 0.5;
const HEIGHT: f64 = 0.5;
const MU: f64 = 0.02;
const RHO: f64 = 2.;
const AREA: f64 = 0.25 * 0.25;
const OFFSETS: [f64; 6] = [0., 1. / 64., 0.25, 0.5, 0.75, 63. / 64.];

// With q = s/H and s normal distance, this solves u_t = nu u_ss + 8 nu/H²
// on [0,H]. Both boundaries are fixed, both velocity scales are 1 m/s.
struct Profile {
    amplitude: f64,
}

impl Profile {
    fn at(t: f64) -> Self {
        Self {
            amplitude: (-MU / RHO * (PI / HEIGHT).powi(2) * t).exp(),
        }
    }

    fn velocity(&self, s: f64) -> f64 {
        let q = s.max(0.) / HEIGHT;
        4. * q * (1. - q) + self.amplitude * (PI * q).sin()
    }

    fn shear(&self) -> f64 {
        MU / HEIGHT * (4. + PI * self.amplitude)
    }

    // Exact viscous dissipation per area from the wall to the first
    // sample, mu integral (du/ds)^2 ds. Wall speed and wall work vanish.
    fn loss(&self, distance: f64) -> f64 {
        let q = distance / HEIGHT;
        let a = self.amplitude;
        let base = 16. * (q - 2. * q * q + 4. / 3. * q.powi(3));
        let cross = 8. * a * ((1. - 2. * q) * (PI * q).sin() + 2. / PI * (1. - (PI * q).cos()));
        let wave = (PI * a).powi(2) * (0.5 * q + (2. * PI * q).sin() / (4. * PI));
        MU / HEIGHT * (base + cross + wave)
    }
}

pub(in crate::voxel_material::viscosity::cut) fn empty_plate(
    n: usize,
    offset: f64,
) -> VoxelMaterialState {
    plate_grid(n, 16, offset, LIMIT)
}

fn plate_grid(n: usize, lateral: usize, offset: f64, limit: usize) -> VoxelMaterialState {
    let t = 1. / lateral as f64;
    let h = 1. / n as f64;
    let grid = GridGeometry::new(
        [lateral as u64, n as u64, lateral as u64],
        [t, h, t],
        [0., -offset * h, 0.],
    )
    .unwrap();
    let corners = (0..8)
        .map(|i| {
            std::array::from_fn(|d| {
                if i & (1 << d) == 0 {
                    0.25
                } else if d == 1 {
                    TOP
                } else {
                    0.75
                }
            })
        })
        .collect();
    let mesh = CollisionMesh::new(
        corners,
        vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, limit).unwrap();
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    VoxelMaterialState::new_with_solid(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        [true, false, true],
        Some(OccupiedSolid::Cut(cut)),
        limit,
    )
    .unwrap()
}

fn fixture(n: usize, offset: f64, velocity: impl Fn(f64) -> f64) -> VoxelMaterialState {
    let mut state = empty_plate(n, offset);
    let grid = state.geometry().clone();
    let [nx, ny, nz] = grid.face_counts(Axis::X);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let p = [i, j, k];
                if state.face_active(Axis::X, p) {
                    let distance = grid.face_position(Axis::X, p).unwrap()[1] - TOP;
                    state.velocity[0][grid.face_unchecked(Axis::X, p)] = velocity(distance);
                }
            }
        }
    }
    state
        .periodic
        .copy_seam(&grid, Axis::X, &mut state.velocity[0]);
    state
}

fn central_square([x, y, z]: [f64; 3]) -> bool {
    (y - TOP).abs() <= 1e-12 && [x, z].into_iter().all(|s| (0.375..0.625).contains(&s))
}

fn force_and_loss(state: &VoxelMaterialState, workspace: &MaterialViscosityWorkspace) -> [f64; 2] {
    let force = workspace.wall_reaction.force_n[0];
    let power = workspace.dissipation;
    let fluid_work_rate: f64 = workspace.ku[0]
        .iter()
        .zip(&state.velocity[0])
        .map(|(k, u)| -k * u)
        .sum();
    assert_eq!(workspace.wall_reaction.force_n[1..], [0., 0.]);
    assert!((workspace.ku[0].iter().sum::<f64>() - force).abs() < 1e-13);
    assert!(power > 0. && (fluid_work_rate + power).abs() < 1e-13);
    [force, power]
}

// Research comparison only. On a straight line normal to the wall, fit
// u(r) = ar + br² + cr³, r = s/h, through three full fluid samples.
// Return the wall traction and the integrated squared polynomial gradient.
fn cubic(h: f64, r: f64, speeds: [f64; 3]) -> [f64; 2] {
    let [u, v, w] = speeds;
    let (u, v, w) = (u / r, v / (r + 1.), w / (r + 2.));
    let c = 0.5 * (w - 2. * v + u);
    let b = v - u - (2. * r + 1.) * c;
    let a = u - r * (b + r * c);
    let integral = a * a * r
        + 2. * a * b * r.powi(2)
        + (4. * b * b / 3. + 2. * a * c) * r.powi(3)
        + 3. * b * c * r.powi(4)
        + 1.8 * c * c * r.powi(5);
    [a, integral].map(|value| value * MU / h)
}

fn compare(n: usize, phase: f64, t: f64) -> [f64; 5] {
    let profile = Profile::at(t);
    let state = fixture(n, phase, |s| profile.velocity(s));
    let grid = state.geometry();
    let h = grid.spacing()[1];
    let distance = h * if phase == 0. { 0.5 } else { 1.5 - phase };
    let mut workspace = MaterialViscosityWorkspace::new(grid, LIMIT).unwrap();
    let cut = state.cut_cell_geometry().unwrap();
    let mut total_area = 0.;
    let mut fit_force = 0.;
    let mut cubic_force = 0.;
    let mut cubic_loss = 0.;
    for wall in cut.walls() {
        if !central_square(wall.centroid_m) {
            continue;
        }
        let area = wall.area_vector_m2[1];
        assert!(area > 0.);
        total_area += area;
        let (p, d) = sample(cut, wall, [0., 1., 0.]).unwrap();
        assert!((d - distance).abs() < 1e-12);
        workspace.cut_shear(&state, cut, wall).unwrap();
        let tau = reconstruct(&state, cut, wall).unwrap().unwrap();
        fit_force += area * tau[0];
        let speeds = std::array::from_fn(|layer| {
            let [i, j, k] = p;
            let q = [i, j + layer, k];
            assert_eq!(
                cut.fluid_volumes()[grid.cell_unchecked(q)],
                grid.cell_volume()
            );
            let u = |i| state.velocity[0][grid.face_unchecked(Axis::X, [i, j + layer, k])];
            0.5 * (u(i) + u(i + 1))
        });
        let [stress, loss] = cubic(h, d / h, speeds);
        let diagnostic = estimate(&state, cut, wall, (p, d)).unwrap().unwrap();
        assert!((stress - diagnostic.shear_pa[0]).abs() < 1e-12);
        assert_eq!(diagnostic.shear_pa[1..], [0., 0.]);
        assert!(
            (diagnostic.noise_gain - cubic(1., d / h, [1., -1., 1.])[0] * (d / h) / MU).abs()
                < 1e-12
        );
        cubic_force += area * diagnostic.shear_pa[0];
        cubic_loss += area * loss;
    }
    assert!((total_area - AREA).abs() < 1e-13);
    let [force, power] = force_and_loss(&state, &workspace);
    assert!((power - force * profile.velocity(distance)).abs() < 1e-13);
    let exact_force = AREA * profile.shear();
    let exact_power = AREA * profile.loss(distance);
    let errors = [
        force / exact_force - 1.,
        fit_force / exact_force - 1.,
        cubic_force / exact_force - 1.,
        power / exact_power - 1.,
        cubic_loss / exact_power - 1.,
    ];
    // The single secant underestimates the gradient of this concave
    // profile. Its squared mean gradient is smaller than the mean square.
    let [matched, fitted, normal, loss, normal_loss] = errors;
    assert!(matched < 0. && loss < 0.);
    assert!(fitted.abs() < matched.abs() && normal.abs() < fitted.abs());
    assert!(normal_loss.abs() < loss.abs());
    assert!((force - AREA * MU * profile.velocity(distance) / distance).abs() < 1e-13);
    eprintln!(
        "ALIGN t={t} n={n} phase={phase} d/h={} exact_N={exact_force:.8e} exact_W={exact_power:.8e} relative={errors:?}",
        distance / h
    );
    errors
}

#[test]
fn planar_wall_alignment() {
    for t in [0.125, 2.] {
        let mut previous = [f64::INFINITY; 5];
        for n in [16, 32, 64, 128] {
            let mut worst = [0_f64; 5];
            for phase in OFFSETS {
                let values = compare(n, phase, t);
                for (max, error) in worst.iter_mut().zip(values) {
                    *max = max.max(error.abs());
                }
            }
            eprintln!("WORST t={t} n={n} {worst:?}");
            // First-order secant, second-order QR fit. The exact fourth
            // derivative vanishes at this particular wall. Test a
            // conservative reduction without assuming that cancellation.
            for ((error, prior), factor) in worst
                .into_iter()
                .zip(previous)
                .zip([0.53, 0.30, 0.15, 0.30, 0.15])
            {
                assert!(error < factor * prior);
            }
            previous = worst;
        }
        for (error, limit) in previous.into_iter().zip([0.02, 0.001, 1e-5, 0.0002, 1e-7]) {
            assert!(error < limit);
        }
    }
}

#[test]
fn planar_wall_alignment_vector_interpolation() {
    // Independently prescribe a profile cubic in the normal coordinate
    // and bilinear in both tangential coordinates. Triangle fragments
    // straddling the diagonal have off-centre centroids.
    let profile = Profile::at(0.125);
    let mut state = fixture(32, 0.25, |s| profile.velocity(s));
    let grid = state.geometry().clone();
    let amplitude = |axis, x: f64, z: f64| {
        if axis == Axis::X {
            1. - x + 2. * z + x * z
        } else {
            -2. + z - 0.3 * x * z
        }
    };
    for sign in [-1., 1.] {
        let plane = if sign > 0. { TOP } else { 0.25 };
        for axis in [Axis::X, Axis::Z] {
            let [nx, ny, nz] = grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        if state.face_active(axis, p) {
                            let [x, y, z] = grid.face_position(axis, p).unwrap();
                            let s = (sign * (y - plane)).max(0.);
                            let value = amplitude(axis, x, z) * s * (1. - s + 0.35 * s * s);
                            state.velocity[axis.index()][grid.face_unchecked(axis, p)] = value;
                        }
                    }
                }
            }
        }
        let mut covered = 0.;
        let mut off_center = false;
        for row in state.cut_wall_cubic_estimates() {
            let row = row.unwrap();
            let area = sign * row.wall.area_vector_m2[1];
            if area <= 0. {
                continue;
            }
            let [x, _, z] = row.wall.centroid_m;
            let supported = [x, z].into_iter().all(|v| (0.3125..0.6875).contains(&v));
            assert_eq!(row.cubic.is_some(), supported);
            if let Some(fit) = row.cubic {
                covered += area;
                off_center |= (16. * x).fract() != 0.5;
                assert_eq!(fit.shear_pa[1], 0.);
                for axis in [Axis::X, Axis::Z] {
                    let exact = MU * amplitude(axis, x, z);
                    assert!((fit.shear_pa[axis.index()] - exact).abs() < 1e-12);
                }
            }
        }
        assert!(off_center && (covered - 0.375_f64.powi(2)).abs() < 1e-13);
    }
}

#[test]
fn planar_wall_alignment_noise_gain() {
    // The sign pattern +,-,+ maximizes derivative error when each
    // sample has an independent absolute error bounded by 1 m/s.
    for r in [0.5, 1.5 - 1. / 64.] {
        let secant = MU / r;
        let [slope, _] = cubic(1., r, [1., -1., 1.]);
        let gain = slope / secant;
        eprintln!("GAIN d/h={r} cubic_to_secant={gain:.6}");
        assert!(gain > 2. && gain < 9.);
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware"]
fn planar_wall_alignment_cuda_parity() {
    // CUDA assembles the bulk strains. The wall pass is shared on the
    // host. Compare complete updates, including every active face.
    for (planar, phase) in OFFSETS.into_iter().flat_map(|p| [(false, p), (true, p)]) {
        let profile = Profile::at(0.125);
        let mut cpu = fixture(32, phase, |s| profile.velocity(s));
        let mut gpu = fixture(32, phase, |s| profile.velocity(s));
        cpu.planar_wall_traction = planar;
        gpu.planar_wall_traction = planar;
        let mut host = MaterialViscosityWorkspace::new(cpu.geometry(), LIMIT).unwrap();
        let mut device = MaterialViscosityWorkspace::new(gpu.geometry(), LIMIT).unwrap();
        let bytes = crate::voxel_material::VoxelMaterialSimulation::cuda_viscosity_device_bytes(
            gpu.geometry(),
        )
        .unwrap();
        assert!(bytes <= LIMIT);
        device.enable_cuda(bytes).unwrap();
        let dt = 0.125 / host.assemble(&cpu, || false).unwrap();
        let a = host.apply(&mut cpu, dt, || false).unwrap();
        let b = device.apply(&mut gpu, dt, || false).unwrap();
        for r in [a, b] {
            assert!(r.kinetic_before > r.kinetic_after);
            assert!(r.dissipation > 0. && r.prescribed_work_j == 0.);
            assert!(r.work_error <= r.work_budget && r.identity_error <= r.arithmetic_budget);
        }
        assert!(a.cut_wall_shear.unwrap().peak_magnitude_pa > 0.);
        assert_eq!(a.cut_wall_shear, b.cut_wall_shear);
        assert_eq!(a.wall_reaction, b.wall_reaction);
        let loss_error = (b.dissipation / a.dissipation - 1.).abs();
        let mut velocity_error = 0_f64;
        for axis in Axis::ALL {
            for (u, v) in cpu.velocity(axis).iter().zip(gpu.velocity(axis)) {
                let delta = (u - v).abs();
                assert!(delta.is_finite());
                velocity_error = velocity_error.max(delta);
            }
        }
        eprintln!(
            "CUDA phase={phase} planar={planar} dt={dt:.6e} relative_loss={loss_error:.6e} velocity_m_s={velocity_error:.6e}"
        );
        assert!(loss_error < 1e-11 && velocity_error < 1e-12);
    }
}
