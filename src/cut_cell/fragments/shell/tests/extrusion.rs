use super::*;
use std::f64::consts::SQRT_2;

fn extrusion(
    ring: &[[f64; 2]],
    tilt: [f64; 2],
    policy: MeshPolicy,
    reverse: bool,
) -> CollisionMesh {
    let cap = (1..ring.len() - 1).map(|i| [0, i, i + 1]);
    extrusion_with_cap(ring, tilt, policy, reverse, cap)
}

fn extrusion_with_cap(
    ring: &[[f64; 2]],
    tilt: [f64; 2],
    policy: MeshPolicy,
    reverse: bool,
    cap: impl IntoIterator<Item = [usize; 3]>,
) -> CollisionMesh {
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    let n = ring.len();
    for z in [0.25, 0.75] {
        vertices.extend(
            ring.iter()
                .map(|&[x, y]| [x + tilt[0] * (z - 0.5), y + tilt[1] * (z - 0.5), z]),
        );
    }
    for [a, b, c] in cap {
        faces.extend([[a, c, b], [n + a, n + b, n + c]]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        faces.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    mesh(&vertices, faces, policy, reverse)
}

#[test]
fn octagonal_extrusion_and_sheared_faces_obey_surface_moment_closure() {
    let ring = [
        [0.25, 0.125],
        [0.75, 0.125],
        [0.875, 0.25],
        [0.875, 0.75],
        [0.75, 0.875],
        [0.25, 0.875],
        [0.125, 0.75],
        [0.125, 0.25],
    ];
    let footprint = 0.75 * 0.75 - 2. * 0.125 * 0.125;
    let solid = 0.5 * footprint;
    for tilt in [[0., 0.], [0.125, -0.0625]] {
        let source = extrusion(&ring, tilt, MeshPolicy::ConvexSolid, true);
        let query = section(&source);
        let cell = Bounds::CELL;
        compare(
            query.volume(cell).unwrap(),
            Integral {
                value: 1. - solid,
                moment: [(1. - solid) * 0.5; 3],
            },
        );
        for at in [0.25, 0.5, 0.75] {
            let measure = query.aperture(cell, Axis::Z, at).unwrap();
            close(measure.value, 1. - footprint);
            for (d, s) in tilt.into_iter().enumerate() {
                close(measure.moment[d], 0.5 - footprint * (0.5 + s * (at - 0.5)));
            }
        }
        let mut area = 0.;
        let mut sum = [0.; 3];
        let mut moment = [[0.; 3]; 3];
        query
            .walls(cell, |normal, patch| {
                area += patch.value;
                for d in 0..3 {
                    sum[d] += normal[d] * patch.value;
                    for (m, x) in moment[d].iter_mut().zip(patch.moment) {
                        *m += normal[d] * x;
                    }
                }
                Ok(())
            })
            .unwrap();
        if tilt == [0.; 2] {
            close(area, 2. * footprint + 0.5 * (2. + 4. * 0.125 * SQRT_2));
        }
        for d in 0..3 {
            close(sum[d], 0.);
            for (j, &m) in moment[d].iter().enumerate() {
                close(m, if d == j { solid } else { 0. });
            }
        }
        // The affine shear preserves central symmetry.
        for n in [
            [0.25, 0.5, 1.],
            [-1., 0.75, -0.35],
            [1., 0., 0.],
            [0., -1., 0.],
        ] {
            close(
                query.clip_volume(cell, n, dot(n, [0.5; 3])).unwrap(),
                0.5 * (1. - solid),
            );
        }
    }
}

fn corner_body(reverse: bool) -> CollisionMesh {
    extrusion(
        &[
            [0.125, 0.125],
            [0.875, 0.125],
            [0.875, 0.375],
            [0.375, 0.375],
            [0.375, 0.875],
            [0.125, 0.875],
        ],
        [0.; 2],
        MeshPolicy::TwoSidedSurface,
        reverse,
    )
}

#[test]
fn notch_keeps_coplanar_wall_and_arbitrary_plic_cuts_with_either_winding() {
    let cell = Bounds::CELL;
    let outer = Bounds {
        lo: [0.125, 0.125, 0.25],
        hi: [0.875, 0.875, 0.75],
    };
    let notch = Bounds {
        lo: [0.375, 0.375, 0.25],
        hi: outer.hi,
    };
    for reverse in [false, true] {
        let source = corner_body(reverse);
        let query = section(&source);
        let solid = difference(rectangular(outer, None), rectangular(notch, None));
        compare(
            query.volume(cell).unwrap(),
            difference(rectangular(cell, None), solid),
        );
        for axis in Axis::ALL {
            let d = axis.index();
            for at in [0., 0.125, 0.25, 0.375, 0.5, 0.75, 0.875, 1.] {
                let face = Some((d, at));
                let mut blocked = Integral::default();
                if (outer.lo[d]..=outer.hi[d]).contains(&at) {
                    blocked = rectangular(outer, face);
                    // A wall occupies the boundary of the recess. Its
                    // missing portion begins strictly beyond the wall.
                    if axis == Axis::Z || at > notch.lo[d] {
                        blocked = difference(blocked, rectangular(notch, face));
                    }
                }
                compare(
                    query.aperture(cell, axis, at).unwrap(),
                    difference(rectangular(cell, face), blocked),
                );
                for part in 0..=1 {
                    let mut slab = cell;
                    slab.restrict(axis, at, part);
                    let sign = if part == 0 { 1. } else { -1. };
                    let mut n = [0.; 3];
                    n[d] = sign;
                    close(
                        query.clip_volume(cell, n, sign * at).unwrap(),
                        query.volume(slab).unwrap().value,
                    );
                }
            }
        }
        for n in [[0.375, 0.625, -1.], [1., -0.75, 0.5], [-0.375, 0.5, 0.75]] {
            for k in [-0.625, -0.25, 0., 0.125, 0.5, 0.875] {
                let expected =
                    box_under(cell, n, k) - box_under(outer, n, k) + box_under(notch, n, k);
                close(query.clip_volume(cell, n, k).unwrap(), expected);
            }
        }
        let mut area = 0.;
        for part in 0..=1 {
            let mut bounds = cell;
            bounds.restrict(Axis::X, 0.375, part);
            let mut shared = 0.;
            query
                .walls(bounds, |n, integral| {
                    if n[0] == 1. && integral.center()[0] == 0.375 {
                        shared += integral.value;
                    }
                    area += integral.value;
                    Ok(())
                })
                .unwrap();
            close(shared, if part == 0 { 0. } else { 0.25 });
        }
        close(area, 2.125);
        let film = 1e-14;
        close(
            query.clip_volume(cell, [1., 0., 0.], film).unwrap() / film,
            1.,
        );
    }
}

#[test]
fn invalid_clip_queries_and_callback_errors_are_returned() {
    let source = corner_body(false);
    let query = section(&source);
    let cell = Bounds::CELL;
    assert!(Shell::with_orientation(&source, &Scale::new(&grid()).unwrap(), 0.).is_err());
    for (n, k) in [
        ([0.; 3], 1.),
        ([0., f64::NAN, 0.], 1.),
        ([1.; 3], f64::INFINITY),
    ] {
        assert_eq!(
            query.clip_volume(cell, n, k),
            Err(Error::InsufficientPrecision)
        );
    }
    assert!(query.aperture(cell, Axis::Z, 1.01).is_err());
    assert_eq!(
        query.facets(cell, |_, _| Err(Error::AllocationFailed)),
        Err(Error::AllocationFailed)
    );
    assert_eq!(
        query.walls(cell, |_, _| Err(Error::RasterizationLimit)),
        Err(Error::RasterizationLimit)
    );
}

#[test]
fn opposing_arms_of_one_shell_bound_the_same_wet_slot() {
    // A U section has two distinct solid intervals on every X ray
    // through the query box. A first-hit ray test loses the far arm.
    let ring = [
        [0.125, 0.125],
        [0.875, 0.125],
        [0.875, 0.875],
        [0.625, 0.875],
        [0.625, 0.375],
        [0.375, 0.375],
        [0.375, 0.875],
        [0.125, 0.875],
    ];
    let source = extrusion_with_cap(
        &ring,
        [0.; 2],
        MeshPolicy::TwoSidedSurface,
        true,
        [
            [0, 1, 4],
            [0, 4, 5],
            [0, 5, 6],
            [0, 6, 7],
            [1, 2, 3],
            [1, 3, 4],
        ],
    );
    let query = section(&source);
    let bounds = Bounds {
        lo: [0.2, 0.45, 0.3],
        hi: [0.85, 0.8, 0.7],
    };
    let mut slot = bounds;
    slot.lo[0] = 0.375;
    slot.hi[0] = 0.625;
    compare(query.volume(bounds).unwrap(), rectangular(slot, None));
    for x in [0.25, 0.375, 0.5, 0.625, 0.75] {
        let expect = if x == 0.5 {
            rectangular(slot, Some((0, x)))
        } else {
            Integral::default()
        };
        compare(query.aperture(bounds, Axis::X, x).unwrap(), expect);
    }
    let mut area = [0.; 2];
    query
        .walls(bounds, |n, patch| {
            let side = usize::from(n[0] < 0.);
            close(n[0].abs(), 1.);
            close(patch.center()[0], [0.375, 0.625][side]);
            area[side] += patch.value;
            Ok(())
        })
        .unwrap();
    for a in area {
        close(a, 0.35 * 0.4);
    }
    for n in [[1., 0.375, -0.25], [-1., 0.75, 0.625]] {
        for k in [-0.125, 0.125, 0.375, 0.625, 0.875] {
            close(
                query.clip_volume(bounds, n, k).unwrap(),
                box_under(slot, n, k),
            );
        }
    }
}
