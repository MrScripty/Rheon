//! Small-cell transport on the same cylinder and water column as the 128³ case.
#[path = "../examples/support/cut_cylinder.rs"]
mod cut_cylinder;
use rheon::{
    Axis, CutCellGeometry, GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MomentumTransport, PressureBackend, ThermalConfig, ThermalInput,
        VoxelConstituents, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialStage,
    },
};

const N: usize = 16;
const LIMIT: usize = 64 << 20;
const CPU: PressureBackend = PressureBackend::Multigrid;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn cylinder() -> CutCellGeometry {
    let grid = GridGeometry::new([N as u64; 3], [1. / N as f64; 3], [0.; 3]).unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &cut_cylinder::cylinder().unwrap(), LIMIT).unwrap()
}

fn build(
    cut: &CutCellGeometry,
    local: bool,
    backend: PressureBackend,
    memory_limit: usize,
    physics: VoxelMaterialPhysics<'_>,
) -> Result<Simulation, VoxelMaterialError> {
    let grid = cut.geometry();
    let fractions: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i % N < N / 2))
        .collect();
    let config = VoxelMaterialConfig {
        gravity: [0., 0., -9.81],
        memory_limit,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
    };
    let create = if local {
        Simulation::new_with_subcycled_cut_cells
    } else {
        Simulation::new_with_cut_cells
    };
    create(
        grid.clone(),
        MaterialPair::water_air(),
        &fractions,
        config,
        physics,
        backend,
        cut,
    )
}

fn run(cut: &CutCellGeometry, local: bool, steps: usize) -> Simulation {
    let mut sim = build(cut, local, CPU, LIMIT, Default::default()).unwrap();
    let dt = 0.036 / steps as f64;
    for _ in 0..steps {
        let r = sim.step(dt, |_| false).unwrap();
        assert_eq!(r.dt, dt);
    }
    assert!((sim.state().time() - 0.036).abs() < 1e-15);
    sim
}

#[test]
fn refinement_reduces_wet_volume_weighted_phase_error() {
    let cut = cylinder();
    let reference = run(&cut, false, 24);
    let error = |steps| {
        let sim = run(&cut, true, steps);
        cut.fluid_volumes()
            .iter()
            .zip(sim.state().liquid_fraction())
            .zip(reference.state().liquid_fraction())
            .map(|((&v, &a), &b)| v * (a - b).abs())
            .sum::<f64>()
    };
    let coarse = error(3);
    let fine = error(6);
    eprintln!("phase errors in m³ at 36 ms, coarse {coarse:e}, fine {fine:e}");
    assert!(fine < 0.75 * coarse && coarse < 0.005);
}

fn check_endpoint(sim: &Simulation) -> f64 {
    let state = sim.state();
    let cut = state.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let dt = sim.last_report().unwrap().dt;
    let mut maximum = 0.0_f64;
    for (i, &v) in cut.fluid_volumes().iter().enumerate() {
        if v == 0. {
            continue;
        }
        assert!((0.0..=1.).contains(&state.liquid_fraction()[i]));
        let p = [i % N, i / N % N, i / (N * N)];
        let mut total = 0.;
        let mut net = 0.;
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut high = p;
            high[d] += 1;
            for (q, sign) in [(p, -1.), (high, 1.)] {
                let index = grid.face_index(axis, q).unwrap();
                let flux = state.velocity(axis)[index] * cut.open_areas(axis)[index];
                total += flux.abs();
                net += sign * flux;
            }
        }
        assert!(net.abs() / v <= sim.config().pressure.divergence_limit);
        let courant = dt * (net.abs() + total) / (2. * v);
        assert!(
            courant
                <= if v < 0.5 * grid.cell_volume() {
                    4.0
                } else {
                    0.5
                }
        );
        maximum = maximum.max(courant);
    }
    maximum
}

fn exact_state(a: &Simulation, b: &Simulation) {
    assert_eq!(a.state().time(), b.state().time());
    assert_eq!(a.state().liquid_fraction(), b.state().liquid_fraction());
    assert_eq!(a.state().pressure(), b.state().pressure());
    for axis in AXES {
        assert_eq!(a.state().velocity(axis), b.state().velocity(axis));
    }
}

#[test]
fn small_volumes_take_multiple_updates_and_replay_after_late_cancel() {
    let cut = cylinder();
    let mut a = build(&cut, true, CPU, LIMIT, Default::default()).unwrap();
    let mut b = build(&cut, true, CPU, LIMIT, Default::default()).unwrap();
    let initial = a.step(0.012, |_| false).unwrap();
    b.step(0.012, |_| false).unwrap();
    assert_eq!(initial.transport.phase_substeps, 1);
    assert!(check_endpoint(&a) > 0.5);
    assert!(matches!(
        a.step(0.012, |s| s == VoxelMaterialStage::BeforeCommit),
        Err(VoxelMaterialError::Cancelled)
    ));
    exact_state(&a, &b);
    assert_eq!(a.last_report().unwrap().generation, 1);
    for expected in [2, 4] {
        let r = a.step(0.012, |_| false).unwrap();
        b.step(0.012, |_| false).unwrap();
        exact_state(&a, &b);
        check_endpoint(&a);
        assert_eq!(r.attempts, 1);
        assert_eq!(r.dt, 0.012);
        let t = r.transport;
        assert_eq!(
            (t.phase_substeps, t.momentum_substeps),
            (expected, expected)
        );
        assert!(t.volume_courant <= 0.5 && t.mass_courant <= 0.5);
        assert!(t.dual_continuity_max < 1e-13 && t.cell_continuity_max < 1e-13);
        for (m, m0) in r.phase_masses.into_iter().zip(initial.phase_masses) {
            assert!((m - m0).abs() < 1e-11);
        }
    }
}

#[test]
fn admission_charges_sparse_arrays_and_rejects_uncoupled_models() {
    let cut = cylinder();
    let needed = Simulation::minimum_payload_with_subcycled_cut_cells(&cut, CPU).unwrap();
    let create = |limit, physics| build(&cut, true, CPU, limit, physics);
    assert!(needed > Simulation::minimum_payload_with_cut_cells(&cut, false, CPU).unwrap());
    assert!(matches!(
        create(needed - 1, Default::default()),
        Err(VoxelMaterialError::BufferLimit { .. })
    ));
    let mut sim = create(needed, Default::default()).unwrap();
    assert_eq!(sim.allocated_bytes(), needed);
    let bytes = Simulation::cuda_viscosity_device_bytes(cut.geometry()).unwrap();
    assert!(matches!(
        sim.enable_cuda_viscosity(bytes - 1),
        Err(VoxelMaterialError::BufferLimit { .. })
    ));
    if !PressureBackend::Cuda.is_compiled() {
        assert!(matches!(
            sim.enable_cuda_viscosity(bytes),
            Err(VoxelMaterialError::CudaViscosityFailure(_))
        ));
    }
    let mut reference = build(&cut, false, CPU, LIMIT, Default::default()).unwrap();
    assert!(matches!(
        reference.enable_cuda_bulk(LIMIT),
        Err(VoxelMaterialError::UnsupportedLocalTransport)
    ));
    for _ in 0..3 {
        sim.step(0.001, |_| false).unwrap();
        reference.step(0.001, |_| false).unwrap();
        exact_state(&sim, &reference);
    }
    let temperature = vec![300.; cut.geometry().cell_len()];
    for physics in [
        VoxelMaterialPhysics {
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        VoxelMaterialPhysics {
            momentum_transport: MomentumTransport::LimitedLinear,
            ..Default::default()
        },
        VoxelMaterialPhysics {
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.01,
            },
            ..Default::default()
        },
        VoxelMaterialPhysics {
            thermal: Some(ThermalInput {
                config: ThermalConfig {
                    specific_heat_j_kg_k: [3.; 2],
                    conductivity_w_m_k: [0.1; 2],
                    wall_temperature_kelvin: [[None; 2]; 3],
                },
                temperature_kelvin: &temperature,
            }),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            create(LIMIT, physics),
            Err(VoxelMaterialError::UnsupportedLocalTransport)
        ));
    }
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn gpu_pressure_and_bulk_kernels_preserve_the_local_solution() {
    let cut = cylinder();
    let backend = PressureBackend::CudaMultigrid;
    let mut sim = build(&cut, true, backend, LIMIT, Default::default()).unwrap();
    let grid = cut.geometry();
    let bytes = Simulation::cuda_viscosity_device_bytes(grid).unwrap()
        + backend.device_array_bytes(grid).unwrap();
    assert!(matches!(
        sim.enable_cuda_viscosity(bytes - 1),
        Err(VoxelMaterialError::BufferLimit { .. })
    ));
    let mut host_donors = build(&cut, true, backend, LIMIT, Default::default()).unwrap();
    host_donors.enable_cuda_viscosity(bytes).unwrap();
    sim.enable_cuda_bulk(bytes).unwrap();
    sim.enable_cuda_bulk(bytes).unwrap();
    for i in 0..3 {
        if i == 1 {
            assert!(matches!(
                sim.step(0.012, |s| s == VoxelMaterialStage::Gravity),
                Err(VoxelMaterialError::Cancelled)
            ));
            assert_eq!(sim.state().generation(), 1);
        }
        let r = sim.step(0.012, |_| false).unwrap();
        let h = host_donors.step(0.012, |_| false).unwrap();
        exact_state(&sim, &host_donors);
        assert_eq!(
            r.transport.dual_continuity_max,
            h.transport.dual_continuity_max
        );
        assert_eq!(r.transport.mass_courant, h.transport.mass_courant);
        check_endpoint(&sim);
    }
    let cpu = run(&cut, true, 3);
    for axis in AXES {
        for (a, b) in sim
            .state()
            .velocity(axis)
            .iter()
            .zip(cpu.state().velocity(axis))
        {
            assert!((a - b).abs() < 1e-8, "{a:e} vs {b:e}");
        }
    }
    for (a, b) in sim
        .state()
        .liquid_fraction()
        .iter()
        .zip(cpu.state().liquid_fraction())
    {
        assert!((a - b).abs() < 1e-8);
    }
}

#[test]
fn closure_does_not_funnel_distant_roundoff_through_a_sliver() {
    const EDGE: usize = 32;
    let grid = GridGeometry::new([EDGE as u64; 3], [1. / EDGE as f64; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &cut_cylinder::cylinder().unwrap(), LIMIT)
        .unwrap();
    let fill: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i / (EDGE * EDGE) < EDGE / 2))
        .collect();
    let config = VoxelMaterialConfig {
        gravity: [0., 0., -9.81],
        memory_limit: LIMIT,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
    };
    let pair = MaterialPair::water_air();
    let expected =
        9.81 * cut.solid_volume_m3() * 0.5 * (pair.liquid().density() + pair.gas().density());
    let mut sim =
        Simulation::new_with_cut_cells(grid, pair, &fill, config, Default::default(), CPU, &cut)
            .unwrap();
    for _ in 0..4 {
        let r = sim.step(0.002, |_| false).unwrap();
        assert!((r.solid_load.unwrap().pressure.force_n[2] - expected).abs() < 1e-7);
        let max = AXES
            .into_iter()
            .flat_map(|a| sim.state().velocity(a))
            .map(|x| x.abs())
            .fold(0.0, f64::max);
        assert!(max < 1e-8, "{} s peak speed {max:e}", r.time);
    }
}
