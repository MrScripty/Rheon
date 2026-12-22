//! In voxel (3,3,3) the first wet slot enters through −X. The
//! solid closes it completely at t = 1/8 s before a new, dry slot
//! enters through −Y. Neither pair of opposite faces swaps openings.
use super::*;
fn notched() -> CollisionMesh {
    let ring = [
        [1.5, 1.5],
        [3.5, 1.5],
        [3.5, 2.875],
        [3.75, 2.875],
        [3.75, 1.5],
        [6.5, 1.5],
        [6.5, 6.5],
        [1.5, 6.5],
        [1.5, 3.625],
        [3.125, 3.625],
        [3.125, 3.375],
        [1.5, 3.375],
    ];
    let vertices = [1.5, 6.5]
        .into_iter()
        .flat_map(|z| ring.map(|[x, y]| [x * H, y * H, z * H]))
        .collect();
    let n = ring.len();
    let mut triangles = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    for [i, j, k] in [
        [0, 1, 2],
        [0, 2, 10],
        [0, 10, 11],
        [3, 4, 5],
        [3, 5, 6],
        [2, 3, 6],
        [2, 6, 10],
        [10, 6, 9],
        [9, 6, 7],
        [9, 7, 8],
    ] {
        triangles.extend([[i, k, j], [i + n, j + n, k + n]]);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

fn run_case(steps: usize, materials: MaterialPair) {
    let mut physics = Physics::default();
    let mut initial = [0.; 512];
    for k in 2..6 {
        initial[3 + 8 * 3 + 64 * k] = 1.;
    }
    physics.open_boundaries.0 = [[Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 293.15,
        },
    }); 2]; 3];
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid(),
        materials,
        &initial,
        config(),
        physics,
        PressureBackend::Cpu,
        &notched(),
    )
    .unwrap();
    assert!(tank.fragments().all(|q| q.cell != 219));
    let mut wall = RigidWallVelocity {
        translation_m_s: [-H, H, 0.],
        ..REST
    };
    tank.initialize_velocity(wall, |a, _| match a {
        Axis::X => -H,
        Axis::Y => H,
        Axis::Z => 0.,
    })
    .unwrap();
    let dt = 0.25 / steps as f64;
    for _ in 0..steps {
        let r = tank.step(dt, wall, |_| false).unwrap();
        wall.pivot_m[0] -= H * dt;
        wall.pivot_m[1] += H * dt;
        let st = tank.state();
        let cut = st.cut_cell_geometry().unwrap();
        assert!(r.cumulative_phase_errors_m3.iter().all(|e| e.abs() < 1e-12));
        for k in 2..6 {
            let cell = 3 + 8 * 3 + 64 * k;
            let v = cut.fluid_volumes()[cell] / H.powi(3);
            assert!((v - (0.125 - r.time).abs() * 0.25).abs() < 1e-12);
            assert!(
                st.liquid_fraction()[cell].abs() < 1e-12,
                "t={} voxel {cell}",
                r.time
            );
        }
    }
    assert!(tank.fragments().all(|q| q.cell != 219));
}

#[test]
fn revealing_a_second_slot_does_not_import_water_from_the_first() {
    let pair = MaterialPair::water_air();
    let inviscid = |density| rheon::voxel_material::MaterialProperties::new(density, 0.).unwrap();
    let materials = MaterialPair::new(
        inviscid(pair.liquid().density()),
        inviscid(pair.gas().density()),
    );
    for steps in [2, 1] {
        run_case(steps, materials);
        run_case(steps, pair);
    }
}
