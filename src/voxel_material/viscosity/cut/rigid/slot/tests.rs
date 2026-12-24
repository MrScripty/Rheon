use super::*;
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{
    ForceTorque, Inflow, MaterialPair, MaterialProperties, OpenFace, RigidWallVelocity,
    moving::Walls,
};
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

const H: f64 = 0.125;
const MU: f64 = 0.25;
const LIMIT: usize = 8 << 20;
const WALL: RigidWallVelocity = RigidWallVelocity {
    pivot_m: [0.5; 3],
    angular_velocity_rad_s: [0.; 3],
    translation_m_s: [0., 0.25, -0.5],
};

// A channel one quarter of a cell wide, entering from -Y.
// Its blind end may coincide with a grid face or cut a minute layer.
fn slot(depth: f64) -> State {
    let ring = [
        [1.5, 1.5],
        [3.375, 1.5],
        [3.375, depth],
        [3.625, depth],
        [3.625, 1.5],
        [6.5, 1.5],
        [6.5, 6.5],
        [1.5, 6.5],
    ];
    extruded(
        ring,
        &[
            [0, 1, 2],
            [0, 2, 7],
            [2, 3, 7],
            [3, 6, 7],
            [3, 4, 5],
            [3, 5, 6],
        ],
    )
}

fn extruded<const N: usize>(ring: [[f64; 2]; N], cap: &[[usize; 3]]) -> State {
    let vertices = [1.5, 6.5]
        .into_iter()
        .flat_map(|z| ring.map(|[x, y]| [x * H, y * H, z * H]))
        .collect();
    let mut triangles = Vec::new();
    for i in 0..N {
        let j = (i + 1) % N;
        triangles.extend([[i, j, j + N], [i, j + N, i + N]]);
    }
    for &[i, j, k] in cap {
        triangles.extend([[i, k, j], [i + N, j + N, k + N]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
    let cut =
        CutCellGeometry::from_fragmented_shell(&grid, &mesh, Default::default(), LIMIT).unwrap();
    let material = MaterialProperties::new(2., MU).unwrap();
    State::new_with_solid(
        grid,
        MaterialPair::new(material, material),
        &[1.; 512],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap()
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a} vs {b}");
}

fn panel(cut: &CutCellGeometry, p: [usize; 3], d: usize, positive: bool) -> &CutCellWall {
    let cell = cut.geometry().cell_index(p).unwrap();
    cut.walls()
        .iter()
        .find(|w| {
            w.cell == cell && w.area_vector_m2[d] != 0. && (w.area_vector_m2[d] > 0.) == positive
        })
        .unwrap()
}

#[test]
fn one_open_face_and_two_open_faces_carry_the_same_total_panel_stiffness() {
    let state = slot(3.);
    let cut = state.cut_cell_geometry().unwrap();
    let grid = state.geometry();
    let p = [3, 2, 3];
    let patch = panel(cut, p, 0, true);
    let mut work = Workspace::new(grid, LIMIT).unwrap();
    let area = patch.area_vector_m2[0];
    let (force, distance) = work
        .slot_shear(&state, cut, Mover::only(WALL), patch, area, MU)
        .unwrap();
    let expected = MU * area / (H / 8.);
    near(distance, H / 8.);
    near(force[0], 0.);
    near(force[1], -0.25 * expected);
    near(force[2], 0.5 * expected);
    near(work.ku[1][grid.face_unchecked(Axis::Y, p)], force[1]);
    near(work.ku[1][grid.face_unchecked(Axis::Y, [3, 3, 3])], 0.);
    for k in [3, 4] {
        near(
            work.ku[2][grid.face_unchecked(Axis::Z, [3, 2, k])],
            0.5 * force[2],
        );
    }
    near(
        work.dissipation,
        expected * (0.25_f64.powi(2) + 0.5_f64.powi(2)),
    );
    near(work.prescribed_power, work.dissipation);
    assert_eq!(work.wall_reaction.force_n, force);
}

#[test]
fn an_opening_beyond_the_solid_end_is_not_a_visible_shear_sample() {
    let state = slot(2.875);
    let cut = state.cut_cell_geometry().unwrap();
    let patch = panel(cut, [3, 2, 6], 0, true);
    let grid = state.geometry();
    let other = grid.face_unchecked(Axis::Y, [3, 3, 6]);
    // The opening on +Y is strictly above the end of the extrusion.
    assert!(cut.open_areas(Axis::Y)[other] > 0.);
    let mut work = Workspace::new(grid, LIMIT).unwrap();
    let wall = RigidWallVelocity {
        angular_velocity_rad_s: [0., 0., 2.],
        ..WALL
    };
    let (force, _) = work
        .slot_shear(
            &state,
            cut,
            Mover::only(wall),
            patch,
            patch.area_vector_m2[0],
            MU,
        )
        .unwrap();
    assert!(force[1] < 0.);
    assert_eq!(work.ku[1][other], 0.);
    near(
        work.ku[1][grid.face_unchecked(Axis::Y, [3, 2, 6])],
        force[1],
    );
    // The -Z aperture is only the channel. The +Z aperture is clear.
    let width = 0.25 * 0.875;
    let high = force[2] / (1. + width);
    near(
        work.ku[2][grid.face_unchecked(Axis::Z, [3, 2, 6])],
        width * high,
    );
    near(work.ku[2][grid.face_unchecked(Axis::Z, [3, 2, 7])], high);
    // Verify power with the lever arm of the MAC at x = 3.5 h.
    let dx = 3.5 * H - cut.solid_centroid_m()[0];
    let torque = work.wall_reaction.torque_n_m[2];
    near(torque, dx * force[1]);
    let speed = 0.25 + 2. * (cut.solid_centroid_m()[0] - 0.5);
    near(
        work.prescribed_power,
        -speed * force[1] + 0.5 * force[2] - 2. * torque,
    );
    near(work.dissipation, work.prescribed_power);
}

#[test]
fn a_vanishing_end_layer_uses_the_continuing_wet_channel() {
    let delta = 2_f64.powi(-20);
    let state = slot(3. + delta);
    let cut = state.cut_cell_geometry().unwrap();
    let patch = panel(cut, [3, 3, 3], 1, false);
    let mut work = Workspace::new(state.geometry(), LIMIT).unwrap();
    let area = -patch.area_vector_m2[1];
    let (force, distance) = work
        .slot_shear(&state, cut, Mover::only(WALL), patch, area, MU)
        .unwrap();
    near(distance, 0.5 * (1. + delta) * H);
    near(force[2], 0.5 * MU * area / distance);
    for k in [3, 4] {
        near(
            work.ku[2][state.grid.face_unchecked(Axis::Z, [3, 2, k])],
            0.5 * force[2],
        );
        assert_eq!(
            work.ku[2][state.grid.face_unchecked(Axis::Z, [3, 3, k])],
            0.
        );
    }
}

#[test]
fn the_whole_slot_in_rigid_rotation_and_translation_has_zero_drag() {
    let mut state = slot(3.);
    let wall = RigidWallVelocity {
        angular_velocity_rad_s: [0., 0., 2.],
        ..WALL
    };
    let pressure = OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 293.15,
        },
    };
    state.open.0 = [[Some(pressure); 2]; 3];
    let grid = state.geometry().clone();
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, _] = grid.face_counts(axis);
        for i in 0..grid.face_len(axis) {
            let p = [i % nx, i / nx % ny, i / (nx * ny)];
            if state.face_active(axis, p) {
                let [x, y, _] = grid.face_position(axis, p).unwrap();
                state.velocity[d][i] = [1. - 2. * y, 2. * x - 0.75, -0.5][d];
            }
        }
    }
    let before = state.velocity.clone();
    let mut work = Workspace::new(&grid, LIMIT).unwrap();
    let bytes = work.allocated_bytes();
    let report = work
        .apply_rigid_wall(&mut state, Walls(&[wall]), None, 1e-5, || false)
        .unwrap();
    assert_eq!(work.allocated_bytes(), bytes);
    assert_eq!(state.velocity, before);
    assert_eq!(report.dissipation, 0.);
    assert_eq!(report.wall_reaction, ForceTorque::default());
    assert_eq!(report.prescribed_work_j, 0.);
}

#[test]
fn a_thin_plate_cannot_use_a_face_shared_by_disconnected_regions() {
    let state = extruded(
        [[3.375, 1.5], [3.625, 1.5], [3.625, 6.5], [3.375, 6.5]],
        &[[0, 1, 2], [0, 2, 3]],
    );
    let cut = state.cut_cell_geometry().unwrap();
    let mut work = Workspace::new(state.geometry(), LIMIT).unwrap();
    for positive in [false, true] {
        let patch = panel(cut, [3, 2, 3], 0, positive);
        assert!(cut.has_split_cell(patch.cell));
        let result = work.slot_shear(
            &state,
            cut,
            Mover::only(WALL),
            patch,
            patch.area_vector_m2[0].abs(),
            MU,
        );
        assert_eq!(
            result,
            Err(Error::UnresolvedWallSample { cell: patch.cell })
        );
    }
    assert_eq!(work.wall_reaction, ForceTorque::default());
    assert_eq!(work.dissipation, 0.);
}
