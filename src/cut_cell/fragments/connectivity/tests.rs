use super::*;
use crate::{
    CollisionMesh, GridGeometry, MeshPolicy,
    cut_cell::{MAX_PARTS, Scale, fragments::shell::Shell},
};

fn scale() -> Scale {
    Scale::new(&GridGeometry::new([10; 3], [1.; 3], [0.; 3]).unwrap()).unwrap()
}

#[test]
fn trimming_a_nearly_aligned_wall_cannot_open_a_solid_cross_section() -> Result<()> {
    // The negative-X wall reaches x = 3.25 only at y = 6.75. The
    // entire window below that height lies inside the solid there.
    // Clipping transverse edges first can round the last triangles
    // onto the query plane and make the cross section appear open.
    let x = 3.25_f64;
    let footprint = [[x.next_down(), 3.], [3.625, 3.], [3.625, 6.75], [x, 6.75]];
    let mut window = Bounds::CELL;
    window.hi[1] = 0.7109375;
    for reverse in [false, true] {
        for z in [2.75, 2.875, 3.] {
            let mesh = prism(&footprint, [z, z + 6.], reverse);
            let section = Shell::new(&mesh, &scale())?.local([3, 6, 3])?;
            let area = section.aperture(window, Axis::X, 0.25)?.value;
            assert_eq!(area, 0., "z={z}, reversed={reverse}");
            let open = section.aperture(window, Axis::X, 0.125)?.value;
            assert!((open - window.hi[1]).abs() < 1e-12);
        }
    }
    Ok(())
}

// Each footprint is counterclockwise and visible from its first vertex.
fn prism(ring: &[[f64; 2]], z: [f64; 2], reverse: bool) -> CollisionMesh {
    let n = ring.len();
    let vertices = z
        .into_iter()
        .flat_map(|h| ring.iter().map(move |&[x, y]| [x, y, h]))
        .collect();
    let mut triangles = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    for i in 1..n - 1 {
        triangles.extend([[0, i + 1, i], [n, n + i, n + i + 1]]);
    }
    if reverse {
        for t in &mut triangles {
            t.swap(1, 2);
        }
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

fn octagon(tip: f64, reverse: bool) -> CollisionMesh {
    let ring: [[f64; 2]; 8] = array::from_fn(|i| {
        let (s, c) = (i as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
        [tip + 2.23 * (c - 1.), 4.573 + 1.91 * s]
    });
    prism(&ring, [2.97, 7.36], reverse)
}

#[test]
fn fluid_meets_beyond_an_edge_that_ends_near_the_face() -> Result<()> {
    // A plate through the voxel at x = 6 that ends at the given x.
    let meets = |tip: f64, inner: bool| {
        let ring = [[2.5, 4.4], [tip, 4.4], [tip, 4.6], [2.5, 4.6]];
        let mesh = prism(&ring, [2.2, 7.8], false);
        let section = Shell::new(&mesh, &scale())?.local([6, 4, 3])?;
        meets_outside(&section, [[true, inner], [true; 2], [true; 2]])
    };
    for tip in [7., 7.01, 7.12] {
        assert!(meets(tip, true)?, "{tip}");
        assert!(!meets(tip, false)?, "{tip}");
    }
    // This plate is a wall for the voxel.
    for tip in [7.13, 7.5, 8.] {
        assert!(!meets(tip, true)?, "{tip}");
    }
    Ok(())
}

#[test]
fn an_octagon_tip_changes_one_open_band_into_two_separate_wedges() -> Result<()> {
    for reverse in [false, true] {
        let at = |tip| {
            let mesh = octagon(tip, reverse);
            let section = Shell::new(&mesh, &scale())?.local([6, 4, 3])?;
            classify(&section, 346)
        };
        assert_eq!(at(7. - 1e-7)?, None);
        assert_eq!(at(7.), Err(Error::UnresolvedCell { cell: 346 }));
        let split = at(7.045)?.unwrap();
        assert_eq!(split.axis, Axis::Y);
        // Intersection of the two straight flanks with the x=7 face.
        let half_width = 0.045 * 1.91 * (1. + 2f64.sqrt()) / 2.23;
        assert!((split.gap[0] - (0.573 - half_width)).abs() < 1e-12);
        assert!((split.gap[1] - (0.573 + half_width)).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn a_bracket_cap_links_the_two_pockets_above_it() -> Result<()> {
    // Yawed L moving obliquely. Its upper left corner has just passed
    // through x=3. The lower 0.42 of cell 363 is unobstructed.
    let (s, c) = 2f64.to_radians().sin_cos();
    let ring = [
        [-2.1, -2.1],
        [2.1, -2.1],
        [2.1, -0.21],
        [-0.21, -0.21],
        [-0.21, 2.1],
        [-2.1, 2.1],
    ]
    .map(|[x, y]| [5.161875 + c * x - s * y, 4.766125 + s * x + c * y]);
    let mesh = prism(&ring, [3.42, 7.81], false);
    let shell = Shell::new(&mesh, &scale())?;
    let cap = shell.local([3, 6, 3])?;
    assert_eq!(classify(&cap, 363)?, None);
    let mut upper = Bounds::CELL;
    upper.restrict(Axis::Z, 0.5, 1);
    assert_eq!(
        check_part(&cap, upper, 363),
        Err(Error::UnresolvedCell { cell: 363 })
    );
    let split = classify(&shell.local([3, 6, 4])?, 463)?.unwrap();
    assert_eq!(split.axis, Axis::Y);
    // Independently intersect the rotated top and left edges at x=3.
    let [x, y] = ring[5];
    assert!((split.gap[0] - (y + (x - 3.) * c / s - 6.)).abs() < 1e-12);
    assert!((split.gap[1] - (y + (3. - x) * s / c - 6.)).abs() < 1e-12);
    Ok(())
}

#[test]
fn four_disconnected_corners_cannot_share_two_controls() -> Result<()> {
    let ring = [[4.5, 3.9], [5.1, 4.5], [4.5, 5.1], [3.9, 4.5]];
    let mesh = prism(&ring, [2.5, 7.5], false);
    let section = Shell::new(&mesh, &scale())?.local([4, 4, 4])?;
    assert_eq!(
        classify(&section, 444),
        Err(Error::UnresolvedCell { cell: 444 })
    );
    let (boxes, n) = choose(std::slice::from_ref(&section), 444, MAX_PARTS, true, None)?;
    assert_eq!(n, 4);
    for &bounds in &boxes[..n] {
        // Each uncovered corner is a triangular prism with legs 0.4.
        assert!((section.volume(bounds)?.value - 0.08).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn one_partition_tracks_three_distinct_pockets_through_translation() -> Result<()> {
    let shapes = [0., 0.03125].map(|offset| {
        // Truncate all but the high x / high y corner of a larger block.
        let ring = [
            [3.875, 4.375],
            [4.375, 3.875],
            [4.625, 3.875],
            [5.125, 4.375],
            [5.125, 5.125],
            [4.375, 5.125],
            [3.875, 4.625],
        ]
        .map(|[x, y]| [x + offset, y]);
        prism(&ring, [3., 6.], false)
    });
    let at = |mesh| Shell::new(mesh, &scale())?.local([4; 3]);
    let poses = [at(&shapes[0])?, at(&shapes[1])?];
    let (boxes, n) = choose(&poses, 444, MAX_PARTS, true, None)?;
    assert_eq!(n, 3);
    let mut volume = 0.;
    for (i, &b) in boxes[..n].iter().enumerate() {
        volume += (0..3).map(|d| b.hi[d] - b.lo[d]).product::<f64>();
        for a in &boxes[..i] {
            assert!((0..3).any(|d| a.hi[d] <= b.lo[d] || b.hi[d] <= a.lo[d]));
        }
    }
    assert!((volume - 1.).abs() < 1e-12);
    for (section, offset) in poses.iter().zip([0., 0.03125]) {
        let mut v = [0.; 3];
        for (entry, &b) in v.iter_mut().zip(&boxes) {
            check_part(section, b, 444)?;
            *entry = section.volume(b)?.value;
        }
        v.sort_by(f64::total_cmp);
        for (actual, x) in v.into_iter().zip([-offset, offset, offset]) {
            let leg = 0.25 + x;
            assert!((actual - 0.5 * leg * leg).abs() < 1e-12);
        }
    }
    Ok(())
}

#[test]
fn five_open_notches_must_not_share_four_controls() -> Result<()> {
    // A fan of solid teeth reaches past y=5. Only the five valleys
    // enter the voxel and each opens on a separate patch of that face.
    let mut ring = vec![[4.5, 3.1], [6.18, 5.2]];
    for i in 0..9 {
        let slope = f64::from(4 - i) * 0.05;
        let y = if i % 2 == 0 { 4.875 } else { 5.125 };
        ring.push([4.5 + slope * (y - 3.1), y]);
    }
    ring.push([2.82, 5.2]);
    let mesh = prism(&ring, [3., 6.], false);
    let section = Shell::new(&mesh, &scale())?.local([4; 3])?;
    assert!(matches!(
        choose(&[section], 444, MAX_PARTS, true, None),
        Err(Error::UnresolvedCell { cell: 444 })
    ));
    Ok(())
}

#[test]
fn a_tilted_plate_needs_a_blocked_slice_at_every_depth() -> Result<()> {
    let ring = [[4.1, 3.], [4.35, 3.], [4.35, 6.], [4.1, 6.]];
    let base = prism(&ring, [3., 6.], false);
    for (d, axis) in Axis::ALL.into_iter().enumerate() {
        let at = |slope| {
            let points = base
                .vertices()
                .iter()
                .map(|&[x, y, z]| {
                    let mut p = [x + slope * (z - 3.), y, z];
                    p.rotate_right(d);
                    p
                })
                .collect();
            CollisionMesh::new(
                points,
                base.triangles().to_vec(),
                MeshPolicy::TwoSidedSurface,
            )
            .unwrap()
        };
        // Over z in [4,5] the maximum lower coordinate is 4.3 and the
        // minimum upper coordinate is 4.45. A larger tilt removes the
        // common interval while leaving both pockets disconnected.
        let mesh = at(0.1);
        let section = Shell::new(&mesh, &scale())?.local([4; 3])?;
        let split = classify(&section, 444)?.unwrap();
        assert_eq!(split.axis, axis);
        assert!((split.gap[0] - 0.3).abs() < 1e-12);
        assert!((split.gap[1] - 0.45).abs() < 1e-12);
        let mesh = at(0.3);
        let section = Shell::new(&mesh, &scale())?.local([4; 3])?;
        assert_eq!(
            classify(&section, 444),
            Err(Error::UnresolvedCell { cell: 444 })
        );
        let (boxes, n) = choose(std::slice::from_ref(&section), 444, MAX_PARTS, true, None)?;
        assert_eq!(n, 4);
        let mut wet = [0.; 2];
        for &b in &boxes[..n] {
            let volume = section.volume(b)?;
            let p = volume.center();
            let x = p[d] - 0.3 * p[(d + 2) % 3];
            assert!(x.is_finite() && !(0.4..=0.65).contains(&x));
            wet[usize::from(x > 0.65)] += volume.value;
        }
        // The two wet widths vary linearly from 0.4 to 0.7 and
        // from 0.35 to 0.05 over the depth of the cell.
        assert!((wet[0] - 0.55).abs() < 1e-12);
        assert!((wet[1] - 0.20).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn a_skewed_tip_communicates_below_its_cap_only() -> Result<()> {
    let base = octagon(7.045, false);
    let vertices = base
        .vertices()
        .iter()
        .map(|&[x, y, z]| [x - 0.01 * (z - 2.97), y, z])
        .collect();
    let mesh = CollisionMesh::new(
        vertices,
        base.triangles().to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    let shell = Shell::new(&mesh, &scale())?;
    // At z=2.97 the solid ends. The two flanks see opposite corners,
    // but the entire band from z=2 to 2.97 joins them.
    let cap = shell.local([6, 4, 2])?;
    assert!(!Walls::collect(&cap, Bounds::CELL)?.connected(Bounds::CELL));
    assert_eq!(classify(&cap, 246)?, None);
    assert_eq!(
        classify(&shell.local([6, 4, 3])?, 346)?.unwrap().axis,
        Axis::Y
    );
    Ok(())
}

#[test]
fn a_leaning_tip_can_leave_just_one_edge_open() -> Result<()> {
    let base = octagon(7., false);
    let at = |offset| {
        let vertices = base
            .vertices()
            .iter()
            .map(|&[x, y, z]| [x + offset + 0.04 * (7. - z), y, z])
            .collect();
        let mesh = CollisionMesh::new(
            vertices,
            base.triangles().to_vec(),
            MeshPolicy::TwoSidedSurface,
        )
        .unwrap();
        let section = Shell::new(&mesh, &scale())?.local([6, 4, 6])?;
        assert!(!Walls::collect(&section, Bounds::CELL)?.connected(Bounds::CELL));
        classify(&section, 646)
    };
    // At z=7 the leaning apex is closest to the interior of cell
    // 646. Only a strict clearance on x=7 connects the two flanks.
    assert_eq!(at(-1e-7)?, None);
    assert_eq!(at(0.), Err(Error::UnresolvedCell { cell: 646 }));
    assert_eq!(at(1e-7)?.unwrap().axis, Axis::Y);
    Ok(())
}
