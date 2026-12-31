use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox, SolidMask,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, OpenBoundaries, OpenFace, PressureBackend,
        SolidMotion, ThermalConfig, ThermalInput, VoxelConstituents, VoxelMaterialConfig,
        VoxelMaterialError, VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage,
    },
};

fn scene(
    backend: PressureBackend,
    open_channel: bool,
) -> Result<VoxelMaterialSimulation, VoxelMaterialError> {
    scaled_scene(backend, open_channel, 8)
}

fn scaled_scene(
    backend: PressureBackend,
    open_channel: bool,
    n: usize,
) -> Result<VoxelMaterialSimulation, VoxelMaterialError> {
    let grid = GridGeometry::new(
        [u64::try_from(n).unwrap(); 3],
        [1.0 / n as f64; 3],
        [0.0; 3],
    )
    .unwrap();
    let eighths = |v: usize| v * n / 8;
    let solid = SolidBox::new(&grid, [3, 2, 2].map(eighths), [5, 4, 4].map(eighths)).unwrap();
    let memory_limit = VoxelMaterialSimulation::minimum_payload_with_backend(
        &grid,
        0.0,
        true,
        SolidMotion::Fixed,
        backend,
    )?;
    let fraction = (0..grid.cell_len())
        .map(|i| f64::from(i / (n * n) < eighths(3)))
        .collect::<Vec<_>>();
    let temperature = fraction
        .iter()
        .map(|f| 285.0 + 15.0 * f)
        .collect::<Vec<_>>();
    let mut open = OpenBoundaries::default();
    if open_channel {
        open.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: 0.06,
                inflow: Inflow {
                    liquid_fraction: 0.65,
                    temperature_kelvin: 298.0,
                },
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 1.0,
                inflow: Inflow {
                    liquid_fraction: 0.3,
                    temperature_kelvin: 285.0,
                },
            }),
        ];
    }
    let material = |density, viscosity| MaterialProperties::new(density, viscosity).unwrap();
    VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::new(material(920.0, 0.012), material(1040.0, 0.002)),
        &fraction,
        VoxelMaterialConfig {
            gravity: [0.0, 0.0, -1.0],
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2_000,
            },
            memory_limit,
        },
        VoxelMaterialPhysics {
            periodic_axes: [!open_channel, true, false],
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.001,
            },
            thermal: Some(ThermalInput {
                config: ThermalConfig {
                    specific_heat_j_kg_k: [2000.0, 3800.0],
                    conductivity_w_m_k: [0.13, 0.42],
                    wall_temperature_kelvin: [[None; 2]; 3],
                },
                temperature_kelvin: &temperature,
            }),
            solid_box: Some(solid),
            open_boundaries: open,
            ..Default::default()
        },
        backend,
    )
}

#[test]
#[ignore = "requires a CUDA device, the cuda Cargo feature and 1 GiB of available host memory"]
fn cuda_128_cubed_advances_a_thermal_channel_with_an_immersed_box() {
    thermal_channel_128(PressureBackend::Cuda);
}

#[test]
#[ignore = "requires a CUDA device, the cuda Cargo feature and 1 GiB of available host memory"]
fn cuda_multigrid_128_cubed_advances_a_thermal_channel_with_an_immersed_box() {
    thermal_channel_128(PressureBackend::CudaMultigrid);
}

fn thermal_channel_128(backend: PressureBackend) {
    let mut sim = scaled_scene(backend, true, 128).unwrap();
    assert_eq!(sim.pressure_backend(), backend);
    let start = std::time::Instant::now();
    let mut projection = None;
    let step = sim
        .step(0.001, |stage| {
            if stage == VoxelMaterialStage::Projection && projection.is_none() {
                projection = Some(std::time::Instant::now());
            }
            false
        })
        .unwrap();
    let elapsed = start.elapsed();
    let projection_elapsed = projection.unwrap().elapsed();
    let p = step.projection;
    eprintln!(
        "{backend:?} 128³ host={} bytes, step={elapsed:?}, projection through commit={projection_elapsed:?}, {p:?}",
        sim.allocated_bytes(),
    );
    assert_eq!(sim.state().generation(), 1);
    assert_eq!(step.dt, 0.001);
    assert!(p.pressure.iterations > 0);
    assert!(p.pressure.predicted_divergence_max <= 1e-8);
    assert!(p.actual_divergence_max <= 1e-8);
    assert!(step.solid_load.unwrap().pressure.force_n[2].abs() > 1.0);
    let thermal = step.thermal.unwrap();
    assert!(thermal.energy_residual_j.abs() <= thermal.energy_roundoff_budget_j);
    // A 1/4 m cube straddles the interface, displacing 1/128 m³ of each liquid.
    for (phase, (density, initial)) in [(920.0, 47.0 / 128.0), (1040.0, 79.0 / 128.0)]
        .into_iter()
        .enumerate()
    {
        let exchange = step
            .transport
            .open_exchange
            .iter()
            .flatten()
            .map(|f| f.volume_in_m3[phase] - f.volume_out_m3[phase])
            .sum::<f64>();
        assert!((step.phase_masses[phase] - density * (initial + exchange)).abs() < 1e-9);
    }
}

fn run_scene(backend: PressureBackend, open_channel: bool) -> (VoxelMaterialSimulation, [f64; 2]) {
    let mut sim = scene(backend, open_channel).unwrap();
    assert_eq!(sim.pressure_backend(), backend);
    let state = sim.state();
    let volume = state.geometry().cell_volume();
    let liquid_volume = state.liquid_fraction().iter().sum::<f64>() * volume;
    let mut expected_mass = [
        920.0 * liquid_volume,
        1040.0 * (504.0 * volume - liquid_volume),
    ];
    let mut solved = false;
    for _ in 0..5 {
        let result = sim.step(0.005, |_| false).unwrap();
        solved |= result.projection.pressure.iterations > 0;
        assert_eq!(result.dt, 0.005);
        assert!(result.projection.actual_divergence_max <= 1e-8);
        let thermal = result.thermal.unwrap();
        assert!(thermal.energy_residual_j.abs() <= thermal.energy_roundoff_budget_j);
        assert!(result.solid_load.unwrap().pressure.force_n[2].abs() > 1.0);
        for (phase, density) in [920.0, 1040.0].into_iter().enumerate() {
            expected_mass[phase] += density
                * result
                    .transport
                    .open_exchange
                    .iter()
                    .flatten()
                    .map(|face| face.volume_in_m3[phase] - face.volume_out_m3[phase])
                    .sum::<f64>();
            assert!((result.phase_masses[phase] - expected_mass[phase]).abs() < 1e-9);
        }
    }
    assert!(solved);
    (sim, expected_mass)
}

#[test]
fn cpu_runs_the_mixed_material_solid_and_boundary_cases() {
    for open in [false, true] {
        run_scene(PressureBackend::Cpu, open);
    }
}

#[test]
fn cuda_request_never_falls_back_to_cpu() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        match scene(backend, false) {
            Ok(sim) => {
                assert!(backend.is_compiled());
                assert_eq!(sim.pressure_backend(), backend);
            }
            Err(VoxelMaterialError::CudaPressureUnavailable(detail)) => {
                eprintln!("{detail}");
                if !backend.is_compiled() {
                    assert!(detail.contains("cuda feature"));
                }
            }
            Err(error) => panic!("{error}"),
        }
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
fn cuda_refuses_invalid_shapes_before_device_allocation() {
    use rheon_cuda::{Error, Workspace};
    for shape in [[0, 8, 8], [usize::MAX, 2, 8], [1000, 1000, 1001]] {
        assert!(matches!(Workspace::new(shape), Err(Error::InvalidInput)));
        assert!(matches!(
            Workspace::with_multigrid(shape),
            Err(Error::InvalidInput)
        ));
    }
    assert!(matches!(
        Workspace::with_multigrid([4, 4, 1001]),
        Err(Error::InvalidInput)
    ));
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an NVIDIA CUDA device"]
fn cuda_rejects_an_incomplete_stencil_before_upload() {
    use rheon_cuda::{Error, Stencil, Workspace};
    let mut workspace = Workspace::new([4; 3]).unwrap();
    let diagonal = [1.0; 64];
    let zero = [0.0; 64];
    let incomplete = Stencil {
        diagonal: &diagonal,
        dirichlet: &diagonal,
        lower: [&zero, &zero, &zero[..63]],
    };
    assert!(matches!(
        workspace.begin(incomplete, &diagonal),
        Err(Error::InvalidInput)
    ));
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an NVIDIA CUDA device"]
fn cuda_rejects_weights_and_sources_that_make_no_sense() {
    use rheon_cuda::{Error, Stencil, Workspace};
    // More than one block of threads.
    let shape = [6, 5, 7];
    let n = 210;
    for mut workspace in [
        Workspace::new(shape).unwrap(),
        Workspace::with_multigrid(shape).unwrap(),
    ] {
        // The diagonal, the boundary, three edges and the source.
        let good = [8., 2., 1., 1., 1., 0.5].map(|value| vec![value; n]);
        let mut begin = |fields: &[Vec<f64>; 6]| {
            let [diagonal, dirichlet, x, y, z, rhs] = fields;
            let lower = [&x[..], y, z];
            let stencil = Stencil {
                diagonal,
                dirichlet,
                lower,
            };
            workspace.begin(stencil, rhs).map(|_| ())
        };
        assert_eq!(begin(&good), Ok(()));
        for field in 0..6 {
            for at in [0, 127, 128, n - 1] {
                for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.] {
                    let mut bad = good.clone();
                    bad[field][at] = value;
                    if field == 5 && value == -1. {
                        continue; // A source may have any sign.
                    }
                    assert_eq!(
                        begin(&bad),
                        Err(Error::InvalidInput),
                        "{field} {at} {value}"
                    );
                }
            }
        }
        let mut bad = good.clone();
        bad[0][7] = 0.;
        assert_eq!(begin(&bad), Err(Error::InvalidInput));
        // The workspace still works.
        assert_eq!(begin(&good), Ok(()));
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an NVIDIA CUDA device"]
fn cuda_multigrid_rejects_a_reference_outside_the_device_vectors() {
    use rheon_cuda::{Error, Stencil, Workspace};
    let mut workspace = Workspace::with_multigrid([4; 3]).unwrap();
    let stencil = Stencil {
        diagonal: &[6.0; 64],
        dirichlet: &[0.0; 64],
        lower: [&[1.0; 64]; 3],
    };
    let mut rhs = [0.0; 64];
    rhs[0] = 1.0;
    rhs[1] = -1.0;
    assert!(matches!(
        workspace.begin_with_reference(stencil, &rhs, Some(rhs.len())),
        Err(Error::InvalidInput)
    ));
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an NVIDIA CUDA device"]
fn cuda_multigrid_checks_the_layers_of_its_levels() {
    use rheon_cuda::{Error, Workspace};
    let mut workspace = Workspace::with_multigrid([5, 4, 4]).unwrap();
    let four = || vec![0, 2, 4];
    let last = || [vec![0, 1, 3], vec![0, 2], vec![0, 1, 2]];
    let good = [[vec![0, 1, 3, 5], four(), four()], last()];
    workspace.set_levels(&good).unwrap();
    for first in [
        vec![],
        vec![0],
        vec![0, 3, 5],
        vec![0, 2, 2, 5],
        vec![0, 2, 1, 5],
        vec![1, 3, 5],
        vec![0, 2, 4],
        vec![0, 2, 4, 6],
    ] {
        let bad = [[first, four(), four()], last()];
        assert_eq!(workspace.set_levels(&bad), Err(Error::InvalidInput));
    }
    // The last level must be small.
    assert_eq!(workspace.set_levels(&good[..1]), Err(Error::InvalidInput));
    assert_eq!(workspace.set_levels(&[]), Err(Error::InvalidInput));
}

#[test]
fn cancellation_inside_cpu_pressure_is_a_cancelled_step() {
    check_cancel_inside_pressure(PressureBackend::Cpu);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cancellation_inside_cuda_pressure_is_a_cancelled_step() {
    check_cancel_inside_pressure(PressureBackend::Cuda);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cancellation_inside_cuda_multigrid_discards_the_cycle_and_reuses_scratch() {
    check_cancel_inside_pressure(PressureBackend::CudaMultigrid);
}

fn check_cancel_inside_pressure(backend: PressureBackend) {
    fn assert_same_state(a: &VoxelMaterialSimulation, b: &VoxelMaterialSimulation) {
        assert_eq!(a.state().generation(), b.state().generation());
        assert_eq!(a.state().time(), b.state().time());
        assert_eq!(a.state().pressure(), b.state().pressure());
        assert_eq!(a.state().liquid_fraction(), b.state().liquid_fraction());
        assert_eq!(a.temperature_kelvin(), b.temperature_kelvin());
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            assert_eq!(a.state().velocity(axis), b.state().velocity(axis));
        }
    }
    let mut uninterrupted = scene(backend, true).unwrap();
    let mut interrupted = scene(backend, true).unwrap();
    uninterrupted.step(0.005, |_| false).unwrap();
    interrupted.step(0.005, |_| false).unwrap();

    let mut projection_checks = 0;
    let result = interrupted.step(0.005, |stage| {
        if stage != VoxelMaterialStage::Projection {
            return false;
        }
        projection_checks += 1;
        // One check at projection entry, one at solver entry, then one
        // before each iteration. Stop after the first iteration ran.
        projection_checks == 4
    });
    assert_eq!(projection_checks, 4);
    assert!(
        matches!(result, Err(VoxelMaterialError::Cancelled)),
        "{result:?}"
    );
    assert_same_state(&interrupted, &uninterrupted);
    let report = uninterrupted.step(0.005, |_| false).unwrap();
    assert!(report.projection.pressure.iterations > 1);
    interrupted.step(0.005, |_| false).unwrap();
    assert_same_state(&interrupted, &uninterrupted);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_matches_cpu_on_nonzero_flow_with_thermal_diffusion_and_a_solid() {
    check_thermal(PressureBackend::Cpu, PressureBackend::Cuda);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_multigrid_matches_cpu_on_periodic_and_open_thermal_flows() {
    check_thermal(PressureBackend::Multigrid, PressureBackend::CudaMultigrid);
}

fn check_thermal(cpu_backend: PressureBackend, cuda_backend: PressureBackend) {
    fn max_error(a: &[f64], b: &[f64]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f64::max)
    }
    for open in [false, true] {
        let (cpu, cpu_mass) = run_scene(cpu_backend, open);
        let (cuda, cuda_mass) = run_scene(cuda_backend, open);
        let a = cpu.state();
        let b = cuda.state();
        let velocity_error = [Axis::X, Axis::Y, Axis::Z]
            .map(|axis| max_error(a.velocity(axis), b.velocity(axis)))
            .into_iter()
            .fold(0.0, f64::max);
        let pressure_error = max_error(a.pressure().unwrap(), b.pressure().unwrap());
        let temperature_error = max_error(
            cpu.temperature_kelvin().unwrap(),
            cuda.temperature_kelvin().unwrap(),
        );
        let fraction_error = max_error(a.liquid_fraction(), b.liquid_fraction());
        let mass_error = max_error(&cpu_mass, &cuda_mass);
        eprintln!(
            "open={open}, speed={velocity_error:e} m/s, pressure={pressure_error:e} Pa, temperature={temperature_error:e} K, fraction={fraction_error:e}, mass={mass_error:e} kg"
        );
        assert!(velocity_error < 1e-8);
        assert!(pressure_error < 1e-5);
        assert!(temperature_error < 1e-7);
        assert!(fraction_error < 1e-9);
        assert!(mass_error < 1e-8);
    }
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_multigrid_matches_cpu_across_odd_seams_solids_and_changing_density() {
    fn obstacle(backend: PressureBackend) -> VoxelMaterialSimulation {
        let grid = GridGeometry::new([17, 7, 5], [0.13, 0.2, 0.4], [0.0; 3]).unwrap();
        let mask =
            SolidMask::from_cells(&grid, [[2, 1, 1], [2, 1, 2], [2, 2, 2], [8, 1, 1]]).unwrap();
        let fraction: Vec<_> = (0..grid.cell_len())
            .map(|i| f64::from(i % 17 < 8))
            .collect();
        let memory_limit = VoxelMaterialSimulation::minimum_payload_with_solid_mask(
            &mask,
            0.0,
            false,
            SolidMotion::Fixed,
            backend,
        )
        .unwrap();
        VoxelMaterialSimulation::new_with_solid_mask(
            grid,
            MaterialPair::water_air(),
            &fraction,
            VoxelMaterialConfig {
                gravity: [0.0, -9.81, 0.0],
                pressure: PressureSettings {
                    relative_residual: 1e-11,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 2000,
                },
                memory_limit,
            },
            VoxelMaterialPhysics {
                periodic_axes: [true, false, true],
                ..Default::default()
            },
            backend,
            &mask,
        )
        .unwrap()
    }
    let mut cpu = obstacle(PressureBackend::Multigrid);
    let mut cuda = obstacle(PressureBackend::CudaMultigrid);
    assert_eq!(cuda.pressure_reference_cell(), Some(8));
    let bytes = cuda.allocated_bytes();
    let mut moved_reference = false;
    for _ in 0..4 {
        let a = cpu.step(0.002, |_| false).unwrap();
        let b = cuda.step(0.002, |_| false).unwrap();
        assert_eq!(cuda.allocated_bytes(), bytes);
        assert!(b.projection.pressure.iterations > 0);
        assert!(b.projection.actual_divergence_max <= 1e-8);
        let p = cpu.state().pressure().unwrap();
        let q = cuda.state().pressure().unwrap();
        let reference = (0..q.len())
            .filter_map(|i| cuda.state().density(i).map(|density| (i, density)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0;
        assert_eq!(cuda.pressure_reference_cell(), Some(reference));
        moved_reference |= reference != 8;
        assert_ne!(reference, 0);
        assert_eq!(q[reference], 0.0);
        for i in 0..q.len() {
            if cuda.state().density(i).is_none() {
                assert_eq!(q[i], 0.0);
            } else {
                assert!((p[i] - p[reference] - q[i]).abs() < 1e-5);
            }
        }
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for (x, y) in cpu
                .state()
                .velocity(axis)
                .iter()
                .zip(cuda.state().velocity(axis))
            {
                assert!((x - y).abs() < 1e-9);
            }
        }
        for (x, y) in a.phase_masses.into_iter().zip(b.phase_masses) {
            assert!((x - y).abs() < 1e-9);
        }
        for (x, y) in a
            .solid_load
            .unwrap()
            .pressure
            .force_n
            .into_iter()
            .zip(b.solid_load.unwrap().pressure.force_n)
        {
            assert!((x - y).abs() < 1e-6);
        }
        eprintln!(
            "CPU/GPU iterations {} / {}, reference {reference}, divergence {:e}",
            a.projection.pressure.iterations,
            b.projection.pressure.iterations,
            b.projection.actual_divergence_max
        );
    }
    assert!(moved_reference);
}
