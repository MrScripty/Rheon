use super::*;
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{MaterialPair, MaterialProperties};
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

const LIMIT: usize = 8 << 20;
const H: [f64; 3] = [0.125, 0.25, 0.0625];
const RHO: f64 = 2.;

// Extrude a counterclockwise outline in lattice units from z=4 to 12.
fn extruded(outline: &[[f64; 2]], cap: &[[usize; 3]], policy: MeshPolicy) -> State {
    let n = outline.len();
    let vertices = [4., 12.]
        .into_iter()
        .flat_map(|z| {
            outline
                .iter()
                .map(move |&[x, y]| [x * H[0], y * H[1], z * H[2]])
        })
        .collect();
    let mut triangles = Vec::new();
    for &[i, j, k] in cap {
        triangles.extend([[k, j, i], [n + i, n + j, n + k]]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    let grid = GridGeometry::new([16; 3], H, [0.; 3]).unwrap();
    let mesh = CollisionMesh::new(vertices, triangles, policy).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
    let fluid = MaterialProperties::new(RHO, 0.02).unwrap();
    State::new_with_solid(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap()
}

fn plate(dx: f64, dy: f64, rise: f64) -> State {
    extruded(
        &[
            [4. + dx, 4. + dy],
            [12. + dx, 4. + dy],
            [12. + dx, 8. + dy + rise],
            [4. + dx, 8. + dy],
        ],
        &[[0, 1, 2], [0, 2, 3]],
        MeshPolicy::ConvexSolid,
    )
}

#[test]
fn aligned_and_translated_plates_partition_tangent_faces_and_mass() {
    for shift in [0., 0.375, 0.99] {
        let state = plate(0., shift, 0.);
        let grid = state.geometry();
        let cut = state.cut_cell_geometry().unwrap();
        for (step, y, wet) in [
            (1, 8, 1. - shift),
            if shift == 0. {
                (-1, 3, 1.)
            } else {
                (-1, 4, shift)
            },
        ] {
            for tangent in [Axis::X, Axis::Z] {
                let strips = columns::<4>(&state, Axis::Y, step, tangent).unwrap();
                // The intact 8x8 plate has a 6x6 interior. Each tangent
                // has five shared faces across each of six rows.
                assert_eq!(strips.len(), 30);
                assert!(strips.windows(2).all(|w| w[0].faces[0] < w[1].faces[0]));
                assert!(
                    strips
                        .iter()
                        .flat_map(|s| &s.patches)
                        .any(|ids| ids.len() > 1)
                );
                let d = tangent.index();
                for strip in strips {
                    assert_eq!(strip.origin[1], y);
                    assert!((6..=10).contains(&strip.origin[d]));
                    assert!((5..=10).contains(&strip.origin[2 - d]));
                    assert!((strip.wet - wet).abs() < 1e-13);
                    for (layer, &face) in strip.faces.iter().enumerate() {
                        let mut p = strip.origin;
                        p[1] = if step > 0 { y + layer } else { y - layer };
                        assert_eq!(Some(face), grid.face_index(tangent, p));
                        let fraction = if layer == 0 { wet } else { 1. };
                        let mass = RHO * H[0] * H[1] * H[2] * fraction;
                        assert!((strip.mass_kg[layer] / mass - 1.).abs() < 1e-12);
                    }
                    for (side, ids) in strip.patches.iter().enumerate() {
                        let mut p = strip.origin;
                        p[d] -= 1 - side;
                        let mut area = 0.;
                        for &id in ids {
                            let patch = &cut.walls()[id];
                            assert_eq!(Some(patch.cell), grid.cell_index(p));
                            area += patch.area_vector_m2[1];
                        }
                        assert!((area - step as f64 * H[0] * H[2]).abs() < 1e-14);
                    }
                }
            }
        }
    }
}

#[test]
fn side_planes_use_the_requested_normal_and_need_three_further_layers() {
    let state = plate(0., 0., 0.);
    for normal in [Axis::X, Axis::Z] {
        for (step, first) in [(-1, 3), (1, 12)] {
            let strips = columns::<4>(&state, normal, step, Axis::Y).unwrap();
            // Along Y the plate covers four cells, leaving only
            // the face at y=6. All six transverse rows are usable.
            assert_eq!(strips.len(), 6);
            for strip in strips {
                assert_eq!(strip.origin[1], 6);
                assert_eq!(strip.origin[normal.index()], first);
                let mut last = strip.origin;
                last[normal.index()] = if step > 0 { 15 } else { 0 };
                assert_eq!(
                    Some(strip.faces[3]),
                    state.geometry().face_index(Axis::Y, last)
                );
            }
        }
    }
    // Moving the top from y=12 to 13 removes just the last layer.
    for (offset, count) in [(4., 30), (5., 0)] {
        let state = plate(0., offset, 0.);
        assert_eq!(
            columns::<4>(&state, Axis::Y, 1, Axis::X).unwrap().len(),
            count
        );
    }
}

#[test]
fn partial_edge_and_oblique_footprints_stay_outside_the_strip() {
    // The first and last footprints are only half-covered. The
    // remaining seven full ones admit four interior shared faces.
    let partial = plate(0.5, 0., 0.);
    let strips = columns::<4>(&partial, Axis::Y, 1, Axis::X).unwrap();
    assert_eq!(strips.len(), 4 * 6);
    assert!(strips.iter().all(|s| (7..=10).contains(&s.origin[0])));
    let tilted = plate(0., 0., 0.25);
    assert!(
        columns::<4>(&tilted, Axis::Y, 1, Axis::X)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        columns::<4>(&tilted, Axis::Y, -1, Axis::X).unwrap().len(),
        30
    );
}

#[test]
fn opposing_surface_in_the_last_full_layer_blocks_the_column() {
    // C profile with its return at y=12 or 13. In both cases all four
    // parent cells at y=8..11 are full. The return at y=12 puts a
    // second wall patch inside the last parent even at unit volume.
    for (return_y, eligible) in [(12., false), (13., true)] {
        let state = extruded(
            &[
                [4., 4.],
                [12., 4.],
                [12., 8.],
                [6., 8.],
                [6., return_y],
                [12., return_y],
                [12., 14.],
                [4., 14.],
            ],
            &[
                [0, 1, 2],
                [0, 2, 3],
                [0, 3, 4],
                [0, 4, 7],
                [4, 5, 6],
                [4, 6, 7],
            ],
            MeshPolicy::TwoSidedSurface,
        );
        let grid = state.geometry();
        let cut = state.cut_cell_geometry().unwrap();
        for y in 8..=11 {
            let i = grid.cell_index([9, y, 8]).unwrap();
            assert_eq!(cut.fluid_volumes()[i], grid.cell_volume());
        }
        let strips = columns::<4>(&state, Axis::Y, 1, Axis::X).unwrap();
        assert_eq!(strips.iter().any(|s| s.origin == [9, 8, 8]), eligible);
    }
}

#[test]
fn the_entire_strip_requires_one_pure_phase_even_at_equal_density() {
    let mut state = plate(0., 0.25, 0.);
    let admitted = |s: &State| {
        columns::<4>(s, Axis::Y, 1, Axis::X)
            .unwrap()
            .iter()
            .any(|c| c.origin == [8, 8, 8])
    };
    assert!(admitted(&state));
    for p in [[7, 8, 8], [8, 9, 8], [7, 10, 8], [8, 11, 8], [7, 11, 9]] {
        let i = state.geometry().cell_index(p).unwrap();
        for phase in [0., 0.5] {
            state.liquid_fraction[i] = phase;
            assert!(!admitted(&state), "phase={phase} at {p:?}");
        }
        state.liquid_fraction[i] = 1.;
    }
    state.liquid_fraction.fill(0.);
    assert!(admitted(&state));
    for (step, tangent) in [(0, Axis::X), (2, Axis::X), (-1, Axis::Y)] {
        assert!(matches!(
            columns::<4>(&state, Axis::Y, step, tangent),
            Err(Error::GeometryMismatch)
        ));
    }
}

#[test]
fn plate_layout_preserves_all_signed_links_and_shared_normal_samples() {
    let state = plate(0., 0., 0.);
    assert!(!state.uses_planar_wall_traction());
    let grid = state.geometry();
    let layout = layout(&state, false, LIMIT).unwrap();
    assert_eq!(layout.conflicts, 0);
    let mut counts = [[[0; 3]; 3]; 2];
    let mut normals = std::collections::BTreeSet::new();
    let mut primaries = std::collections::BTreeSet::new();
    let mut mixed = std::collections::BTreeSet::new();
    for line in &layout.lines {
        let (n, t) = (line.n, line.t);
        let (normal, tangent) = (Axis::ALL[n], Axis::ALL[t]);
        let forward = line.sign > 0.;
        counts[usize::from(forward)][n][t] += 1;
        assert_eq!(line.sign.abs(), 1.);
        assert_eq!(line.wet, 1.);
        assert_eq!(line.mass_kg, [grid.cell_volume() * RHO; 4]);
        let mut p = coordinate(grid, line.cells[1]);
        assert_eq!(p[n], if forward { [12, 8, 12][n] } else { 3 });
        let mut low = p;
        low[t] -= 1;
        assert_eq!(grid.cell_index(low), Some(line.cells[0]));
        for (layer, &face) in line.faces.iter().enumerate() {
            assert!(primaries.insert((t, face)));
            assert_eq!(grid.face_index(tangent, p), Some(face));
            if layer < 3 {
                let mut high = p;
                high[n] += usize::from(forward);
                low = high;
                low[t] -= 1;
                let pair = [low, high].map(|q| grid.face_index(normal, q).unwrap());
                assert_eq!(line.normal[layer], pair);
                normals.extend(pair.map(|i| (n, i)));
                let mut row = [
                    (t, face),
                    (t, line.faces[layer + 1]),
                    (n, pair[0]),
                    (n, pair[1]),
                ];
                row.sort_unstable();
                assert!(mixed.insert(row));
                p[n] = if forward { p[n] + 1 } else { p[n] - 1 };
            }
        }
    }
    assert_eq!(counts, [[[0, 6, 10], [30, 0, 30], [10, 6, 0]]; 2]);
    assert!(normals.len() < 6 * layout.lines.len());
    assert!(primaries.is_disjoint(&normals));
}

#[test]
fn reentrant_corner_discards_every_primary_and_transverse_owner() {
    // Two perpendicular planes meet at x=y=6. At x=10 a +Y column's
    // primary samples are clear, but its low normal touches the very
    // last (unsplit) primary sample of a +X column at x=9.
    let state = extruded(
        &[
            [4., 4.],
            [12., 4.],
            [12., 6.],
            [6., 6.],
            [6., 12.],
            [4., 12.],
        ],
        &[[0, 1, 2], [0, 2, 3], [0, 3, 5], [3, 4, 5]],
        MeshPolicy::TwoSidedSurface,
    );
    let grid = state.geometry();
    let (_, footprints) =
        footprints(&state, state.cut_cell_geometry().unwrap(), 3, false, LIMIT).unwrap();
    let raw: Vec<_> = pairs(grid, &footprints)
        .map(|pair| pair.line(&state).unwrap())
        .collect();
    let column = |axis: Axis, p| {
        let face = grid.face_index(axis, p).unwrap();
        raw.iter()
            .find(|line| line.t == axis.index() && line.faces[0] == face)
            .unwrap()
    };

    // The last mixed row at x=y=9 is the same strain with the
    // two derivatives interchanged. Both owners must be excluded.
    let floor = column(Axis::X, [9, 6, 8]);
    let side = column(Axis::Y, [6, 9, 8]);
    assert_eq!(floor.faces[2..], side.normal[2]);
    assert_eq!(side.faces[2..], floor.normal[2]);

    // Only a single transverse sample coincides with a primary face.
    let edge = column(Axis::X, [10, 6, 8]);
    assert_eq!(edge.normal[2][0], side.faces[3]);
    assert!(
        side.normal
            .iter()
            .flatten()
            .all(|i| !edge.faces.contains(i))
    );

    // Two tangential columns share only their coarse end velocity.
    let z_floor = column(Axis::Z, [9, 6, 8]);
    let z_side = column(Axis::Z, [6, 9, 8]);
    assert_eq!(z_floor.faces[3], z_side.faces[3]);
    let clear = column(Axis::Z, [10, 6, 8]);

    let layout = layout(&state, false, LIMIT).unwrap();
    assert_eq!(layout.lines.len() + layout.conflicts, raw.len());
    let retained = |q: &Line| {
        layout
            .lines
            .iter()
            .any(|l| l.t == q.t && l.faces == q.faces)
    };
    for line in [floor, side, edge, z_floor, z_side] {
        assert!(!retained(line));
    }
    assert!(retained(clear));
    // The corner cell at (6,6) contains both planes. With an extra
    // one-cell margin only footprints 8..=10 remain. Z faces collide
    // in lanes 8 and 9. The two X/Y lanes 9 and 10 collide through
    // transverse samples, including those on otherwise clear faces.
    assert_eq!(layout.conflicts, 2 * (5 * 2 + 6 * 2));
    assert_eq!(layout.bytes, layout.lines.capacity() * size_of::<Line>());
}

#[test]
fn strip_memory_limit_covers_geometry_candidates_and_conflict_scratch() {
    let state = plate(0., 0., 0.);
    let cut = state.cut_cell_geometry().unwrap();
    let cells: std::collections::BTreeSet<_> = cut.walls().iter().map(|w| w.cell).collect();
    let index = cut.walls().len() * size_of::<usize>();
    let support = cells.len() * size_of::<Footprint>();
    let result = layout(&state, false, LIMIT).unwrap();
    assert_eq!(result.bytes, result.lines.capacity() * size_of::<Line>());
    let peak = result.bytes + result.lines.len() * 10 * size_of::<usize>();
    for required in [index, index + support, support + result.bytes, peak] {
        let limit = required - 1;
        assert_eq!(
            layout(&state, false, limit).unwrap_err(),
            Error::BufferLimit { required, limit }
        );
    }
    assert_eq!(layout(&state, false, peak).unwrap().bytes, result.bytes);
    assert_eq!(
        buffer::<Line>(usize::MAX, &mut 0, LIMIT).unwrap_err(),
        Error::CapacityOverflow
    );
}
