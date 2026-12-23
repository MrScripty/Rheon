//! Water transport gives the same bits on any number of threads.
#![cfg(feature = "parallel")]
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        GeometricTank, MaterialPair, NoSlipWalls, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

/// A column of water collapses onto a block just above the floor. Return
/// the final fields and the number of attempted steps.
fn collapse(substeps: bool) -> (Vec<u64>, usize) {
    // Unequal dimensions leave partial tasks at the end of each loop.
    let counts = [30, 19, 11];
    let grid = GridGeometry::new(counts.map(|n| n as u64), [0.01; 3], [0.; 3]).unwrap();
    let block = SolidBox::new(&grid, [14, 1, 3], [18, 6, 8]).unwrap();
    let initial = (0..grid.cell_len())
        .map(|id| {
            let (i, j) = (id % counts[0], id / counts[0] % counts[1]);
            f64::from(u8::from(i < 9 && j < 14))
        })
        .collect::<Vec<_>>();
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::water_air(),
        &initial,
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-14,
                divergence_limit: 1e-5,
                max_iterations: 800,
            },
            gravity: [0., -9.81, 0.4],
            memory_limit: 1 << 28,
        },
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[false; 2], [true, false], [false; 2]]),
            solid_box: Some(block),
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )
    .unwrap();
    let mut tank = if substeps {
        GeometricTank::with_interface_substeps(sim).unwrap()
    } else {
        GeometricTank::new(sim).unwrap()
    };
    let mut attempts = 0;
    for _ in 0..30 {
        attempts += tank.step(4e-3, |_| false).unwrap().attempts;
    }
    let state = tank.state();
    let fields = [Axis::X, Axis::Y, Axis::Z]
        .into_iter()
        .map(|axis| state.velocity(axis))
        .chain([state.liquid_fraction()])
        .flatten()
        .map(|v| v.to_bits())
        .collect();
    (fields, attempts)
}

#[test]
fn a_collapsing_column_does_not_depend_on_the_thread_count() {
    for substeps in [false, true] {
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| collapse(substeps))
        };
        let serial = run(1);
        assert!(serial.1 > 30, "no step was retried");
        for threads in [2, 5] {
            let other = run(threads);
            assert!(serial == other, "substeps={substeps} threads={threads}");
        }
    }
}
