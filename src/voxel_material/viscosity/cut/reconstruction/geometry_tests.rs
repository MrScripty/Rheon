//! Independent physical integrals for two manufactured axial fields.
//! The wall and the bulk operator both contribute to the work comparison.
use super::super::{MaterialViscosityWorkspace, patch_area};
use super::{Axis, CutCellGeometry, CutCellWall, MeshPolicy, VoxelMaterialState, reconstruct};
use crate::{
    CollisionMesh, GridGeometry,
    mesh_import::{MeshPlacement, import_mesh},
    solid_mask::OccupiedSolid,
    voxel_material::{MaterialPair, MaterialProperties, ViscosityReport},
};
use std::f64::consts::SQRT_2;

const LIMIT: usize = 64 << 20;
const MU: f64 = 0.02;
const RHO: f64 = 2.;
const NZ: u64 = 12;
const INNER: f64 = 0.42;
const WIDTH: f64 = 0.37;
const DEPTH: f64 = 0.44;
const H: f64 = 0.375;
const L: f64 = 0.5;
const SLOPE: f64 = 27. / 4.;
const SHIFTS: [f64; 3] = [0., 11. / 16., 7. / 8.];

// A(s) = 27/4 s(1-s)^2 on [0,1], B(v) = (1-v^2)^2 on [-1,1].
// Both vanish elsewhere. The analytical integrals are independent of
// the cells, cut fragments and quadrature used by the solver.
fn a(s: f64) -> f64 {
    if (0.0..=1.0).contains(&s) {
        SLOPE * s * (1. - s).powi(2)
    } else {
        0.
    }
}

fn b(v: f64) -> f64 {
    (1. - v * v).max(0.).powi(2)
}

#[derive(Clone, Copy, Debug)]
enum Solid {
    Prism,
    Bracket,
}

struct Exact {
    area: f64,
    peak: f64,
    force: f64,
    power: f64,
}

impl Solid {
    fn mesh(self) -> CollisionMesh {
        match self {
            Self::Prism => CollisionMesh::new(
                vec![
                    [0.25, 0.25, 0.25],
                    [0.75, 0.25, 0.25],
                    [0.25, 0.75, 0.25],
                    [0.25, 0.25, 0.75],
                    [0.75, 0.25, 0.75],
                    [0.25, 0.75, 0.75],
                ],
                vec![
                    [0, 2, 1],
                    [3, 4, 5],
                    [0, 1, 4],
                    [0, 4, 3],
                    [1, 2, 5],
                    [1, 5, 4],
                    [2, 0, 3],
                    [2, 3, 5],
                ],
                MeshPolicy::ConvexSolid,
            )
            .unwrap(),
            Self::Bracket => {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("examples/scenes/cut-bracket.obj");
                let data = import_mesh(&path, MeshPlacement::default()).unwrap();
                CollisionMesh::new(data.vertices, data.triangles, MeshPolicy::TwoSidedSurface)
                    .unwrap()
            }
        }
    }

    fn velocity(self, [x, y, _]: [f64; 3]) -> f64 {
        match self {
            Self::Prism => a((x + y - 1.) / H) * b((x - y) / L),
            Self::Bracket => a((x - INNER) / WIDTH) * a((y - INNER) / WIDTH),
        }
    }

    // The axial velocity w has no z dependence, vanishes at the walls,
    // and has compact support in the 1 m x 1 m cross section. Dissipation
    // integrates mu ((dw/dx)^2 + (dw/dy)^2) over that section times 1 m.
    fn reference(self) -> Exact {
        let integral_a = SLOPE / 12.;
        let integral_a2 = SLOPE.powi(2) / 105.;
        let integral_da2 = SLOPE.powi(2) * 2. / 15.;
        match self {
            Self::Prism => Exact {
                area: SQRT_2 * L * 0.5,
                peak: MU * SQRT_2 * SLOPE / H,
                force: MU * SLOPE * L * 0.5 / H * 16. / 15.,
                power: MU
                    * (L / H * integral_da2 * 256. / 315. + H / L * integral_a2 * 256. / 105.),
            },
            Self::Bracket => Exact {
                area: 2. * WIDTH * DEPTH,
                peak: MU * SLOPE / WIDTH,
                force: 2. * MU * SLOPE * DEPTH * integral_a,
                power: 2. * MU * integral_a2 * integral_da2,
            },
        }
    }

    // Only the inclined face or the two inner walls carry exact shear.
    // Report pointwise error at the centroid separately from force error.
    fn traction(self, wall: &CutCellWall) -> Option<f64> {
        let [x, y, _] = wall.centroid_m;
        let [nx, ny, _] = wall.area_vector_m2;
        let profile = match self {
            Self::Prism if nx > 0. && ny > 0. => b((x - y) / L),
            Self::Bracket if nx > 0. && (x - INNER).abs() < 1e-12 => a((y - INNER) / WIDTH),
            Self::Bracket if ny > 0. && (y - INNER).abs() < 1e-12 => a((x - INNER) / WIDTH),
            _ => return None,
        };
        Some(profile * self.reference().peak)
    }

    fn field(self, n: u64, shift: f64) -> VoxelMaterialState {
        let h = 1. / n as f64;
        let grid = GridGeometry::new(
            [n, n, NZ],
            [h, h, 1. / NZ as f64],
            [-shift * h, -shift * h, 0.],
        )
        .unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &self.mesh(), LIMIT).unwrap();
        let fluid = MaterialProperties::new(RHO, MU).unwrap();
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            [false, false, true],
            Some(OccupiedSolid::Cut(cut)),
            LIMIT,
        )
        .unwrap();
        let [nx, ny, nz] = grid.counts();
        for j in 0..ny {
            for i in 0..nx {
                let u = self.velocity(grid.face_position(Axis::Z, [i, j, 0]).unwrap());
                for k in 0..nz {
                    let p = [i, j, k];
                    if state.face_active(Axis::Z, p) {
                        state.velocity[2][grid.face_unchecked(Axis::Z, p)] = u;
                    } else {
                        assert_eq!(u, 0.);
                    }
                }
            }
        }
        state
            .periodic
            .copy_seam(&grid, Axis::Z, &mut state.velocity[2]);
        state
    }
}

fn measure(solid: Solid, n: u64, shift: f64) -> [f64; 5] {
    let state = solid.field(n, shift);
    let cut = state.cut_cell_geometry().unwrap();
    let exact = solid.reference();
    let mut area = 0.;
    let mut force = 0.;
    let mut leak = 0.;
    let mut rms = 0.;
    let mut peak = 0_f64;
    let mut fit_rms = 0.;
    let mut fit_area = 0.;
    for row in state.cut_wall_shear_pa() {
        let (wall, tau) = row.unwrap();
        let patch = patch_area(wall).unwrap();
        assert_eq!([tau[0], tau[1]], [0.; 2]);
        force += patch * tau[2];
        if let Some(reference) = solid.traction(wall) {
            let error = (tau[2] - reference) / exact.peak;
            area += patch;
            rms += patch * error.powi(2);
            peak = peak.max(error.abs());
            if let Some(fit) = reconstruct(&state, cut, wall).unwrap() {
                fit_area += patch;
                fit_rms += patch * ((fit[2] - reference) / exact.peak).powi(2);
            }
        } else {
            leak += patch * tau[2].abs();
        }
    }
    assert!((area - exact.area).abs() < 1e-12);
    assert!((fit_area - exact.area).abs() < 1e-12);
    let mut workspace = MaterialViscosityWorkspace::new(state.geometry(), LIMIT).unwrap();
    workspace.assemble(&state, || false).unwrap();
    // K u is the negative of the force applied to the fluid. Integrate
    // all active face forces and their work independently of strain sums.
    let reaction = workspace.wall_reaction.force_n[2];
    let fluid_force = -workspace.ku[2].iter().sum::<f64>();
    let work = -workspace.ku[2]
        .iter()
        .zip(state.velocity(Axis::Z))
        .map(|(k, u)| k * u)
        .sum::<f64>();
    let power = workspace.dissipation;
    assert!((force - reaction).abs() < 1e-12);
    assert!((fluid_force + reaction).abs() < 1e-12);
    assert!((work + power).abs() < 1e-12);
    assert_eq!(workspace.prescribed_power, 0.);
    assert!(leak < 1e-12);
    let rms = (rms / area).sqrt();
    let fit_rms = (fit_rms / fit_area).sqrt();
    let force_error = reaction / exact.force - 1.;
    let loss_error = power / exact.power - 1.;
    eprintln!(
        "GEOMETRY {solid:?} n={n} shift={shift} rms={rms:.8e} peak={peak:.8e} fit={fit_rms:.8e} support={fit_area:.8e} force={force_error:.8e} leak={leak:.8e} loss={loss_error:.8e} work_W={work:.8e}"
    );
    [rms, peak, fit_rms, force_error.abs(), loss_error.abs()]
}

fn worst_errors(solid: Solid, n: u64, limits: [f64; 5]) -> [f64; 5] {
    let mut worst = [0_f64; 5];
    for phase in SHIFTS {
        for (m, e) in worst.iter_mut().zip(measure(solid, n, phase)) {
            assert!(e.is_finite());
            *m = m.max(e);
        }
    }
    eprintln!("ENVELOPE {solid:?} n={n} worst={worst:.7?}");
    let metrics = ["matched RMS", "peak", "fit RMS", "force", "loss"];
    for ((name, e), limit) in metrics.into_iter().zip(worst).zip(limits) {
        assert!(e < limit, "{solid:?} n={n} {name} {e} exceeds {limit}");
    }
    worst
}

#[test]
fn manufactured_geometry_traction_and_work() {
    for solid in [Solid::Prism, Solid::Bracket] {
        let errors = [
            worst_errors(solid, 16, [0.32, 0.53, 0.18, 0.50, 0.10]),
            worst_errors(solid, 32, [0.18, 0.30, 0.05, 0.27, 0.12]),
            worst_errors(solid, 64, [0.09, 0.18, 0.012, 0.14, 0.08]),
        ];
        for pair in errors.windows(2) {
            // Dissipation is less accurate on some intermediate grids.
            for (coarse, fine) in pair[0].into_iter().zip(pair[1]).take(4) {
                assert!(fine < 0.8 * coarse);
            }
        }
    }
}

#[test]
#[ignore = "extended 128 x 128 x 12 wall alignment sweep"]
fn manufactured_geometry_fine_alignment() {
    for solid in [Solid::Prism, Solid::Bracket] {
        worst_errors(solid, 128, [0.05, 0.11, 0.003, 0.07, 0.05]);
    }
}

#[test]
fn manufactured_geometry_rejects_disconnected_prism_tip() {
    // On this grid the obstacle cuts all the way across one cell and
    // leaves two separated pockets. Do not accept a shared pressure.
    let h = 1. / 16.;
    let grid =
        GridGeometry::new([16, 16, NZ], [h, h, 1. / NZ as f64], [-0.375 * h, 0., 0.]).unwrap();
    assert!(matches!(
        CutCellGeometry::from_closed_mesh(&grid, &Solid::Prism.mesh(), LIMIT),
        Err(crate::CutCellError::UnresolvedCell { .. })
    ));
}

// Rebuild the impulse and work from the actual velocity changes. Each
// internal face owns half of each adjacent wet cell. The two z planes
// represent the same periodic faces and must be counted only once.
fn audit_update(solid: Solid, state: &VoxelMaterialState, dt: f64, report: ViscosityReport) {
    let grid = state.geometry();
    let wet = state.cut_cell_geometry().unwrap().fluid_volumes();
    let mut impulse = [0.; 3];
    let mut work = 0.;
    let mut change = 0.;
    let mut quadratic = 0.;
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, nz] = grid.face_counts(axis);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    if !state.face_active(axis, p) {
                        continue;
                    }
                    let mut low = p;
                    low[d] = (p[d] + grid.counts()[d] - 1) % grid.counts()[d];
                    let mass =
                        0.5 * RHO * (wet[grid.cell_unchecked(low)] + wet[grid.cell_unchecked(p)]);
                    let u = if axis == Axis::Z {
                        solid.velocity(grid.face_position(axis, p).unwrap())
                    } else {
                        0.
                    };
                    let v = state.velocity(axis)[grid.face_unchecked(axis, p)];
                    let delta = v - u;
                    impulse[d] += mass * delta;
                    work += mass * delta * u;
                    change += 0.5 * mass * (v * v - u * u);
                    quadratic += 0.5 * mass * delta * delta;
                }
            }
        }
    }
    for (momentum, force) in impulse.into_iter().zip(report.wall_reaction.force_n) {
        assert!((momentum + dt * force).abs() < 1e-13);
    }
    assert!(work < 0. && change < 0. && quadratic > 0.);
    assert_eq!(report.prescribed_work_j, 0.);
    assert!((work + dt * report.dissipation).abs() < 1e-13);
    assert!((change - work - quadratic).abs() < 1e-13);
    assert!((report.kinetic_after - report.kinetic_before - change).abs() < 1e-12);
    assert!(report.work_error <= report.work_budget);
    assert!(report.identity_error <= report.arithmetic_budget);
}

fn advance(solid: Solid, shift: f64) -> (VoxelMaterialState, f64, ViscosityReport) {
    let mut state = solid.field(32, shift);
    let mut workspace = MaterialViscosityWorkspace::new(state.geometry(), LIMIT).unwrap();
    let dt = 0.125 / workspace.assemble(&state, || false).unwrap();
    let report = workspace.apply(&mut state, dt, || false).unwrap();
    audit_update(solid, &state, dt, report);
    (state, dt, report)
}

#[test]
fn manufactured_geometry_face_work_after_update() {
    for solid in [Solid::Prism, Solid::Bracket] {
        advance(solid, SHIFTS[1]);
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware"]
fn manufactured_geometry_cuda_parity() {
    for solid in [Solid::Prism, Solid::Bracket] {
        for shift in SHIFTS {
            let (cpu, dt, a) = advance(solid, shift);
            let mut gpu = solid.field(32, shift);
            let mut device = MaterialViscosityWorkspace::new(gpu.geometry(), LIMIT).unwrap();
            let bytes =
                crate::voxel_material::VoxelMaterialSimulation::cuda_viscosity_device_bytes(
                    gpu.geometry(),
                )
                .unwrap();
            assert!(bytes <= LIMIT);
            device.enable_cuda(bytes).unwrap();
            let b = device.apply(&mut gpu, dt, || false).unwrap();
            audit_update(solid, &gpu, dt, b);
            assert_eq!(a.cut_wall_shear, b.cut_wall_shear);
            assert_eq!(a.wall_reaction, b.wall_reaction);
            let loss = (a.dissipation / b.dissipation - 1.).abs();
            let mut speed = 0_f64;
            for axis in Axis::ALL {
                for (u, v) in cpu.velocity(axis).iter().zip(gpu.velocity(axis)) {
                    let difference = (u - v).abs();
                    assert!(difference.is_finite());
                    speed = speed.max(difference);
                }
            }
            eprintln!(
                "PARITY {solid:?} shift={shift} dt={dt:.8e} loss={loss:.8e} max_speed_diff={speed:.8e}"
            );
            assert!(loss < 1e-11 && speed < 1e-12);
        }
    }
}
