//! End-to-end balances for an immersed polyhedron with fractional cells.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings, SolidBox,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
        VoxelMaterialSimulation, VoxelMaterialStage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 64 << 20;

fn settings(gravity: [f64; 3]) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        gravity,
        memory_limit: LIMIT,
    }
}

fn body(grid: &GridGeometry, center: [f64; 3], radius: f64) -> CutCellGeometry {
    let mut vertices = Vec::new();
    for d in 0..3 {
        for sign in [-1.0, 1.0] {
            let mut v = center;
            v[d] += sign * radius;
            vertices.push(v);
        }
    }
    let triangles = vec![
        [0, 4, 2],
        [0, 2, 5],
        [0, 3, 4],
        [0, 5, 3],
        [1, 2, 4],
        [1, 5, 2],
        [1, 4, 3],
        [1, 3, 5],
    ];
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    CutCellGeometry::from_convex_mesh(grid, &mesh, LIMIT).unwrap()
}

fn verify_flux(sim: &VoxelMaterialSimulation) {
    let state = sim.state();
    let cut = state.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let [nx, ny, _] = grid.counts();
    let mut maximum = 0.0_f64;
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        let cell = [i % nx, i / nx % ny, i / (nx * ny)];
        let mut net = 0.0;
        let mut total = 0.0;
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut high = cell;
            high[d] += 1;
            for (point, sign) in [(cell, -1.0), (high, 1.0)] {
                let face = grid.face_index(axis, point).unwrap();
                let area = cut.open_areas(axis)[face];
                let speed = state.velocity(axis)[face];
                if area == 0.0 {
                    assert_eq!(speed, 0.0);
                }
                net += sign * speed * area;
                total += speed.abs() * area;
            }
        }
        if volume > 0.0 {
            maximum = maximum.max(net.abs() / volume);
            // max(in, out) = (total absolute flux + |net flux|)/2.
            let courant = sim.last_report().unwrap().dt * (total + net.abs()) / (2.0 * volume);
            assert!(
                courant <= 0.5 + 1e-14,
                "cell {i} has Courant number {courant}"
            );
        } else {
            assert_eq!(net, 0.0);
            assert!(state.density(i).is_none());
            assert_eq!(state.pressure().unwrap()[i], 0.0);
        }
    }
    assert!(
        maximum <= sim.config().pressure.divergence_limit,
        "{maximum:e}"
    );
    let report = sim.last_report().unwrap();
    assert!((report.projection.actual_divergence_max - maximum).abs() < 1e-11);
    assert!(
        report.projection.pressure.predicted_divergence_max
            <= sim.config().pressure.divergence_limit
    );
}

#[test]
fn hydrostatic_displacement_and_moment_include_a_subcell_body() {
    let grid = GridGeometry::new([12, 10, 8], [1.0 / 12.0, 0.1, 0.125], [0.0; 3]).unwrap();
    for radius in [0.025, 0.26] {
        let cut = body(&grid, [0.51, 0.53, 0.49], radius);
        assert_eq!(cut.occupied_count() == 0, radius < 0.1);
        let volume = 4.0 * radius.powi(3) / 3.0;
        let gravity = [2.0, -9.81, 0.7];
        let pair = MaterialPair::water_air();
        for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
            let mut sim = VoxelMaterialSimulation::new_with_cut_cells(
                grid.clone(),
                pair,
                &vec![1.0; grid.cell_len()],
                settings(gravity),
                VoxelMaterialPhysics::default(),
                backend,
                &cut,
            )
            .unwrap();
            let report = sim.step(0.002, |_| false).unwrap();
            let load = report.solid_load.unwrap();
            let rho = pair.liquid().density();
            assert!((report.phase_masses[0] - rho * (1.0 - volume)).abs() < 1e-10);
            for (d, &g) in gravity.iter().enumerate() {
                assert!(
                    (load.pressure.force_n[d] + rho * volume * g).abs() < 1e-7,
                    "{load:?}"
                );
                assert!(
                    load.pressure.torque_n_m[d].abs() < 1e-8,
                    "{radius} {load:?}"
                );
                assert!((load.center_m[d] - [0.51, 0.53, 0.49][d]).abs() < 1e-11);
            }
            verify_flux(&sim);
        }
    }
}

fn channel(backend: PressureBackend) -> VoxelMaterialSimulation {
    run_channel(backend, false, false)
}

fn run_channel(
    backend: PressureBackend,
    gpu_viscosity: bool,
    local: bool,
) -> VoxelMaterialSimulation {
    let grid =
        GridGeometry::new([13, 11, 9], [1.0 / 13.0, 1.0 / 11.0, 1.0 / 9.0], [0.0; 3]).unwrap();
    let cut = body(&grid, [6.0 / 13.0, 6.0 / 11.0, 4.0 / 9.0], 0.283);
    let pair = MaterialPair::new(
        MaterialProperties::new(4.0, 0.02).unwrap(),
        MaterialProperties::new(2.0, 0.01).unwrap(),
    );
    let fractions: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i % 13 < 7))
        .collect();
    let mut volumes = [0.0; 2];
    for (&fraction, &volume) in fractions.iter().zip(cut.fluid_volumes()) {
        volumes[0] += fraction * volume;
        volumes[1] += (1.0 - fraction) * volume;
    }
    let inflow = Inflow {
        liquid_fraction: 0.3,
        temperature_kelvin: 290.0,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.12,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.5,
            inflow,
        }),
    ];
    let construct = if local {
        VoxelMaterialSimulation::new_with_subcycled_cut_cells
    } else {
        VoxelMaterialSimulation::new_with_cut_cells
    };
    let mut sim = construct(
        grid,
        pair,
        &fractions,
        settings([0.0, -0.2, 0.0]),
        VoxelMaterialPhysics {
            open_boundaries: open,
            periodic_axes: [false, false, true],
            momentum_transport: if local {
                MomentumTransport::DonorCell
            } else {
                MomentumTransport::LimitedLinear
            },
            ..Default::default()
        },
        backend,
        &cut,
    )
    .unwrap();
    if gpu_viscosity && local {
        sim.enable_cuda_bulk(LIMIT).unwrap();
    } else if gpu_viscosity {
        sim.enable_cuda_viscosity(LIMIT).unwrap();
    }
    for _ in 0..5 {
        let r = sim.step(0.002, |_| false).unwrap();
        assert!(r.viscosity.dissipation > 0.0);
        assert!(r.solid_load.unwrap().viscosity.force_n[0] > 0.0);
        assert!(r.transport.dual_continuity_max < 1e-14);
        for (phase, rho) in [4.0, 2.0].into_iter().enumerate() {
            for face in r.transport.open_exchange.iter().flatten() {
                volumes[phase] += face.volume_in_m3[phase] - face.volume_out_m3[phase];
            }
            assert!((r.phase_masses[phase] - rho * volumes[phase]).abs() < 1e-12);
        }
        verify_flux(&sim);
    }
    sim
}

#[test]
fn mixed_open_and_periodic_flow_closes_phase_and_dual_mass() {
    let mut sim = channel(PressureBackend::Multigrid);
    // Deliberately exceed the local small-volume limit on the next step.
    let report = sim.step(1.0, |_| false).unwrap();
    assert!(report.dt > 0.0 && report.dt < 1.0);
    verify_flux(&sim);
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn gpu_and_cpu_match_on_open_cut_cells() {
    let cpu = channel(PressureBackend::Multigrid);
    let gpu = channel(PressureBackend::CudaMultigrid);
    for axis in AXES {
        for (a, b) in cpu
            .state()
            .velocity(axis)
            .iter()
            .zip(gpu.state().velocity(axis))
        {
            assert!((a - b).abs() < 1e-9);
        }
    }
    for (a, b) in cpu
        .state()
        .pressure()
        .unwrap()
        .iter()
        .zip(gpu.state().pressure().unwrap())
    {
        assert!((a - b).abs() < 1e-6);
    }
}

#[test]
fn local_donors_preserve_open_volume_and_the_periodic_seam() {
    run_channel(PressureBackend::Multigrid, false, true);
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn cuda_cut_strain_matches_host_on_odd_periodic_channel() {
    for local in [false, true] {
        compare_channel(local);
    }
}

fn compare_channel(local: bool) {
    let run = |gpu| run_channel(PressureBackend::Multigrid, gpu, local);
    let cpu = run(false);
    let gpu = run(true);
    let again = run(true);
    for axis in AXES {
        let values = gpu.state().velocity(axis);
        assert_eq!(values, again.state().velocity(axis));
        for (a, b) in cpu.state().velocity(axis).iter().zip(values) {
            assert!((a - b).abs() < 1e-11);
        }
    }
    for (a, b) in cpu
        .state()
        .liquid_fraction()
        .iter()
        .zip(gpu.state().liquid_fraction())
    {
        assert!((a - b).abs() < 1e-12);
    }
    let a = cpu.last_report().unwrap().viscosity;
    let b = gpu.last_report().unwrap().viscosity;
    for (x, y) in [
        (a.spectral_bound, b.spectral_bound),
        (a.dissipation, b.dissipation),
        (a.prescribed_work_j, b.prescribed_work_j),
        (a.kinetic_after, b.kinetic_after),
    ]
    .into_iter()
    .chain(
        a.wall_reaction
            .force_n
            .into_iter()
            .zip(b.wall_reaction.force_n),
    ) {
        assert!((x - y).abs() < 1e-11 * (1. + x.abs()), "{x:e}, {y:e}");
    }
    assert!(b.work_error <= b.work_budget && b.identity_error <= b.arithmetic_budget);
}

#[test]
fn admission_counts_the_shared_geometry_once_and_cancellation_cannot_commit() {
    let grid = GridGeometry::new([10; 3], [0.1; 3], [0.0; 3]).unwrap();
    let cut = body(&grid, [0.51, 0.53, 0.49], 0.25);
    let backend = PressureBackend::Multigrid;
    let required =
        VoxelMaterialSimulation::minimum_payload_with_cut_cells(&cut, false, backend).unwrap();
    let create = |limit, physics| {
        let mut config = settings([0.0, -9.81, 0.0]);
        config.memory_limit = limit;
        VoxelMaterialSimulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::water_air(),
            &vec![1.0; grid.cell_len()],
            config,
            physics,
            backend,
            &cut,
        )
    };
    assert!(matches!(
        create(required - 1, Default::default()),
        Err(VoxelMaterialError::BufferLimit { .. })
    ));
    assert!(matches!(
        create(
            required,
            VoxelMaterialPhysics {
                solid_box: Some(SolidBox::new(&grid, [2; 3], [4; 3]).unwrap()),
                ..Default::default()
            }
        ),
        Err(VoxelMaterialError::IncompatibleSolidGeometry)
    ));
    assert!(matches!(
        create(
            required,
            VoxelMaterialPhysics {
                surface_tension_n_m: 0.07,
                ..Default::default()
            }
        ),
        Err(VoxelMaterialError::UnsupportedCutCellPhysics)
    ));
    let mut sim = create(required, Default::default()).unwrap();
    assert_eq!(sim.allocated_bytes(), required);
    sim.step(0.001, |_| false).unwrap();
    let pressure = sim.state().pressure().unwrap().to_vec();
    let generation = sim.state().generation();
    assert!(matches!(
        sim.step(0.001, |s| matches!(s, VoxelMaterialStage::BeforeCommit)),
        Err(VoxelMaterialError::Cancelled)
    ));
    assert_eq!(sim.state().generation(), generation);
    assert_eq!(sim.state().pressure().unwrap(), pressure);
    sim.step(0.001, |_| false).unwrap();
    verify_flux(&sim);
}

#[test]
fn heat_and_constituents_use_the_same_open_area_and_local_volume() {
    use rheon::voxel_material::{ThermalConfig, ThermalInput, VoxelConstituents};
    let grid = GridGeometry::new([10; 3], [0.1; 3], [0.0; 3]).unwrap();
    let cut = body(&grid, [0.5; 3], 0.275);
    // Isolate a single partial-volume donor with a fractional face.
    let source = [6, 6, 5];
    let donor = grid.cell_index(source).unwrap();
    let face = grid.face_index(Axis::X, source).unwrap();
    let receiver = grid.cell_index([5, 6, 5]).unwrap();
    let area = cut.open_areas(Axis::X)[face];
    let volume = cut.fluid_volumes()[receiver];
    assert!(area > 0.0 && area < 0.01 && volume > 0.0 && volume < grid.cell_volume());
    let backend = PressureBackend::Multigrid;
    let material = MaterialProperties::new(2.0, 0.0).unwrap();
    let mut config = settings([0.0; 3]);
    config.memory_limit =
        VoxelMaterialSimulation::minimum_payload_with_cut_cells(&cut, true, backend).unwrap();
    for heat_pulse in [true, false] {
        let mut temperature = vec![300.0; grid.cell_len()];
        let mut fraction = vec![0.0; grid.cell_len()];
        if heat_pulse {
            temperature[donor] += 10.0;
        } else {
            fraction[donor] = 1.0;
        }
        let thermal = ThermalInput {
            config: ThermalConfig {
                specific_heat_j_kg_k: [3.0; 2],
                conductivity_w_m_k: [0.12; 2],
                wall_temperature_kelvin: [[None; 2]; 3],
            },
            temperature_kelvin: &temperature,
        };
        let physics = VoxelMaterialPhysics {
            thermal: Some(thermal),
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.02,
            },
            ..Default::default()
        };
        let mut sim = VoxelMaterialSimulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::new(material, material),
            &fraction,
            config,
            physics,
            backend,
            &cut,
        )
        .unwrap();
        assert_eq!(sim.allocated_bytes(), config.memory_limit);
        let report = sim.step(1.0, |_| false).unwrap();
        assert_eq!(report.dt, sim.diffusion_timestep_limit().unwrap());
        assert!(report.dt < sim.thermal_timestep_limit().unwrap());
        let transferred = 0.02 * area * report.dt / (0.1 * volume);
        if heat_pulse {
            let predicted = 300.0 + 10.0 * transferred;
            assert!((sim.temperature_kelvin().unwrap()[receiver] - predicted).abs() < 1e-12);
        } else {
            assert!((sim.state().liquid_fraction()[receiver] - transferred).abs() < 1e-14);
            assert!((sim.temperature_kelvin().unwrap()[receiver] - 300.0).abs() < 1e-12);
            assert!((report.phase_masses[0] - 2.0 * cut.fluid_volumes()[donor]).abs() < 1e-14);
        }
        let thermal = report.thermal.unwrap();
        assert!(thermal.energy_residual_j.abs() <= thermal.energy_roundoff_budget_j);
        let expected: f64 = cut
            .fluid_volumes()
            .iter()
            .zip(&temperature)
            .map(|(v, t)| v * 6.0 * t)
            .sum();
        assert!((thermal.sensible_energy_j - expected).abs() < 1e-9);
    }
}

// A flat density jump crosses partially filled sloping cells. At rest the
// exact pressure difference is g times the integral of density between
// Cartesian centres. Using aperture times pressure jump in the predictor
// would unbalance gravity despite the subsequent divergence-free projection.
fn cut_pressure_at_rest(backend: PressureBackend) {
    let grid = GridGeometry::new([12, 10, 8], [1. / 12., 0.1, 0.125], [0.; 3]).unwrap();
    let cut = body(&grid, [0.51, 0.53, 0.49], 0.26);
    let fluid = MaterialPair::water_air();
    let fraction: Vec<_> = (0..grid.cell_len()).map(|i| f64::from(i < 480)).collect();
    let mut sim = VoxelMaterialSimulation::new_with_cut_cells(
        grid.clone(),
        fluid,
        &fraction,
        settings([0., 0., -9.81]),
        VoxelMaterialPhysics {
            momentum_transport: MomentumTransport::Incremental,
            ..Default::default()
        },
        backend,
        &cut,
    )
    .unwrap();
    if backend.is_cuda() {
        sim.enable_cuda_bulk(LIMIT).unwrap();
    }
    for dt in [0.002, 0.001, 0.0015, 0.002] {
        let r = sim.step(dt, |_| false).unwrap();
        verify_flux(&sim);
        let state = sim.state();
        let p = state.pressure().unwrap();
        let head = |i: usize| {
            let z = (i / 120) as f64 * 0.125 + 0.0625;
            let rho = if z < 0.5 {
                fluid.liquid().density()
            } else {
                fluid.gas().density()
            };
            (0.5 - z) * rho * 9.81
        };
        let offset = head(sim.pressure_reference_cell().unwrap());
        for (i, &value) in p.iter().enumerate() {
            if cut.fluid_volumes()[i] > 0. {
                assert!(
                    (value - (head(i) - offset)).abs() < 1e-6,
                    "cell {i}: {value}"
                );
            }
        }
        for axis in AXES {
            assert!(state.velocity(axis).iter().all(|v| v.abs() < 1e-8));
        }
        assert!(r.viscosity.cut_wall_shear.unwrap().peak_magnitude_pa < 1e-8);
    }
}

#[test]
fn incremental_cut_pressure_balances_two_layers_and_variable_intervals() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        cut_pressure_at_rest(backend);
    }
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA GPU"]
fn cuda_incremental_cut_pressure_balances_two_layers_and_variable_intervals() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        cut_pressure_at_rest(backend);
    }
}
