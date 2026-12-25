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
    let wall = RigidWallVelocity {
        translation_m_s: [0.3, -0.2, 0.1],
        angular_velocity_rad_s: [0.4, 0.1, -0.7],
        ..REST
    };
    let walls = [wall];
    let walls = crate::voxel_material::moving::Walls(&walls);
    let run = |rows: bool| {
        let mut out = Workspace::new(state.geometry(), 64 << 20).unwrap();
        if rows {
            out.assemble_around_walls(state, walls, &mut || false)
        } else {
            out.assemble_every_strain(state, Region::Whole, Some(walls), &mut || false)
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
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                assert_eq!(a.to_bits(), b.to_bits(), "axis {d}, face {i}: {a} {b}");
            }
        }
    }
    let close = |a: f64, b: f64, error| assert!((a - b).abs() <= error * b.abs(), "{a} vs {b}");
    close(rows.dissipation, strains.dissipation, 1e-12);
    // Both are upper bounds. Rounding every term upwards adds a little more.
    close(rows.strain_work_scale, strains.strain_work_scale, 1e-10);
    assert_eq!(rows.prescribed_power, strains.prescribed_power);
    assert_eq!(rows.wall_reaction, strains.wall_reaction);
    let map =
        crate::voxel_material::regular::Irregular::new(state, state.cut_cell_geometry().unwrap())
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
        let map = crate::voxel_material::regular::Irregular::new(state, cut).unwrap();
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
