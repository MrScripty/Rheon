//! Periodic extrusions must use wet volumes and aperture fluxes even on
//! the seam. Check conservation and genuine 3D modes in every orientation.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        GeometricTank, Inflow, MaterialPair, MaterialProjectionWorkspace, MaterialProperties,
        MomentumTransport, OpenBoundaries, OpenFace, PressureBackend, RefinedCutCells,
        VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 64 << 20;
const DT: f64 = 1. / 512.;
const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-11,
    absolute_residual: 1e-12,
    divergence_limit: 1e-8,
    max_iterations: 1000,
};

fn rotate<T>(mut a: [T; 3], flow: usize) -> [T; 3] {
    a.rotate_right(flow);
    a
}

fn prism(flow: usize) -> CutCellGeometry {
    let grid = GridGeometry::new(
        rotate([32, 16, 5], flow),
        rotate([1. / 16., 1. / 16., 0.2], flow),
        [0.; 3],
    )
    .unwrap();
    // The offset avoids exact symmetry in X. Apertures at the seam include
    // fully blocked, fully open and partially open rectangles.
    let vertices = [0., 1.]
        .into_iter()
        .flat_map(|z| {
            [
                [0.59, 0.5, z],
                [0.76, 0.33, z],
                [0.93, 0.5, z],
                [0.76, 0.67, z],
            ]
            .map(|p| rotate(p, flow))
        })
        .collect();
    let mut faces = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        faces.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid).unwrap();
    CutCellGeometry::from_periodic_prism(&grid, &mesh, AXES[(flow + 2) % 3], LIMIT).unwrap()
}

#[test]
fn geometric_front_advances_by_the_same_distance_in_partial_and_full_columns() {
    let cut = prism(0);
    let grid = cut.geometry();
    let plane = grid.counts()[0] * grid.counts()[1];
    let profile = [0.5, 0., 0., 0.5, 1.];
    let f: Vec<_> = (0..grid.cell_len()).map(|i| profile[i / plane]).collect();
    let fluid = |rho| MaterialProperties::new(rho, 0.).unwrap();
    let sim = Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid(998.), fluid(1.2)),
        &f,
        VoxelMaterialConfig {
            pressure: SETTINGS,
            gravity: [0., 0., 1.25],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let total = cut.fluid_volumes().iter().sum::<f64>();
    assert!(
        cut.fluid_volumes()
            .iter()
            .any(|&v| v > 0. && v < grid.cell_volume())
    );
    // Uniform inviscid acceleration in the periodic span. Transport
    // samples the old velocity. The slab straddles the seam and neither
    // end runs out of its upwind phase in these three intervals.
    for displacement in [0., 0.0625, 0.1875] {
        let r = tank.step(0.1, |_| false).unwrap();
        assert_eq!(r.dt, 0.1);
        assert!((r.transport.phase_volumes[0] - 0.4 * total).abs() < 1e-12);
        assert!((r.transport.phase_volumes[1] - 0.6 * total).abs() < 1e-12);
        let exact = [0.5 + displacement, 0., 0., 0.5 - displacement, 1.];
        for (i, &f) in tank.state().liquid_fraction().iter().enumerate() {
            if cut.fluid_volumes()[i] == 0. {
                assert_eq!(f, 0.);
            } else {
                assert!((f - exact[i / plane]).abs() < 1e-10, "cell {i}, F={f}");
            }
        }
    }
}

fn simulation(
    cut: &CutCellGeometry,
    flow: usize,
    backend: PressureBackend,
    periodic: bool,
    reverse: bool,
) -> Result<Simulation, VoxelMaterialError> {
    let grid = cut.geometry();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[flow] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.25,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    if reverse {
        open.0[flow].reverse();
    }
    let fluid = MaterialProperties::new(1., 0.01).unwrap();
    Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            pressure: SETTINGS,
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: rotate([false, false, periodic], flow),
            open_boundaries: open,
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
        cut,
    )
}

fn verify(backend: PressureBackend) {
    for flow in 0..3 {
        let span = (flow + 2) % 3;
        let cut = prism(flow);
        let g = cut.geometry();
        for reverse in [false, true] {
            let mut sim = simulation(&cut, flow, backend, true, reverse).unwrap();
            sim.enable_integrated_inlet_ramp(4. * DT).unwrap();
            for step in 1..=8 {
                let (report, balance) = sim.step_with_open_momentum(DT, |_| false).unwrap();
                assert_eq!(report.dt, DT);
                let state = sim.state();
                assert_eq!(state.generation(), step);
                assert!(balance.closure_ns.iter().all(|v| v.abs() < 1e-12));
                assert!((report.phase_masses[0] - (2. - 2. * 0.17_f64.powi(2))).abs() < 1e-12);
                let mut peak = 0.0_f64;
                for (i, &vol) in cut.fluid_volumes().iter().enumerate() {
                    if vol == 0. {
                        continue;
                    }
                    let [nx, ny, _] = g.counts();
                    let p = [i % nx, i / nx % ny, i / (nx * ny)];
                    let mut flux = 0.;
                    for (d, a) in AXES.into_iter().enumerate() {
                        let rate = |q| {
                            let j = g.face_index(a, q).unwrap();
                            let u = state.velocity(a)[j];
                            let mut base = q;
                            base[span] = 0;
                            let expected = if d == span {
                                0.
                            } else {
                                state.velocity(a)[g.face_index(a, base).unwrap()]
                            };
                            assert_eq!(
                                u, expected,
                                "step {step} axis {a:?}, face {q:?}, span {span}"
                            );
                            u * cut.open_areas(a)[j]
                        };
                        let mut high = p;
                        high[d] += 1;
                        flux += rate(high) - rate(p);
                    }
                    peak = peak.max((flux / vol).abs());
                }
                assert!(peak < SETTINGS.divergence_limit);
                assert!((peak - report.projection.actual_divergence_max).abs() < 1e-12);
            }
        }
        // A small perturbation across a partial seam aperture must survive.
        let mut sim = simulation(&cut, flow, backend, true, false).unwrap();
        sim.enable_integrated_inlet_ramp(4. * DT).unwrap();
        let state = sim.state();
        let a = AXES[span];
        let mut predictor = AXES.map(|d| vec![0.; g.face_len(d)]);
        let face = |i, j| g.face_index(a, rotate([i, j, 0], flow)).unwrap();
        let (i, j) = (0..32)
            .flat_map(|i| (0..16).map(move |j| (i, j)))
            .find(|&(i, j)| {
                let area = cut.open_areas(a)[face(i, j)];
                area > 0. && area < 1. / 256.
            })
            .unwrap();
        let u = 2_f64.powi(-32);
        for k in [0, 5] {
            predictor[span][g.face_index(a, rotate([i, j, k], flow)).unwrap()] = u;
        }
        let mut ws = MaterialProjectionWorkspace::new_with_backend(state, LIMIT, backend).unwrap();
        let result = ws
            .project(
                state,
                predictor.each_ref().map(Vec::as_slice),
                DT,
                PressureSettings {
                    absolute_residual: 1e-21,
                    ..SETTINGS
                },
                || false,
            )
            .unwrap();
        let pressure = |k| result.pressure()[g.cell_index(rotate([i, j, k], flow)).unwrap()];
        let diff = pressure(4) - pressure(0);
        assert!(diff.abs() > u * 1e-4);
        let speed = result.velocity(a)[face(i, j)];
        assert!(speed.abs() > u * 1e-4);
        assert!((speed - u - DT * diff / 0.2).abs() < u * 1e-12);
    }
}

#[test]
fn rotated_periodic_prisms_conserve_flux_and_resolve_seam_perturbations() {
    verify(PressureBackend::Multigrid);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "needs an NVIDIA CUDA device"]
fn cuda_rotated_prisms_preserve_repeated_planes_and_resolve_span_flow() {
    verify(PressureBackend::CudaMultigrid);
}

#[test]
fn requires_matching_periodic_pair() {
    for flow in 0..3 {
        assert!(matches!(
            simulation(&prism(flow), flow, PressureBackend::Multigrid, false, false),
            Err(VoxelMaterialError::IncompatibleSolidGeometry)
        ));
    }
}

#[test]
fn refined_child_carries_the_same_solid_across_its_periodic_axis() {
    let cut = prism(0);
    let mut sim = simulation(&cut, 0, PressureBackend::Multigrid, true, false).unwrap();
    sim.enable_integrated_inlet_ramp(4. * DT).unwrap();
    let mut nested = RefinedCutCells::new(sim, 2, LIMIT).unwrap();
    let fine = nested.fine().cut_cell_geometry().unwrap();
    assert_eq!(fine.spanning_axis(), Some(Axis::Z));
    assert_eq!(fine.geometry().counts()[2], 10);
    assert!((fine.solid_volume_m3() - cut.solid_volume_m3()).abs() < 1e-12);
    let r = nested.step(DT, |_| false).unwrap();
    assert_eq!(r.coarse.dt, r.fine.dt);
    assert!(r.fine.projection.actual_divergence_max < SETTINGS.divergence_limit);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn existing_closed_mesh_records_cannot_publish_a_periodic_prism() {
    use rheon::recording::{
        RecordingError, voxel_material_publication, voxel_material_publication_bytes_with_cut_cells,
    };
    let cut = prism(0);
    let sim = simulation(&cut, 0, PressureBackend::Multigrid, true, false).unwrap();
    assert!(matches!(
        voxel_material_publication_bytes_with_cut_cells(&cut, false, false, true),
        Err(RecordingError::Unsupported("periodic cut prism"))
    ));
    assert!(matches!(
        voxel_material_publication(&sim, 0, LIMIT),
        Err(RecordingError::Unsupported("periodic cut prism"))
    ));
}
