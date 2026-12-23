//! Free stream through pressure ends. A closed bracket and both phases
//! translate together, so a horizontal interface must remain horizontal.
use super::*;
use rheon::mesh_import::{MeshPlacement, import_mesh};

const U: [f64; 3] = [0.185, 0.103, 0.24];
const DX: f64 = 0.1;
const HEIGHT: f64 = 4.875;
const DT: f64 = 0.05;

fn bracket(angle: f64) -> MovingCutTank {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let mut obj = import_mesh(&path, MeshPlacement::default()).unwrap();
    let (s, c) = angle.to_radians().sin_cos();
    for p in &mut obj.vertices {
        let (x, y) = (p[0] - 0.5, p[1] - 0.5);
        p[0] = 0.5 + c * x - s * y;
        p[1] = 0.5 + s * x + c * y;
    }
    let mesh =
        CollisionMesh::new(obj.vertices, obj.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([10; 3], [DX; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut physics = Physics {
        periodic_axes: [true, true, false],
        ..Physics::default()
    };
    physics.open_boundaries.0[2] = [1., 0.].map(|liquid_fraction| {
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction,
                temperature_kelvin: 293.15,
            },
        })
    });
    let f = (0..grid.cell_len())
        .map(|i| (HEIGHT - (i / 100) as f64).clamp(0., 1.))
        .collect::<Vec<_>>();
    let sim = Simulation::new_with_cut_cells(
        grid,
        MaterialPair::water_air(),
        &f,
        config(),
        physics,
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    let mut tank = MovingCutTank::new(sim).unwrap();
    let tag = f
        .iter()
        .zip(cut.fluid_volumes())
        .map(|(&a, &v)| if v > 0. { 1. - a } else { 0. })
        .collect::<Vec<_>>();
    tank.enable_gas_tag(&tag, [[0.; 2], [0.; 2], [0., 1.]])
        .unwrap();
    tank
}

#[test]
fn oblique_bracket_keeps_transverse_flow_from_draining_the_normal_slab() {
    // The plane crosses the prismatic portion of the bracket, so
    // liquid and fluid volumes have exactly the same horizontal factor.
    let submerged = (0.58 * 0.21 + 0.37 * 0.21) * (HEIGHT * DX - 0.28);
    for angle in [2., 89.] {
        let mut tank = bracket(angle);
        let mut wall = RigidWallVelocity {
            translation_m_s: U,
            ..REST
        };
        tank.initialize_velocity(wall, |axis, _| match axis {
            Axis::X => U[0],
            Axis::Y => U[1],
            Axis::Z => U[2],
        })
        .unwrap();
        let mut changes = [0; 2];
        let mut retries = 0;
        for k in 1..=8 {
            let sample = k as f64 * DT;
            // At 89 degrees, one corner cell closes completely before
            // its bottom opens. Keep the same physical samples and also
            // check every accepted intermediate pose.
            while tank.state().time() + 1e-14 < sample {
                let r = tank
                    .step_up_to(sample - tank.state().time(), |_| wall, |_| false)
                    .unwrap();
                assert!(r.time <= sample + 1e-14 && r.dt > 0.);
                if r.retries > 0 {
                    assert_eq!((angle, k, r.retries), (89., 2, 1));
                    assert!((r.time - 0.075).abs() < 1e-14);
                    assert_eq!(tank.last_report().unwrap().retries, r.retries);
                    retries += r.retries;
                }
                wall.pivot_m = U.map(|u| 0.5 + r.time * u);
                changes[0] += r.transport.new_fluid_cells;
                changes[1] += r.transport.new_dry_cells;
                let state = tank.state();
                let cut = state.cut_cell_geometry().unwrap();
                let height = HEIGHT + U[2] * r.time / DX;
                assert!((r.transport.phase_volumes[0] - (height * DX - submerged)).abs() < 1e-9);
                assert!(
                    r.cumulative_phase_errors_m3
                        .into_iter()
                        .all(|e| e.abs() < 1e-12)
                );
                for (axis, u) in AXES.into_iter().zip(U) {
                    for (&speed, &area) in state.velocity(axis).iter().zip(cut.open_areas(axis)) {
                        let expected = if area > 0. { u } else { 0. };
                        assert!((speed - expected).abs() < 1e-9);
                    }
                }
                let mut l1 = 0.;
                let mut leaked = 0.;
                let tag = tank.tagged_gas_fraction().unwrap();
                for (i, (&v, &a)) in cut
                    .fluid_volumes()
                    .iter()
                    .zip(state.liquid_fraction())
                    .enumerate()
                {
                    let expected = (height - (i / 100) as f64).clamp(0., 1.);
                    let error = v * (a - expected).abs();
                    l1 += error;
                    if expected == 0. || expected == 1. {
                        leaked += error;
                    }
                    assert!((tag[i] - if v > 0. { 1. - a } else { 0. }).abs() < 1e-12);
                }
                // The front reaches 4.995 cells after one step. Far from
                // the bracket, the layer directly above z=0.5 m is still dry.
                if k == 1 && (r.time - sample).abs() < 1e-14 {
                    assert!(state.liquid_fraction()[500] < 1e-12);
                    assert!(l1 < 0.12 * DX.powi(3), "{angle}° step {k} L1 {l1}");
                }
                assert!(l1 < 0.18 * DX.powi(3), "{angle}° step {k} L1 {l1}");
                assert!(
                    leaked < 0.05 * DX.powi(3),
                    "{angle}° step {k} leakage {leaked}"
                );
            }
            assert!((tank.state().time() - sample).abs() < 1e-14);
        }
        assert_eq!(retries, usize::from(angle == 89.));
        assert!(changes.into_iter().all(|n| n > 0));
    }
}
