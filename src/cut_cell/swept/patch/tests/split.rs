use super::*;
use crate::cut_cell::fragments::{FragmentGeometry, FragmentLayout};

struct Tip {
    old: CutCellGeometry,
    new: CutCellGeometry,
    first: FragmentGeometry,
    row: usize,
    path: BodyMotion,
}

fn tip(angle: f64) -> Tip {
    let grid = GridGeometry::new([8; 3], H, O).unwrap();
    let pose = |tip: f64, theta: f64| {
        let (s, c) = theta.sin_cos();
        let ring = [
            [0., 0.],
            [-0.5, 1.25],
            [-1.75, 1.75],
            [-3., 1.25],
            [-3.5, 0.],
            [-3., -1.25],
            [-1.75, -1.75],
            [-0.5, -1.25],
        ]
        // H[x]=2H[y]. Rotate physical distances about the moving tip.
        .map(|[x, y]| [tip + c * x - 0.5 * s * y, 4.5 + 2. * s * x + c * y]);
        let mesh = rings(&ring, &ring, |p| p, false);
        CutCellGeometry::from_fragmented_shell(&grid, &mesh, Default::default(), LIMIT).unwrap()
    };
    let old = pose(5.90625, 0.);
    let new = pose(6.03125, angle);
    let layout = FragmentLayout::new(&[&old, &new], LIMIT).unwrap();
    let first = layout.at(&old, LIMIT).unwrap();
    let last = layout.at(&new, LIMIT).unwrap();
    let cell = grid.cell_unchecked([5, 4, 3]);
    let row = first.cells().iter().position(|c| c.cell == cell).unwrap();
    assert!(!first.cells()[row].is_split);
    assert!(last.cells()[row].is_split);
    let path = BodyMotion {
        pivot_m: world([5.90625, 4.5, 3.]),
        rotation_rad: [0., 0., angle],
        ..motion([0.125, 0., 0.])
    };
    Tip {
        old,
        new,
        first,
        row,
        path,
    }
}

#[test]
fn moving_octagonal_tip_closes_the_internal_link_and_leaves_two_face_slots() {
    let Tip {
        old,
        new,
        first,
        row,
        path,
    } = tip(0.);
    let grid = old.geometry();
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    // Along the horizontal bisector the open strip between the moving
    // tip and x=6 shrinks linearly and closes at t=3/4.
    let link = first.fixed_patch(first.faces().len() + row).unwrap();
    let opening = sweep.patch(link, || false).unwrap();
    check(
        opening,
        Axis::Y,
        4.5,
        cubic(0., 0.75, |t| {
            let width = 0.09375 - 0.125 * t;
            [width, 3.5 * width, (6. - 0.5 * width) * width, t * width]
        }),
    );
    // The x=6 face has separate low and high windows. After closure
    // each loses a strip at a rate given by the two flank slopes.
    let index = grid.face_unchecked(Axis::X, [6, 4, 3]);
    let mut seen = [false; 2];
    for (i, f) in first.faces().iter().enumerate() {
        if f.axis != Axis::X || f.face != index {
            continue;
        }
        let part = f.low.part;
        assert!(!seen[part]);
        seen[part] = true;
        let window = first.fixed_patch(i).unwrap();
        let measured = sweep.patch(window, || false).unwrap();
        let section = |t: f64| {
            let h = 0.5 - 2.5 * 0.125 * (t - 0.75).max(0.);
            let y = if part == 0 {
                4. + 0.5 * h
            } else {
                5. - 0.5 * h
            };
            [h, h * y, h * 3.5, h * t]
        };
        let before = cubic(0., 0.75, section);
        let after = cubic(0.75, 1., section);
        check(
            measured,
            Axis::X,
            6.,
            array::from_fn(|j| before[j] + after[j]),
        );
    }
    assert_eq!(seen, [true, true]);
}

#[test]
fn rotating_tip_matches_the_instant_its_flank_closes_the_link() {
    for angle in [-0.03, 0.03] {
        let Tip {
            old,
            new,
            first,
            row,
            path,
        } = tip(angle);
        let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
        let link = first.fixed_patch(first.faces().len() + row).unwrap();
        let y = 4. + link.at;
        let opening = sweep.patch(link, || false).unwrap();
        // At fixed y, intersect the sloping upper or lower flank with
        // the link. Locate its closure independently by bisection.
        let side = (y - 4.5).signum();
        let width = |t: f64| {
            let (s, c) = (angle * t).sin_cos();
            let dx = -0.5 * c - 0.625 * side * s;
            let dy = -s + 1.25 * side * c;
            6. - (5.90625 + 0.125 * t + (y - 4.5) * dx / dy)
        };
        assert!(width(0.) > 0. && width(1.) < 0.);
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..55 {
            let t = 0.5 * (lo + hi);
            if width(t) > 0. {
                lo = t;
            } else {
                hi = t;
            }
        }
        let mut expected = [0.; 4];
        for i in 0..80 {
            let step = cubic(i as f64 * lo / 80., (i + 1) as f64 * lo / 80., |t| {
                let w = width(t);
                [w, 3.5 * w, w * (6. - 0.5 * w), t * w]
            });
            for (value, add) in expected.iter_mut().zip(step) {
                *value += add;
            }
        }
        check(opening, Axis::Y, y, expected);
    }
}

#[test]
fn one_link_closes_as_another_reopens_in_the_same_assembly() {
    // Place two copies of the same tip above one another and run their
    // histories in opposite directions. A third solid remains motionless.
    let Tip { old, new, path, .. } = tip(0.);
    let grid = GridGeometry::new([8, 8, 20], H, O).unwrap();
    let ring = square(2.25, 5.75);
    let fixed = rings(&ring, &ring, |[x, y, z]| [x, y, z + 12. * H[2]], true);
    let assemble = |a: &CutCellGeometry, b: &CutCellGeometry| {
        let top = b
            .source_mesh()
            .rigid_copy(|[x, y, z]| [x, y, z + 6. * H[2]])
            .unwrap();
        CutCellGeometry::from_fragmented_bodies(
            &grid,
            &[&top, &fixed, a.source_mesh()],
            Default::default(),
            LIMIT,
        )
        .unwrap()
    };
    let first = assemble(&old, &new);
    let last = assemble(&new, &old);
    let history = [motion([-0.125, 0., 0.]), BodyMotion::default(), path];
    let mut sweep = PatchSweep::from_bodies(&first, &last, &history, || false).unwrap();
    let layout = FragmentLayout::new(&[&first, &last], LIMIT).unwrap();
    let a = layout.at(&first, LIMIT).unwrap();
    let b = layout.at(&last, LIMIT).unwrap();
    for (z, reverse) in [(3, false), (9, true)] {
        let id = grid.cell_unchecked([5, 4, z]);
        let index = a.cells().iter().position(|c| c.cell == id).unwrap();
        assert_eq!(a.cells()[index].is_split, reverse);
        assert_eq!(b.cells()[index].is_split, !reverse);
        let link = a.fixed_patch(a.faces().len() + index).unwrap();
        let measured = sweep.patch(link, || false).unwrap();
        let expected = cubic(0., 0.75, |t| {
            let width = 0.09375 - 0.125 * t;
            let time = if reverse { 1. - t } else { t };
            [
                width,
                (z as f64 + 0.5) * width,
                (6. - 0.5 * width) * width,
                time * width,
            ]
        });
        check(measured, Axis::Y, 4.5, expected);
    }
}
