//! Tilted planes truncate three or four nonadjacent corners of a solid cube.
//! Each exposed tetrahedron has its own pressure and phase inventory.
use super::*;

const CELL: usize = 219; // [3,3,3] in the 8³ grid
const CENTER: [f64; 3] = [3.5 * H; 3];
const CORNERS: [(usize, f64); 4] = [(7, 0.25), (2, 0.375), (1, 0.3125), (4, 0.1875)];

fn signs(corner: usize) -> [f64; 3] {
    std::array::from_fn(|d| if corner & (1 << d) == 0 { -1. } else { 1. })
}

fn clipped_cube(cuts: &[(usize, f64)]) -> CollisionMesh {
    // The uncut cube extends a quarter cell beyond each face. Cutting
    // a corner at equal distances r+3/4 along its three incident edges
    // removes a tetrahedron with leg r inside the central voxel.
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let mut nodes = [[0usize; 3]; 8];
    for (i, indices) in nodes.iter_mut().enumerate() {
        let n = signs(i);
        let x: [f64; 3] = std::array::from_fn(|d| CENTER[d] + 0.75 * H * n[d]);
        if let Some(&(_, r)) = cuts.iter().find(|&&(j, _)| j == i) {
            for d in 0..3 {
                let mut tip = x;
                tip[d] -= (r + 0.75) * H * n[d];
                indices[d] = vertices.len();
                vertices.push(tip);
            }
            // The selected corners all have an odd number of high bits.
            triangles.push(*indices);
        } else {
            indices.fill(vertices.len());
            vertices.push(x);
        }
    }
    for face in [
        [0usize, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ] {
        let mut rim = Vec::new();
        for (j, &i) in face.iter().enumerate() {
            for k in [(j + 3) % 4, (j + 1) % 4] {
                let axis = (i ^ face[k]).trailing_zeros() as usize;
                rim.push(nodes[i][axis]);
            }
        }
        rim.dedup();
        for edge in rim[1..].windows(2) {
            triangles.push([rim[0], edge[0], edge[1]]);
        }
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

fn tank(cuts: &[(usize, f64)], open: bool, phase: f64) -> MovingCutTank {
    let mut physics = Physics::default();
    if open {
        physics.open_boundaries.0[0] = [Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 0.,
                temperature_kelvin: 293.15,
            },
        }); 2];
    }
    MovingCutTank::new_with_fragmented_shell(
        grid(),
        MaterialPair::water_air(),
        &[phase; 512],
        config(),
        physics,
        PressureBackend::Cpu,
        &clipped_cube(cuts),
    )
    .unwrap()
}

fn corner(q: [f64; 3]) -> usize {
    (0..3).map(|d| usize::from(q[d] > CENTER[d]) << d).sum()
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-10,
        "{actual:e} != {expected:e}"
    );
}

fn check_pose(tank: &MovingCutTank, cuts: &[(usize, f64)], u: f64, omega: f64, time: f64) {
    let (s, c) = (omega * time).sin_cos();
    let shift = u * time;
    let cut = tank.state().cut_cell_geometry().unwrap();
    let parts: Vec<_> = tank.fragments().filter(|p| p.cell == CELL).collect();
    let mut active = 0;
    let mut wet = 0.;
    let mut pressure_integral = 0.;
    for &(i, r) in cuts {
        let part = parts.iter().find(|p| corner(p.centroid_m) == i);
        let signs = signs(i);
        let [x, y, z] = signs;
        // A rotated plane n·(q−pivot)=(1.5−r)H cuts the three incident
        // edges at gap / |n[d]| from the corner, for this small motion.
        let n = [c * x - s * y, s * x + c * y, z];
        let gap = H * (r + c - 1.) - n[0] * shift;
        if gap <= 0. {
            assert!(part.is_none(), "dry corner {i} has a wet control");
            continue;
        }
        active += 1;
        let p = part.unwrap_or_else(|| panic!("missing wet corner {i}"));
        let id = (CELL, p.part);
        let leg = n.map(|a| gap / a.abs());
        assert!(leg.iter().all(|&x| x > 0. && x < 0.5 * H));
        let volume = leg.iter().product::<f64>() / 6.;
        wet += volume;
        if let Some(pressure) = p.pressure_pa {
            pressure_integral += pressure * volume;
        }
        close(p.volume_m3 / volume, 1.);
        let mut flux = 0.;
        let mut faces = [false; 3];
        for f in tank
            .fragment_apertures()
            .filter(|f| f.low == id || f.high == id)
        {
            let d = AXES.iter().position(|&axis| axis == f.axis).unwrap();
            assert!(!faces[d]);
            faces[d] = true;
            assert_eq!(f.low == id, signs[d] > 0.);
            let area = leg[(d + 1) % 3] * leg[(d + 2) % 3] / 2.;
            close(f.area_m2 / area, 1.);
            let centroid: [f64; 3] = std::array::from_fn(|j| {
                let inward = if j == d { 0. } else { leg[j] / 3. };
                CENTER[j] + signs[j] * (0.5 * H - inward)
            });
            for (a, b) in f.centroid_m.into_iter().zip(centroid) {
                close(a, b);
            }
            // The rigid extension through the fluid is divergence-free.
            // Each triangular opening integrates its affine normal speed
            // exactly at the centroid. Subtract to cancel the unknown wall flux.
            let rigid = [
                u - omega * (centroid[1] - CENTER[1]),
                omega * (centroid[0] - CENTER[0] - shift),
                0.,
            ];
            if omega == 0. {
                close(f.velocity_m_s, rigid[d]);
            }
            flux += signs[d] * area * (f.velocity_m_s - rigid[d]);
        }
        assert_eq!(faces, [true; 3]);
        assert!(
            (flux / volume).abs() < 1e-7,
            "pocket {i} divergence {}",
            flux / volume
        );
        for d in 0..3 {
            close(
                p.centroid_m[d],
                CENTER[d] + signs[d] * (0.5 * H - leg[d] / 4.),
            );
        }
    }
    assert_eq!(parts.len(), active);
    close(cut.fluid_volumes()[CELL] / wet, 1.);
    if let Some(pressure) = tank.state().pressure() {
        close(pressure[CELL], pressure_integral / wet);
    }
}

#[test]
fn stationary_and_translating_pockets_keep_separate_phases() {
    for cuts in [&CORNERS[..3], &CORNERS[..]] {
        for u in [0., 0.0625, -0.0625] {
            translate(cuts, u);
        }
    }
}

#[test]
fn a_third_or_fourth_pocket_appears_or_empties_mid_step() {
    // The low-X plane crosses corner 2 halfway through a 1/32-cell
    // translation. It opens to air or exports its entire water inventory.
    for u in [H, -H] {
        let mut cuts = CORNERS;
        cuts[1].1 = -u.signum() / 64.;
        translate(&cuts[..3], u);
        translate(&cuts, u);
    }
}

fn translate(cuts: &[(usize, f64)], u: f64) {
    let mut tank = tank(cuts, u != 0., 0.);
    let (filled, radius) = cuts[usize::from(u < 0.)];
    tank.initialize_fragment_fractions(|p| {
        f64::from(p.cell == CELL && corner(p.centroid_m) == filled)
    })
    .unwrap();
    let wall = RigidWallVelocity {
        translation_m_s: [u, 0., 0.],
        pivot_m: CENTER,
        ..REST
    };
    let start = tank
        .initialize_velocity(wall, |a, _| if a == Axis::X { u } else { 0. })
        .unwrap();
    assert!(start.actual_divergence_max < 1e-7);
    check_pose(&tank, cuts, u, 0., 0.);
    let stock = (radius * H).powi(3) / 6.;
    let result = tank.step(1. / 32., wall, |_| false).unwrap();
    assert!(result.sweep_projection.actual_divergence_max < 1e-7);
    assert!(result.projection.actual_divergence_max < 1e-7);
    assert!(
        result
            .cumulative_phase_errors_m3
            .iter()
            .all(|v| v.abs() < 1e-13)
    );
    close(result.transport.phase_volumes[0] / stock, 1.);
    let t = result.time;
    check_pose(&tank, cuts, u, 0., t);
    for p in tank.fragments().filter(|p| p.cell == CELL) {
        close(p.liquid_fraction, f64::from(corner(p.centroid_m) == filled));
        assert!(p.pressure_pa.unwrap().is_finite());
    }
    // Only one X-directed face of the wet tetrahedron exports water.
    // Its exact decrease must appear in the adjoining Cartesian cell.
    let remaining = (radius * H - u.abs() * t).max(0.).powi(3) / 6.;
    let receiver = if u < 0. { CELL - 1 } else { CELL + 1 };
    let state = tank.state();
    let volume = state.cut_cell_geometry().unwrap().fluid_volumes();
    for (i, &a) in state.liquid_fraction().iter().enumerate() {
        let want = if i == CELL {
            remaining
        } else if i == receiver {
            stock - remaining
        } else {
            0.
        };
        close(a * volume[i] / stock, want / stock);
    }
}

#[test]
fn rotating_pockets_balance_their_own_wall_flux() {
    for cuts in [&CORNERS[..3], &CORNERS[..]] {
        rotate(cuts);
    }
}

fn rotate(cuts: &[(usize, f64)]) {
    let mut tank = tank(cuts, false, 0.375);
    let u = 0.025;
    let omega = 0.3;
    let mut wall = RigidWallVelocity {
        translation_m_s: [u, 0., 0.],
        angular_velocity_rad_s: [0., 0., omega],
        pivot_m: CENTER,
    };
    let start = tank.initialize_velocity(wall, |_, _| 0.).unwrap();
    assert!(start.actual_divergence_max < 1e-7);
    check_pose(&tank, cuts, u, omega, 0.);
    for _ in 0..3 {
        let r = tank.step(1. / 128., wall, |_| false).unwrap();
        assert!(r.sweep_projection.actual_divergence_max < 1e-7);
        assert!(r.projection.actual_divergence_max < 1e-7);
        assert!(r.cumulative_phase_errors_m3.iter().all(|v| v.abs() < 1e-13));
        check_pose(&tank, cuts, u, omega, r.time);
        let mut pressure = Vec::new();
        for p in tank.fragments().filter(|p| p.cell == CELL) {
            close(p.liquid_fraction, 0.375);
            pressure.push(p.pressure_pa.unwrap());
        }
        pressure.sort_by(f64::total_cmp);
        assert!(
            pressure.windows(2).all(|w| w[1] - w[0] > 1e-8),
            "{pressure:?}"
        );
        wall.pivot_m[0] = CENTER[0] + u * r.time;
    }
}
