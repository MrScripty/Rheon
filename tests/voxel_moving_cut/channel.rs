//! Check a diagonal plate moving by 1/32 of a cell in Y.
//! The two channels have no material exchange anywhere in the target voxel.
use super::*;
const TARGET: usize = 86; // (2,2,2)
fn plate(c: f64) -> CollisionMesh {
    let vertices = (0..8)
        .map(|i| {
            let x = [1.5, 3.5][i & 1];
            let z = [1.5, 3.5][(i >> 2) & 1];
            let y = 2. + c + 0.5 * (x - 2.) + 0.375 * ((i >> 1) & 1) as f64;
            [x * H, y * H, z * H]
        })
        .collect();
    let faces = vec![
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
    ];
    CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid).unwrap()
}
fn upper(q: [f64; 3], c: f64) -> bool {
    q[1] / H > 2. + c + 0.5 * (q[0] / H - 2.) + 0.1875
}
fn lift(c: f64, shear: bool) -> Result<(), Error> {
    let grid = GridGeometry::new([6; 3], [H; 3], [0.; 3]).unwrap();
    let mut physics = Physics::default();
    physics.open_boundaries.0[1] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 293.15,
        },
    }); 2];
    let a = [0.; 216];
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid,
        MaterialPair::water_air(),
        &a,
        config(),
        physics,
        PressureBackend::Cpu,
        &plate(c),
    )?;
    tank.initialize_fragment_fractions(|p| f64::from(p.cell == TARGET && upper(p.centroid_m, c)))?;
    let wall = RigidWallVelocity {
        translation_m_s: [0., H, 0.],
        ..REST
    };
    tank.initialize_velocity(wall, |axis, q| {
        if shear {
            let [x, y, z] = q.map(|x| x as f64 - 2.5);
            match axis {
                Axis::X => 0.025 * (y + z),
                Axis::Y => -0.02 * x + 0.01 * z,
                Axis::Z => 0.017 * (x - y),
            }
        } else if axis == Axis::Y {
            H
        } else {
            0.
        }
    })?;

    let report = tank.step(1. / 32., wall, |_| false)?;
    let end = c + report.time;
    assert!(
        report
            .cumulative_phase_errors_m3
            .iter()
            .all(|x| x.abs() < 1e-13)
    );
    let mut water = [0.; 2];
    let mut volumes = [0.; 2];
    for p in tank.fragments().filter(|p| p.cell == TARGET) {
        let side = usize::from(upper(p.centroid_m, end));
        volumes[side] += p.volume_m3 / H.powi(3);
        water[side] += p.liquid_fraction * p.volume_m3 / H.powi(3);
    }
    // In target local coordinates the top surface is
    // y = end + 3/8 + x/2, while the bottom intersects y=0.
    let above = 1. - end - 0.375 - 0.25;
    let below = (0.5 + end).powi(2);
    assert!((volumes[0] - below).abs() < 1e-12 && (volumes[1] - above).abs() < 1e-12);
    // The only initial source is in this voxel above the plate. No
    // adjacent donor below the plate has any water to send back.
    assert!(
        water[0].abs() < 1e-12,
        "c={c} shear={shear}, wrong-side volume {:?} voxels",
        water[0]
    );
    if !shear {
        assert!((water[1] - above).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn rising_plate_preserves_two_separate_channels() {
    for c in [-0.3125, -0.25] {
        lift(c, false).unwrap();
    }
}

#[test]
fn projected_shear_preserves_two_separate_channels() {
    for c in [-0.3125, -0.25] {
        lift(c, true).unwrap();
    }
}
