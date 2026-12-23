//! A periodic extrusion has side walls even where a wet centre is inside
//! the prism and much closer to one of the two artificial end caps.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, NoSlipWalls, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

const LIMIT: usize = 16 << 20;
const H: f64 = 1. / 256.;
const R: f64 = 0.3125;

fn world<T>(mut local: [T; 3], rotation: usize) -> [T; 3] {
    local.rotate_right(rotation);
    local
}

fn fixture(rotation: usize, spanning: bool) -> VoxelMaterialSimulation {
    let (nz, base) = if spanning { (4, 1.) } else { (8, 1. - 2. * H) };
    let grid = GridGeometry::new(
        world([16, 8, nz], rotation),
        world([0.125, 0.125, H], rotation),
        world([0., 0., base], rotation),
    )
    .unwrap();
    let vertices = [1., 1. + 4. * H]
        .into_iter()
        .flat_map(|z| {
            [[R, 0.], [0., R], [-R, 0.], [0., -R]]
                .map(|[x, y]| world([x + 0.5, y + 0.5, z], rotation))
        })
        .collect();
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    let axis = [Axis::Z, Axis::X, Axis::Y][rotation];
    let cut = if spanning {
        CutCellGeometry::from_periodic_prism(&grid, &mesh, axis, LIMIT).unwrap()
    } else {
        CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap()
    };
    let fluid = MaterialProperties::new(1., 0.01).unwrap();
    VoxelMaterialSimulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 1000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: world([true, false, true], rotation),
            no_slip_walls: NoSlipWalls(world([[false; 2], [true, false], [false; 2]], rotation)),
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap()
}

// Rotate the diamond to an axis-aligned square, then find its nearest
// side or corner. Distances are unsigned on both sides of the boundary.
fn perimeter(x: f64, y: f64) -> f64 {
    let u = (x + y).abs() - R;
    let v = (x - y).abs() - R;
    let outside = u.max(0.).hypot(v.max(0.));
    (outside - u.max(v).min(0.)) / 2_f64.sqrt()
}

#[test]
fn periodic_prism_distances_ignore_caps_and_include_transverse_images_and_walls() {
    for rotation in 0..3 {
        let sim = fixture(rotation, true);
        let field = sim.state().wall_distances(LIMIT, || false).unwrap();
        for i in 0..16 {
            for j in 0..8 {
                let x = (i as f64 + 0.5) / 8. - 0.5;
                let y = (j as f64 + 0.5) / 8. - 0.5;
                let dry = x.abs() + y.abs() + 0.125 <= R;
                let expected = [-2., 0., 2.]
                    .into_iter()
                    .map(|dx| perimeter(x + dx, y))
                    .fold(y + 0.5, f64::min);
                for k in 0..4 {
                    let cell = world([i, j, k], rotation);
                    let actual = field.distance_m(cell);
                    if dry {
                        assert_eq!(actual, None);
                    } else {
                        let got = actual.unwrap();
                        assert!(
                            (got - expected).abs() < 1e-13,
                            "{cell:?}: {got} vs {expected}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn ordinary_closed_mesh_keeps_its_end_caps_inside_a_periodic_domain() {
    let sim = fixture(0, false);
    let field = sim.state().wall_distances(LIMIT, || false).unwrap();
    // This centre lies inside the diamond and the wet cell crosses a side.
    for k in [1, 2, 5, 6] {
        assert_eq!(field.distance_m([5, 4, k]), Some(0.5 * H));
    }
}
