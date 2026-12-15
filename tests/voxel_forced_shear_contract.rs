//! Compare the recorded pre-diffusion patch tractions with the applied
//! interval loads and a control run that does not request patch output.
#[path = "../examples/support/pressure_geometry.rs"]
mod bracket;
use rheon::{
    Axis, CutCellGeometry, GridGeometry,
    voxel_material::{
        ForcedCutReport, ForcedCutSimulation as Forced, MaterialPair, MaterialProperties,
        MomentumTransport, NoSlipWalls, PressureBackend, VoxelMaterialConfig as Config,
        VoxelMaterialError as Error, VoxelMaterialPhysics as Physics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    },
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const SOLID: f64 = 0.08778;
const DT: f64 = 1. / 2048.;
const CPU: PressureBackend = PressureBackend::Multigrid;

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Full,
    Planar,
    Averaged,
}

fn materials() -> MaterialPair {
    let fluid = MaterialProperties::new(2., 0.002).unwrap();
    MaterialPair::new(fluid, fluid)
}

fn config(memory_limit: usize) -> Config {
    Config {
        gravity: [0.; 3],
        pressure: bracket::SETTINGS,
        memory_limit,
    }
}

fn base(cut: &CutCellGeometry, limit: usize, backend: PressureBackend) -> Simulation {
    let grid = cut.geometry();
    Simulation::new_with_cut_cells(
        grid.clone(),
        materials(),
        &vec![1.; grid.cell_len()],
        config(limit),
        Physics {
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
        cut,
    )
    .unwrap()
}

fn model(cut: &CutCellGeometry, limit: usize, backend: PressureBackend, rule: Rule) -> Forced {
    let mut sim = base(cut, limit, backend);
    if rule == Rule::Planar {
        sim.enable_planar_wall_traction().unwrap();
    }
    if backend.is_cuda() {
        sim.enable_cuda_bulk(bracket::LIMIT).unwrap();
    }
    let mut flow = Forced::new(sim).unwrap();
    if rule == Rule::Averaged {
        flow.enable_averaged_wall_traction().unwrap();
    }
    flow
}

// A divergence-free pulse in four full cells under the low Y wall. The
// two closest full layers have opposing X velocities.
fn pulse(grid: &GridGeometry, scale: f64) -> [Vec<f64>; 3] {
    let mut field = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    for (d, p, sign) in [
        (0, [6, 1, 6], 1.),
        (0, [6, 0, 6], -1.),
        (1, [5, 1, 6], 1.),
        (1, [6, 1, 6], -1.),
    ] {
        field[d][grid.face_index(AXES[d], p).unwrap()] = sign * scale * 128.;
    }
    field
}

fn check_loads(cut: &CutCellGeometry, result: &ForcedCutReport, shear: &[[f64; 3]]) {
    let solid = result.step.solid_load.unwrap();
    assert_eq!(shear.len(), cut.walls().len());
    assert_eq!(solid.viscosity, result.step.viscosity.wall_reaction);
    let mut force = [0.; 3];
    let mut torque = [0.; 3];
    for (wall, tau) in cut.walls().iter().zip(shear) {
        let [x, y, z] = wall.area_vector_m2;
        let area = x.hypot(y).hypot(z);
        assert!((x * tau[0] + y * tau[1] + z * tau[2]).abs() < 1e-13 * area);
        let arm = |d: usize| wall.centroid_m[d] - solid.center_m[d];
        for d in 0..3 {
            let i = (d + 1) % 3;
            let j = (d + 2) % 3;
            force[d] += area * tau[d];
            torque[d] += area * (arm(i) * tau[j] - arm(j) * tau[i]);
        }
    }
    for d in 0..3 {
        assert!((force[d] - solid.viscosity.force_n[d]).abs() < 1e-13);
        assert!((torque[d] - solid.viscosity.torque_n_m[d]).abs() < 1e-13);
    }
}

fn same_state(actual: &Forced, control: &Forced) {
    assert_eq!(actual.state().generation(), control.state().generation());
    assert_eq!(actual.state().time(), control.state().time());
    assert_eq!(actual.state().pressure(), control.state().pressure());
    for axis in AXES {
        assert_eq!(
            actual.state().velocity(axis),
            control.state().velocity(axis)
        );
    }
    let last = |s: &Forced| s.last_report().map(|r| (r.generation, r.solid_load));
    assert_eq!(last(actual), last(control));
}

#[test]
fn signed_shear_precedes_flow_reversal_and_capture_preserves_all_three_trajectories() {
    let cut = bracket::geometry(12, 0.).unwrap();
    let cell = cut.geometry().cell_index([5, 2, 6]).unwrap();
    let patch = cut
        .walls()
        .iter()
        .position(|w| w.cell == cell && w.area_vector_m2[1] < 0.)
        .unwrap();
    let peaks = [Rule::Full, Rule::Planar, Rule::Averaged].map(|rule| {
        let mut actual = model(&cut, bracket::LIMIT, CPU, rule);
        let mut control = model(&cut, bracket::LIMIT, CPU, rule);
        let mut positive = 0.;
        for (k, scale) in [1., -2., 0.].into_iter().enumerate() {
            let field = pulse(cut.geometry(), scale);
            let input = field.each_ref().map(Vec::as_slice);
            let (r, shear) = actual.step_with_wall_shear(DT, input, |_| false).unwrap();
            let reference = control.step(DT, input, |_| false).unwrap();
            same_state(&actual, &control);
            assert_eq!(r.impulse_ns, reference.impulse_ns);
            assert_eq!(r.work_j, reference.work_j);
            assert_eq!(
                actual.state().uses_planar_wall_traction(),
                rule != Rule::Full
            );
            assert_eq!(
                actual.state().uses_averaged_wall_traction(),
                rule == Rule::Averaged
            );
            check_loads(&cut, &r, &shear);
            let end = actual
                .state()
                .cut_wall_shear_pa()
                .nth(patch)
                .unwrap()
                .unwrap()
                .1[0];
            match k {
                0 => {
                    assert!(shear.iter().all(|&tau| tau == [0.; 3]));
                    assert!(end > 1e-5);
                }
                1 => {
                    positive = shear[patch][0];
                    assert!(positive > 1e-5 && end < -1e-5);
                }
                _ => assert!(shear[patch][0] < -1e-5),
            }
        }
        positive
    });
    for other in &peaks[..2] {
        assert!((peaks[2] - other).abs() > 1e-6, "{peaks:?}");
    }
}

#[test]
fn exact_output_budget_survives_cancellation_and_retry_with_nonzero_wall_speed() {
    let cut = bracket::geometry(12, 0.).unwrap();
    let required = base(&cut, bracket::LIMIT, CPU).allocated_bytes()
        + cut.walls().len() * size_of::<[f64; 3]>();
    let field = pulse(cut.geometry(), 1.);
    let input = field.each_ref().map(Vec::as_slice);
    let limit = required - 1;
    let mut tight = model(&cut, limit, CPU, Rule::Full);
    assert_eq!(
        tight
            .step_with_wall_shear(DT, input, |_| false)
            .unwrap_err(),
        Error::BufferLimit { required, limit }
    );
    assert_eq!(tight.state().generation(), 0);
    assert!(tight.last_report().is_none());
    tight.step(DT, input, |_| false).unwrap();
    assert_eq!(
        tight.enable_averaged_wall_traction(),
        Err(Error::UnsupportedPlanarTraction)
    );
    assert!(!tight.state().uses_planar_wall_traction());
    let mut flow = model(&cut, required, CPU, Rule::Averaged);
    let mut reference = model(&cut, bracket::LIMIT, CPU, Rule::Averaged);
    for s in [&mut flow, &mut reference] {
        s.step(DT, input, |_| false).unwrap();
    }
    for stage in [Stage::Viscosity, Stage::BeforeCommit] {
        assert_eq!(
            flow.step_with_wall_shear(DT, input, |s| s == stage)
                .unwrap_err(),
            Error::Cancelled
        );
        same_state(&flow, &reference);
    }
    let mut invalid = input;
    invalid[2] = &invalid[2][1..];
    assert_eq!(
        flow.step_with_wall_shear(DT, invalid, |_| false)
            .unwrap_err(),
        Error::LengthMismatch
    );
    same_state(&flow, &reference);
    let (r, observed) = flow.step_with_wall_shear(DT, input, |_| false).unwrap();
    let (_, clean) = reference
        .step_with_wall_shear(DT, input, |_| false)
        .unwrap();
    assert_eq!(observed, clean);
    assert!(observed.iter().flatten().any(|v| v.abs() > 1e-5));
    check_loads(&cut, &r, &observed);
    same_state(&flow, &reference);
}

#[test]
fn channels_reject_embedded_wall_modes_without_advancing() {
    let grid = GridGeometry::new([4; 3], [0.25; 3], [0.; 3]).unwrap();
    let sim = Simulation::new_with_physics(
        grid.clone(),
        materials(),
        &vec![1.; grid.cell_len()],
        config(bracket::LIMIT),
        Physics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            ..Default::default()
        },
    )
    .unwrap();
    let mut flow = Forced::new_channel(sim).unwrap();
    assert_eq!(
        flow.enable_averaged_wall_traction(),
        Err(Error::UnsupportedPlanarTraction)
    );
    let zero = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    assert_eq!(
        flow.step_with_wall_shear(DT, zero.each_ref().map(Vec::as_slice), |_| false)
            .unwrap_err(),
        Error::InvalidSettings
    );
    assert_eq!(flow.state().generation(), 0);
    assert!(flow.last_report().is_none());
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn gpu_bulk_and_multigrid_match_cpu_on_each_averaged_patch() {
    let cut = bracket::geometry(12, 0.).unwrap();
    let mut cpu = model(&cut, bracket::LIMIT, CPU, Rule::Averaged);
    let mut gpu = model(
        &cut,
        bracket::LIMIT,
        PressureBackend::CudaMultigrid,
        Rule::Averaged,
    );
    assert!(gpu.uses_cuda_viscosity());
    for scale in [1., -2., 0.] {
        let field = pulse(cut.geometry(), scale);
        let input = field.each_ref().map(Vec::as_slice);
        let (_, expected) = cpu.step_with_wall_shear(DT, input, |_| false).unwrap();
        let (step, actual) = gpu.step_with_wall_shear(DT, input, |_| false).unwrap();
        check_loads(&cut, &step, &actual);
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
            assert!((a - b).abs() < 1e-10, "{a:e} vs {b:e}");
        }
    }
}
