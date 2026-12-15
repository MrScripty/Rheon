use super::*;
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{
    CutWallStencil, MaterialPair, MaterialProperties, VoxelMaterialState as State,
    state::PrismTraction, viscosity::MaterialViscosityWorkspace,
};
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

fn near(x: f64, y: f64) {
    assert!((x - y).abs() < 1e-13, "{x} vs {y}");
}

#[test]
fn moments_cover_two_segments_and_a_change_of_plane_on_a_wet_face() {
    // Two triangular portions separated by a dry half of the face.
    for (planes, area, integral) in [
        ([[0.25, -0.75], [-0.75, 0.25]], 0.5, 0.0625),
        ([[0.75, -0.25], [-0.25, 0.75]], 1., 0.5),
        ([[-1., -0.5], [-0.5, 0.5]], 0.5, 0.125),
        ([[0., -1.], [-1., 0.]], 0., 0.),
    ] {
        for p in [planes, [planes[1], planes[0]]] {
            let (a, m) = moment(p);
            near(a, area);
            near(m, integral);
        }
    }
}

#[test]
fn disjoint_moment_ranges_never_extrapolate_or_borrow_closed_faces() {
    assert_eq!(blend([Some(0.3), None], 0.3, 1e-12), Some(0.));
    assert_eq!(blend([None, Some(0.5)], 0.5, 1e-12), Some(1.));
    assert_eq!(blend([Some(0.3), Some(0.3)], 0.3, 1e-12), Some(0.5));
    for pair in [[None, None], [Some(0.5), None], [Some(0.8), Some(0.5)]] {
        assert_eq!(blend(pair, 0.3, 1e-12), None);
    }
}

fn rotate<T>(mut v: [T; 3], a: usize) -> [T; 3] {
    v.rotate_right(a);
    v
}

#[test]
fn two_incident_normals_share_one_vector_and_separate_positive_strains() {
    const LIMIT: usize = 32 << 20;
    const H: f64 = 1. / 16.;
    const MU: f64 = 0.4;
    for a in 0..3 {
        let b = (a + 1) % 3;
        let span = (a + 2) % 3;
        let grid =
            GridGeometry::new(rotate([16, 16, 4], a), rotate([H, H, 0.25], a), [0.; 3]).unwrap();
        let points = [0., 1.]
            .into_iter()
            .flat_map(|z| {
                [[-2.5, 0.], [0., -2.5], [2.5, 0.], [0., 2.5]]
                    .map(|[x, y]| rotate([(8.25 + x) * H, (8. + y) * H, z], a))
            })
            .collect();
        let mut faces = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
        for i in 0..4 {
            let j = (i + 1) % 4;
            faces.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
        }
        let mesh = CollisionMesh::new(points, faces, MeshPolicy::ConvexSolid).unwrap();
        let cut =
            CutCellGeometry::from_periodic_prism(&grid, &mesh, Axis::ALL[span], LIMIT).unwrap();
        let phase = MaterialProperties::new(1., MU).unwrap();
        let mut state = State::new_with_solid(
            grid.clone(),
            MaterialPair::new(phase, phase),
            &vec![1.; grid.cell_len()],
            rotate([false, false, true], a),
            Some(OccupiedSolid::Cut(cut.clone())),
            LIMIT,
        )
        .unwrap();
        state.prism_traction = Some(PrismTraction::Wedges);
        // Local tip at (1/4,1/2). D = h (y-1/2+|x-1/4|) / sqrt(2)
        // on the wet set. Prescribe u=q D as a constitutive test only.
        let cell = rotate([8, 10, 1], a);
        let pair = cut.prism_pair(grid.cell_index(cell).unwrap()).unwrap();
        let unit = H / 2_f64.sqrt();
        let q = rotate([2., -0.75, 0.], a);
        for (d, means) in [(a, [0.375, 0.75]), (b, [0.125, 0.8125])] {
            for (side, m) in means.into_iter().enumerate() {
                let mut face = cell;
                face[d] += side;
                let idx = grid.face_index(Axis::ALL[d], face).unwrap();
                state.velocity[d][idx] = q[d] * unit * m;
            }
        }
        let mut total = [0.; 3];
        let mut dissipation = 0.;
        let mut work = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        for wall in pair {
            let (shear, s) = super::super::super::endpoint_shear(&state, &cut, wall).unwrap();
            let CutWallStencil::PrismWedge {
                transverse_distance_m,
                high_weights,
            } = s.unwrap().stencil
            else {
                panic!("expected two-plane model")
            };
            near(transverse_distance_m, 0.375 * unit);
            near(high_weights[a], 0.);
            near(high_weights[b], 4. / 11.);
            let n = wall.area_vector_m2;
            let area = n[a].hypot(n[b]);
            let tangent = rotate([-n[b] / area, n[a] / area, 0.], a);
            let grad = q[a] * tangent[a] + q[b] * tangent[b];
            for d in 0..3 {
                near(shear[d], MU * tangent[d] * grad);
                total[d] += area * shear[d];
            }
            dissipation += MU * area * transverse_distance_m * grad * grad;
            work.cut_shear(&state, &cut, wall).unwrap();
            near(work.dissipation, dissipation);
        }
        let mut power = 0.;
        for (d, force) in total.into_iter().enumerate() {
            near(work.wall_reaction.force_n[d], force);
            near(work.ku[d].iter().sum::<f64>(), force);
            for (i, f) in work.ku[d].iter().enumerate() {
                if *f != 0. {
                    assert!(work.row_bound[d][i] > 0.);
                    power += f * state.velocity[d][i];
                }
            }
        }
        assert!(dissipation > 0.);
        near(power, dissipation);
    }
}
