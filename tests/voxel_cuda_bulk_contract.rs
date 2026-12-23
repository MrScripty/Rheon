//! Cross-check the resident pressure assembly and scalar transport against
//! the host assembly using the same CUDA pressure iteration and strain.
#[path = "../examples/support/cut_cylinder.rs"]
mod cut_cylinder;

use rheon::{
    Axis, CutCellGeometry, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
        VoxelMaterialSimulation, VoxelMaterialStage,
    },
};

const LIMIT: usize = 64 << 20;

fn cylinder() -> CutCellGeometry {
    let grid = GridGeometry::new([15, 13, 11], [1. / 15., 1. / 13., 1. / 11.], [0.; 3]).unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &cut_cylinder::cylinder().unwrap(), LIMIT).unwrap()
}

fn simulation(
    cut: &CutCellGeometry,
    bulk: bool,
    open: bool,
    gravity: [f64; 3],
    momentum_transport: MomentumTransport,
) -> VoxelMaterialSimulation {
    let grid = cut.geometry();
    let fractions = (0..grid.cell_len())
        .map(|i| ((i % 15) + 2 * (i / 15 % 13)) as f64 / 38.)
        .collect::<Vec<_>>();
    let mut boundaries = OpenBoundaries::default();
    if open {
        let inflow = Inflow {
            liquid_fraction: 0.3,
            temperature_kelvin: 298.,
        };
        boundaries.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: 0.05,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.7,
                inflow,
            }),
        ];
        // Two pressure edges on each corner cell exercise the ordered
        // Dirichlet forcing and a backflow reservoir.
        boundaries.0[1] = [
            Some(OpenFace::Pressure {
                pressure_pa: 0.9,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.3,
                inflow,
            }),
        ];
    }
    let pair = MaterialPair::new(
        MaterialProperties::new(4., 0.02).unwrap(),
        MaterialProperties::new(2., 0.01).unwrap(),
    );
    let constructor = if momentum_transport == MomentumTransport::Centered {
        VoxelMaterialSimulation::new_with_cut_cells
    } else {
        VoxelMaterialSimulation::new_with_subcycled_cut_cells
    };
    let mut sim = constructor(
        grid.clone(),
        pair,
        &fractions,
        VoxelMaterialConfig {
            gravity,
            memory_limit: LIMIT,
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
        },
        VoxelMaterialPhysics {
            momentum_transport,
            periodic_axes: [!open, !open, true],
            open_boundaries: boundaries,
            ..Default::default()
        },
        PressureBackend::CudaMultigrid,
        cut,
    )
    .unwrap();
    if bulk {
        sim.enable_cuda_bulk(LIMIT).unwrap();
    } else {
        sim.enable_cuda_viscosity(LIMIT).unwrap();
    }
    sim
}

fn matches_reference(host: &VoxelMaterialSimulation, bulk: &VoxelMaterialSimulation) {
    let a = host.state();
    let b = bulk.state();
    assert_eq!((a.time(), a.generation()), (b.time(), b.generation()));
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.liquid_fraction(), b.liquid_fraction());
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
    let a = host.last_report().unwrap();
    let b = bulk.last_report().unwrap();
    assert_eq!(a.phase_masses, b.phase_masses);
    assert_eq!(a.transport.phase_budgets, b.transport.phase_budgets);
    assert_eq!(a.transport.open_exchange, b.transport.open_exchange);
    assert_eq!(a.transport.volume_courant, b.transport.volume_courant);
    assert_eq!(
        a.transport.cell_continuity_max,
        b.transport.cell_continuity_max
    );
    assert_eq!(
        a.transport.dual_continuity_max,
        b.transport.dual_continuity_max
    );
    assert_eq!(
        a.projection.pressure.iterations,
        b.projection.pressure.iterations
    );
    assert_eq!(
        a.projection.actual_divergence_max,
        b.projection.actual_divergence_max
    );
    assert!(b.projection.actual_divergence_max < 1e-8);
}

#[test]
#[ignore = "requires the cuda feature and a supported NVIDIA device"]
fn odd_periodic_and_open_cut_domains_match_host_assembly_after_cancellation() {
    let cut = cylinder();
    for method in [MomentumTransport::DonorCell, MomentumTransport::Centered] {
        for open in [true, false] {
            let gravity = [0.2, -0.4, 0.15];
            let mut host = simulation(&cut, false, open, gravity, method);
            let mut bulk = simulation(&cut, true, open, gravity, method);
            for k in 0..4 {
                if k == 2 {
                    let mut probes = 0;
                    assert!(matches!(
                        bulk.step(0.001, |stage| {
                            if stage == VoxelMaterialStage::Projection {
                                probes += 1;
                            }
                            probes == 5
                        }),
                        Err(VoxelMaterialError::Cancelled)
                    ));
                    matches_reference(&host, &bulk);
                }
                host.step(0.001, |_| false).unwrap();
                bulk.step(0.001, |_| false).unwrap();
                matches_reference(&host, &bulk);
            }
            if open {
                assert!(
                    bulk.last_report().unwrap().transport.open_exchange[0][0].volume_in_m3[0] > 0.
                );
            }
        }
    }
}

#[test]
#[ignore = "requires the cuda feature and a supported NVIDIA device"]
fn zero_iteration_cut_projection_reads_fresh_zero_pressure() {
    let cut = cylinder();
    let mut bulk = simulation(&cut, true, false, [0.; 3], MomentumTransport::DonorCell);
    let mut host = simulation(&cut, false, false, [0.; 3], MomentumTransport::DonorCell);
    for _ in 0..2 {
        host.step(0.001, |_| false).unwrap();
        let report = bulk.step(0.001, |_| false).unwrap();
        assert_eq!(report.projection.pressure.iterations, 0);
        assert_eq!(report.projection.actual_divergence_max, 0.);
        matches_reference(&host, &bulk);
    }
}
