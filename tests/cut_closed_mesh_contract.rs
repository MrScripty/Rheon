//! Independent box integrals for the reentrant solid shipped with Rheon.
use rheon::{
    Axis, CollisionMesh, CutCellError, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::{MeshPlacement, import_mesh},
    voxel_material::{MaterialPair, PressureBackend, VoxelMaterialConfig, VoxelMaterialSimulation},
};
use std::path::Path;

const LIMIT: usize = 64 << 20;
type Point = [f64; 3];

fn bracket() -> (Vec<Point>, Vec<[usize; 3]>) {
    let data = import_mesh(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj"),
        MeshPlacement::default(),
    )
    .unwrap();
    (data.vertices, data.triangles)
}

fn make(vertices: Vec<Point>, triangles: Vec<[usize; 3]>) -> CollisionMesh {
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

fn grid() -> GridGeometry {
    GridGeometry::new([16; 3], [1. / 16.; 3], [0.; 3]).unwrap()
}

fn near(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a:e} != {b:e}");
}

// The full box minus a square notch, evaluated without triangle clipping.
fn overlap(p: [usize; 3], normal: Option<usize>) -> f64 {
    let edge = 1. / 16.;
    let measure = |low: f64| {
        (0..3)
            .map(|d| {
                let (lo, hi) = if d == 2 { (0.28, 0.72) } else { (low, 0.79) };
                let x = edge * p[d] as f64;
                if normal == Some(d) {
                    f64::from(x >= lo && x <= hi)
                } else {
                    ((x + edge).min(hi) - x.max(lo)).max(0.)
                }
            })
            .product::<f64>()
    };
    measure(0.21) - measure(0.42)
}

#[test]
fn reentrant_bracket_has_exact_local_measures_in_both_windings() {
    let g = grid();
    let (v, t) = bracket();
    assert!(CollisionMesh::new(v.clone(), t.clone(), MeshPolicy::ConvexSolid).is_err());
    for reverse in [false, true] {
        let mut indices = t.clone();
        if reverse {
            for tri in &mut indices {
                tri.swap(1, 2);
            }
        }
        let mesh = make(v.clone(), indices);
        let cut = CutCellGeometry::from_closed_mesh(&g, &mesh, LIMIT).unwrap();
        assert_eq!(cut.source_mesh().vertices(), mesh.vertices());
        assert_eq!(cut.source_mesh().triangles(), mesh.triangles());
        let peak = cut.construction_bytes();
        assert!(peak > cut.allocated_bytes());
        assert!(matches!(
            CutCellGeometry::from_closed_mesh(&g, &mesh, peak - 1),
            Err(CutCellError::BufferLimit { .. })
        ));
        assert_eq!(
            CutCellGeometry::from_closed_mesh(&g, &mesh, peak).unwrap(),
            cut
        );
        near(cut.solid_volume_m3(), 0.08778, 2e-15);
        let c = (0.58_f64.powi(2) * 0.5 - 0.37_f64.powi(2) * 0.605)
            / (0.58_f64.powi(2) - 0.37_f64.powi(2));
        for (x, y) in cut.solid_centroid_m().into_iter().zip([c, c, 0.5]) {
            near(x, y, 1e-14);
        }
        for i in 0..g.cell_len() {
            let p = [i % 16, i / 16 % 16, i / 256];
            near(
                cut.fluid_volumes()[i],
                g.cell_volume() - overlap(p, None),
                1e-16,
            );
        }
        for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
            let [nx, ny, _] = g.face_counts(axis);
            for (i, &area) in cut.open_areas(axis).iter().enumerate() {
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                near(area, 1. / 256. - overlap(p, Some(d)), 5e-16);
            }
        }
    }
}

#[test]
fn open_inconsistent_folded_and_intersecting_shells_are_refused() {
    let (v, t) = bracket();
    let check = |v, t| CutCellGeometry::from_closed_mesh(&grid(), &make(v, t), LIMIT);
    let mut open = t.clone();
    open.pop();
    assert_eq!(check(v.clone(), open), Err(CutCellError::InvalidShell));
    let mut flipped = t.clone();
    flipped[0].swap(0, 1);
    assert_eq!(check(v.clone(), flipped), Err(CutCellError::InvalidShell));
    let mut folded = v.clone();
    // Fold the corner past the opposite face without changing the edge graph.
    folded[0] = [0.33, 0.31, 0.83];
    assert_eq!(
        check(folded, t.clone()),
        Err(CutCellError::IntersectingTriangles)
    );
    let mut double = v.clone();
    double.extend(v.iter().map(|p| p.map(|x| x + 0.01)));
    let mut both = t.clone();
    both.extend(t.iter().map(|ids| ids.map(|i| i + v.len())));
    assert_eq!(check(double, both), Err(CutCellError::InvalidShell));
    let mut crossing = v.clone();
    crossing.swap(0, 1);
    assert_eq!(check(crossing, t), Err(CutCellError::IntersectingTriangles));
}

#[test]
fn concave_pressure_load_and_moment_include_the_recess() {
    let g = grid();
    for reflect in [false, true] {
        let (mut vertices, indices) = bracket();
        if reflect {
            for v in &mut vertices {
                v[0] = 1. - v[0];
                v[1] = 1. - v[1];
            }
        }
        let cut = CutCellGeometry::from_closed_mesh(&g, &make(vertices, indices), LIMIT).unwrap();
        let pair = MaterialPair::water_air();
        let gravity = [1.5, 0.3, -9.81];
        let mut sim = VoxelMaterialSimulation::new_with_cut_cells(
            g.clone(),
            pair,
            &vec![1.; g.cell_len()],
            VoxelMaterialConfig {
                memory_limit: LIMIT,
                gravity,
                pressure: PressureSettings {
                    relative_residual: 1e-11,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 2000,
                },
            },
            Default::default(),
            PressureBackend::Multigrid,
            &cut,
        )
        .unwrap();
        for _ in 0..2 {
            let r = sim.step(0.002, |_| false).unwrap();
            let load = r.solid_load.unwrap().pressure;
            for (i, acc) in gravity.into_iter().enumerate() {
                near(
                    load.force_n[i],
                    -pair.liquid().density() * 0.08778 * acc,
                    1e-7,
                );
                near(load.torque_n_m[i], 0., 1e-8);
            }
            assert!(r.projection.actual_divergence_max < 1e-8);
        }
    }
}

#[test]
fn polygonal_sleeve_preserves_the_open_bore_and_annular_area() {
    // A genus-one shell has inward-facing facets on the bore. Its volume
    // centroid is in the fluid, so unsigned tetrahedra would overcount.
    let g = grid();
    let n = 32;
    let angle = std::f64::consts::TAU / n as f64;
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for k in 0..n {
        let (y, x) = (angle * (k as f64 + 0.25)).sin_cos();
        for radius in [0.30, 0.16] {
            for z in [0.25, 0.75] {
                vertices.push([0.5 + x * radius, 0.5 + y * radius, z]);
            }
        }
        let i = 4 * k;
        let j = 4 * ((k + 1) % n);
        for (a, b) in [(0, 1), (1, 3), (3, 2), (2, 0)] {
            triangles.extend([[i + a, j + a, j + b], [i + a, j + b, i + b]]);
        }
    }
    let cut = CutCellGeometry::from_closed_mesh(&g, &make(vertices, triangles), LIMIT).unwrap();
    let annulus = 0.5 * n as f64 * angle.sin() * (0.30_f64.powi(2) - 0.16_f64.powi(2));
    near(cut.solid_volume_m3(), 0.5 * annulus, 2e-15);
    for (k, plane) in cut.open_areas(Axis::Z).chunks_exact(256).enumerate() {
        let area = if (4..=12).contains(&k) {
            1. - annulus
        } else {
            1.
        };
        near(plane.iter().sum(), area, 2e-14);
        near(plane[8 + 16 * 8], 1. / 256., 1e-16);
    }
}
