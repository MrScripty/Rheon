//! Compare a shared rasterization with independently clipped solids. With a
//! full-cell gap, each blocked measure belongs to exactly one input body.
use super::*;
use crate::cut_cell::MAX_CUT_BODIES;

fn join(
    g: &GridGeometry,
    parts: &[Case],
    next: bool,
    limit: usize,
) -> std::result::Result<CutCellGeometry, Invalid> {
    let inputs = parts
        .iter()
        .map(|p| if next { &p.end } else { &p.start })
        .map(CutCellGeometry::source_mesh)
        .collect::<Vec<_>>();
    CutCellGeometry::from_closed_bodies(g, &inputs, limit)
}

fn motions(parts: &[Case]) -> Vec<BodyMotion> {
    parts
        .iter()
        .map(|p| BodyMotion {
            pivot_m: p.pivot,
            displacement_m: p.shift,
            rotation_rad: p.angle,
        })
        .collect()
}

fn sample() -> (GridGeometry, [Case; 3]) {
    let g = GridGeometry::new([40, 16, 16], H, [-0.75, 0.25, -0.125]).unwrap();
    let fixed = Case::new(&g, &bracket(), ZERO, ZERO);
    let mut reversed = cuboid([16.25, 4.25, 5.25], [21.75, 11.25, 10.625]);
    for face in &mut reversed.faces {
        face.swap(1, 2);
    }
    let rotating = Case::new(&g, &reversed, [0.18, -0.06, 0.035], [0.011, 0.013, -0.017]);
    let moving = Case::new(
        &g,
        &cuboid([27., 5.625, 6.25], [33.375, 11.25, 11.5]),
        [0.2, 0., 0.],
        ZERO,
    );
    (g, [fixed, rotating, moving])
}

fn moved(
    old: &CutCellGeometry,
    motions: &[BodyMotion],
    limit: usize,
) -> std::result::Result<CutCellGeometry, Invalid> {
    old.moved_bodies(limit, |i| {
        let motion = motions[i];
        if motion.displacement_m == ZERO && motion.rotation_rad == ZERO {
            return None;
        }
        Some(move |x: Point| {
            let p = motion.pivot_m;
            let r = rotate(array::from_fn(|d| x[d] - p[d]), motion.rotation_rad, 1.);
            array::from_fn(|d| p[d] + motion.displacement_m[d] + r[d])
        })
    })
}

impl BodyMotion {
    fn is_zero(&self) -> bool {
        self.displacement_m == ZERO && self.rotation_rad == ZERO
    }
}

fn check_ownership(combined: &CutCellGeometry, cuts: &[&CutCellGeometry], sweep: &MeshSweep) {
    let g = combined.geometry();
    let mut index = 0;
    for (id, cut) in cuts.iter().enumerate() {
        assert_eq!(combined.body_source(id).unwrap(), cut.source_mesh());
        assert_eq!(combined.body_volume_m3(id), Some(cut.solid_volume_m3()));
        assert_eq!(combined.body_centroid_m(id), Some(cut.solid_centroid_m()));
        for wall in cut.walls() {
            assert_eq!(combined.walls()[index], *wall);
            assert_eq!(combined.wall_body(index), Some(id));
            assert_eq!(combined.cell_body(wall.cell), Some(id));
            assert_eq!(sweep.cell_body(wall.cell), Some(id));
            index += 1;
        }
    }
    assert_eq!(index, combined.walls().len());
    assert_eq!(combined.wall_body(index), None);
    assert_eq!(combined.body_source(cuts.len()), None);
    let full = g.cell_volume();
    for (i, &v) in combined.fluid_volumes().iter().enumerate() {
        let expected = cuts
            .iter()
            .map(|a| a.fluid_volumes()[i])
            .fold(full, f64::min);
        close(v / full, expected / full);
        if expected < full {
            let owner = cuts.iter().position(|a| a.fluid_volumes()[i] < full);
            assert_eq!(combined.cell_body(i), owner);
            assert_eq!(sweep.cell_body(i), owner);
        }
    }
    for axis in Axis::ALL {
        let full = g.cell_volume() / g.spacing()[axis.index()];
        for (i, &v) in combined.open_areas(axis).iter().enumerate() {
            let expected = cuts
                .iter()
                .map(|a| a.open_areas(axis)[i])
                .fold(full, f64::min);
            close(v / full, expected / full);
            if expected < full {
                let owner = cuts.iter().position(|a| a.open_areas(axis)[i] < full);
                assert_eq!(combined.face_body(axis, i), owner);
                assert_eq!(sweep.face_body(axis, i), owner);
            }
        }
    }
}

#[test]
fn fixed_bracket_and_two_distinct_motions_match_independent_face_moments() {
    let (g, parts) = sample();
    let old = join(&g, &parts, false, LIMIT).unwrap();
    let next = join(&g, &parts, true, LIMIT).unwrap();
    let motion = motions(&parts);
    assert_eq!(
        moved(&old, &motion, next.construction_bytes()).unwrap(),
        next
    );
    let sweep = MeshSweep::from_bodies(&old, &next, &motion, LIMIT, || false).unwrap();
    check_ownership(&old, &parts.each_ref().map(|p| &p.start), &sweep);
    check_ownership(&next, &parts.each_ref().map(|p| &p.end), &sweep);
    let singles = parts.each_ref().map(Case::sweep);
    let mut at_rest = 0;
    for axis in Axis::ALL {
        let full = g.cell_volume() / H[axis.index()];
        let project = |a: SweptAperture| {
            let w = a.area_m2 / full;
            let [x, y, z] = a.centroid_m;
            [w, w * a.time_fraction, w * x, w * y, w * z]
        };
        for i in 0..g.face_len(axis) {
            let [x, y, z] = g
                .face_position(axis, coordinate(g.face_counts(axis), i))
                .unwrap();
            // Each individual aperture includes the entire unobstructed
            // area. Subtract the redundant full-face moments.
            let mut expected = [1., 0.5, x, y, z].map(|m| m * (1. - parts.len() as f64));
            for (id, s) in singles.iter().enumerate() {
                let a = s.face(axis, i).unwrap();
                if a.area_m2 < full {
                    assert_eq!(sweep.face_body(axis, i), Some(id));
                }
                for (sum, value) in expected.iter_mut().zip(project(a)) {
                    *sum += value;
                }
            }
            // The poses hold the opening at a body at rest.
            let [a, b] = [&old, &next].map(|cut| cut.open_areas(axis)[i]);
            if sweep.untraced(axis, i) && a < full && a == b {
                let owner = sweep.face_body(axis, i).unwrap();
                assert!(motion[owner].is_zero());
                close(a / full, expected[0]);
                at_rest += 1;
                continue;
            }
            let observed = project(sweep.face(axis, i).unwrap());
            for (actual, expected) in observed.into_iter().zip(expected) {
                close(actual, expected);
            }
        }
    }
    assert!(at_rest > 0);
    // The aligned wall retracts immediately. Its mean opening is full,
    // yet a predictor still needs this body's speed on the initial wall.
    let i = g.face_unchecked(Axis::X, [27, 7, 7]);
    assert_eq!(old.open_areas(Axis::X)[i], 0.);
    assert_eq!(sweep.face(Axis::X, i).unwrap().area_m2, H[1] * H[2]);
    assert_eq!(sweep.face_body(Axis::X, i), Some(2));
}

#[test]
fn moving_reentrant_bracket_between_fixed_posts_matches_independent_sections() {
    let g = GridGeometry::new([16, 32, 16], [1. / 16.; 3], [-0.75, 0.25, -0.125]).unwrap();
    let mut moving = bracket();
    for point in &mut moving.vertices {
        point[1] += 8.;
    }
    let moving = Case::new(
        &g,
        &moving,
        [0.14, -0.09, 0.1],
        [0.2, -0.31, 0.4].map(|x| x / 16.),
    );
    // The fixed posts are aligned, so their apertures are exactly full or
    // exactly blocked. Every partial aperture belongs to the bracket.
    let post = |lo, hi| Case::new(&g, &cuboid([4., lo, 5.], [12., hi, 11.]), ZERO, ZERO);
    let parts = [post(26., 30.), moving, post(2., 6.)];
    let old = join(&g, &parts, false, LIMIT).unwrap();
    let motion = motions(&parts);
    let next = moved(&old, &motion, LIMIT).unwrap();
    let sweep = MeshSweep::from_bodies(&old, &next, &motion, LIMIT, || false).unwrap();
    check_ownership(&old, &parts.each_ref().map(|p| &p.start), &sweep);
    let point = |[x, y, z]: Point| world(&g, [16. * x, 8. + 16. * y, 16. * z]);
    let high = point([0.79, 0.79, 0.72]);
    let sections = [
        [point([0.21, 0.21, 0.28]), high],
        [point([0.42, 0.42, 0.28]), high],
    ];
    reference::compare_partial(&parts[1], &sections, &sweep);
}

#[test]
fn every_body_slot_can_share_one_cartesian_column() {
    let g = GridGeometry::new([4 * MAX_CUT_BODIES as u64, 8, 8], H, ZERO).unwrap();
    let sources = (0..MAX_CUT_BODIES)
        .map(|i| {
            let x = 4. * i as f64;
            let b = cuboid(
                world(&g, [x + 1.25, 2.25, 2.25]),
                world(&g, [x + 2.75, 5.75, 5.75]),
            );
            CollisionMesh::new(b.vertices, b.faces, b.policy).unwrap()
        })
        .collect::<Vec<_>>();
    let inputs = sources.iter().collect::<Vec<_>>();
    let old = CutCellGeometry::from_closed_bodies(&g, &inputs, LIMIT).unwrap();
    let mut motion = [BodyMotion::default(); MAX_CUT_BODIES];
    motion[0].displacement_m[0] = H[0] * 0.25;
    motion[MAX_CUT_BODIES - 1].displacement_m[0] = -H[0] * 0.25;
    let next = moved(&old, &motion, LIMIT).unwrap();
    let sweep = MeshSweep::from_bodies(&old, &next, &motion, LIMIT, || false).unwrap();
    assert_eq!(old.body_count(), MAX_CUT_BODIES);
    for (i, motion) in motion.iter().enumerate() {
        let index = g.face_unchecked(Axis::X, [4 * i + 2, 3, 3]);
        assert_eq!(old.face_body(Axis::X, index), Some(i));
        assert_eq!(next.face_body(Axis::X, index), Some(i));
        assert_eq!(sweep.face_body(Axis::X, index), Some(i));
        assert_eq!(old.open_areas(Axis::X)[index], 0.);
        assert_eq!(sweep.untraced(Axis::X, index), motion.is_zero());
        if !motion.is_zero() {
            assert_eq!(sweep.face(Axis::X, index).unwrap().area_m2, 0.);
        }
    }
}

#[test]
fn combined_query_surface_has_common_outward_winding_and_preserves_source_policies() {
    let (g, parts) = sample();
    let cut = join(&g, &parts, false, LIMIT).unwrap();
    assert_eq!(cut.body_count(), 3);
    let source = cut.source_mesh();
    assert_eq!(source.policy(), MeshPolicy::TwoSidedSurface);
    assert_eq!(
        CutCellGeometry::from_closed_mesh(&g, source, LIMIT),
        Err(Invalid::InvalidShell)
    );

    // Integrate the combined surface in world coordinates, independently
    // of the per-body signed tetrahedra about a lattice reference point.
    let mut volume = 0.;
    for triangle in source.triangles() {
        let [a, b, c] = triangle.map(|i| source.vertices()[i]);
        volume += (a[0] + b[0] + c[0])
            * ((b[1] - a[1]) * (c[2] - a[2]) - (c[1] - a[1]) * (b[2] - a[2]))
            / 6.;
    }
    close(volume, cut.solid_volume_m3());
    let expected = parts.iter().map(|p| p.start.solid_volume_m3()).sum();
    close(volume, expected);
    for d in 0..3 {
        let first = parts
            .iter()
            .map(|p| p.start.solid_centroid_m()[d] * p.start.solid_volume_m3())
            .sum();
        close(volume * cut.solid_centroid_m()[d], first);
    }
    for (id, p) in parts.iter().enumerate() {
        assert_eq!(cut.body_source(id), Some(p.start.source_mesh()));
        assert_eq!(p.start.body_count(), 1);
        assert_eq!(p.start.wall_body(0), Some(0));
        assert_eq!(p.start.body_source(0), Some(p.start.source_mesh()));
        assert_eq!(p.start.body_source(1), None);
    }
}

#[test]
fn composition_guards_capacity_topology_and_motion_correspondence() {
    let (g, parts) = sample();
    let old = join(&g, &parts, false, LIMIT).unwrap();
    let next = join(&g, &parts, true, LIMIT).unwrap();
    let mut motion = motions(&parts);
    let cap = old.construction_bytes();
    assert!(old.allocated_bytes() < cap);
    assert_eq!(join(&g, &parts, false, cap).unwrap(), old);
    assert_eq!(
        join(&g, &parts, false, cap - 1),
        Err(Invalid::BufferLimit {
            required: cap,
            limit: cap - 1
        })
    );
    let cap = next.construction_bytes();
    assert_eq!(
        moved(&old, &motion, cap - 1),
        Err(Invalid::BufferLimit {
            required: cap,
            limit: cap - 1
        })
    );
    let sweep = MeshSweep::from_bodies(&old, &next, &motion, LIMIT, || false).unwrap();
    let cap = sweep.construction_bytes();
    assert!(sweep.allocated_bytes() < cap);
    MeshSweep::from_bodies(&old, &next, &motion, cap, || false).unwrap();
    assert_eq!(
        MeshSweep::from_bodies(&old, &next, &motion, cap - 1, || false).unwrap_err(),
        Error::BufferLimit {
            required: cap,
            limit: cap - 1
        }
    );
    let mut polls = 0;
    assert_eq!(
        MeshSweep::from_bodies(&old, &next, &motion, LIMIT, || {
            polls += 1;
            polls == 4
        })
        .unwrap_err(),
        Error::Cancelled
    );
    assert_eq!(
        MeshSweep::new(&old, &next, ZERO, ZERO, ZERO, LIMIT, || false).unwrap_err(),
        Error::MovingGeometry(Invalid::InvalidShell)
    );
    motion.swap(0, 1);
    assert_eq!(
        MeshSweep::from_bodies(&old, &next, &motion, LIMIT, || false).unwrap_err(),
        Error::MovingGeometry(Invalid::InvalidShell)
    );
    let one = parts[0].start.source_mesh();
    assert_eq!(
        CutCellGeometry::from_closed_bodies(&g, &[], LIMIT),
        Err(Invalid::InvalidShell)
    );
    assert_eq!(
        CutCellGeometry::from_closed_bodies(&g, &[one; MAX_CUT_BODIES + 1], LIMIT),
        Err(Invalid::RasterizationLimit)
    );
    assert_eq!(
        CutCellGeometry::from_closed_bodies(&g, &[one], LIMIT).unwrap(),
        parts[0].start
    );
    let broken = CollisionMesh::new(
        one.vertices().to_vec(),
        one.triangles()[1..].to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    assert_eq!(
        CutCellGeometry::from_closed_bodies(&g, &[&broken, parts[1].start.source_mesh()], LIMIT),
        Err(Invalid::InvalidShell)
    );
}

#[test]
fn separated_endpoints_cannot_hide_crossings_or_rotation_into_a_stationary_object() {
    let g = grid(20, [0.0625; 3]);
    let fixed = Case::new(&g, &cuboid([8.25, 7., 7.], [11.75, 12., 12.]), ZERO, ZERO);
    let crossing = Case::new(
        &g,
        &cuboid([2.25, 8., 8.], [5.75, 11., 11.]),
        [12., 0., 0.],
        ZERO,
    );
    let close = Case::new(&g, &cuboid([4.25, 7., 7.], [7.25, 11., 11.]), ZERO, ZERO);
    let body = fixed.start.source_mesh();
    for other in [body, close.start.source_mesh()] {
        assert_eq!(
            CutCellGeometry::from_closed_bodies(&g, &[body, other], LIMIT),
            Err(Invalid::BodyClearance)
        );
    }
    let post = Case::new(
        &g,
        &cuboid([8.25, 14., 8.25], [11.75, 17., 11.75]),
        ZERO,
        ZERO,
    );
    let rotor = Case::new(
        &g,
        &cuboid([3.5, 9.25, 8.], [16.5, 10.75, 12.]),
        ZERO,
        [0., 0., std::f64::consts::PI],
    );
    for cases in [[fixed, crossing], [post, rotor]] {
        let a = join(&g, &cases, false, LIMIT).unwrap();
        let b = join(&g, &cases, true, LIMIT).unwrap();
        let m = motions(&cases);
        assert_eq!(
            MeshSweep::from_bodies(&a, &b, &m, LIMIT, || false).unwrap_err(),
            Error::MovingGeometry(Invalid::BodyClearance)
        );
    }
}

/// Round tube about the middle of a grid of 32 cells. A disc has no bore.
fn tube(bore: Option<f64>, radius: f64, z: [f64; 2]) -> Body {
    const N: usize = 48;
    let mut vertices = vec![[16., 16., z[0]], [16., 16., z[1]]];
    for (r, z) in [bore.unwrap_or(0.5 * radius), radius]
        .into_iter()
        .flat_map(|r| z.map(|z| (r, z)))
    {
        vertices.extend((0..N).map(|k| {
            let (sin, cos) = (std::f64::consts::TAU * (k as f64 + 0.3) / N as f64).sin_cos();
            [16. + r * cos, 16. + r * sin, z]
        }));
    }
    let mut faces = Vec::new();
    for k in 0..N {
        let [a, b, c, d] = [0, 1, 2, 3].map(|ring| 2 + ring * N + k);
        let next = |i: usize| i - k + (k + 1) % N;
        // Lower and upper ring, outer wall, then the bore or the middle.
        faces.extend([[a, next(c), c], [a, next(a), next(c)]]);
        faces.extend([[b, d, next(d)], [b, next(d), next(b)]]);
        faces.extend([[c, next(c), next(d)], [c, next(d), d]]);
        if bore.is_some() {
            faces.extend([[a, next(b), next(a)], [a, b, next(b)]]);
        } else {
            faces.extend([[0, next(a), a], [1, b, next(b)]]);
        }
    }
    if bore.is_some() {
        vertices.drain(..2);
        faces.iter_mut().flatten().for_each(|i| *i -= 2);
    }
    Body {
        vertices,
        faces,
        policy: MeshPolicy::TwoSidedSurface,
    }
}

#[test]
fn a_rotor_marks_only_cells_on_its_path_and_fits_into_a_close_housing() {
    const R: f64 = 9.3;
    const Z: [f64; 2] = [8.25, 14.75];
    let g = grid(32, [0.0625; 3]);
    let angle = [0., 0., 0.045];
    let rotor = || Case::new(&g, &tube(None, R, Z), ZERO, angle);
    let housing = |gap: f64| {
        let ring = tube(Some(R + gap), R + gap + 2.5, [5.5, 17.5]);
        Case::new(&g, &ring, ZERO, ZERO)
    };
    let sweep = |cases: [Case; 2]| {
        let old = join(&g, &cases, false, LIMIT)?;
        let next = join(&g, &cases, true, LIMIT)?;
        MeshSweep::from_bodies(&old, &next, &motions(&cases), LIMIT, || false).map_err(|e| {
            let Error::MovingGeometry(e) = e else {
                panic!("{e:?}")
            };
            e
        })
    };
    // Cells that meet at a corner reach 2.83 cells across the diagonal.
    assert!(sweep([housing(3.), rotor()]).is_ok());
    assert_eq!(
        sweep([housing(1.9), rotor()]).err(),
        Some(Invalid::BodyClearance)
    );
    let cases = [housing(3.), rotor()];
    let old = join(&g, &cases, false, LIMIT).unwrap();
    let next = join(&g, &cases, true, LIMIT).unwrap();
    let mut never = || false;
    let mut work = super::super::Work {
        remaining: 1 << 20,
        cancelled: &mut never,
    };
    let path = Motion::new(&old, &next, 1, motions(&cases)[1], &mut work).unwrap();
    let cells = path.touched(&old, LIMIT).unwrap();
    for (x, k) in tube(None, R, Z)
        .vertices
        .into_iter()
        .flat_map(|x| (0..=50).map(move |k| (x, k)))
    {
        let r = rotate(array::from_fn(|d| x[d] - 16.), angle, f64::from(k) / 50.);
        assert!(cells.contains(r.map(|v| (v + 16.) as usize)));
    }
    for p in (0..32_usize.pow(3)).map(|i| [i % 32, i / 32 % 32, i / 1024]) {
        // Nearest point of the closed cell to the axis.
        let near = [p[0], p[1]].map(|v| (v as f64 - 16.).max(15. - v as f64).max(0.));
        let distance = near[0].hypot(near[1]);
        let level = (8..=14).contains(&p[2]);
        if cells.contains(p) {
            assert!(level && distance < R + 0.08, "{p:?} {distance}");
        } else {
            assert!(!level || distance > R - 0.03, "{p:?} {distance}");
        }
    }
}
