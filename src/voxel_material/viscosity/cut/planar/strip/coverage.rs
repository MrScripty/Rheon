//! Geometry only. The bracket has two tangential components per wall area.
#![cfg(not(target_arch = "wasm32"))]

use super::{Axis, CutCellGeometry, State, columns};
use crate::mesh_import::{MeshPlacement, import_mesh};
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{MaterialPair, MaterialProperties};
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

fn coverage<const N: usize>(state: &State) {
    let grid = state.geometry();
    let edge = grid.counts()[0];
    // Each accepted face carries half of two complete wall footprints.
    let area = grid.spacing()[0].powi(2);
    let mut total = (0, 0, 0.);
    let report = |axis: &str, count: usize, kept: usize, full: f64| {
        let conflicts = count - kept;
        assert!(kept > 0 && count as f64 * area <= full);
        eprintln!(
            "COVER,{edge},{N},{axis},{count},{conflicts},{kept},{:.9},{:.9},{:.9},{full:.9}",
            count as f64 * area,
            conflicts as f64 * area,
            kept as f64 * area,
        );
    };
    for tangent in Axis::ALL {
        let mut candidates = Vec::new();
        for normal in Axis::ALL.into_iter().filter(|&d| d != tangent) {
            for step in [-1, 1] {
                candidates.extend(columns::<N>(state, normal, step, tangent).unwrap());
            }
        }
        // Face indices are local to each component. Count the unsplit
        // outer parent too, and discard both sides of every collision.
        let mut touches = vec![0_u8; grid.face_len(tangent)];
        for column in &candidates {
            for face in column.faces {
                touches[face] += 1;
            }
        }
        let kept = candidates
            .iter()
            .filter(|column| column.faces.iter().all(|&face| touches[face] == 1))
            .count();
        // X and Y include two L-shaped caps and one set of side walls.
        // Z includes the entire perimeter of the extrusion.
        let sides = 2. * 0.58 * 0.44;
        let caps = 2. * (0.58_f64.powi(2) - 0.37_f64.powi(2));
        let (label, full) = match tangent {
            Axis::X => ("X", caps + sides),
            Axis::Y => ("Y", caps + sides),
            Axis::Z => ("Z", 2. * sides),
        };
        report(label, candidates.len(), kept, full);
        total.0 += candidates.len();
        total.1 += kept;
        total.2 += full;
    }
    report("ALL", total.0, total.1, total.2);
}

#[test]
#[ignore = "bracket wall geometry coverage at two column depths through 128 cubed"]
fn imported_bracket_strip_coverage() {
    const LIMIT: usize = 1 << 30;
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let source = import_mesh(&path, MeshPlacement::default()).unwrap();
    let mesh = CollisionMesh::new(
        source.vertices,
        source.triangles,
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    let fluid = MaterialProperties::new(1., 0.001).unwrap();
    eprintln!(
        "COVER,edge,layers,tangent,candidates,conflicts,retained,candidate_m2,conflict_m2,retained_m2,full_m2"
    );
    for n in [32, 64, 96, 128] {
        let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
        let state = State::new_with_solid(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            [false; 3],
            Some(OccupiedSolid::Cut(cut)),
            LIMIT,
        )
        .unwrap();
        coverage::<4>(&state);
        coverage::<7>(&state);
    }
}
