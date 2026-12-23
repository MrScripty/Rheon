//! Independent physical integrals for two manufactured axial fields.
//! The wall and the bulk operator both contribute to the work comparison.
use super::super::{MaterialViscosityWorkspace, patch_area};
use super::{Axis, CutCellGeometry, CutCellWall, MeshPolicy, VoxelMaterialState, reconstruct};
use crate::{
    CollisionMesh, GridGeometry,
    mesh_import::{MeshPlacement, import_mesh},
    solid_mask::OccupiedSolid,
    voxel_material::{CutWallStencil, MaterialPair, MaterialProperties, ViscosityReport},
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
// Put the two inner walls on x and y face 14 of the 32-cell grid.
const ALIGNED_BRACKET: f64 = 14. - 32. * INNER;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    Full,
    Planar,
    Average,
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

    fn field(self, n: u64, shift: f64, rule: Rule) -> VoxelMaterialState {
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
        state.planar_wall_traction = rule != Rule::Full;
        state.averaged_wall_traction = rule == Rule::Average;
        // Keep identical MAC point values across rules to isolate operator
        // changes. This benchmark does not prescribe wet-face averages.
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

// Count whole panels on the two loaded bracket walls from their physical
// extents. End caps and cut edges leave incomplete tangential apertures.
// With an aligned corner the first full panel touches the other wall.
fn planar_area(solid: Solid, n: u64, shift: f64) -> [f64; 2] {
    if matches!(solid, Solid::Prism) {
        return [0.; 2];
    }
    let n = n as f64;
    let nz = NZ as f64;
    let width = ((INNER + WIDTH) * n + shift).floor() - (INNER * n + shift).ceil();
    let depth = ((1. + DEPTH) * nz / 2.).floor() - ((1. - DEPTH) * nz / 2.).ceil();
    let strip = 2. * depth / (n * nz);
    if shift == ALIGNED_BRACKET {
        [0., (width - 1.) * strip]
    } else {
        [width * strip, 0.]
    }
}

fn measure(solid: Solid, n: u64, shift: f64, rule: Rule) -> [f64; 5] {
    let state = solid.field(n, shift, rule);
    let cut = state.cut_cell_geometry().unwrap();
    let exact = solid.reference();
    let mut area = 0.;
    let mut fallback_area = 0.;
    let mut blended_area = 0.;
    let mut extrapolated_area = 0.;
    let mut force = 0.;
    let mut torque = [0.; 3];
    let [cx, cy, _] = cut.solid_centroid_m();
    let mut leak = 0.;
    let mut rms = 0.;
    let mut peak = 0_f64;
    let mut fit_rms = 0.;
    let mut fit_area = 0.;
    let mut diagnostics = state.cut_wall_units();
    for row in state.cut_wall_shear_pa() {
        let (wall, tau) = row.unwrap();
        let units = diagnostics.next().unwrap().unwrap();
        assert_eq!(wall, units.wall);
        assert_eq!(tau, units.shear_pa);
        if rule == Rule::Full {
            assert_eq!(units.stencil, CutWallStencil::FullCell);
        }
        let patch = patch_area(wall).unwrap();
        assert_eq!([tau[0], tau[1]], [0.; 2]);
        force += patch * tau[2];
        torque[0] += (wall.centroid_m[1] - cy) * patch * tau[2];
        torque[1] -= (wall.centroid_m[0] - cx) * patch * tau[2];
        if let Some(reference) = solid.traction(wall) {
            match units.stencil {
                CutWallStencil::FullCell => fallback_area += patch,
                CutWallStencil::PlanarBlend { cut_weight } => {
                    assert!(cut_weight > 0. && cut_weight < 1.);
                    if rule == Rule::Average {
                        let wet = 1. - (INNER * n as f64 + shift).fract();
                        assert!((cut_weight - wet).abs() < 1e-12);
                    }
                    blended_area += patch;
                }
                CutWallStencil::PlanarExtrapolation => extrapolated_area += patch,
                CutWallStencil::PrismAperture { .. } | CutWallStencil::PrismWedge { .. } => {
                    panic!("unexpected prism stencil")
                }
            }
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
    assert!(diagnostics.next().is_none());
    assert!((area - exact.area).abs() < 1e-12);
    assert!((fit_area - exact.area).abs() < 1e-12);
    let mut workspace = MaterialViscosityWorkspace::new(state.geometry(), LIMIT).unwrap();
    let bound = workspace.assemble(&state, || false).unwrap();
    assert!(bound.is_finite() && bound > 0.);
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
    assert_eq!(workspace.wall_reaction.force_n[..2], [0.; 2]);
    assert!((force - reaction).abs() < 1e-12);
    for (moment, applied) in torque.into_iter().zip(workspace.wall_reaction.torque_n_m) {
        assert!((moment - applied).abs() < 1e-12);
    }
    assert!((fluid_force + reaction).abs() < 1e-12);
    assert!((work + power).abs() < 1e-12);
    assert_eq!(workspace.prescribed_power, 0.);
    assert!(leak < 1e-12);
    let rms = (rms / area).sqrt();
    let fit_rms = (fit_rms / fit_area).sqrt();
    let force_error = reaction / exact.force - 1.;
    let loss_error = power / exact.power - 1.;
    eprintln!(
        "GEOMETRY {solid:?} n={n} shift={shift} rms={rms:.8e} peak={peak:.8e} fit={fit_rms:.8e} support={fit_area:.8e} force={force_error:.8e} leak={leak:.8e} loss={loss_error:.8e} work_W={work:.8e} rule={rule:?} fallback_m2={fallback_area:.8e} blend_m2={blended_area:.8e} extrapolated_m2={extrapolated_area:.8e} bound={bound:.8e}"
    );
    assert!((fallback_area + blended_area + extrapolated_area - exact.area).abs() < 1e-12);
    if rule != Rule::Full {
        let [blend, extrapolated] = planar_area(solid, n, shift);
        assert!((blended_area - blend).abs() < 1e-12);
        assert!((extrapolated_area - extrapolated).abs() < 1e-12);
    }
    [rms, peak, fit_rms, force_error.abs(), loss_error.abs()]
}

fn worst_errors(solid: Solid, n: u64, limits: [f64; 5], rule: Rule) -> [f64; 5] {
    let mut worst = [0_f64; 5];
    for phase in SHIFTS {
        for (m, e) in worst.iter_mut().zip(measure(solid, n, phase, rule)) {
            assert!(e.is_finite());
            *m = m.max(e);
        }
    }
    eprintln!("ENVELOPE {solid:?} n={n} worst={worst:.7?} rule={rule:?}");
    let metrics = ["matched RMS", "peak", "fit RMS", "force", "loss"];
    for ((name, e), limit) in metrics.into_iter().zip(worst).zip(limits) {
        assert!(e < limit, "{solid:?} n={n} {name} {e} exceeds {limit}");
    }
    worst
}

fn traction_and_work(rule: Rule) {
    for solid in [Solid::Prism, Solid::Bracket] {
        // Only the bracket carries shear on the new stencil. Peak error
        // can still occur next to a corner or a cap on the original one.
        let limits = if rule == Rule::Planar && matches!(solid, Solid::Bracket) {
            [
                [0.15, 0.38, 0.08, 0.065, 0.06],
                [0.10, 0.30, 0.04, 0.030, 0.05],
                [0.04, 0.18, 0.01, 0.016, 0.045],
            ]
        } else {
            [
                [0.32, 0.53, 0.18, 0.50, 0.10],
                [0.18, 0.30, 0.05, 0.27, 0.12],
                [0.09, 0.18, 0.012, 0.14, 0.08],
            ]
        };
        let errors = [
            worst_errors(solid, 16, limits[0], rule),
            worst_errors(solid, 32, limits[1], rule),
            worst_errors(solid, 64, limits[2], rule),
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
fn manufactured_geometry_traction_and_work() {
    traction_and_work(Rule::Full);
}

#[test]
#[ignore = "extended 128 x 128 x 12 wall alignment sweep"]
fn manufactured_geometry_fine_alignment() {
    for solid in [Solid::Prism, Solid::Bracket] {
        worst_errors(solid, 128, [0.05, 0.11, 0.003, 0.07, 0.05], Rule::Full);
    }
}

#[test]
fn planar_geometry_traction_and_work() {
    traction_and_work(Rule::Planar);
}

#[test]
#[ignore = "extended 128 x 128 x 12 planar traction alignment sweep"]
fn planar_geometry_fine_alignment() {
    worst_errors(
        Solid::Prism,
        128,
        [0.05, 0.11, 0.003, 0.07, 0.05],
        Rule::Planar,
    );
    worst_errors(
        Solid::Bracket,
        128,
        [0.02, 0.11, 0.003, 0.01, 0.015],
        Rule::Planar,
    );
}

#[test]
fn planar_geometry_aligned_bracket_improves_force() {
    let baseline = measure(Solid::Bracket, 32, ALIGNED_BRACKET, Rule::Full);
    let planar = measure(Solid::Bracket, 32, ALIGNED_BRACKET, Rule::Planar);
    assert!(planar[0] < baseline[0] && planar[3] < baseline[3]);
    assert!(planar[3] < 0.025 && planar[4] < 0.10);
}

#[test]
fn averaged_geometry_prism_falls_back_on_the_incline_and_both_tips() {
    use std::collections::HashSet;

    let shift = SHIFTS[1];
    let full = Solid::Prism.field(32, shift, Rule::Full);
    let average = Solid::Prism.field(32, shift, Rule::Average);
    let cut = average.cut_cell_geometry().unwrap();
    // An X or Y side and the incline cut the same cell at each acute tip.
    // Identify these cells from the mesh fragments, independently of the
    // solver's stencil and its choice of velocity samples.
    let inclined: HashSet<_> = cut
        .walls()
        .iter()
        .filter(|w| w.area_vector_m2[0] > 0. && w.area_vector_m2[1] > 0.)
        .map(|w| w.cell)
        .collect();
    let mut tips = [0.; 2];
    let mut loaded = 0.;
    let mut control = full.cut_wall_units();
    for row in average.cut_wall_units() {
        let sample = row.unwrap();
        let baseline = control.next().unwrap().unwrap();
        let wall = sample.wall;
        assert_eq!(wall, baseline.wall);
        if !inclined.contains(&wall.cell) {
            continue;
        }
        let [x, y, _] = wall.area_vector_m2;
        if x > 0. && y > 0. {
            loaded += patch_area(wall).unwrap();
        } else if x < 0. {
            tips[0] += -x;
        } else if y < 0. {
            tips[1] += -y;
        } else {
            continue; // End caps.
        }
        assert_eq!(sample.stencil, CutWallStencil::FullCell);
        assert_eq!(sample.shear_pa, baseline.shear_pa);
        assert_eq!(sample.sample_cell, baseline.sample_cell);
        assert_eq!(sample.normal_distance_m, baseline.normal_distance_m);
    }
    assert!(control.next().is_none());
    assert!((loaded - Solid::Prism.reference().area).abs() < 1e-12);
    // The upper endpoint of each side is shift cells from the lower
    // grid line, and both sides span the full half-metre extrusion.
    for area in tips {
        assert!((area - 0.5 * shift / 32.).abs() < 1e-12);
    }
    eprintln!("PRISM fallback_incline_m2={loaded:.8e} mixed_side_m2={tips:?}");
}

#[test]
fn averaged_geometry_traction_and_work() {
    let shift = SHIFTS[1];
    for solid in [Solid::Prism, Solid::Bracket] {
        let [full, planar, average] =
            [Rule::Full, Rule::Planar, Rule::Average].map(|rule| measure(solid, 32, shift, rule));
        assert_eq!(average[2], full[2]); // Independent quadratic fit.
        match solid {
            Solid::Prism => {
                assert_eq!(average, full);
                assert_eq!(average, planar);
            }
            Solid::Bracket => {
                // Nonzero loaded blend area is checked against the physical
                // panel count in measure. Both force and work must respond.
                for other in [full, planar] {
                    assert!((average[3] - other[3]).abs() > 1e-10);
                    assert!((average[4] - other[4]).abs() > 1e-10);
                }
            }
        }
        advance(solid, shift, Rule::Average);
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

fn advance(solid: Solid, shift: f64, rule: Rule) -> (VoxelMaterialState, f64, ViscosityReport) {
    let mut state = solid.field(32, shift, rule);
    let mut workspace = MaterialViscosityWorkspace::new(state.geometry(), LIMIT).unwrap();
    let dt = 0.125 / workspace.assemble(&state, || false).unwrap();
    let report = workspace.apply(&mut state, dt, || false).unwrap();
    audit_update(solid, &state, dt, report);
    (state, dt, report)
}

#[test]
fn manufactured_geometry_face_work_after_update() {
    for solid in [Solid::Prism, Solid::Bracket] {
        advance(solid, SHIFTS[1], Rule::Full);
    }
}

#[test]
fn planar_geometry_face_work_after_update() {
    for solid in [Solid::Prism, Solid::Bracket] {
        for shift in SHIFTS {
            advance(solid, shift, Rule::Planar);
        }
    }
    advance(Solid::Bracket, ALIGNED_BRACKET, Rule::Planar);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
fn compare_cuda(solid: Solid, shift: f64, rule: Rule) {
    let (cpu, dt, a) = advance(solid, shift, rule);
    let mut gpu = solid.field(32, shift, rule);
    let mut device = MaterialViscosityWorkspace::new(gpu.geometry(), LIMIT).unwrap();
    let bytes =
        crate::voxel_material::VoxelMaterialSimulation::cuda_viscosity_device_bytes(gpu.geometry())
            .unwrap();
    assert!(bytes <= LIMIT);
    device.enable_cuda(bytes).unwrap();
    let b = device.apply(&mut gpu, dt, || false).unwrap();
    audit_update(solid, &gpu, dt, b);
    assert_eq!(a.cut_wall_shear, b.cut_wall_shear);
    assert_eq!(a.wall_reaction, b.wall_reaction);
    let loss = (a.dissipation / b.dissipation - 1.).abs();
    let bound = (a.spectral_bound / b.spectral_bound - 1.).abs();
    let mut speed = 0_f64;
    for axis in Axis::ALL {
        for (u, v) in cpu.velocity(axis).iter().zip(gpu.velocity(axis)) {
            let difference = (u - v).abs();
            assert!(difference.is_finite());
            speed = speed.max(difference);
        }
    }
    eprintln!(
        "PARITY {solid:?} shift={shift} dt={dt:.8e} loss={loss:.8e} max_speed_diff={speed:.8e} rule={rule:?} bound_diff={bound:.8e}"
    );
    assert!(loss < 1e-11 && speed < 1e-12 && bound < 1e-11);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware"]
fn manufactured_geometry_cuda_parity() {
    for solid in [Solid::Prism, Solid::Bracket] {
        for shift in SHIFTS {
            compare_cuda(solid, shift, Rule::Full);
        }
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware"]
fn planar_geometry_cuda_parity() {
    for solid in [Solid::Prism, Solid::Bracket] {
        for shift in SHIFTS {
            compare_cuda(solid, shift, Rule::Planar);
        }
    }
    compare_cuda(Solid::Bracket, ALIGNED_BRACKET, Rule::Planar);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware"]
fn averaged_geometry_cuda_parity() {
    for solid in [Solid::Prism, Solid::Bracket] {
        compare_cuda(solid, SHIFTS[1], Rule::Average);
    }
}
