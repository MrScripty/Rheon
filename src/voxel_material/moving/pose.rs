//! Rebuild a cut shell at the end of a constant rigid motion interval.
use crate::voxel_material::{
    RigidWallVelocity, VoxelMaterialError as Error, check_limit, checked, multiply,
};
use crate::{CutCellError, CutCellGeometry, MeshCollisionError};
use std::array;

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

// One checked map per body, shared by all its vertices.
fn rigid_map(
    motion: RigidWallVelocity,
    dt: f64,
) -> Result<impl Fn([f64; 3]) -> [f64; 3] + Copy, Error> {
    let RigidWallVelocity {
        pivot_m: pivot,
        translation_m_s: translation,
        angular_velocity_rad_s: omega,
    } = motion;
    let displacement = |v: [f64; 3]| {
        let [x, y, z] = v.map(|x| multiply(x, dt));
        Ok::<_, Error>([x?, y?, z?])
    };
    let shift = displacement(translation)?;
    let rotation = displacement(omega)?;
    let angle = checked(rotation[0].hypot(rotation[1]).hypot(rotation[2]))?;
    let axis = if angle == 0. {
        [0.; 3]
    } else {
        rotation.map(|v| v / angle)
    };
    let (s, c) = (0.5 * angle).sin_cos();
    Ok(move |x: [f64; 3]| {
        // Rodrigues' formula in half angles avoids subtracting cos(theta)
        // from one. Adding only the rotational displacement avoids loss of
        // the original coordinate for a distant pivot and a small angle.
        let first = cross(axis, array::from_fn(|d| x[d] - pivot[d]));
        let second = cross(axis, first);
        array::from_fn(|d| {
            let delta = (2. * s).mul_add(c.mul_add(first[d], s * second[d]), shift[d]);
            x[d] + delta
        })
    })
}

pub(super) fn advance_bodies(
    cut: &CutCellGeometry,
    walls: super::Walls<'_>,
    dt: f64,
    limit: usize,
) -> Result<CutCellGeometry, Error> {
    let mut poses = [None; crate::cut_cell::MAX_CUT_BODIES];
    for (pose, &motion) in poses.iter_mut().zip(walls.0) {
        if motion.translation_m_s != [0.; 3] || motion.angular_velocity_rad_s != [0.; 3] {
            *pose = Some(rigid_map(motion, dt)?);
        }
    }
    cut.moved_bodies(limit, |i| poses[i]).map_err(|e| match e {
        CutCellError::BufferLimit { required, limit } => Error::BufferLimit { required, limit },
        CutCellError::CapacityOverflow => Error::CapacityOverflow,
        CutCellError::AllocationFailed => Error::AllocationFailed,
        other => Error::MovingGeometry(other),
    })
}

/// The input remains borrowed. The peak above it includes a temporary
/// transformed mesh for the entire duration of cut-cell construction.
pub(super) fn advance(
    cut: &CutCellGeometry,
    motion: RigidWallVelocity,
    dt: f64,
    limit: usize,
) -> Result<CutCellGeometry, Error> {
    if !dt.is_normal() || dt <= 0. {
        return Err(Error::InvalidTimeStep);
    }
    let RigidWallVelocity {
        pivot_m: _,
        translation_m_s: translation,
        angular_velocity_rad_s: omega,
    } = motion;
    let span = cut.spanning_axis();
    if translation
        .iter()
        .chain(&omega)
        .chain(&motion.pivot_m)
        .any(|&x| x != 0. && !x.is_normal())
        || span.is_some_and(|axis| {
            let d = axis.index();
            translation[d] != 0. || (0..3).any(|j| j != d && omega[j] != 0.)
        })
        || (cut.is_fragmented() && !cut.is_fragmented_shell() && (omega[0] != 0. || omega[2] != 0.))
    {
        return Err(Error::InvalidSolidMotion);
    }
    if translation == [0.; 3] && omega == [0.; 3] {
        return Ok(cut.clone());
    }

    let transform = rigid_map(motion, dt)?;
    let source = cut.source_mesh();
    check_limit(source.compact_bytes(), limit)?;
    let mesh = source.rigid_copy(transform).map_err(|e| match e {
        MeshCollisionError::AllocationFailed => Error::AllocationFailed,
        _ => Error::MovingGeometry(CutCellError::InsufficientPrecision),
    })?;
    let temporary = mesh.allocated_bytes();
    check_limit(temporary, limit)?;
    let remaining = limit - temporary;
    let grid = cut.geometry();
    match span {
        Some(axis) => CutCellGeometry::from_periodic_prism(grid, &mesh, axis, remaining),
        None if cut.is_fragmented_shell() => {
            CutCellGeometry::from_fragmented_shell(grid, &mesh, cut.exterior(), remaining)
        }
        None if cut.is_fragmented() => {
            CutCellGeometry::from_fragmented_prism(grid, &mesh, remaining)
        }
        None => CutCellGeometry::from_closed_mesh(grid, &mesh, remaining),
    }
    .map_err(|e| match e {
        CutCellError::BufferLimit { required, .. } => match temporary.checked_add(required) {
            Some(required) => Error::BufferLimit { required, limit },
            None => Error::CapacityOverflow,
        },
        CutCellError::CapacityOverflow => Error::CapacityOverflow,
        CutCellError::AllocationFailed => Error::AllocationFailed,
        other => Error::MovingGeometry(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy};
    use std::f64::consts::{PI, TAU};

    const H: f64 = 1. / 16.;
    const LIMIT: usize = 16 << 20;
    const LOW: [f64; 3] = [0.25, 0.375, 0.25];
    const HIGH: [f64; 3] = [0.4375, 0.625, 0.5];
    const REST: RigidWallVelocity = RigidWallVelocity {
        pivot_m: [0.5; 3],
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
    };

    fn block(policy: MeshPolicy, span: Option<Axis>) -> CutCellGeometry {
        let grid = GridGeometry::new([16; 3], [H; 3], [0.; 3]).unwrap();
        let mut lo = LOW;
        let mut hi = HIGH;
        if let Some(a) = span {
            lo[a.index()] = 0.;
            hi[a.index()] = 1.;
        }
        let vertices = (0..8)
            .map(|i| array::from_fn(|d| if i & (1 << d) == 0 { lo[d] } else { hi[d] }))
            .collect();
        let triangles = vec![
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
        ];
        let mesh = CollisionMesh::new(vertices, triangles, policy).unwrap();
        match span {
            Some(a) => CutCellGeometry::from_periodic_prism(&grid, &mesh, a, LIMIT),
            None => CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT),
        }
        .unwrap()
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-13, "{a} vs {b}");
    }

    fn check_block(cut: &CutCellGeometry, lo: [f64; 3], hi: [f64; 3]) {
        near(
            cut.solid_volume_m3(),
            (0..3).map(|d| hi[d] - lo[d]).product(),
        );
        for (d, center) in cut.solid_centroid_m().into_iter().enumerate() {
            near(center, (lo[d] + hi[d]) * 0.5);
        }
        // Exact rectangle intersections exercise cells both covered and
        // released by a motion through the old grid planes.
        for (i, &wet) in cut.fluid_volumes().iter().enumerate() {
            let solid: f64 = (0..3)
                .map(|d| {
                    let x = (i / [1, 16, 256][d] % 16) as f64 * H;
                    (hi[d].min(x + H) - lo[d].max(x)).max(0.)
                })
                .product();
            near(wet / H.powi(3), 1. - solid / H.powi(3));
        }
        // A fresh constructor independently rebuilds all normals, tolerances
        // and tree bounds from the posed shell.
        let mesh = cut.source_mesh();
        let fresh = CollisionMesh::new(
            mesh.vertices().to_vec(),
            mesh.triangles().to_vec(),
            mesh.policy(),
        )
        .unwrap();
        assert_eq!(mesh, &fresh);
    }

    #[test]
    fn translation_rasterizes_the_shifted_shell_with_its_original_policy() {
        for policy in [MeshPolicy::ConvexSolid, MeshPolicy::TwoSidedSurface] {
            let cut = block(policy, None);
            let motion = RigidWallVelocity {
                translation_m_s: [5. * H, 0., 0.],
                pivot_m: [1e20; 3],
                ..REST
            };
            let next = advance(&cut, motion, 0.5, LIMIT).unwrap();
            assert_eq!(next.source_mesh().policy(), policy);
            assert_eq!(
                next.source_mesh().triangles(),
                cut.source_mesh().triangles()
            );
            check_block(&next, [0.40625, 0.375, 0.25], [0.59375, 0.625, 0.5]);
            check_block(&cut, LOW, HIGH);
        }
    }

    #[test]
    fn quarter_turn_about_a_translating_off_center_pivot() {
        let cut = block(MeshPolicy::ConvexSolid, None);
        let motion = RigidWallVelocity {
            angular_velocity_rad_s: [0., 0., PI],
            translation_m_s: [2. * H; 3],
            ..REST
        };
        let next = advance(&cut, motion, 0.5, LIMIT).unwrap();
        check_block(&next, [0.4375, 0.3125, 0.3125], [0.6875, 0.5, 0.5625]);
    }

    #[test]
    fn a_third_turn_about_the_diagonal_permutes_coordinates() {
        let cut = block(MeshPolicy::ConvexSolid, None);
        let motion = RigidWallVelocity {
            angular_velocity_rad_s: [TAU / (3. * 3_f64.sqrt()); 3],
            ..REST
        };
        let next = advance(&cut, motion, 1., LIMIT).unwrap();
        check_block(&next, [LOW[2], LOW[0], LOW[1]], [HIGH[2], HIGH[0], HIGH[1]]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn bracket() -> CutCellGeometry {
        use crate::mesh_import::{MeshPlacement, import_mesh};
        let input = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/scenes/cut-bracket.obj");
        let data = import_mesh(&input, MeshPlacement::default()).unwrap();
        let shell =
            CollisionMesh::new(data.vertices, data.triangles, MeshPolicy::TwoSidedSurface).unwrap();
        let grid = GridGeometry::new([16; 3], [H; 3], [0.; 3]).unwrap();
        CutCellGeometry::from_closed_mesh(&grid, &shell, LIMIT).unwrap()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn oblique_rotation_of_the_reentrant_cad_bracket_preserves_its_notch() {
        let cut = bracket();
        let grid = cut.geometry();
        let motion = RigidWallVelocity {
            angular_velocity_rad_s: [0., 0., 3_f64.atan2(4.)],
            ..REST
        };
        let next = advance(&cut, motion, 1., LIMIT).unwrap();
        // 0.58 m square minus a 0.37 m square notch, extruded 0.44 m.
        // A 3-4-5 rotation gives exact centroid offsets in the xy plane.
        let area = 0.58_f64.powi(2) - 0.37_f64.powi(2);
        let offset = -0.105 * 0.37_f64.powi(2) / area;
        let [x, y, z] = next.solid_centroid_m();
        near(next.solid_volume_m3(), area * 0.44);
        near(x, 0.5 + 0.2 * offset);
        near(y, 0.5 + 1.4 * offset);
        near(z, 0.5);
        assert_eq!(
            next.fluid_volumes()[grid.cell_index([8, 10, 8]).unwrap()],
            H.powi(3)
        );
        // At the rotated tip (0.78, 0.61, 0.28), no corner of this cell
        // sees all three adjacent surfaces. The middle of its upper y
        // edge, however, lies on the wet side of all three.
        let tip = grid.cell_index([12, 9, 4]).unwrap();
        let visible = |p: [f64; 3]| {
            next.walls().iter().filter(|w| w.cell == tip).all(|w| {
                (0..3)
                    .map(|d| w.area_vector_m2[d] * (p[d] - w.centroid_m[d]))
                    .sum::<f64>()
                    > 0.
            })
        };
        assert!((0..8).all(|bits| !visible(array::from_fn(|d| {
            H * ([12., 9., 4.][d] + f64::from((bits >> d) & 1))
        }))));
        assert!(visible([12.5 * H, 10. * H, 4. * H]));
        let peak = cut.source_mesh().compact_bytes() + next.construction_bytes();
        let limit = peak - 1;
        assert_eq!(
            advance(&cut, motion, 1., limit),
            Err(Error::BufferLimit {
                required: peak,
                limit
            })
        );
        assert_eq!(advance(&cut, motion, 1., peak).unwrap(), next);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn eight_successive_turns_of_the_cad_bracket_recover_the_starting_pose() {
        let mut cut = bracket();
        let original = cut.clone();
        let angle = TAU / 8.;
        let motion = RigidWallVelocity {
            angular_velocity_rad_s: [0., 0., angle],
            ..REST
        };
        let offset = original.solid_centroid_m()[0] - 0.5;
        for turn in 1..=8 {
            cut = advance(&cut, motion, 1., LIMIT).unwrap();
            let (s, c) = (turn as f64 * angle).sin_cos();
            let [x, y, z] = cut.solid_centroid_m();
            near(x, 0.5 + (c - s) * offset);
            near(y, 0.5 + (c + s) * offset);
            near(z, 0.5);
            near(cut.solid_volume_m3(), original.solid_volume_m3());
        }
        for (&a, &b) in cut.fluid_volumes().iter().zip(original.fluid_volumes()) {
            near(a / H.powi(3), b / H.powi(3));
        }
    }

    #[test]
    fn small_arc_keeps_the_second_order_shift_from_a_distant_pivot() {
        let cut = block(MeshPolicy::ConvexSolid, None);
        let motion = RigidWallVelocity {
            pivot_m: [0.5, 1e8, 0.],
            angular_velocity_rad_s: [0., 0., 1e-9],
            translation_m_s: [0., H * 0.5, 0.],
        };
        let next = advance(&cut, motion, 1., LIMIT).unwrap();
        // At this radius the second order term is 5e-11 metres and the
        // cubic remainder is below 2e-20 metres.
        let [x, y, z] = cut.solid_centroid_m();
        let [a, b, c] = next.solid_centroid_m();
        near(a, x + (1e8 - y) * 1e-9);
        near(b, y + H * 0.5 + (x - 0.5) * 1e-9 + (1e8 - y) * 0.5e-18);
        near(c, z);
        near(next.solid_volume_m3(), cut.solid_volume_m3());
    }

    #[test]
    fn spanning_caps_remain_fixed_and_only_transverse_motion_is_admitted() {
        for axis in Axis::ALL {
            let d = axis.index();
            let a = (d + 1) % 3;
            let b = (d + 2) % 3;
            let cut = block(MeshPolicy::ConvexSolid, Some(axis));
            let mut motion = REST;
            motion.angular_velocity_rad_s[d] = PI;
            motion.translation_m_s[a] = 2. * H;
            let next = advance(&cut, motion, 0.5, LIMIT).unwrap();
            assert_eq!(next.spanning_axis(), Some(axis));
            assert!(next.walls().iter().all(|w| w.area_vector_m2[d] == 0.));
            let mut lo = [0.; 3];
            let mut hi = [1.; 3];
            lo[a] = 1. - HIGH[b] + H;
            hi[a] = 1. - LOW[b] + H;
            lo[b] = LOW[a];
            hi[b] = HIGH[a];
            check_block(&next, lo, hi);
            let mut tilted = motion;
            tilted.angular_velocity_rad_s[a] = 1.;
            motion.translation_m_s[d] = 1.;
            for bad in [tilted, motion] {
                assert_eq!(advance(&cut, bad, 0.5, 0), Err(Error::InvalidSolidMotion));
            }
        }
    }

    #[test]
    fn moving_rectangular_caps_allow_a_positive_gap_but_no_tilt_or_contact() {
        let base = block(MeshPolicy::ConvexSolid, None);
        let upright =
            CutCellGeometry::from_fragmented_prism(base.geometry(), base.source_mesh(), LIMIT)
                .unwrap();
        let mut wall = RigidWallVelocity {
            translation_m_s: [0., H * 0.5 - LOW[1], 0.],
            angular_velocity_rad_s: [0., PI / 2., 0.],
            ..REST
        };
        let cut = advance(&upright, wall, 1., LIMIT).unwrap();
        assert!(cut.is_fragmented());
        near(cut.source_mesh().bounds().0[1], H * 0.5);
        wall.translation_m_s[1] = -LOW[1];
        assert_eq!(
            advance(&upright, wall, 1., LIMIT),
            Err(Error::MovingGeometry(CutCellError::ExteriorClearance))
        );
        wall.angular_velocity_rad_s = [PI, 0., 0.];
        assert_eq!(
            advance(&upright, wall, 1., 0),
            Err(Error::InvalidSolidMotion)
        );
    }

    #[test]
    fn stationary_clone_is_free_and_the_rebuild_limit_includes_temporary_mesh() {
        let cut = block(MeshPolicy::ConvexSolid, None);
        let still = advance(&cut, REST, 1., 0).unwrap();
        assert!(std::ptr::eq(cut.source_mesh(), still.source_mesh()));
        let mut motion = REST;
        motion.translation_m_s[1] = 1.5 * H;
        let next = advance(&cut, motion, 1., LIMIT).unwrap();
        let copy = cut.source_mesh().compact_bytes();
        let peak = copy + next.construction_bytes();
        for required in [copy, peak] {
            let limit = required - 1;
            assert_eq!(
                advance(&cut, motion, 1., limit),
                Err(Error::BufferLimit { required, limit })
            );
        }
        assert_eq!(advance(&cut, motion, 1., peak).unwrap(), next);
    }

    #[test]
    fn invalid_motion_fails_before_allocation_and_clearance_remains_enforced() {
        let cut = block(MeshPolicy::ConvexSolid, None);
        for dt in [0., -1., f64::NAN, f64::INFINITY, f64::from_bits(1)] {
            assert_eq!(advance(&cut, REST, dt, 0), Err(Error::InvalidTimeStep));
        }
        for motion in [
            RigidWallVelocity {
                pivot_m: [f64::NAN; 3],
                ..REST
            },
            RigidWallVelocity {
                angular_velocity_rad_s: [f64::INFINITY; 3],
                ..REST
            },
            RigidWallVelocity {
                translation_m_s: [f64::NEG_INFINITY; 3],
                ..REST
            },
        ] {
            assert_eq!(advance(&cut, motion, 1., 0), Err(Error::InvalidSolidMotion));
        }
        let mut motion = REST;
        motion.translation_m_s[0] = f64::MAX;
        assert_eq!(advance(&cut, motion, 2., 0), Err(Error::ArithmeticFailure));
        motion.translation_m_s[0] = -0.25;
        assert_eq!(
            advance(&cut, motion, 1., LIMIT),
            Err(Error::MovingGeometry(CutCellError::ExteriorClearance))
        );
    }
}
