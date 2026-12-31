use super::*;
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{ForceTorque, Inflow, MaterialPair, MaterialProperties, OpenFace};
use crate::voxel_material::{RigidWallVelocity, stretch};
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

mod bore;
mod divided;
mod regular;

pub(super) const H: f64 = 0.125;
pub(super) const RHO: f64 = 2.;
pub(super) const MU: f64 = 0.25;
const DT: f64 = 0.0001;
const LIMIT: usize = 8 << 20;
pub(super) const REST: RigidWallVelocity = RigidWallVelocity {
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

/// A plate through a wide tank at an angle about Z, and the direction out of
/// its upper side.
pub(super) fn tilted(angle: f64) -> (State, [f64; 3]) {
    let grid = GridGeometry::new([24, 24, 8], [H; 3], [0.; 3]).unwrap();
    let (sin, cos) = angle.sin_cos();
    let straight = cuboid([-0.8, -0.13, 0.13], [0.8, 0.13, 0.87]);
    let vertices = straight
        .vertices()
        .iter()
        .map(|&[x, y, z]| [1.51 + cos * x - sin * y, 1.52 + sin * x + cos * y, z]);
    let mesh = CollisionMesh::new(
        vertices.collect(),
        straight.triangles().to_vec(),
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let cut =
        CutCellGeometry::from_fragmented_shell(&grid, &mesh, Default::default(), LIMIT).unwrap();
    let material = MaterialProperties::new(RHO, MU).unwrap();
    let count = grid.cell_len();
    let state = State::new_with_solid(
        grid,
        MaterialPair::new(material, material),
        &vec![1.; count],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap();
    (state, [-sin, cos, 0.])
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

/// Fluid parts at the current pose, if the body divides a voxel.
pub(super) fn parts(state: &State) -> Option<Fragments> {
    let split = state.cut_cell_geometry().unwrap().has_split_cells();
    let mut budget = crate::voxel_material::moving::fragments::Budget {
        used: 0,
        limit: LIMIT,
    };
    split.then(|| Fragments::initial(state, &mut budget).unwrap())
}

fn advance(state: &mut State, wall: RigidWallVelocity) -> ViscosityReport {
    let mut workspace = Workspace::new(state.geometry(), LIMIT).unwrap();
    let parts = parts(state);
    let report = workspace
        .apply_rigid_wall(
            state,
            crate::voxel_material::moving::Walls(&[wall]),
            parts.as_ref(),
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

/// Like [set_field], with the mean over each opening of a cut face.
fn set_openings(state: &mut State, field: impl Fn([f64; 3]) -> [f64; 3]) {
    set_field(state, &field);
    for (axis, index, position) in super::near::tests::openings(state) {
        state.velocity[axis][index] = field(position)[axis];
    }
}

fn unchanged(state: &State, before: &[Vec<f64>; 3]) {
    for (a, b) in state.velocity.iter().flatten().zip(before.iter().flatten()) {
        assert!((a - b).abs() < 1e-14, "{a} vs {b}");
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
            set_openings(&mut state, |[x, y, _]| [1. - 2. * y, 2. * x - 1., 0.]);
        } else {
            wall.translation_m_s[0] = 0.5;
            set_field(&mut state, |_| [0.5, 0., 0.]);
        }
        let initial = state.velocity.clone();
        let report = advance(&mut state, wall);
        unchanged(&state, &initial);
        for d in 0..3 {
            near(report.wall_reaction.force_n[d], 0.);
            near(report.wall_reaction.torque_n_m[d], 0.);
        }
        near(report.cut_wall_shear.unwrap().peak_magnitude_pa, 0.);
        near(report.dissipation, 0.);
        near(report.prescribed_work_j, 0.);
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
        // Four tangential faces of area 1/4 sampled at h/2. At each end
        // 16 voxels resist the approach with a stiffness of 3 mu h. The
        // fluid starts to follow within the step, so the load is lower.
        let shear = MU * speed / (0.5 * H);
        let normal = 2. * 16. * (3. * MU * H) * speed;
        let force = report.wall_reaction.force_n[0];
        let share = -force / (shear + normal);
        assert!((0.98..1.).contains(&share), "{share}");
        let stress = report.cut_wall_shear.unwrap();
        let share = stress.peak_magnitude_pa / shear.abs();
        assert!((0.98..1.).contains(&share), "{share}");
        let share = stress.mean_magnitude_pa / (shear.abs() * 4. / 6.);
        assert!((0.98..1.).contains(&share), "{share}");
        near(report.prescribed_work_j, -DT * speed * force);
        assert!(report.dissipation > 0. && report.implicit_damping_j > 0.);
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
fn a_thin_fluid_sliver_does_not_control_the_explicit_time_step() {
    let wall = RigidWallVelocity {
        translation_m_s: [0.125, 0.25, 0.],
        ..REST
    };
    let mut plain = block(0.75, false);
    let reference = advance(&mut plain, wall);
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
    // Faces beside the sliver have half the usual mass.
    assert!(report.spectral_bound <= 2. * reference.spectral_bound);
    // All faces in the sliver move with the wall that they touch.
    let cut = state.cut_cell_geometry().unwrap();
    let thin = cut.open_areas(Axis::Y).iter().zip(state.velocity(Axis::Y));
    let mut count = 0;
    for (_, &speed) in thin.filter(|(a, _)| **a > 0. && **a < H * H * 1e-5) {
        count += usize::from((speed / 0.25 - 1.).abs() < 1e-2);
    }
    assert_eq!(count, 4 * 5);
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
fn a_thin_gap_reaches_the_shear_of_couette_flow() {
    for side in [0, 1] {
        for g in [0.1 * H, 0.25 * H, 0.6 * H] {
            let mut state = plate(side, g);
            state.no_slip_walls.0[1][side] = true;
            let speed = 0.25;
            let wall = RigidWallVelocity {
                translation_m_s: [speed, 0., 0.],
                ..REST
            };
            set_field(&mut state, |_| [0.5 * speed, 0., 0.]);
            let report = advance(&mut state, wall);
            // The flow around the rim adds to the drag on the floor.
            let shear = report.cut_wall_shear.unwrap().peak_magnitude_pa;
            assert!((shear / (MU * speed / g) - 1.).abs() < 5e-2, "{g} {shear}");
            let low = report.domain_wall_force_n[1][side][0];
            let expected = MU * speed * (0.25 / g + 0.75 / H);
            assert!(
                (0.99..1.2).contains(&(low / expected)),
                "{g} {low} {expected}"
            );
        }
    }
}

const M: usize = 10;

/// Block turned about two axes.
fn slanted() -> State {
    slanted_in(false)
}

/// The same box, also in layers whose widths differ.
fn slanted_in(layers: bool) -> State {
    let grid = GridGeometry::new([M as u64; 3], [H, 0.75 * H, 1.25 * H], [0.; 3]).unwrap();
    let stretch = layers.then(|| stretch::sample(&grid, [[4, 3], [2, 5], [5, 4]]));
    let mesh = cuboid([-0.22, -0.2, -0.3], [0.23, 0.21, 0.3]);
    let turn = |[x, y, z]: [f64; 3]| {
        let (s, c) = 0.4_f64.sin_cos();
        let [x, y] = [c * x - s * y, s * x + c * y];
        [c * x - s * z + 0.6, y + 0.45, s * x + c * z + 0.8]
    };
    let mesh = CollisionMesh::new(
        mesh.vertices().iter().map(|&p| turn(p)).collect(),
        mesh.triangles().to_vec(),
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let image = stretch
        .as_ref()
        .and_then(|s| s.image(&grid, &mesh).unwrap());
    let mesh = image.as_ref().unwrap_or(&mesh);
    let cut =
        CutCellGeometry::from_fragmented_shell(&grid, mesh, Default::default(), LIMIT).unwrap();
    assert!(layers || cut.has_split_cells());
    let material = MaterialProperties::new(RHO, MU).unwrap();
    let mut state = State::new_with_solid(
        grid,
        MaterialPair::new(material, material),
        &[1.; M * M * M],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap();
    state.stretch = stretch;
    state
}

#[test]
fn a_slanted_body_and_its_fluid_exchange_momentum_and_power_exactly() {
    let mut state = slanted();
    let speeds = |[x, y, z]: [f64; 3]| [y * z - 0.2, x - z, 0.3 - x * y];
    set_field(&mut state, speeds);
    let wall = RigidWallVelocity {
        pivot_m: [0.4, 0.5, 0.6],
        angular_velocity_rad_s: [0.5, -1., 2.],
        translation_m_s: [0.25, 0.1, -0.3],
    };
    let volumes = state.cut_cell_geometry().unwrap().fluid_volumes();
    assert!(
        volumes
            .iter()
            .filter(|&&v| v > 0.)
            .any(|&v| v < 1e-2 * H.powi(3))
    );
    let momentum = |state: &State| {
        Axis::ALL.map(|axis| {
            let [nx, ny, _] = state.geometry().face_counts(axis);
            let speeds = state.velocity(axis).iter().enumerate();
            speeds
                .map(|(i, u)| {
                    let p = [i % nx, i / nx % ny, i / (nx * ny)];
                    u * crate::voxel_material::carried_mass(state, axis, p).unwrap()
                })
                .sum::<f64>()
        })
    };
    // Without friction on the tank only the body takes momentum. The fixed
    // speeds across the ends of the tank take the rest.
    let before = momentum(&state);
    let mut work = Workspace::new(state.geometry(), LIMIT).unwrap();
    let parts = parts(&state);
    let report = work
        .apply_rigid_wall(&mut state, Walls(&[wall]), parts.as_ref(), DT, || false)
        .unwrap();
    assert!(report.identity_error <= report.arithmetic_budget);
    assert!(report.work_error <= report.work_budget);
    let load = report.wall_reaction;
    assert_eq!(work.body_reactions()[0], load);
    let center = state.cut_cell_geometry().unwrap().solid_centroid_m();
    let power = (0..3)
        .map(|d| {
            load.force_n[d] * wall.speed(d, center).unwrap()
                + load.torque_n_m[d] * wall.angular_velocity_rad_s[d]
        })
        .sum::<f64>();
    near(report.prescribed_work_j, -DT * power);
    // Forces on the ends come from normal strains of the outermost voxels.
    let after = momentum(&state);
    let grid = state.geometry().clone();
    for (d, axis) in Axis::ALL.into_iter().enumerate() {
        let h = grid.spacing()[d];
        let mut ends = 0.;
        for i in 0..grid.cell_len() {
            let p = coordinate(&grid, i);
            let mut q = p;
            q[d] += 1;
            let sign = match p[d] {
                0 => 1.,
                n if n == M - 1 => -1.,
                _ => continue,
            };
            let inner = if p[d] == 0 { q } else { p };
            let speed = speeds(grid.face_position(axis, inner).unwrap())[d];
            ends += sign * sign * 2. * MU * grid.cell_volume() * speed / (h * h);
        }
        let lost = (before[d] - after[d]) / DT;
        assert!((lost - load.force_n[d] - ends).abs() < 1e-10 * lost.abs().max(1.));
    }
}

#[test]
fn a_linear_profile_gives_the_exact_shear_on_a_slanted_wall() {
    for layers in [false, true] {
        let state = slanted_in(layers);
        let marks = Marks::new(state.cut_cell_geometry().unwrap()).unwrap();
        let wall = RigidWallVelocity {
            translation_m_s: [0.25, 0.1, -0.3],
            ..REST
        };
        let mut moved = slanted_in(layers);
        let count = super::near::tests::check_linear_profile(&state, &mut moved, &marks, wall);
        // Wider layers have fewer voxels with one plane only.
        let expected = if layers { 3 } else { 5 };
        assert!(count >= expected, "{layers} {count}");
    }
}

#[cfg(feature = "parallel")]
#[test]
fn wall_friction_has_the_same_bits_on_any_number_of_threads() {
    let run = |threads: usize| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let mut state = slanted();
                set_field(&mut state, |[x, y, z]| [y * z - 0.2, x - z, 0.3 - x * y]);
                let wall = RigidWallVelocity {
                    angular_velocity_rad_s: [0.5, -1., 2.],
                    ..REST
                };
                let report = advance(&mut state, wall);
                format!("{report:?} {:?}", state.velocity)
            })
    };
    assert_eq!(run(1), run(4));
}
