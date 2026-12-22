//! A moving wall displaces each pocket separately even when its velocity
//! contributions at the Cartesian cell happen to cancel.
use super::*;

// The motion increases the blade angle in the x-z plane. Integrating this
// affine field on a plane needs only the first moments of that plane.
fn source(omega: f64, [x, _, z]: [f64; 3], [a, _, c]: [f64; 3]) -> f64 {
    omega * ((x - 0.4) * c - (z - 0.4) * a)
}

// For a zero predictor and no flow through the tank ends, pressure work
// must equal the quadratic norm of velocity on the real hydraulic edges.
fn metric(
    st: &State,
    cut: &CutCellGeometry,
    geo: &FragmentGeometry,
    out: &FragmentProjection<'_>,
) -> f64 {
    let grid = cut.geometry();
    let mut work = 0.;
    let mut replaced = Axis::ALL.map(|axis| vec![false; grid.face_len(axis)]);
    let density = |a, b| 0.5 * (st.density(a).unwrap() + st.density(b).unwrap());
    for (f, flow) in geo.faces().iter().zip(&out.patches) {
        replaced[f.axis.index()][f.face] = true;
        if f.area_m2 > 0. {
            work += density(f.low.cell, f.high.cell) * H * f.area_m2 * flow.velocity_m_s.powi(2);
        } else {
            assert_eq!(flow.rate_m3_s, 0.);
        }
    }
    for i in 0..grid.cell_len() {
        for axis in Axis::ALL {
            let d = axis.index();
            let mut p = coordinate(grid, i);
            p[d] += 1;
            if p[d] == grid.counts()[d] {
                continue;
            }
            let f = grid.face_unchecked(axis, p);
            let area = cut.open_areas(axis)[f];
            if area > 0. && !replaced[d][f] {
                work +=
                    density(i, grid.cell_unchecked(p)) * H * area * out.base.velocity[d][f].powi(2);
            }
        }
    }
    work
}

fn rotating(cut: &CutCellGeometry, pose: usize) -> (f64, f64) {
    let st = state(cut);
    let layout = FragmentLayout::new(&[cut], LIMIT).unwrap();
    let geo = layout.at(cut, LIMIT).unwrap();
    assert!(!geo.cells().is_empty() && geo.cells().iter().all(|r| r.is_split));
    let fractions: Vec<_> = geo
        .cells()
        .iter()
        .map(|r| blade_values([st.liquid_fraction[r.cell]; 2]))
        .collect();
    let speed = vec![0.; geo.faces().len() + geo.links().len()];
    let data = input(&geo, &geo, &fractions, &speed);
    let omega = FRAC_PI_4 * TAU * (pose as f64 * DT * TAU).sin();
    let mut wall = STILL;
    wall.angular_velocity_rad_s[1] = -omega;
    let mut ws =
        MaterialProjectionWorkspace::new_with_backend(&st, LIMIT, PressureBackend::Multigrid)
            .unwrap();
    let out = ws
        .project_fragment_wall(&st, data, Walls(&[wall]), DT, SETTINGS, || false)
        .unwrap();

    let mut work = 0.;
    for w in cut.walls() {
        if !geo.cells().iter().any(|r| r.cell == w.cell) {
            work += DT * out.base.pressure[w.cell] * source(omega, w.centroid_m, w.area_vector_m2);
        }
    }
    let mut max_jump = 0f64;
    let mut max_error = 0f64;
    for (i, r) in geo.cells().iter().enumerate() {
        assert_eq!(geo.links()[i].area_m2, 0.);
        assert_eq!(out.patches[geo.faces().len() + i].rate_m3_s, 0.);
        let [p, q, ..] = out.pressure[i];
        max_jump = max_jump.max((p - q).abs());
        for part in 0..r.parts {
            let owner = FragmentOwner { cell: r.cell, part };
            let displacement: f64 = geo
                .walls()
                .iter()
                .filter(|w| w.owner == owner)
                .map(|w| source(omega, w.centroid_m, w.area_vector_m2))
                .sum();
            let net = outgoing(&geo, &out.patches, owner);
            max_error = max_error.max((net - displacement).abs() / r.volume_m3[part]);
            work += DT * out.pressure[i][part] * displacement;
        }
    }
    let norm = metric(&st, cut, &geo, &out);
    eprintln!(
        "pose {pose}, error {max_error:e} /s, jump {max_jump:e} Pa, work {work:e} J, norm {norm:e} J"
    );
    assert!(max_jump > 1. && max_error <= SETTINGS.divergence_limit);
    assert!(work > 0. && (work - norm).abs() < 1e-9 * work);
    (max_jump, work)
}

#[test]
fn sealed_rotating_blade_obeys_each_wall_and_pressure_work() {
    rotating(&blade(20), 20);
    // At 48 both blade ends split a column. At 53 the smaller tip
    // pocket occupies less than a millionth of a Cartesian voxel.
    let grid = GridGeometry::at_cell_density([20, 12, 20], 60, [22. * H, 0., 22. * H]).unwrap();
    for pose in [48, 53] {
        rotating(&blade_on(&grid, pose), pose);
    }
}

#[test]
fn sealed_endpoint_measures_displacement_on_the_wet_sliver() {
    // At 0.28125 s the solid occupies all but 5.36e-8 of these cells.
    // Subtracting two nearly full blocked-face rates loses the small
    // displacement that the pressure correction must actually reproduce.
    let grid = GridGeometry::at_cell_density([20, 12, 20], 60, [22. * H, 0., 22. * H]).unwrap();
    let time = 0.28125;
    let radians = FRAC_PI_4 * (1. - (time * TAU).cos());
    let cut = blade_at(&grid, radians);
    let st = state(&cut);
    let geo = FragmentLayout::new(&[&cut], LIMIT)
        .unwrap()
        .at(&cut, LIMIT)
        .unwrap();
    assert!(geo.cells().is_empty());
    let data = input(&geo, &geo, &[], &[]);
    let omega = FRAC_PI_4 * TAU * (time * TAU).sin();
    let mut wall = STILL;
    wall.angular_velocity_rad_s[1] = -omega;
    let settings = PressureSettings {
        divergence_limit: 1e-8,
        ..SETTINGS
    };
    let mut ws =
        MaterialProjectionWorkspace::new_with_backend(&st, LIMIT, PressureBackend::Multigrid)
            .unwrap();
    let out = ws
        .project_fragment_wall(&st, data, Walls(&[wall]), DT / 2., settings, || false)
        .unwrap();
    for y in 2..9 {
        let point = [6, y, 9];
        let cell = grid.cell_unchecked(point);
        let v = cut.fluid_volumes()[cell];
        assert!((2.48e-13..2.49e-13).contains(&v));
        let displaced: f64 = cut
            .walls()
            .iter()
            .filter(|w| w.cell == cell)
            .map(|w| source(omega, w.centroid_m, w.area_vector_m2))
            .sum();
        let flux: f64 = Axis::ALL
            .into_iter()
            .map(|axis| {
                let d = axis.index();
                let mut end = point;
                end[d] += 1;
                let rate = |p| out.base.rates[d][grid.face_unchecked(axis, p)];
                rate(end) - rate(point)
            })
            .sum();
        assert!((flux - displaced).abs() / v < settings.divergence_limit);
    }
}

#[test]
#[ignore = "full 60/m demonstration tank"]
fn demonstration_blade_matches_independent_direct_fragment_solve() {
    // Reference uses the complement of the four analytic blade half-planes
    // extruded from y=0.02 to 0.16 m. Integrate rigid flux on each wet
    // Cartesian aperture instead of on triangle walls. Pin one pressure and
    // solve the 41,332 wet controls and 119,874 links directly by sparse LU,
    // without merging the two pressures or reducing the system.
    let grid = GridGeometry::at_cell_density([48, 18, 48], 60, [0.; 3]).unwrap();
    let (jump, work) = rotating(&blade_on(&grid, 20), 20);
    assert!((jump - 3130.544105265832).abs() < 1e-5);
    assert!((work - 0.10289051705966475).abs() < 1e-10);
}
