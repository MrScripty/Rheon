//! Rows of regular faces against the strain by strain assembly.
use super::*;

const N: [usize; 3] = [90, 13, 11];

/// A repeatable value between 0 and 1.
fn noise(i: usize) -> f64 {
    let x = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((x ^ (x >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 11) as f64 / (1u64 << 53) as f64
}

fn scene(fraction: impl Fn([usize; 3], usize) -> f64, speed: impl Fn(usize) -> f64) -> State {
    scene_of(N, fraction, speed)
}

fn scene_of(
    n: [usize; 3],
    fraction: impl Fn([usize; 3], usize) -> f64,
    speed: impl Fn(usize) -> f64,
) -> State {
    let spacing = [0.125, 0.1, 0.15];
    let grid = GridGeometry::new(n.map(|n| n as u64), spacing, [0.; 3]).unwrap();
    let [low, high] = if n[2] == 4 {
        [0.22, 0.38]
    } else {
        [0.61, 1.04]
    };
    let mesh = cuboid([2.03, 0.52, low], [2.77, 0.81, high]);
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let material = |density, viscosity| MaterialProperties::new(density, viscosity).unwrap();
    let values = (0..grid.cell_len())
        .map(|i| {
            let p = coordinate(&grid, i);
            fraction(p, i)
        })
        .collect::<Vec<_>>();
    let mut state = State::new_with_solid(
        grid.clone(),
        MaterialPair::new(material(2., 0.25), material(0.1, 0.03)),
        &values,
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        64 << 20,
    )
    .unwrap();
    for axis in Axis::ALL {
        let [nx, ny, _] = grid.face_counts(axis);
        for i in 0..grid.face_len(axis) {
            let p = [i % nx, i / nx % ny, i / (nx * ny)];
            // The ends along x carry a prescribed speed.
            let end = axis == Axis::X && (p[0] == 0 || p[0] == n[0]);
            if end || state.face_active(axis, p) {
                state.velocity[axis.index()][i] = speed(3 * i + axis.index());
            }
        }
    }
    state
}

/// Compare both ways and return the share of forces that rows collected.
fn compare(state: &State) -> f64 {
    compare_with(state, None)
}

/// The same with a viscosity of its own in each voxel, if given.
fn compare_with(state: &State, eddies: Option<&dyn Fn(usize) -> f64>) -> f64 {
    let marks = Marks::new(state.cut_cell_geometry().unwrap()).unwrap();
    let run = |rows: bool| {
        let mut out = Workspace::new(state.geometry(), 64 << 20).unwrap();
        if let Some(eddies) = eddies {
            out.enable_body_wale(0.5, 0, 64 << 20).unwrap();
            let model = out.eddy.as_mut().unwrap();
            model.effective = (0..state.geometry().cell_len()).map(eddies).collect();
            model.inverse = model.effective.iter().map(|x| 1. / x).collect();
        }
        if rows {
            out.assemble_around_walls(state, &marks, &mut || false)
        } else {
            out.assemble_every_strain(state, Region::Whole, Some(&marks), &mut || false)
        }
        .unwrap();
        out
    };
    let [rows, strains] = [run(true), run(false)];
    for d in 0..3 {
        for (a, b) in [
            (&rows.ku[d], &strains.ku[d]),
            (&rows.row_bound[d], &strains.row_bound[d]),
        ] {
            // The sizes of wider voxels enter in a different order.
            let largest = b.iter().fold(0_f64, |m, b| m.max(b.abs()));
            let exact = state.stretch.is_none() && eddies.is_none();
            let error = if exact { 0. } else { 1e-13 };
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                let same = a.to_bits() == b.to_bits() || (a - b).abs() <= error * largest;
                assert!(same, "axis {d}, face {i}: {a} {b}");
            }
        }
    }
    let close = |a: f64, b: f64, error| assert!((a - b).abs() <= error * b.abs(), "{a} vs {b}");
    close(rows.dissipation, strains.dissipation, 1e-12);
    // Both are upper bounds. Rounding every term upwards adds a little more.
    close(rows.strain_work_scale, strains.strain_work_scale, 1e-10);
    assert_eq!(rows.prescribed_power, strains.prescribed_power);
    let map = crate::voxel_material::regular::Irregular::new(
        state,
        state.cut_cell_geometry().unwrap(),
        Some(marks.cells()),
    )
    .unwrap();
    let mut runs = Vec::new();
    let mut general = 0;
    let n = state.geometry().counts();
    for k in 0..n[2] {
        for j in 0..n[1] {
            map.faces(Axis::X, j, k, &mut runs);
            general += runs.iter().map(|r| r.1 - r.0).sum::<usize>();
        }
    }
    1. - general as f64 / state.geometry().face_len(Axis::X) as f64
}

#[test]
fn rows_of_one_fluid_match_every_bit() {
    let share = compare(&scene(|_, _| 1., |i| noise(i) - 0.5));
    assert!(share > 0.8, "{share}");
}

#[test]
fn rows_reach_closed_walls_but_not_open_ends() {
    // Rows must cover a tank of four layers.
    let speed = |i| noise(i) - 0.5;
    let mut state = scene_of([60, 13, 4], |_, _| 1., speed);
    let mut runs = Vec::new();
    let mut general = |state: &State, axis, j, k| {
        let cut = state.cut_cell_geometry().unwrap();
        let map = crate::voxel_material::regular::Irregular::new(state, cut, None).unwrap();
        map.faces(axis, j, k, &mut runs);
        runs.iter().map(|r| r.1 - r.0).sum::<usize>()
    };
    compare(&state);
    for k in 0..=4 {
        assert_eq!(general(&state, Axis::Z, 0, k), 2);
    }
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    state.open.0[2][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    });
    state.open.0[1][0] = Some(OpenFace::VelocityInlet {
        speed_m_s: 0.25,
        inflow,
    });
    state.velocity[1][..60].fill(0.25);
    compare(&state);
    assert_eq!(general(&state, Axis::Z, 0, 2), 2);
    assert_eq!(general(&state, Axis::Z, 0, 3), 60);
    assert_eq!(general(&state, Axis::Y, 1, 1), 60);
    assert_eq!(general(&state, Axis::Y, 2, 1), 2);
}

#[test]
fn rows_match_next_to_a_water_surface_and_a_drop() {
    let fraction = |[x, y, z]: [usize; 3], _| match y {
        _ if (40..44).contains(&x) && z > 6 => 0.3,
        0..5 => 1.,
        5 => 0.6,
        _ => 0.,
    };
    let share = compare(&scene(fraction, |i| noise(i) - 0.5));
    assert!(share > 0.3 && share < 0.8, "{share}");
    // Without any uniform voxels only the general way remains.
    let share = compare(&scene(|_, i| noise(i), |i| noise(i) - 0.5));
    assert_eq!(share, 0.);
}

#[test]
fn rows_match_for_fluid_at_rest_and_for_tiny_speeds() {
    compare(&scene(|_, _| 1., |_| 0.));
    // Squares of these strains underflow, products with a mass do not.
    let tiny = |i: usize| if i % 97 < 40 { 1e-170 * noise(i) } else { 0. };
    compare(&scene(|_, _| 1., tiny));
    let mixed = |i: usize| match i / 60 % 3 {
        0 => 1e-160 * noise(i),
        1 => -0.0,
        _ => noise(i),
    };
    compare(&scene(|_, _| 1., mixed));
}

#[test]
fn rows_match_beside_wider_voxels() {
    let wide = [[9, 31], [4, 3], [3, 2]];
    let mut state = scene(|_, _| 1., |i| noise(i) - 0.5);
    state.stretch = Some(crate::voxel_material::stretch::sample(&state.grid, wide));
    let share = compare(&state);
    assert!(share > 0.8, "{share}");
    let fraction = |[_, y, _]: [usize; 3], _| [1., 0.6, 0.][y.clamp(8, 10) - 8];
    let mut state = scene(fraction, |i| noise(i) - 0.5);
    state.stretch = Some(crate::voxel_material::stretch::sample(&state.grid, wide));
    compare(&state);
}

#[test]
fn rows_match_with_eddies_of_any_strength() {
    // Up to a thousand times the viscosity of the fluid.
    let eddies = |i: usize| 0.25 * (1. + 1000. * noise(7 * i).powi(4));
    let speed = |i| noise(i) - 0.5;
    let share = compare_with(&scene(|_, _| 1., speed), Some(&eddies));
    assert!(share > 0.8, "{share}");
    let mut state = scene(|_, _| 1., speed);
    let wide = [[9, 31], [4, 3], [3, 2]];
    state.stretch = Some(crate::voxel_material::stretch::sample(&state.grid, wide));
    compare_with(&state, Some(&eddies));
    // Numbers that need the checks of the general way.
    let mixed = |i: usize| match i / 60 % 3 {
        0 => 1e-160 * noise(i),
        1 => -0.0,
        _ => noise(i),
    };
    compare_with(&scene(|_, _| 1., mixed), Some(&eddies));
}

#[test]
fn a_linear_shear_flow_has_no_friction_force_in_uneven_voxels() {
    let mut state = scene(|_, _| 1., |_| 0.);
    let stretch = crate::voxel_material::stretch::sample(&state.grid, [[9, 31], [4, 3], [3, 2]]);
    let grid = state.geometry().clone();
    let center = |d: usize, i: usize| {
        let edge = |i: usize| {
            let widths = &stretch.widths(d)[..i];
            grid.spacing()[d] * widths.iter().sum::<f64>()
        };
        0.5 * (edge(i) + edge(i + 1))
    };
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, _] = grid.face_counts(axis);
        for i in 0..grid.face_len(axis) {
            let p = [i % nx, i / nx % ny, i / (nx * ny)];
            let [a, b] = [(d + 1) % 3, (d + 2) % 3];
            state.velocity[d][i] = 0.7 * center(a, p[a]) - 0.4 * center(b, p[b]);
        }
    }
    state.stretch = Some(stretch.clone());
    let marks = Marks::new(state.cut_cell_geometry().unwrap()).unwrap();
    let mut out = Workspace::new(&grid, 64 << 20).unwrap();
    out.assemble_around_walls(&state, &marks, &mut || false)
        .unwrap();
    let mut checked = 0;
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, _] = grid.face_counts(axis);
        for i in 0..grid.face_len(axis) {
            let p = [i % nx, i / nx % ny, i / (nx * ny)];
            let near = |q: [usize; 3]| (0..3).any(|a| q[a] < 2 || q[a] + 2 > N[a]);
            let body = p[0] > 13 && p[0] < 26 && p[1] > 2 && p[1] < 11;
            if near(p) || body {
                continue;
            }
            // Each strain alone is this large.
            let strain = stretch.dual(d, p);
            assert!(
                out.ku[d][i].abs() < 1e-13 * strain,
                "{axis:?} {p:?} {}",
                out.ku[d][i]
            );
            checked += 1;
        }
    }
    assert!(checked > 5000, "{checked}");
}
