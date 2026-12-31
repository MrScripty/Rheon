//! Runs of voxels against a search that visits every voxel.
use super::super::{Budget, CutCellError, CutCellGeometry, Fields, coordinate};
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy};
use std::sync::Arc;

const N: [usize; 3] = [7, 5, 4];

fn budget() -> Budget {
    Budget {
        used: 0,
        limit: 1 << 20,
    }
}

fn fields() -> Fields {
    let grid = GridGeometry::new(N.map(|n| n as u64), [1.; 3], [0.; 3]).unwrap();
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| if i >> d & 1 == 0 { 1.3 } else { 2.6 }))
        .collect();
    let faces = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ]
    .iter()
    .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
    .collect();
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, 1 << 20).unwrap();
    Arc::try_unwrap(cut.0).ok().unwrap()
}

/// Visit the fluid voxel by voxel, from the outlets or from the first one.
fn search(f: &Fields) -> Result<(), CutCellError> {
    let outlets = f.exterior.outlets;
    let divided = outlets != [[false; 2]; 3];
    let mut seen = vec![false; f.volumes.len()];
    let mut queue = Vec::new();
    for (i, &volume) in f.volumes.iter().enumerate() {
        let p = coordinate(N, i);
        let source = if divided {
            (0..3).any(|d| outlets[d][0] && p[d] == 0 || outlets[d][1] && p[d] + 1 == N[d])
        } else {
            queue.is_empty()
        };
        if volume > 0. && source {
            seen[i] = true;
            queue.push(i);
        }
    }
    while let Some(i) = queue.pop() {
        let p = coordinate(N, i);
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            for side in 0..2 {
                let mut face = p;
                face[d] += side;
                if face[d] == 0 || face[d] == N[d] {
                    continue;
                }
                if f.areas[d][f.grid.face_unchecked(axis, face)] == 0. {
                    continue;
                }
                let mut next = p;
                next[d] = p[d] + 2 * side - 1;
                let j = f.grid.cell_unchecked(next);
                if !std::mem::replace(&mut seen[j], true) {
                    queue.push(j);
                }
            }
        }
    }
    if (0..seen.len()).all(|i| seen[i] || f.volumes[i] == 0.) {
        Ok(())
    } else {
        Err(CutCellError::DisconnectedFluid)
    }
}

#[test]
fn runs_find_the_same_regions_as_a_search_of_every_voxel() {
    let mut fields = fields();
    let mut state = 1_u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1_u64 << 53) as f64
    };
    let mut results = [0; 2];
    for case in 0..6000 {
        let [wet, open] = [0.6 + 0.4 * random(), 0.3 + 0.7 * random()];
        fields
            .volumes
            .fill_with(|| f64::from(u8::from(random() < wet)));
        fields.dry.clear();
        for (i, &volume) in fields.volumes.iter().enumerate() {
            if volume == 0. {
                fields.dry.push(i as u32);
            }
        }
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            fields.areas[d].fill(0.);
            for i in 0..fields.volumes.len() {
                let p = coordinate(N, i);
                let mut below = p;
                below[d] = p[d].saturating_sub(1);
                let both = fields.volumes[i].min(fields.volumes[fields.grid.cell_unchecked(below)]);
                let face = fields.grid.face_unchecked(axis, p);
                fields.areas[d][face] = both * f64::from(u8::from(random() < open));
            }
        }
        for side in fields.exterior.outlets.as_flattened_mut() {
            *side = case % 2 == 1 && random() < 0.4;
        }
        let plain = (0..N[1] * N[2])
            .map(|row| {
                let face = fields
                    .grid
                    .face_unchecked(Axis::X, [1, row % N[1], row / N[1]]);
                let wet = &fields.volumes[row * N[0]..][..N[0]];
                let open = &fields.areas[0][face..][..N[0] - 1];
                wet.iter().chain(open).all(|&x| x > 0.) && random() < 0.5
            })
            .collect::<Vec<_>>();
        let found = fields.check_regions(&plain, &mut budget());
        assert_eq!(found, search(&fields), "case {case}");
        results[usize::from(found.is_ok())] += 1;
    }
    assert!(results.iter().all(|&n| n > 500), "{results:?}");
}

#[test]
fn fluid_must_not_flow_into_a_voxel_without_any() {
    let mut fields = fields();
    let plain = [false; N[1] * N[2]];
    let check = |fields: &Fields| fields.check_regions(&plain, &mut budget());
    assert_eq!(check(&fields), Ok(()));
    fields.volumes[0] = 0.;
    fields.dry.push(0);
    assert_eq!(check(&fields), Err(CutCellError::InsufficientPrecision));
}
