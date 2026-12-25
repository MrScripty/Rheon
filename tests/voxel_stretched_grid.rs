//! Tanks whose voxels grow towards the outer walls.
use rheon::voxel_material::{
    CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
    OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
    VoxelMaterialError, VoxelMaterialPhysics,
};
use rheon::{Axis, CollisionMesh, MeshPolicy, PressureSettings};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: f64 = 0.125;
const STILL: RigidWallVelocity = RigidWallVelocity::STATIONARY;

fn octahedron(center: [f64; 3], radius: f64) -> CollisionMesh {
    let vertices = (0..6)
        .map(|i| {
            let mut p = center;
            p[i / 2] += if i % 2 == 0 { radius } else { -radius };
            p
        })
        .collect();
    let faces = (0..8_usize)
        .map(|octant| {
            let [a, b, c] = [octant & 1, 2 + (octant >> 1 & 1), 4 + (octant >> 2)];
            if octant.count_ones() % 2 == 0 {
                [a, b, c]
            } else {
                [a, c, b]
            }
        })
        .collect();
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn grid() -> StretchedGrid {
    let core = [[0., 2.], [0., 1.75], [0., 1.5]];
    let domain = [[-1.5, 5.], [-2., 3.], [-1., 2.75]];
    StretchedGrid::new(H, core, domain, 1.25).unwrap()
}

fn setup(
    grid: &StretchedGrid,
    center: [f64; 3],
    gravity: [f64; 3],
    physics: VoxelMaterialPhysics<'_>,
    initial: &[f64],
    backend: PressureBackend,
) -> Result<MovingCutTank, VoxelMaterialError> {
    let material = |density, viscosity| MaterialProperties::new(density, viscosity).unwrap();
    MovingCutTank::new_stretched(
        grid,
        MaterialPair::new(material(1000., 2.), material(1.2, 0.01)),
        initial,
        VoxelMaterialConfig {
            gravity,
            pressure: PressureSettings {
                relative_residual: 1e-12,
                absolute_residual: 1e-14,
                divergence_limit: 1e-9,
                max_iterations: 2000,
            },
            memory_limit: 1 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&octahedron(center, 0.31)],
            crossed: Default::default(),
        },
    )
}

fn stream(speed_m_s: f64) -> VoxelMaterialPhysics<'static> {
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet { speed_m_s, inflow }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    physics
}

fn drift(backend: PressureBackend) {
    let grid = grid();
    let speed = 0.5;
    let mut center = [0.86, 0.91, 0.77];
    let initial = vec![1.; grid.cell_len()];
    let mut tank = setup(&grid, center, [0.; 3], stream(speed), &initial, backend).unwrap();
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)
        .unwrap();
    let wall = |center: [f64; 3]| RigidWallVelocity {
        translation_m_s: [speed, 0., 0.],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: center,
    };
    let x = |axis: Axis| if axis == Axis::X { speed } else { 0. };
    tank.initialize_velocity(wall(center), |axis, _| x(axis))
        .unwrap();
    for _ in 0..6 {
        let report = tank.step_up_to(0.05, |_| wall(center), |_| false).unwrap();
        center[0] += speed * report.dt;
        for axis in AXES {
            let open = tank.state().cut_cell_geometry().unwrap().open_areas(axis);
            for (i, (u, a)) in tank.state().velocity(axis).iter().zip(open).enumerate() {
                assert!(*a == 0. || (u - x(axis)).abs() < 1e-7, "{axis:?} {i} {u}");
            }
        }
        let load = tank.body_loads()[0].total();
        assert!(load.force_n.iter().all(|f| f.abs() < 1e-3), "{load:?}");
        // Everything that flows in leaves again.
        let exchange = report.transport.open_exchange[0];
        let expected = speed * report.dt * 5. * 3.75;
        for volume in [exchange[0].volume_in_m3[0], exchange[1].volume_out_m3[0]] {
            assert!((volume - expected).abs() < 1e-8, "{volume} {expected}");
        }
        let total = report.transport.phase_volumes[0];
        let solid = tank.state().cut_cell_geometry().unwrap();
        let expected = 6.5 * 5. * 3.75 - solid.solid_volume_m3();
        assert!((total - expected).abs() < 1e-9, "{total} {expected}");
    }
}

#[test]
fn a_body_that_drifts_with_a_stream_leaves_it_uniform() {
    drift(PressureBackend::Multigrid);
}

#[test]
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[ignore = "needs a GPU"]
fn a_body_that_drifts_with_a_stream_leaves_it_uniform_on_the_gpu() {
    drift(PressureBackend::CudaMultigrid);
}

#[test]
fn water_with_a_flat_surface_stays_at_rest() {
    let grid = grid();
    let initial = vec![0.; grid.cell_len()];
    // One surface inside the core and one among the wider voxels.
    for level in [0.3, 2.2] {
        let physics = VoxelMaterialPhysics::default();
        let gravity = [0., -9.81, 0.];
        let backend = PressureBackend::Multigrid;
        let mut tank = setup(
            &grid,
            [0.86, 0.91, 0.77],
            gravity,
            physics,
            &initial,
            backend,
        )
        .unwrap();
        tank.initialize_liquid_half_space([0., 1., 0.], level)
            .unwrap();
        for _ in 0..4 {
            let report = tank.step(0.004, STILL, |_| false).unwrap();
            let water = report.transport.phase_volumes[0];
            let body = tank.state().cut_cell_geometry().unwrap().solid_volume_m3();
            if level > 2. {
                let expected = 6.5 * 3.75 * (level + 2.) - body;
                assert!((water - expected).abs() < 1e-8, "{water} {expected}");
                // Buoyancy of the submerged body.
                let force = tank.body_loads()[0].total().force_n;
                let expected = 1000. * 9.81 * body;
                assert!(
                    (force[1] - expected).abs() < 1e-3 * expected,
                    "{force:?} {expected}"
                );
            }
        }
        let fastest = AXES
            .into_iter()
            .flat_map(|axis| tank.state().velocity(axis))
            .fold(0_f64, |m, u| m.max(u.abs()));
        assert!(fastest < 1e-11, "{level} {fastest}");
    }
}

#[test]
fn bodies_must_keep_away_from_wider_voxels() {
    let grid = grid();
    let initial = vec![1.; grid.cell_len()];
    let backend = PressureBackend::Multigrid;
    let make = |x| {
        setup(
            &grid,
            [x, 0.91, 0.77],
            [0.; 3],
            stream(0.5),
            &initial,
            backend,
        )
    };
    assert!(matches!(
        make(0.6),
        Err(VoxelMaterialError::MovingGeometry(_))
    ));
    let mut tank = make(0.7).unwrap();
    let before = tank.state().time();
    let back = RigidWallVelocity {
        translation_m_s: [-1., 0., 0.],
        ..STILL
    };
    assert!(matches!(
        tank.step(0.05, back, |_| false),
        Err(VoxelMaterialError::MovingGeometry(_))
    ));
    assert_eq!(tank.state().time(), before);
}
