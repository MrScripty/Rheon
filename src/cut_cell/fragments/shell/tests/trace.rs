//! Analytic space-time traces across open parts of a Cartesian face.
use super::*;

fn leading_edge() -> CollisionMesh {
    let vertices: [Point; 8] = array::from_fn(|i| {
        [
            [1., 2.25][i & 1],
            [0.375, 0.625][(i >> 1) & 1],
            [-0.75, 1.75][(i >> 2) & 1],
        ]
    });
    mesh(
        &vertices,
        vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ],
        MeshPolicy::ConvexSolid,
        true,
    )
}

#[test]
fn full_donor_feeds_pure_water_and_air_through_separate_openings() {
    let plate = leading_edge();
    let query = section(&plate);
    let cell = Bounds::CELL;
    // The plate starts on the high X face and blocks 3/8 ≤ y ≤ 5/8.
    // A plane at y=0.4 lies inside that strip. Both outgoing rates
    // have the same donor but only the lower opening carries water.
    close(query.volume(cell).unwrap().value, 1.);
    let mut exported = 0.;
    for part in 0..2 {
        let mut bounds = cell;
        bounds.restrict(Axis::Y, 0.5, part);
        let aperture = query.aperture(bounds, Axis::X, 1.).unwrap().value;
        close(aperture, 0.375);
        let amount = 0.075;
        let travel = [amount / aperture, 0., 0.];
        let water = query
            .aperture_trace(bounds, Axis::X, 1., [0., 1., 0.], 0.4, travel)
            .unwrap();
        let air = query
            .aperture_trace(bounds, Axis::X, 1., [0., -1., 0.], -0.4, travel)
            .unwrap();
        close(water / aperture, if part == 0 { 1. } else { 0. });
        close(water + air, aperture);
        exported += amount * water / aperture;
    }
    close(exported, 0.075);

    let trace = |n, k, travel| {
        query
            .aperture_trace(cell, Axis::X, 1., n, k, travel)
            .unwrap()
    };
    close(trace([0., 1., 0.], 0.25, [0.2, 0.125, 0.]), 0.3125);
    close(trace([0., 1., 0.], 0.375, [-0.2, -0.125, 0.]), 0.3125);
    close(trace([1., 0., 0.], 0.95, [0.2, 0., 0.]), 0.75 * 0.75);
    // The equality is included when it persists for the whole interval.
    close(trace([1., 0., 0.], 1., [0., 0.25, 0.]), 0.75);
    close(trace([1., 0., 0.], 1., [-0.25, 0., 0.]), 0.);
}

#[test]
fn linearly_opening_patch_weights_the_phase_after_front_arrival() {
    let plate = leading_edge();
    let q = section(&plate);
    let area = 0.75;
    let moments = |k, speed| {
        q.aperture_time_moments(Bounds::CELL, Axis::X, 1., [1., 0., 0.], k, [speed, 0., 0.])
            .unwrap()
    };
    // For A(τ) = area * τ and arrival halfway through the step, water
    // occupies three quarters of the integrated opening. Reversing time
    // interchanges the two masks and preserves this share.
    let [old, new] = moments(0.75, 0.5);
    close(old, area / 8.);
    close(new, 3. * area / 8.);
    close(new / (area / 2.), 0.75);
    let [back_old, back_new] = moments(1.25, -0.5);
    close(old, back_new);
    close(new, back_old);
    assert_eq!(moments(1., 0.), [area / 2.; 2]);
    assert_eq!(moments(0.5, 0.), [0.; 2]);
}

#[test]
fn a_sloping_blocked_triangle_is_clipped_in_space_and_time() {
    let source = tetra(&[[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], false);
    let query = section(&source);
    let cell = Bounds::CELL;
    let x = 0.25;
    let area = 1. - 0.5 * 0.75 * 0.75;
    let trace = |n, k, travel| {
        query
            .aperture_trace(cell, Axis::X, x, n, k, travel)
            .unwrap()
    };
    // At x=1/4 the open strip at y has length 1/4 + y up to y=3/4.
    // Integrate that strip to y=a+bτ, then average over unit time.
    let a = 0.25;
    let n = [1., 1., 0.];
    let k = x + a;
    for b in [0., 0.25, 1e-15, -0.125] {
        let travel = [0.125, b - 0.125, 0.];
        let mean = 0.25 * (a + 0.5 * b) + 0.5 * (a * a + a * b + b * b / 3.);
        close(trace(n, k, travel), mean);
        close(trace(n, k + b, travel.map(|v| -v)), mean);
        close(trace(n.map(|v| -v), -k, travel), area - mean);

        // First time moment of (a + bτ)/4 + (a + bτ)²/2.
        let time = a / 8. + a * a / 4. + (0.25 + a) * b / 3. + b * b / 8.;
        let [old, new] = query
            .aperture_time_moments(cell, Axis::X, x, n, k, travel)
            .unwrap();
        close(new, time);
        close(old, mean - time);
        let reversed = query
            .aperture_time_moments(cell, Axis::X, x, n, k + b, travel.map(|v| -v))
            .unwrap();
        close(reversed[0], new);
        close(reversed[1], old);
    }
    // y+z ≤ 1/2 + τ/2 first emerges from the solid at τ=1/2.
    let crossing = (1. - 0.75f64.powi(3)) / 3. - 0.25 * 0.75 * 0.75;
    close(trace([1.; 3], x + 0.5, [0.5, 0., 0.]), crossing);
}

#[test]
fn tiny_projected_travel_and_tangential_cancellation_preserve_the_trace() {
    let plate = leading_edge();
    let q = section(&plate);
    let trace = |n, k, v| {
        q.aperture_trace(Bounds::CELL, Axis::X, 0., n, k, v)
            .unwrap()
    };
    for tiny in [1e-14, 1e-100, 1e-300] {
        // At the low face, τ ≤ 1/4 even at a vanishingly small speed.
        close(trace([1., 0., 0.], 0.25 * tiny, [-tiny, 0., 0.]), 0.25);
        close(trace([1., 0., 0.], -0.25 * tiny, [tiny, 0., 0.]), 0.75);
        let [old, new] = q
            .aperture_time_moments(
                Bounds::CELL,
                Axis::X,
                0.,
                [1., 0., 0.],
                0.25 * tiny,
                [-tiny, 0., 0.],
            )
            .unwrap();
        close(new, 1. / 32.);
        close(old, 7. / 32.);
        // A tiny tangential normal and tiny displacement projection
        // cancel exactly in the predicate y ≤ τ/2.
        close(trace([1., tiny, 0.], 0., [0., 0.5, 0.]), 0.25);
        close(trace([1., tiny, 0.], 0.25 * tiny, [-tiny, 1., 0.]), 0.25);
    }
    // A one-ulp initial gap at the high face closes after one sixth of
    // the step. The aperture itself is three quarters of the unit face.
    let n = [0.75_f64, 0., 0.];
    let k = n[0].next_down();
    let travel = [4. * f64::EPSILON, 0., 0.];
    close(
        q.aperture_trace(Bounds::CELL, Axis::X, 1., n, k, travel)
            .unwrap(),
        0.625,
    );
    assert_eq!(
        q.aperture_trace(Bounds::CELL, Axis::Z, 0., [1.; 3], 0., [f64::NAN; 3]),
        Err(Error::InsufficientPrecision)
    );
}

#[test]
fn arbitrary_signed_full_panel_travel_matches_a_truncated_unit_time_box() {
    let plate = leading_edge();
    let q = Shell::new(&plate, &Scale::new(&grid()).unwrap())
        .unwrap()
        .local([0; 3])
        .unwrap();
    let n = [-0.4, 0.8, 1.];
    for axis in Axis::ALL {
        let d = axis.index();
        let mut space_time = SUB;
        space_time.lo[d] = 0.;
        space_time.hi[d] = 1.;
        for at in [SUB.lo[d], SUB.hi[d]] {
            for direction in [-0.25, 0.25] {
                let travel = n.map(|x| x * direction);
                let mut plane = n;
                plane[d] = -dot(n, travel);
                for k in [-0.125, 0.125, 0.5, 0.875] {
                    let actual = q.aperture_trace(SUB, axis, at, n, k, travel).unwrap();
                    close(actual, box_under(space_time, plane, k - at * n[d]));
                }
            }
        }
    }
}

#[test]
fn a_phase_below_the_smallest_number_is_dry() {
    let plate = leading_edge();
    let query = section(&plate);
    let cell = Bounds::CELL;
    let corner = |k| {
        query
            .aperture_time_moments(cell, Axis::X, 1., [0., 1., 1.], k, [0.; 3])
            .unwrap()
    };
    // The wet triangle in the corner has the area k² / 2.
    let [start, end] = corner(1e-100);
    assert!((start + end) / 5e-201 > 0.99 && (start + end) / 5e-201 < 1.01);
    assert_eq!(corner(1e-156), [0.; 2]);
    // The wet tetrahedron has the volume k³ / 6.
    let volume = |k| query.clip_volume(cell, [1.; 3], k).unwrap();
    assert!((volume(1e-100) / (1e-300 / 6.) - 1.).abs() < 0.01);
    assert_eq!(volume(1e-103), 0.);
}
