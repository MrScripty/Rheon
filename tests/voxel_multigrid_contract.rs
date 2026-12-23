//! Coupled acceptance, rollback and memory bounds for the voxel V-cycle.
use rheon::{
    Axis, GridGeometry, PressureError, PressureSettings, SolidMask,
    voxel_material::{
        MaterialPair, PressureBackend, SolidMotion, VoxelMaterialConfig, VoxelMaterialError,
        VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage,
    },
};

fn simulation(
    backend: PressureBackend,
    limit: usize,
    iterations: usize,
) -> Result<VoxelMaterialSimulation, VoxelMaterialError> {
    // Uneven aggregates, a one-cell baffle, and a periodic direction.
    let grid = GridGeometry::new([13, 9, 7], [0.12, 0.11, 0.15], [0.0; 3]).unwrap();
    let mask =
        SolidMask::from_cells(&grid, (2..7).flat_map(|j| (1..5).map(move |k| [5, j, k]))).unwrap();
    let f: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i % 13 < 8))
        .collect();
    let config = VoxelMaterialConfig {
        gravity: [0.0, -9.81, 0.0],
        memory_limit: limit,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: iterations,
        },
    };
    VoxelMaterialSimulation::new_with_solid_mask(
        grid,
        MaterialPair::water_air(),
        &f,
        config,
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            ..Default::default()
        },
        backend,
        &mask,
    )
}

#[test]
fn multigrid_matches_face_fields_loads_and_pressure_differences_as_density_changes() {
    let mut cpu = simulation(PressureBackend::Cpu, 1 << 20, 2000).unwrap();
    let mut mg = simulation(PressureBackend::Multigrid, 1 << 20, 2000).unwrap();
    let bytes = mg.allocated_bytes();
    let mut cpu_iterations = 0;
    let mut mg_iterations = 0;
    for _ in 0..4 {
        let a = cpu.step(0.002, |_| false).unwrap();
        let b = mg.step(0.002, |_| false).unwrap();
        assert_eq!(b.time, a.time);
        assert_eq!(mg.allocated_bytes(), bytes);
        assert!(b.projection.actual_divergence_max < 1e-8);
        assert!(b.projection.pressure.predicted_divergence_max < 1e-8);
        cpu_iterations += a.projection.pressure.iterations;
        mg_iterations += b.projection.pressure.iterations;
        let reference = cpu.state();
        let result = mg.state();
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for (v, w) in reference.velocity(axis).iter().zip(result.velocity(axis)) {
                assert!((v - w).abs() < 1e-9, "{v} {w}");
            }
        }
        let p = reference.pressure().unwrap();
        let q = result.pressure().unwrap();
        // The pressure origin changes, so compare differences over the
        // connected fluid. Solids have zero pressure in both arrays.
        for i in 0..q.len() {
            if result.density(i).is_none() {
                assert_eq!(q[i], 0.0);
            } else {
                assert!((q[i] - q[0] - p[i]).abs() < 1e-5);
            }
            assert!((reference.liquid_fraction()[i] - result.liquid_fraction()[i]).abs() < 1e-9);
        }
        let lightest = (0..q.len())
            .filter_map(|i| result.density(i).map(|v| (i, v)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0;
        assert_eq!(q[lightest], 0.0);
        assert_eq!(mg.pressure_reference_cell(), Some(lightest));
        assert_eq!(cpu.pressure_reference_cell(), Some(0));
        for (v, w) in a
            .solid_load
            .unwrap()
            .pressure
            .force_n
            .into_iter()
            .zip(b.solid_load.unwrap().pressure.force_n)
        {
            assert!((v - w).abs() < 1e-6, "{v} {w}");
        }
        for (v, w) in a.phase_masses.into_iter().zip(b.phase_masses) {
            assert!((v - w).abs() < 1e-9);
        }
    }
    assert!(mg_iterations < cpu_iterations);
}

#[test]
fn admission_charges_all_coarse_levels_and_failed_steps_never_publish_scratch() {
    let backend = PressureBackend::Multigrid;
    let mut run = simulation(backend, 1 << 20, 2000).unwrap();
    let mask = run.state().solid_mask().unwrap();
    let minimum = VoxelMaterialSimulation::minimum_payload_with_solid_mask(
        mask,
        0.0,
        false,
        SolidMotion::Fixed,
        backend,
    )
    .unwrap();
    assert_eq!(run.allocated_bytes(), minimum);
    assert!(matches!(simulation(backend,minimum-1,2000),
        Err(VoxelMaterialError::BufferLimit{required,..}) if required==minimum));
    let mut short = simulation(backend, minimum, 1).unwrap();
    assert!(matches!(
        short.step(0.002, |_| false),
        Err(VoxelMaterialError::Pressure(
            PressureError::IterationLimit { iterations: 1, .. }
        ))
    ));
    assert_eq!(short.state().generation(), 0);
    assert!(short.state().pressure().is_none());
    run.step(0.002, |_| false).unwrap();
    let original = run.state().pressure().unwrap().to_vec();
    let mut calls = 0;
    let result = run.step(0.002, |stage| {
        if stage == VoxelMaterialStage::Projection {
            calls += 1;
        }
        calls == 6
    });
    assert!(matches!(result, Err(VoxelMaterialError::Cancelled)));
    assert_eq!(run.state().pressure().unwrap(), original);
    assert_eq!(run.state().generation(), 1);
    let mut reference = simulation(backend, minimum, 2000).unwrap();
    reference.step(0.002, |_| false).unwrap();
    reference.step(0.002, |_| false).unwrap();
    run.step(0.002, |_| false).unwrap();
    assert_eq!(run.state().pressure(), reference.state().pressure());
    assert_eq!(
        run.state().liquid_fraction(),
        reference.state().liquid_fraction()
    );
}

#[test]
fn device_arrays_include_odd_coarse_shapes_and_can_be_planned_offline() {
    let grid = GridGeometry::new([13, 9, 7], [0.1; 3], [0.0; 3]).unwrap();
    let fine = 13 * 9 * 7 * 80;
    let hierarchy = (7 * 5 * 4 + 4 * 3 * 2 + 2 * 2) * 64;
    assert_eq!(PressureBackend::Multigrid.device_array_bytes(&grid), Ok(0));
    assert_eq!(PressureBackend::Cuda.device_array_bytes(&grid), Ok(fine));
    assert_eq!(
        PressureBackend::CudaMultigrid.device_array_bytes(&grid),
        Ok(fine + hierarchy)
    );
    let grid = GridGeometry::new([128; 3], [1.0 / 128.0; 3], [0.0; 3]).unwrap();
    assert_eq!(
        PressureBackend::CudaMultigrid.device_array_bytes(&grid),
        Ok(186_946_048)
    );
}
