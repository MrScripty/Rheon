//! Stationary no-slip box walls in the forced material integrator.
#[path = "../examples/support/pressure_geometry.rs"]
mod bracket;
use rheon::{
    Axis, GridGeometry,
    voxel_material::{
        ForcedCutSimulation as Forced, MaterialPair, MaterialProperties, NoSlipWalls,
        PressureBackend, VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};
use std::array;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Fields = [Vec<f64>; 3];
const SOLID: f64 = 0.08778;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: f64 = 0.125;
const DT: f64 = 1. / 1024.;
const RHO: f64 = 2.;
const MU: f64 = 0.03125;

fn materials() -> MaterialPair {
    MaterialPair::new(
        MaterialProperties::new(RHO, MU).unwrap(),
        MaterialProperties::new(0.5, 0.001).unwrap(),
    )
}

fn config() -> Config {
    Config {
        gravity: [0.; 3],
        pressure: bracket::SETTINGS,
        memory_limit: bracket::LIMIT,
    }
}

fn channel_physics(normal: usize) -> Physics<'static> {
    Physics {
        periodic_axes: array::from_fn(|d| d != normal),
        no_slip_walls: NoSlipWalls(array::from_fn(|d| [d == normal; 2])),
        ..Default::default()
    }
}

fn regular(physics: Physics<'_>, spacing: [f64; 3], phase: f64) -> Simulation {
    let grid = GridGeometry::new([4, 6, 8], spacing, [0.; 3]).unwrap();
    let fractions = vec![phase; grid.cell_len()];
    Simulation::new_with_physics(grid, materials(), &fractions, config(), physics).unwrap()
}

fn channel(normal: usize) -> Forced {
    Forced::new_channel(regular(channel_physics(normal), [H; 3], 1.)).unwrap()
}

fn sealed(shift: f64, no_slip_walls: NoSlipWalls) -> Forced {
    let cut = bracket::geometry(12, shift).unwrap();
    let grid = cut.geometry();
    let sim = Simulation::new_with_cut_cells(
        grid.clone(),
        materials(),
        &vec![0.; grid.cell_len()],
        config(),
        Physics {
            no_slip_walls,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    Forced::new(sim).unwrap()
}

fn samples(grid: &GridGeometry, value: impl Fn(usize, [usize; 3]) -> f64) -> Fields {
    array::from_fn(|d| {
        let [nx, ny, _] = grid.face_counts(AXES[d]);
        (0..grid.face_len(AXES[d]))
            .map(|i| value(d, [i % nx, i / nx % ny, i / (nx * ny)]))
            .collect()
    })
}

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-11, "{got:e} vs {want:e}");
}

#[test]
fn two_tangent_poiseuille_flow_recovers_the_exact_wall_forces_on_every_axis() {
    for normal in 0..3 {
        let mut flow = channel(normal);
        flow.enable_quadratic_outer_walls().unwrap();
        let grid = flow.state().geometry();
        let n = grid.counts()[normal];
        let gap = n as f64 * H;
        let area = (grid.cell_len() / n) as f64 * H * H;
        let mut c = [0.5, -1., 0.25];
        c[normal] = 0.;
        // Exact slab mean of u = c*y*(gap-y). The mean differs from the
        // centre sample by -c*h²/12 even in the wall-adjacent slab.
        let mean = |d: usize, j: usize| {
            let y = (j as f64 + 0.5) * H;
            c[d] * (y * (gap - y) - H * H / 12.)
        };
        let pulse = samples(grid, |d, p| mean(d, p[normal]) / DT);
        let drive = samples(grid, |d, _| 2. * MU * c[d] / RHO);
        let start = flow
            .step(DT, pulse.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        let step = flow
            .step(DT, drive.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        let stress = step.step.viscosity;
        let mut kinetic = 0.;
        let mut loss = 0.;
        let mut correction = 0.;
        for (d, axis) in AXES.into_iter().enumerate() {
            let force = area * MU * c[d] * gap;
            for side in stress.domain_wall_force_n[normal] {
                near(side[d], force);
            }
            near(start.impulse_ns[d], RHO * area * c[d] * gap.powi(3) / 6.);
            near(step.impulse_ns[d], 2. * DT * force);
            for (&u, &a) in flow.state().velocity(axis).iter().zip(&pulse[d]) {
                near(u, a * DT);
            }
            let mass = RHO * area * H;
            let acceleration = 2. * MU * c[d] / RHO;
            for j in 0..n {
                let u = mean(d, j);
                kinetic += 0.5 * mass * u * u;
                loss += mass * acceleration * u;
                correction += 0.5 * mass * (acceleration * DT).powi(2);
            }
        }
        near(start.work_j, kinetic);
        near(stress.kinetic_before, kinetic);
        near(stress.dissipation, loss);
        near(stress.explicit_correction_j, correction);
        near(step.work_j, DT * loss - correction);
        near(stress.kinetic_after + step.work_j, kinetic);
    }
}

#[test]
fn reversed_shear_uses_both_layers_and_the_tighter_time_limit_only_when_selected() {
    let mut bounds = [0.; 2];
    // Near-wall speeds oppose both quadratic wall slopes. The combined
    // bulk and wall work must still dissipate energy.
    let u = [0.125, 1.125, 0., 0., -0.375, -0.03125];
    for (i, quadratic) in [false, true].into_iter().enumerate() {
        let mut flow = channel(1);
        if quadratic {
            flow.enable_quadratic_outer_walls().unwrap();
        }
        let grid = flow.state().geometry();
        let area = (grid.cell_len() / u.len()) as f64 * H * H;
        let pulse = samples(grid, |d, p| if d == 0 { u[p[1]] / DT } else { 0. });
        let zero = samples(grid, |_, _| 0.);
        let idle = zero.each_ref().map(Vec::as_slice);
        flow.step(DT, pulse.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        let stress = flow.step(DT, idle, |_| false).unwrap().step.viscosity;
        bounds[i] = stress.spectral_bound;
        let mut power = u.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f64>();
        for (side, [a, b]) in [[u[0], u[1]], [u[5], u[4]]].into_iter().enumerate() {
            let gradient = if quadratic { 3.5 * a - 0.5 * b } else { 2. * a };
            near(
                stress.domain_wall_force_n[1][side][0],
                area * MU / H * gradient,
            );
            power += a * gradient;
        }
        near(stress.dissipation, power * area * MU / H);
        assert!(stress.kinetic_after < stress.kinetic_before);
        assert!(matches!(
            flow.step(1.01 / bounds[i], idle, |_| false),
            Err(Error::ViscousStability { .. })
        ));
        assert_eq!(flow.state().generation(), 2);
    }
    near(bounds[1], 3. * bounds[0]);
}

#[test]
fn channel_and_wall_requirements_are_checked_before_stepping() {
    let valid = channel_physics(1);
    let mut single_wall = valid;
    single_wall.no_slip_walls.0[1][1] = false;
    let mut one_periodic = valid;
    one_periodic.periodic_axes[0] = false;
    let mut advanced = regular(valid, [H; 3], 1.);
    advanced.step(DT, |_| false).unwrap();
    for sim in [
        regular(single_wall, [H; 3], 1.),
        regular(one_periodic, [H; 3], 1.),
        regular(valid, [H; 3], 0.5),
        advanced,
    ] {
        assert!(matches!(
            Forced::new_channel(sim),
            Err(Error::InvalidSettings)
        ));
    }
    let walls = NoSlipWalls([[true; 2]; 3]);
    let mut non_cubic = Forced::new_channel(regular(valid, [H, H, H * 2.], 0.)).unwrap();
    for flow in [
        &mut non_cubic,
        &mut sealed(0., NoSlipWalls::default()),
        &mut sealed(-0.08, walls),
    ] {
        assert_eq!(
            flow.enable_quadratic_outer_walls(),
            Err(Error::InvalidSettings)
        );
    }
    let mut flow = channel(1);
    let bytes = Simulation::cuda_viscosity_device_bytes(flow.state().geometry()).unwrap();
    assert_eq!(
        flow.enable_cuda_viscosity(bytes - 1),
        Err(Error::BufferLimit {
            required: bytes,
            limit: bytes - 1
        })
    );
    assert!(!flow.uses_cuda_viscosity());
}

fn mixed(flow: &Forced, k: usize) -> Fields {
    let state = flow.state();
    let grid = state.geometry();
    samples(grid, |d, mut p| {
        if let Some(cut) = state.cut_cell_geometry() {
            let f = grid.face_index(AXES[d], p).unwrap();
            if cut.open_areas(AXES[d])[f] == 0. {
                return 0.;
            }
        }
        p[d] %= grid.counts()[d];
        if p[d] == 0 && !state.periodic_axes()[d] {
            return 0.;
        }
        let [x, y, z] = p;
        ((3 * x + 5 * y + 7 * z + 11 * d + k) % 17) as f64 - 7.
    })
}

#[test]
fn mixed_strain_obeys_the_explicit_energy_bound_in_channels_and_around_a_part() {
    // At this placement only the low X wall lacks two full fluid layers.
    let mut walls = NoSlipWalls([[true; 2]; 3]);
    walls.0[0][0] = false;
    for mut flow in [channel(0), sealed(-0.08, walls)] {
        flow.enable_quadratic_outer_walls().unwrap();
        for k in 0..3 {
            let field = mixed(&flow, k);
            let report = flow
                .step(DT, field.each_ref().map(Vec::as_slice), |_| false)
                .unwrap();
            if k == 0 {
                continue;
            }
            let stress = report.step.viscosity;
            // Twice the explicit correction is the squared mass norm of
            // the velocity increment. Check its bound before cancellation
            // with the much larger dissipated energy.
            let loss = DT * stress.dissipation;
            let number = DT * stress.spectral_bound;
            assert!(loss > 0. && number <= 1.);
            assert!(2. * stress.explicit_correction_j <= number * loss);
            assert!(stress.kinetic_after <= stress.kinetic_before - 0.5 * loss);
            assert!(stress.identity_error <= stress.arithmetic_budget);
        }
    }
}

#[test]
fn invalid_seams_closed_faces_and_cancelled_trials_leave_the_channel_unchanged() {
    let mut flow = channel(1);
    flow.enable_quadratic_outer_walls().unwrap();
    let field = mixed(&flow, 1);
    let input = field.each_ref().map(Vec::as_slice);
    flow.step(DT, input, |_| false).unwrap();
    let velocity = AXES.map(|axis| flow.state().velocity(axis).to_vec());
    let pressure = flow.state().pressure().unwrap().to_vec();
    assert_eq!(
        flow.enable_quadratic_outer_walls(),
        Err(Error::InvalidSettings)
    );
    for (d, p) in [(0, [4, 3, 1]), (1, [1, 6, 1]), (2, [1, 1, 8])] {
        let mut invalid = field.clone();
        invalid[d][flow.state().geometry().face_index(AXES[d], p).unwrap()] += 1.;
        assert_eq!(
            flow.step(DT, invalid.each_ref().map(Vec::as_slice), |_| false)
                .unwrap_err(),
            Error::InvalidSettings
        );
    }
    for stage in [Stage::Viscosity, Stage::BeforeCommit] {
        assert_eq!(
            flow.step(DT, input, |s| s == stage).unwrap_err(),
            Error::Cancelled
        );
        assert_eq!(flow.last_report().unwrap().generation, 1);
        assert_eq!(flow.state().time(), DT);
        assert_eq!(flow.state().pressure().unwrap(), pressure);
        for (d, axis) in AXES.into_iter().enumerate() {
            assert_eq!(flow.state().velocity(axis), velocity[d]);
        }
    }
    let report = flow.step(DT, input, |_| false).unwrap();
    assert_eq!(report.step.generation, 2);
    assert!(report.step.viscosity.dissipation > 0.);
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn gpu_bulk_strain_matches_cpu_with_quadratic_channel_and_sealed_cut_walls() {
    for cut in [false, true] {
        let model = || {
            let mut flow = if cut {
                sealed(0., NoSlipWalls([[true; 2]; 3]))
            } else {
                channel(2)
            };
            flow.enable_quadratic_outer_walls().unwrap();
            flow
        };
        let mut cpu = model();
        let mut gpu = model();
        let bytes = Simulation::cuda_viscosity_device_bytes(gpu.state().geometry()).unwrap();
        gpu.enable_cuda_viscosity(bytes).unwrap();
        assert!(gpu.uses_cuda_viscosity());
        assert!(!cpu.uses_cuda_viscosity());
        for k in 0..4 {
            let field = mixed(&cpu, k);
            let input = field.each_ref().map(Vec::as_slice);
            let reference = cpu.step(DT, input, |_| false).unwrap();
            let actual = gpu.step(DT, input, |_| false).unwrap();
            let a = actual.step.viscosity;
            let b = reference.step.viscosity;
            if k > 0 {
                assert!(a.dissipation > 0. && a.kinetic_after < a.kinetic_before);
            }
            near(a.dissipation, b.dissipation);
            near(a.kinetic_after, b.kinetic_after);
            near(a.spectral_bound, b.spectral_bound);
            near(actual.work_j, reference.work_j);
            for (d, axis) in AXES.into_iter().enumerate() {
                near(actual.impulse_ns[d], reference.impulse_ns[d]);
                for side in 0..2 {
                    for component in 0..3 {
                        near(
                            a.domain_wall_force_n[d][side][component],
                            b.domain_wall_force_n[d][side][component],
                        );
                    }
                }
                for (&u, &v) in gpu
                    .state()
                    .velocity(axis)
                    .iter()
                    .zip(cpu.state().velocity(axis))
                {
                    near(u, v);
                }
            }
        }
    }
}
