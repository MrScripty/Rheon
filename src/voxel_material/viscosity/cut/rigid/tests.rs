use super::*;
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{ForceTorque, Inflow, MaterialPair, MaterialProperties, OpenFace};
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

mod bore;
mod divided;
mod regular;

const H: f64 = 0.125;
const RHO: f64 = 2.;
const MU: f64 = 0.25;
const DT: f64 = 0.0001;
const LIMIT: usize = 8 << 20;
const REST: RigidWallVelocity = RigidWallVelocity {
    pivot_m: [0.5; 3],
    angular_velocity_rad_s: [0.; 3],
    translation_m_s: [0.; 3],
};

fn cuboid(low: [f64; 3], high: [f64; 3]) -> CollisionMesh {
    CollisionMesh::new(
        (0..8)
            .map(|i| std::array::from_fn(|d| if i & (1 << d) == 0 { low[d] } else { high[d] }))
            .collect(),
        vec![
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
            [0, 1, 5],
            [0, 5, 4],
            [1, 3, 7],
            [1, 7, 5],
            [3, 2, 6],
            [3, 6, 7],
            [2, 0, 4],
            [2, 4, 6],
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap()
}

fn block(high_x: f64, periodic_x: bool) -> State {
    let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
    let mesh = cuboid([0.25; 3], [high_x, 0.75, 0.75]);
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let material = MaterialProperties::new(RHO, MU).unwrap();
    State::new_with_solid(
        grid,
        MaterialPair::new(material, material),
        &[1.; 512],
        [periodic_x, false, false],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap()
}

fn advance(state: &mut State, wall: RigidWallVelocity) -> ViscosityReport {
    let mut workspace = Workspace::new(state.geometry(), LIMIT).unwrap();
    let report = workspace
        .apply_rigid_wall(
            state,
            crate::voxel_material::moving::Walls(&[wall]),
            None,
            DT,
            || false,
        )
        .unwrap();
    assert!(report.identity_error <= report.arithmetic_budget);
    assert!(report.work_error <= report.work_budget);
    for axis in Axis::ALL {
        for (&u, &a) in state
            .velocity(axis)
            .iter()
            .zip(state.cut_cell_geometry().unwrap().open_areas(axis))
        {
            if a == 0. {
                assert_eq!(u, 0.);
            }
        }
    }
    report
}

fn set_field(state: &mut State, field: impl Fn([f64; 3]) -> [f64; 3]) {
    let grid = state.geometry().clone();
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, nz] = grid.face_counts(axis);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    if state.face_active(axis, p) {
                        let x = grid.face_position(axis, p).unwrap();
                        state.velocity[d][grid.face_unchecked(axis, p)] = field(x)[d];
                    }
                }
            }
        }
        state
            .periodic
            .copy_seam(&grid, axis, &mut state.velocity[d]);
    }
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-12, "{actual} vs {expected}");
}

#[test]
fn matching_translation_and_rigid_spin_produce_no_strain() {
    for spin in [false, true] {
        let mut state = block(0.71875, !spin);
        let mut wall = REST;
        if spin {
            // Rotational flow enters and leaves the four lateral pressure
            // planes. The two remaining walls admit tangential slip.
            let pressure = OpenFace::Pressure {
                pressure_pa: 0.,
                inflow: Inflow {
                    liquid_fraction: 1.,
                    temperature_kelvin: 293.15,
                },
            };
            state.open.0[..2].fill([Some(pressure); 2]);
            wall.angular_velocity_rad_s[2] = 2.;
            set_field(&mut state, |[x, y, _]| [1. - 2. * y, 2. * x - 1., 0.]);
        } else {
            wall.translation_m_s[0] = 0.5;
            set_field(&mut state, |_| [0.5, 0., 0.]);
        }
        let initial = state.velocity.clone();
        let report = advance(&mut state, wall);
        assert_eq!(state.velocity, initial);
        assert_eq!(report.wall_reaction, ForceTorque::default());
        assert_eq!(report.cut_wall_shear.unwrap().peak_magnitude_pa, 0.);
        assert_eq!(report.dissipation, 0.);
        assert_eq!(report.prescribed_work_j, 0.);
    }
}

#[test]
fn translating_cube_in_still_fluid_has_opposing_normal_and_tangential_reactions() {
    for speed in [-0.5, 0.5] {
        let mut state = block(0.75, false);
        let wall = RigidWallVelocity {
            translation_m_s: [speed, 0., 0.],
            ..REST
        };
        let report = advance(&mut state, wall);
        // Four tangential faces of area 1/4 sampled at h/2. Two normal
        // faces each support 16 bulk rows with stiffness 2 mu h.
        let shear = MU * speed / (0.5 * H);
        let normal = 2. * 16. * (2. * MU * H) * speed;
        let force = -(shear + normal);
        let stress = report.cut_wall_shear.unwrap();
        near(stress.peak_magnitude_pa, shear.abs());
        near(stress.mean_magnitude_pa, shear.abs() * 4. / 6.);
        near(report.wall_reaction.force_n[0], force);
        near(report.dissipation, -speed * force);
        near(report.prescribed_work_j, -DT * speed * force);
        assert!(report.kinetic_after > 0.);
        let impulse = RHO * H.powi(3) * state.velocity(Axis::X).iter().sum::<f64>();
        near(impulse / DT, -force);
    }
}

#[test]
fn rotating_body_power_and_torque_match_the_staggered_impulse() {
    let mut state = block(0.75, false);
    let wall = RigidWallVelocity {
        pivot_m: [0.375, 0.5, 0.5],
        angular_velocity_rad_s: [0., 0., 2.],
        translation_m_s: [0.25, 0., 0.],
    };
    let report = advance(&mut state, wall);
    let [fx, fy, _] = report.wall_reaction.force_n;
    let torque = report.wall_reaction.torque_n_m[2];
    assert!(fx < 0. && fy < 0. && torque < 0.);
    // U at the cube centroid is (1/4,1/4,0). Axial samples at their
    // own MAC arms supply an independent angular momentum balance.
    near(
        report.prescribed_work_j / DT,
        -0.25 * (fx + fy) - 2. * torque,
    );
    let mut angular_impulse = 0.;
    for axis in [Axis::X, Axis::Y] {
        let [nx, ny, _] = state.geometry().face_counts(axis);
        for (i, &u) in state.velocity(axis).iter().enumerate() {
            let arm = if axis == Axis::X {
                0.5 - ((i / nx % ny) as f64 + 0.5) * H
            } else {
                ((i % nx) as f64 + 0.5) * H - 0.5
            };
            angular_impulse += arm * RHO * H.powi(3) * u;
        }
    }
    near(angular_impulse / DT, -torque);
}

#[test]
fn stationary_pose_preserves_the_existing_velocity_update_and_stability_bound() {
    let mut moving = block(0.6875, true);
    let mut fixed = block(0.6875, true);
    for state in [&mut moving, &mut fixed] {
        set_field(state, |[_, y, z]| [y * z, 0., 0.]);
    }
    let mut workspace = Workspace::new(fixed.geometry(), LIMIT).unwrap();
    let ordinary = workspace.apply(&mut fixed, DT, || false).unwrap();
    let motion = advance(&mut moving, REST);
    assert_eq!(ordinary.dissipation, motion.dissipation);
    assert_eq!(ordinary.spectral_bound, motion.spectral_bound);
    assert_eq!(moving.velocity, fixed.velocity);
    assert_eq!(motion.prescribed_work_j, 0.);
}

#[test]
fn a_thin_fluid_sliver_does_not_control_the_explicit_time_step() {
    let wall = RigidWallVelocity {
        translation_m_s: [0.125, 0.25, 0.],
        ..REST
    };
    let reference = advance(&mut block(0.75, false), wall);
    let mut state = block(0.75 - H * 2_f64.powi(-20), false);
    assert!(
        state
            .cut_cell_geometry()
            .unwrap()
            .fluid_volumes()
            .iter()
            .any(|&v| v > 0. && v < H.powi(3) * 1e-6)
    );
    let report = advance(&mut state, wall);
    assert!(report.spectral_bound < 2. * reference.spectral_bound);
}

fn plate(side: usize, gap: f64) -> State {
    let source = block(0.75, true);
    let mesh = source.cut_cell_geometry().unwrap().source_mesh();
    let vertices = mesh
        .vertices()
        .iter()
        .map(|&[x, y, z]| {
            let moved = if side == 0 && y == 0.25 {
                gap
            } else if side == 1 && y == 0.75 {
                1. - gap
            } else {
                y
            };
            [x, moved, z]
        })
        .collect();
    let mesh =
        CollisionMesh::new(vertices, mesh.triangles().to_vec(), MeshPolicy::ConvexSolid).unwrap();
    let cut = CutCellGeometry::from_fragmented_prism(source.geometry(), &mesh, LIMIT).unwrap();
    State::new_with_solid(
        source.geometry().clone(),
        source.materials(),
        &[1.; 512],
        [true, false, false],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap()
}

#[test]
fn an_unresolved_mac_height_uses_the_physical_gap_for_couette_shear_and_work() {
    for side in [0, 1] {
        for g in [0.25 * H, 0.6 * H] {
            let mut state = plate(side, g);
            state.no_slip_walls.0[1][side] = true;
            let speed = 0.25;
            let wall = RigidWallVelocity {
                translation_m_s: [speed, 0., 0.],
                ..REST
            };
            set_field(&mut state, |_| [0.5 * speed, 0., 0.]);
            let mut workspace = Workspace::new(state.geometry(), LIMIT).unwrap();
            let cut = state.cut_cell_geometry().unwrap();
            let mut area = 0.;
            for patch in cut.walls() {
                let a = patch_area(patch).unwrap();
                if let Some((force, distance)) = workspace
                    .cap_gap(&state, cut, Mover::only(wall), patch, a, MU)
                    .unwrap()
                {
                    near(distance, g / 2.);
                    near(force[0], -MU * speed * a / g);
                    area += a;
                }
            }
            near(area, 0.25);
            near(workspace.wall_reaction.force_n[0], -MU * speed * area / g);
            near(workspace.prescribed_power, MU * speed * speed * area / g);
            let report = advance(&mut state, wall);
            // The rigid plate covers 1/4 m². The remainder of the stationary
            // domain wall still samples a full-height boundary cell.
            near(
                report.domain_wall_force_n[1][side][0],
                MU * speed * (area / g + (1. - area) / H),
            );
        }
    }
}

#[test]
fn a_plate_and_fluid_in_common_translation_produce_no_subcell_gap_drag() {
    let mut state = plate(0, 0.6 * H);
    set_field(&mut state, |_| [0.25, 0., 0.]);
    let wall = RigidWallVelocity {
        translation_m_s: [0.25, 0., 0.],
        ..REST
    };
    let before = state.velocity.clone();
    let report = advance(&mut state, wall);
    assert_eq!(state.velocity, before);
    assert_eq!(report.dissipation, 0.);
    assert_eq!(report.wall_reaction, ForceTorque::default());
}

#[test]
fn rigid_torque_retains_subnormal_moments_of_a_normal_force() {
    let mut state = block(0.75, false);
    let mut workspace = Workspace::new(state.geometry(), LIMIT).unwrap();
    let dof = Dof::sample(&state, 0, [2, 1, 3], 1.).unwrap();
    let force = f64::MIN_POSITIVE;
    state.velocity[0][dof.index] = force;
    let cut = state.cut_cell_geometry().unwrap();
    workspace
        .rigid_row(&state, cut, Mover::only(REST), &[dof], 1., Row::Tangential)
        .unwrap();
    // x face at (4,3,7)/16, centroid at (8,8,8)/16.
    let reaction = workspace.wall_reaction;
    assert_eq!(reaction.force_n, [force, 0., 0.]);
    assert_eq!(reaction.torque_n_m, [0., -force / 16., 5. * force / 16.]);
}
