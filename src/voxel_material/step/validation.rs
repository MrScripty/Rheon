//! Physical checks through the production timestep. The two solenoidal MAC
//! initial conditions are test fixtures only and cannot enter a saved draft.
use super::*;
use crate::voxel_material::MaterialProperties;
use std::f64::consts::{PI, TAU};

fn config() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        memory_limit: 1 << 30,
    }
}

fn homogeneous(mu: f64) -> MaterialPair {
    let fluid = MaterialProperties::new(1., mu).unwrap();
    MaterialPair::new(fluid, fluid)
}

fn periodic_flow(
    grid: &GridGeometry,
    mu: f64,
    solid_box: Option<SolidBox>,
    momentum_transport: MomentumTransport,
    initial: impl Fn(Axis, [f64; 3]) -> f64,
) -> VoxelMaterialSimulation {
    let mut sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid.clone(),
        homogeneous(mu),
        &vec![1.; grid.cell_len()],
        config(),
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            solid_box,
            momentum_transport,
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )
    .unwrap();
    // Count each periodic face once, then copy rather than re-evaluate the seam.
    for axis in Axis::ALL {
        for cell in 0..grid.cell_len() {
            let p = coordinate(grid, cell);
            if sim.state.face_active(axis, p) {
                sim.state.velocity[axis.index()][grid.face_index(axis, p).unwrap()] =
                    initial(axis, grid.face_position(axis, p).unwrap());
            }
        }
        sim.state
            .periodic
            .copy_seam(grid, axis, &mut sim.state.velocity[axis.index()]);
    }
    sim
}

fn specific_energy(state: &VoxelMaterialState) -> f64 {
    let grid = state.geometry();
    let mut sum = 0.;
    for axis in Axis::ALL {
        for i in 0..grid.cell_len() {
            let face = grid.face_index(axis, coordinate(grid, i)).unwrap();
            sum += state.velocity(axis)[face].powi(2);
        }
    }
    0.5 * sum / grid.cell_len() as f64
}

struct Decay {
    energy: f64,
    peak_time: f64,
    peak_rate: f64,
    viscous_loss: f64,
    transport_loss: f64,
    viscous_change: f64,
    projection_loss: f64,
}

fn taylor_green(n: u64, scheme: MomentumTransport, end: usize, steps_per_unit: usize) -> Decay {
    let grid = GridGeometry::new([n; 3], [TAU / n as f64; 3], [0.; 3]).unwrap();
    let mut sim = periodic_flow(
        &grid,
        1. / 1600.,
        None,
        scheme,
        |axis, [x, y, z]| match axis {
            Axis::X => x.sin() * y.cos() * z.cos(),
            Axis::Y => -x.cos() * y.sin() * z.cos(),
            Axis::Z => 0.,
        },
    );
    let mut decay = Decay {
        energy: specific_energy(sim.state()),
        peak_time: 0.,
        peak_rate: 0.,
        viscous_loss: 0.,
        transport_loss: 0.,
        viscous_change: 0.,
        projection_loss: 0.,
    };
    assert!((decay.energy - 0.125).abs() < 1e-12);
    let dt = 1. / steps_per_unit as f64;
    assert_eq!(steps_per_unit % 4, 0);
    let mut max_div = 0_f64;
    let mut previous = decay.energy;
    let mut accepted = 0;
    for quarter in 1..=end * 4 {
        let target = quarter as f64 / 4.;
        while sim.state().time() < target {
            assert!(
                accepted < 4 * end * steps_per_unit,
                "vortex timestep budget"
            );
            let request = dt.min(target - sim.state().time());
            let r = sim
                .step(request, |_| false)
                .unwrap_or_else(|e| panic!("TGV {n} {scheme:?} interval {accepted}: {e:?}"));
            accepted += 1;
            assert!(r.dt > 0. && r.dt <= request && r.time <= target);
            assert!((r.phase_masses[0] - TAU.powi(3)).abs() < 1e-8);
            max_div = max_div.max(r.projection.actual_divergence_max);
            decay.viscous_loss += r.viscosity.dissipation * r.dt / TAU.powi(3);
            // In this constant-density, unforced case only projection follows
            // viscosity. The actual viscous change differs from dt times the
            // dissipation by the explicit update's quadratic energy term.
            let energy = specific_energy(sim.state());
            let advected = r.viscosity.kinetic_before / TAU.powi(3);
            let diffused = r.viscosity.kinetic_after / TAU.powi(3);
            decay.transport_loss += previous - advected;
            decay.viscous_change += advected - diffused;
            decay.projection_loss += diffused - energy;
            assert!(diffused <= advected + 1e-12 && energy <= diffused + 1e-12);
            previous = energy;
        }
        assert_eq!(sim.state().time(), target);
        let energy = previous;
        let rate = (decay.energy - energy) * 4.;
        assert!(energy > 0. && rate > 0.);
        if rate > decay.peak_rate {
            decay.peak_rate = rate;
            decay.peak_time = target - 0.125;
        }
        decay.energy = energy;
        if quarter % 4 == 0 {
            eprintln!(
                "TGV {n} {scheme:?} dt={dt} t={} energy={energy:.8} last_quarter_loss_rate={rate:.8} integrated_viscosity={:.8} max_div={max_div:.2e}",
                target, decay.viscous_loss
            );
        }
    }
    assert!(max_div < config().pressure.divergence_limit);
    assert!(decay.viscous_change > 0. && decay.viscous_change <= decay.viscous_loss + 1e-11);
    let accounted = decay.transport_loss + decay.viscous_change + decay.projection_loss;
    assert!((0.125 - decay.energy - accounted).abs() < 1e-12);
    eprintln!(
        "BUDGET {n} {scheme:?} dt={dt} accepted={accepted} transport={:.9e} viscosity={:.9e} projection={:.9e} total={accounted:.9e}",
        decay.transport_loss, decay.viscous_change, decay.projection_loss
    );
    decay
}

#[test]
fn centered_timestep_accounts_for_the_fastest_row() {
    // Each successive row is more restrictive than the last. A search that
    // stops at the first violation runs out of attempts before reaching it.
    let grid = GridGeometry::new([8, 16, 8], [1.; 3], [0.; 3]).unwrap();
    let mut sim = periodic_flow(
        &grid,
        1e-4,
        None,
        MomentumTransport::Centered,
        |axis, [_, y, _]| if axis == Axis::X { y + 0.5 } else { 0. },
    );
    let report = sim.step(1., |_| false).unwrap();
    assert_eq!(report.attempts, 1);
    assert!((16. * report.dt - 0.475).abs() < 1e-12);
    assert!(regular_courant(sim.state(), report.dt, true).unwrap() <= 0.5);
}

#[test]
fn incremental_pressure_reduces_combined_inviscid_loss() {
    let regular = taylor_green(8, MomentumTransport::Centered, 1, 16);
    let inc = taylor_green(8, MomentumTransport::Incremental, 1, 16);
    assert!(inc.projection_loss < 0.2 * regular.projection_loss);
    assert!(
        (inc.transport_loss + inc.projection_loss).abs()
            < 0.2 * (regular.transport_loss + regular.projection_loss)
    );
}

#[test]
fn taylor_green_short_decay() {
    let sample = taylor_green(8, MomentumTransport::LimitedLinear, 1, 16);
    assert!(sample.energy > 0.08);
}

// Digitized van Rees et al. (2011) spectral result, see validation notes.
// Use independent tolerances. A coarse run finishing is not a turbulence pass.
#[test]
#[ignore = "Re=1600 grid and timestep study, run in release mode"]
fn taylor_green_re1600_study() {
    for (n, scheme, steps) in [
        (16, MomentumTransport::DonorCell, 16),
        (16, MomentumTransport::LimitedLinear, 16),
        (16, MomentumTransport::LimitedLinear, 32),
        (32, MomentumTransport::LimitedLinear, 32),
    ] {
        measure_peak(n, scheme, steps);
    }
}

#[test]
#[ignore = "timestep sensitivity on the 32 cubed mesh, run in release mode"]
fn taylor_green_half_step() {
    measure_peak(32, MomentumTransport::LimitedLinear, 64);
}

#[test]
#[ignore = "large Re=1600 comparison, run in release mode"]
fn taylor_green_fine() {
    measure_peak(48, MomentumTransport::LimitedLinear, 32);
}

#[test]
#[ignore = "centered momentum and energy split, run in release mode"]
fn centered_taylor_green() {
    for n in [16, 32] {
        let limited = measure_peak(n, MomentumTransport::LimitedLinear, 32);
        let centered = measure_peak(n, MomentumTransport::Centered, 32);
        assert!(centered.transport_loss.abs() < limited.transport_loss);
    }
}

#[test]
#[ignore = "fine centered momentum study, run in release mode"]
fn fine_centered_vortex() {
    measure_peak(48, MomentumTransport::Centered, 32);
}

#[test]
#[ignore = "centered timestep sensitivity, run in release mode"]
fn fine_centered_half_step() {
    measure_peak(48, MomentumTransport::Centered, 64);
}

#[test]
#[ignore = "64 cubed centered momentum refinement, run in release mode"]
fn refined_centered_vortex() {
    measure_peak(64, MomentumTransport::Centered, 32);
}

#[test]
#[ignore = "pressure splitting on progressively finer grids"]
fn incremental_study() {
    for n in [16, 32, 48] {
        measure_peak(n, MomentumTransport::Incremental, 32);
    }
}

#[test]
#[ignore = "64 cubed pressure splitting study"]
fn incremental_fine() {
    measure_peak(64, MomentumTransport::Incremental, 32);
}

#[test]
#[ignore = "pressure splitting at half the requested step"]
fn incremental_half() {
    measure_peak(48, MomentumTransport::Incremental, 64);
}

fn measure_peak(n: u64, scheme: MomentumTransport, steps: usize) -> Decay {
    let r = taylor_green(n, scheme, 10, steps);
    let rate_error = r.peak_rate / 0.01289 - 1.;
    let time_error = r.peak_time - 8.86;
    let resolved = rate_error.abs() <= 0.1 && time_error.abs() <= 0.5;
    if scheme == MomentumTransport::Incremental && n >= 48 {
        assert!(resolved, "incremental Taylor–Green peak failed at {n}³");
    }
    eprintln!(
        "TGV {n} {scheme:?} steps/unit={steps} peak={:.8} at {:.3} relative_error={rate_error:+.4} timing_error={time_error:+.3} meets_peak_criteria={resolved}",
        r.peak_rate, r.peak_time
    );
    r
}

// A periodic unit cube with a square bar spanning x. On the four surfaces
// y,z = 1/4,3/4 the axial mode vanishes. Advection and the pressure gradient
// are identically zero. Integrating the heat equation gives the exact decay.
fn axial_bar(n: u64) -> [f64; 2] {
    const MU: f64 = 0.05;
    let h = 1. / n as f64;
    let grid = GridGeometry::new([4, n, n], [0.25, h, h], [0.; 3]).unwrap();
    let q = n as usize / 4;
    let bar =
        SolidBox::new_with_periodic_axes(&grid, [0, q, q], [4, 3 * q, 3 * q], [true; 3]).unwrap();
    let mut flow = periodic_flow(
        &grid,
        MU,
        Some(bar),
        MomentumTransport::DonorCell,
        |axis, [_, y, z]| {
            if axis == Axis::X {
                -(TAU * y).cos() * (TAU * z).cos()
            } else {
                0.
            }
        },
    );
    let mut max_drag = 0_f64;
    let mut max_shear = 0_f64;
    let mut max_balance = 0_f64;
    let steps = 16 * (n / 8).pow(2);
    let dt = 0.25 / steps as f64;
    let momentum = |s: &VoxelMaterialState| {
        (0..grid.cell_len())
            .map(|i| {
                let p = coordinate(&grid, i);
                s.velocity(Axis::X)[grid.face_index(Axis::X, p).unwrap()] * grid.cell_volume()
            })
            .sum::<f64>()
    };
    let mut previous = momentum(flow.state());
    for _ in 0..steps {
        let amplitude = (-8. * PI * PI * MU * flow.state().time()).exp();
        let peak_stress = TAU * MU * amplitude;
        let mut stress_integral = 0.;
        for j in q..3 * q {
            let expected = -peak_stress * (TAU * (j as f64 + 0.5) * h).cos();
            for [y, z] in [[q - 1, j], [3 * q, j], [j, q - 1], [j, 3 * q]] {
                for x in 0..4 {
                    let face = grid.face_index(Axis::X, [x, y, z]).unwrap();
                    let shear = 2. * MU * flow.state().velocity(Axis::X)[face] / h;
                    max_shear = max_shear.max((shear - expected).abs() / peak_stress);
                    stress_integral += shear * 0.25 * h;
                }
            }
        }
        let r = flow.step(dt, |_| false).unwrap();
        assert_eq!(r.dt, dt);
        let load = r.solid_load.unwrap();
        let drag = load.viscosity.force_n[0];
        assert!((drag - stress_integral).abs() < 1e-12);
        assert!(load.pressure.force_n.iter().all(|f| f.abs() < 1e-10));
        max_drag = max_drag.max((drag / (8. * MU * amplitude) - 1.).abs());
        let current = momentum(flow.state());
        max_balance = max_balance.max((current - previous + dt * drag).abs());
        previous = current;
    }
    eprintln!(
        "BAR {n} steps={steps} max_drag_error={max_drag:.6e} max_shear_error={max_shear:.6e} max_impulse_defect={max_balance:.3e}"
    );
    assert!(max_balance < 1e-12);
    [max_drag, max_shear]
}

#[test]
fn transient_bar_drag_and_wall_stress_refine() {
    let coarse = axial_bar(8);
    let fine = axial_bar(16);
    for i in 0..2 {
        assert!(fine[i] < 0.35 * coarse[i] && fine[i] < 0.02);
    }
}

#[test]
#[ignore = "fine wall-stress refinement, run in release mode"]
fn transient_bar_fine() {
    let fine = axial_bar(32);
    assert!(fine.iter().all(|&error| error < 0.005));
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
struct Impulse {
    pressure: f64,
    shear: f64,
    reaction: f64,
    peak_shear: f64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Impulse {
    fn gap(self) -> f64 {
        (self.pressure + self.shear) / self.reaction - 1.
    }
}

// Momentum control volume for the actual example OBJ. Use one fluid (rho = 1)
// in a periodic box to remove inflow, buoyancy and external-wall terms.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn bracket(
    n: u64,
    backend: PressureBackend,
    scheme: MomentumTransport,
) -> (VoxelMaterialSimulation, f64) {
    use crate::{
        CollisionMesh, CutCellGeometry, MeshPolicy,
        mesh_import::{MeshPlacement, import_mesh},
    };
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let source = import_mesh(&path, MeshPlacement::default()).unwrap();
    let mesh = CollisionMesh::new(
        source.vertices,
        source.triangles,
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, config().memory_limit).unwrap();
    let volume = 1. - (0.58 * 0.58 - 0.37 * 0.37) * 0.44;
    assert!((cut.fluid_volumes().iter().sum::<f64>() - volume).abs() < 1e-11);
    let local = scheme == MomentumTransport::DonorCell;
    let constructor = if local {
        VoxelMaterialSimulation::new_with_subcycled_cut_cells
    } else {
        VoxelMaterialSimulation::new_with_cut_cells
    };
    let mut flow = constructor(
        grid.clone(),
        homogeneous(0.001),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [1., 0., 0.],
            ..config()
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            momentum_transport: scheme,
            ..Default::default()
        },
        backend,
        &cut,
    )
    .unwrap();
    if backend.is_cuda() {
        flow.enable_cuda_bulk(config().memory_limit).unwrap();
        assert!(flow.uses_cuda_momentum());
        assert!(flow.uses_cuda_viscosity());
    }
    (flow, volume)
}

#[cfg(not(target_arch = "wasm32"))]
fn bracket_impulse(
    n: u64,
    intervals: usize,
    backend: PressureBackend,
    scheme: MomentumTransport,
) -> Impulse {
    let (mut flow, volume) = bracket(n, backend, scheme);
    let local = flow.uses_local_transport();
    let grid = flow.state().geometry().clone();
    let cut = flow.state().cut_cell_geometry().unwrap().clone();
    let end = 0.0625;
    let cap = end / intervals as f64;
    let mut peak_shear = 0_f64;
    let mut pressure = 0.;
    let mut shear = 0.;
    let mut momentum = 0.;
    let mut max_defect = 0_f64;
    let mut step = 0;
    while flow.state().time() < end {
        step += 1;
        assert!(step <= intervals * 4);
        let request = cap.min(end - flow.state().time());
        let r = flow
            .step(request, |_| false)
            .unwrap_or_else(|e| panic!("bracket {n} step {step}: {e:?}"));
        let dt = r.dt;
        assert!(dt > 0. && dt <= request && r.time <= end);
        let stress = r.viscosity.cut_wall_shear.unwrap();
        assert!(
            stress.mean_magnitude_pa >= 0. && stress.mean_magnitude_pa <= stress.peak_magnitude_pa
        );
        peak_shear = peak_shear.max(stress.peak_magnitude_pa);
        assert!((r.phase_masses[0] - volume).abs() < 1e-10);
        let load = r.solid_load.unwrap();
        pressure += dt * load.pressure.force_n[0];
        shear += dt * load.viscosity.force_n[0];
        // Integrate the staggered field independently, including both sides
        // of each wet cell. Blocked faces have zero velocity.
        let u = flow.state().velocity(Axis::X);
        let previous = momentum;
        momentum = cut
            .fluid_volumes()
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let [x, y, z] = coordinate(&grid, i);
                let face = |k| u[grid.face_index(Axis::X, [k, y, z]).unwrap()];
                0.5 * v * (face(x) + face(x + 1))
            })
            .sum::<f64>();
        let defect =
            (momentum - previous) / dt + load.pressure.force_n[0] + load.viscosity.force_n[0]
                - volume;
        max_defect = max_defect.max(defect.abs());
    }
    assert_eq!(flow.state().time(), end);
    if local {
        assert_eq!(step, intervals);
    }
    if !local {
        // Use the same physical face for every grid, including both edges.
        let mut area = 0.;
        let mut fit_area = 0.;
        let mut mean = [0.; 2];
        let mut peak = [0_f64; 2];
        for estimate in flow.state().cut_wall_shear_estimates() {
            let e = estimate.unwrap();
            let a = e.wall.area_vector_m2[0];
            if a <= 0. || (e.wall.centroid_m[0] - 0.42).abs() > 1e-10 {
                continue;
            }
            area += a;
            if let Some(fit) = e.quadratic_pa {
                fit_area += a;
                for (i, [x, y, z]) in [e.matched_pa, fit].into_iter().enumerate() {
                    let magnitude = x.hypot(y).hypot(z);
                    mean[i] += a * magnitude;
                    peak[i] = peak[i].max(magnitude);
                }
            }
        }
        assert!((area - 0.37 * 0.44).abs() < 1e-12);
        assert!((fit_area - area).abs() < 1e-12);
        eprintln!(
            "INNER {n} {backend:?} matched_mean={:.7e} fit_mean={:.7e} matched_peak={:.7e} fit_peak={:.7e}",
            mean[0] / area,
            mean[1] / area,
            peak[0],
            peak[1]
        );
    }
    let reaction = volume * flow.state().time() - momentum;
    let impulse = Impulse {
        pressure,
        shear,
        reaction,
        peak_shear,
    };
    let gap = impulse.gap();
    eprintln!(
        "BRACKET {n} {backend:?} {scheme:?} steps={step} peak_shear_pa={peak_shear:.8e} pressure_impulse={pressure:.8e} shear_impulse={shear:.8e} inferred={reaction:.8e} relative_defect={gap:+.6e} worst_force_gap={max_defect:.6e}"
    );
    assert!(pressure > 0. && shear > 0. && reaction > 0. && impulse.peak_shear > 0.);
    eprintln!(
        "BRACKET meets_one_percent_impulse_criterion={}",
        gap.abs() < 0.01
    );
    impulse
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "cut-cell impulse study, run in release mode"]
fn transient_bracket_drag_study() {
    let runs = [
        (8, 16),
        (16, 16),
        (16, 32),
        (24, 32),
        (32, 32),
        (48, 32),
        (64, 32),
    ]
    .map(|(n, steps)| {
        bracket_impulse(
            n,
            steps,
            PressureBackend::Multigrid,
            MomentumTransport::DonorCell,
        )
    });
    assert!(runs[1].gap().abs() < runs[0].gap().abs());
    assert!(runs[4].gap().abs() < runs[2].gap().abs());
    let total = |r: Impulse| r.pressure + r.shear;
    assert!((total(runs[2]) / total(runs[1]) - 1.).abs() < 0.01);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "cut-cell centered momentum refinement, run in release mode"]
fn centered_bracket_drag_study() {
    let runs = [16, 32, 48, 64].map(|n| {
        bracket_impulse(
            n,
            32,
            PressureBackend::Multigrid,
            MomentumTransport::Centered,
        )
    });
    assert!(runs[3].gap().abs() < runs[0].gap().abs());
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware"]
fn bracket_impulse_cuda_parity() {
    for scheme in [
        MomentumTransport::DonorCell,
        MomentumTransport::Centered,
        MomentumTransport::Incremental,
    ] {
        let cpu = bracket_impulse(16, 16, PressureBackend::Multigrid, scheme);
        let gpu = bracket_impulse(16, 16, PressureBackend::CudaMultigrid, scheme);
        assert!((cpu.peak_shear / gpu.peak_shear - 1.).abs() < 1e-8);
        assert!((cpu.gap() - gpu.gap()).abs() < 1e-8);
        assert!((cpu.pressure / gpu.pressure - 1.).abs() < 1e-8);
        assert!((cpu.shear / gpu.shear - 1.).abs() < 1e-8);
        assert!((cpu.reaction / gpu.reaction - 1.).abs() < 1e-8);
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware and 1 GiB host memory, run in release mode"]
fn centered_cuda_bracket_refinement() {
    let runs = [16, 32, 48, 64, 128].map(|n| {
        bracket_impulse(
            n,
            32,
            PressureBackend::CudaMultigrid,
            MomentumTransport::Centered,
        )
    });
    assert!(runs[4].gap().abs() < runs[0].gap().abs());
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires NVIDIA CUDA hardware and 1 GiB host memory, run in release mode"]
fn incremental_cuda_bracket_refinement() {
    for n in [16, 32, 48, 64, 128] {
        let result = bracket_impulse(
            n,
            32,
            PressureBackend::CudaMultigrid,
            MomentumTransport::Incremental,
        );
        if n >= 48 {
            assert!(result.gap().abs() < 0.01);
        }
    }
}

#[test]
fn incremental_pressure_follows_the_advected_multigrid_reference() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let f = (0..grid.cell_len())
        .map(|i| if i % 8 == 2 { 0.2 } else { 0.8 })
        .collect::<Vec<_>>();
    let mut flow = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::new(
            MaterialProperties::new(2., 0.01).unwrap(),
            MaterialProperties::new(1., 0.01).unwrap(),
        ),
        &f,
        VoxelMaterialConfig {
            gravity: [0., -1., 0.],
            ..config()
        },
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            momentum_transport: MomentumTransport::Incremental,
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )
    .unwrap();
    flow.state.velocity[0].fill(1.);
    let mut moved = false;
    for _ in 0..6 {
        let old = flow.state().pressure().map(<[f64]>::to_vec);
        let report = flow.step(0.03, |_| false).unwrap();
        let gauge = flow.pressure_reference_cell().unwrap();
        if let Some(previous) = old {
            moved |= previous[gauge].abs() > 1e-6;
        }
        assert_eq!(flow.state().pressure().unwrap()[gauge], 0.);
        assert!(report.projection.actual_divergence_max < 1e-8);
    }
    assert!(moved);
}
