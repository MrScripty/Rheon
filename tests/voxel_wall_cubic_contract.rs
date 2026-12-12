//! Public cubic diagnostic. Missing support must leave the original
//! endpoint traction available on the same patch in the same order.
use rheon::{
    CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
    },
};

const LIMIT: usize = 32 << 20;

fn block(upper: f64) -> CollisionMesh {
    let corners = (0..8)
        .map(|i| std::array::from_fn(|d| if i & (1 << d) == 0 { 0.25 } else { upper }))
        .collect();
    CollisionMesh::new(
        corners,
        vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ],
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap()
}

fn flow(mesh: CollisionMesh, mu: f64, mixed: bool) -> Simulation {
    let g = GridGeometry::new([16; 3], [0.0625; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&g, &mesh, LIMIT).unwrap();
    let liquid = MaterialProperties::new(1., mu).unwrap();
    let gas = MaterialProperties::new(1., 0.003).unwrap();
    let fraction: Vec<_> = (0..g.cell_len())
        .map(|i| if mixed && i % 2 == 0 { 0. } else { 1. })
        .collect();
    Simulation::new_with_cut_cells(
        g,
        MaterialPair::new(liquid, gas),
        &fraction,
        VoxelMaterialConfig {
            gravity: [1., 0., 0.],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap()
}

#[test]
fn planar_interior_retains_matched_shear_and_rejects_edges() {
    let mut run = flow(block(0.75), 0.001, false);
    run.step(0.002, |_| false).unwrap();
    let state = run.state();
    let mut rows = 0;
    let mut covered = [[0.; 2]; 3];
    let mut peak = 0_f64;
    for (row, matched) in state
        .cut_wall_cubic_estimates()
        .zip(state.cut_wall_shear_pa())
    {
        let row = row.unwrap();
        assert_eq!((row.wall, row.matched_pa), matched.unwrap());
        rows += 1;
        if let Some(c) = row.cubic {
            let vector = row.wall.area_vector_m2;
            let d = vector.iter().position(|&v| v != 0.).unwrap();
            assert_eq!(c.shear_pa[d], 0.);
            assert_eq!(c.normal_distance_m, 0.03125);
            assert!((c.noise_gain - 71. / 30.).abs() < 1e-12);
            covered[d][usize::from(vector[d] > 0.)] += vector[d].abs();
            for v in c.shear_pa {
                assert!(v.is_finite());
                peak = peak.max(v.abs());
            }
        }
    }
    assert_eq!(rows, state.cut_cell_geometry().unwrap().walls().len());
    for side in covered.into_iter().flatten() {
        assert!((side - 0.375_f64.powi(2)).abs() < 1e-12);
    }
    assert!(peak > 0.);
    assert_eq!(state.generation(), 1);
}

#[test]
fn no_cubic_across_material_changes_or_without_three_layers() {
    for (mu, mixed) in [(0., false), (0.001, true)] {
        let run = flow(block(0.75), mu, mixed);
        assert!(
            run.state()
                .cut_wall_cubic_estimates()
                .all(|e| e.unwrap().cubic.is_none())
        );
    }
    let run = flow(block(0.875), 0.001, false);
    let mut accepted = false;
    for row in run.state().cut_wall_cubic_estimates() {
        let row = row.unwrap();
        if row.wall.area_vector_m2.iter().any(|&v| v > 0.) {
            assert!(row.cubic.is_none());
        }
        accepted |= row.cubic.is_some();
    }
    assert!(accepted);
}

#[test]
fn oblique_wall_retains_only_the_matched_value() {
    let mesh = CollisionMesh::new(
        vec![
            [0.25; 3],
            [0.75, 0.25, 0.25],
            [0.25, 0.75, 0.25],
            [0.25, 0.25, 0.75],
        ],
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let run = flow(mesh, 0.001, false);
    let mut found = false;
    for row in run.state().cut_wall_cubic_estimates() {
        let row = row.unwrap();
        if row.wall.area_vector_m2[0] > 0. {
            assert!(row.cubic.is_none());
            assert_eq!(row.matched_pa, [0.; 3]);
            found = true;
        }
    }
    assert!(found);
}
