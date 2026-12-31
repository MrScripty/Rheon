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

const CORE: [[f64; 2]; 3] = [[0., 2.], [0., 1.75], [0., 1.5]];
const DOMAIN: [[f64; 2]; 3] = [[-1.5, 5.], [-2., 3.], [-1., 2.75]];

fn grid() -> StretchedGrid {
    StretchedGrid::new(H, CORE, DOMAIN, 1.25).unwrap()
}

/// The voxels in the core are flat boxes.
fn flat() -> StretchedGrid {
    StretchedGrid::with_spacing([H, 0.5 * H, 0.75 * H], CORE, DOMAIN, 1.25).unwrap()
}

/// Layers of all widths cut the body. The tank is the same.
fn uneven() -> StretchedGrid {
    let planes = [0, 1, 2].map(|d| {
        let [low, high] = DOMAIN[d];
        let narrow = [0.62, 1.1, 0.77][d];
        let mut below = vec![narrow];
        let mut above = vec![narrow];
        for (side, end) in [(&mut below, low), (&mut above, high)] {
            let sign = (end - narrow).signum();
            let room = (end - narrow).abs();
            // The widths grow by a constant ratio.
            let widths = (0..).map(|i| 0.6 * H * 1.12_f64.powi(i));
            let mut sum = 0.;
            let widths = widths
                .take_while(|w| {
                    sum += w;
                    sum <= room
                })
                .collect::<Vec<_>>();
            let scale = room / widths.iter().sum::<f64>();
            let mut from = 0.;
            for w in widths {
                from += scale * w;
                side.push(narrow + sign * from);
            }
        }
        below.reverse();
        below.pop();
        below.extend(above);
        below
    });
    StretchedGrid::from_planes(planes.each_ref().map(Vec::as_slice)).unwrap()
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

fn drift(grid: &StretchedGrid, backend: PressureBackend) {
    // Products with the sizes of the voxels round this speed.
    let speed = 0.53;
    let mut center = [0.86, 0.91, 0.77];
    let initial = vec![1.; grid.cell_len()];
    let mut tank = setup(grid, center, [0.; 3], stream(speed), &initial, backend).unwrap();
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
    drift(&grid(), PressureBackend::Multigrid);
    drift(&flat(), PressureBackend::Multigrid);
}

#[test]
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[ignore = "needs a GPU"]
fn a_body_that_drifts_with_a_stream_leaves_it_uniform_on_the_gpu() {
    drift(&grid(), PressureBackend::CudaMultigrid);
    drift(&flat(), PressureBackend::CudaMultigrid);
}

#[test]
fn water_with_a_flat_surface_stays_at_rest() {
    rest(&grid());
    rest(&flat());
    rest(&uneven());
}

#[test]
fn unsuitable_voxels_are_refused() {
    for spacing in [
        [H, H, 0.1 * H],
        [H, 0., H],
        [H, H, f64::NAN],
        [H, H, 0.7 * H],
    ] {
        let grid = StretchedGrid::with_spacing(spacing, CORE, DOMAIN, 1.25);
        assert_eq!(
            grid.err(),
            Some(VoxelMaterialError::InvalidSettings),
            "{spacing:?}"
        );
    }
}

fn rest(grid: &StretchedGrid) {
    let initial = vec![0.; grid.cell_len()];
    // One surface inside the core and one among the wider voxels.
    for level in [0.3, 2.2] {
        let physics = VoxelMaterialPhysics::default();
        let gravity = [0., -9.81, 0.];
        let backend = PressureBackend::Multigrid;
        let mut tank = setup(
            grid,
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
                // The lattice shows another volume outside of the core.
                let body = if grid.cell_len() == uneven().cell_len() {
                    4. / 3. * 0.31_f64.powi(3)
                } else {
                    body
                };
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
fn moving_bodies_must_keep_away_from_wider_voxels() {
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
    let back = RigidWallVelocity {
        translation_m_s: [-1., 0., 0.],
        ..STILL
    };
    for x in [0.6, 0.7] {
        let mut tank = make(x).unwrap();
        assert!(matches!(
            tank.step(0.05, back, |_| false),
            Err(VoxelMaterialError::MovingGeometry(_))
        ));
        assert_eq!(tank.state().time(), 0.);
        // At rest it may touch them.
        tank.step(0.01, STILL, |_| false).unwrap();
    }
}

/// Water of viscosity `nu` that slides past all of a tank at `speed`, with
/// turbulent friction at the walls across Y. Returns the friction per area on
/// both of these walls and the largest eddy viscosity after some steps.
fn turbulent(grid: &StretchedGrid, speed: f64, nu: f64, steps: usize) -> ([f64; 2], f64) {
    let water = MaterialProperties::new(1000., 1000. * nu).unwrap();
    let mut physics = stream(speed);
    physics.no_slip_walls.0[1] = [true; 2];
    let mut tank = MovingCutTank::new_stretched(
        grid,
        MaterialPair::new(water, water),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-14,
                divergence_limit: 1e-7 * speed / H,
                max_iterations: 2000,
            },
            memory_limit: 1 << 30,
        },
        physics,
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&octahedron([1.01, 1.02, 0.77], 0.31)],
            crossed: Default::default(),
        },
    )
    .unwrap();
    tank.enable_large_eddies(0.5).unwrap();
    tank.initialize_velocity(STILL, |axis, _| if axis == Axis::X { speed } else { 0. })
        .unwrap();
    let mut force = [0.; 2];
    for _ in 0..steps {
        let step = tank.step(1e-3 * H / speed, STILL, |_| false).unwrap();
        force = step.viscosity.domain_wall_force_n[1].map(|f| f[0]);
    }
    let planes = [Axis::X, Axis::Z].map(|axis| grid.planes_m(axis));
    let area = planes
        .iter()
        .map(|p| p[p.len() - 1] - p[0])
        .product::<f64>();
    let eddies = tank.eddy_viscosity().unwrap().max_m2_s;
    (force.map(|f| f / area), eddies)
}

#[test]
fn turbulent_friction_follows_the_width_of_the_layer_at_a_wall() {
    let [nu, speed] = [1e-6, 2.];
    let core = [[0., 2.], [0., 2.], [0., 1.5]];
    let plain = StretchedGrid::new(H, core, core, 1.2).unwrap();
    let wide = StretchedGrid::new(H, core, [core[0], [-1., 2.], core[2]], 1.2).unwrap();
    let planes = wide.planes_m(Axis::Y);
    let width = planes[1] - planes[0];
    assert!(width > 1.5 * H, "{width}");
    let ([near, _], _) = turbulent(&plain, speed, nu, 1);
    let ([low, high], _) = turbulent(&wide, speed, nu, 1);
    assert!((high / near - 1.).abs() < 0.02, "{high} {near}");
    // The friction velocity from the logarithmic part of the profile.
    let law = |distance: f64| {
        let mut u = 0.05 * speed;
        for _ in 0..100 {
            u = speed / ((1. + 0.41 * u * distance / nu).ln() / 0.41 + 7.8);
        }
        1000. * u * u
    };
    for (stress, width) in [(near, H), (low, width)] {
        let expected = law(0.5 * width);
        assert!((stress / expected - 1.).abs() < 0.02, "{stress} {expected}");
    }
}
