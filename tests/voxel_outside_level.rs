//! Tanks with openings to a river or a lake.
use rheon::voxel_material::{
    CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
    OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
    VoxelMaterialError, VoxelMaterialPhysics,
};
use rheon::{Axis, CollisionMesh, MeshPolicy, PressureSettings};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: f64 = 0.125;
const STILL: RigidWallVelocity = RigidWallVelocity::STATIONARY;
/// Extents of the tank.
const DOMAIN: [[f64; 2]; 3] = [[-1., 3.], [-1.5, 3.], [-1., 2.75]];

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

/// The conditions of the openings give way to the level outside.
const INFLOW: Inflow = Inflow {
    liquid_fraction: 0.3,
    temperature_kelvin: 293.15,
};
const LAKE: Option<OpenFace> = Some(OpenFace::Pressure {
    pressure_pa: 0.,
    inflow: INFLOW,
});

/// Water up to `level` along an axis. Gravity points down it if `sign` is
/// negative.
fn tank(
    (axis, sign): (usize, f64),
    level: f64,
    open: [[Option<OpenFace>; 2]; 3],
    center: [f64; 3],
) -> (StretchedGrid, MovingCutTank) {
    let core = [[0., 2.], [0., 1.75], [0., 1.5]];
    let grid = StretchedGrid::new(H, core, DOMAIN, 1.25).unwrap();
    let counts = grid.counts();
    let planes = grid.planes_m(AXES[axis]);
    let fill = |i: usize| {
        let p = [
            i % counts[0],
            i / counts[0] % counts[1],
            i / (counts[0] * counts[1]),
        ][axis];
        let part = ((level - planes[p]) / (planes[p + 1] - planes[p])).clamp(0., 1.);
        if sign < 0. { part } else { 1. - part }
    };
    let initial = (0..grid.cell_len()).map(fill).collect::<Vec<_>>();
    let material = |density, viscosity| MaterialProperties::new(density, viscosity).unwrap();
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0 = open;
    let mut gravity = [0.; 3];
    gravity[axis] = sign * 9.81;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(material(1000., 0.001), material(1.2, 2e-5)),
        &initial,
        VoxelMaterialConfig {
            gravity,
            pressure: PressureSettings {
                relative_residual: 1e-12,
                absolute_residual: 1e-14,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: 1 << 30,
        },
        physics,
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&octahedron(center, 0.31)],
            crossed: Default::default(),
        },
    )
    .unwrap();
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)
        .unwrap();
    (grid, tank)
}

fn fastest(tank: &MovingCutTank, axis: Axis, speed: f64) -> f64 {
    let open = tank.state().cut_cell_geometry().unwrap().open_areas(axis);
    let speeds = tank.state().velocity(axis).iter().zip(open);
    speeds
        .filter(|(_, area)| **area > 0.)
        .fold(0., |m, (u, _)| m.max((u - speed).abs()))
}

#[test]
fn water_as_high_as_the_lake_outside_stays_at_rest() {
    // The surface lies inside a voxel or on a face, in the core or above it.
    for (axis, sign, level) in [
        (2, -1., 1.),
        (2, -1., 1.79),
        (1, -1., 1.03),
        (2, 1., 0.55),
        (0, 1., 0.31),
    ] {
        // Openings on two sides and on the top, which gas fills.
        let mut open = [[None; 2]; 3];
        open[(axis + 1) % 3] = [LAKE; 2];
        open[(axis + 2) % 3][1] = LAKE;
        open[axis][usize::from(sign < 0.)] = LAKE;
        let (_, mut tank) = tank((axis, sign), level, open, [0.86, 0.91, 0.77]);
        tank.set_outside_level(Some(level)).unwrap();
        assert_eq!(tank.outside_level_m(), Some(level));
        for _ in 0..4 {
            tank.step_up_to(0.02, |_| STILL, |_| false).unwrap();
        }
        let most = AXES.map(|a| fastest(&tank, a, 0.));
        assert!(most.iter().all(|u| *u < 1e-9), "{axis} {level}: {most:?}");
        // The openings hold the pressure of the depth without a free constant.
        let state = tank.state();
        let grid = state.geometry();
        let deep = if sign < 0. {
            DOMAIN[axis][0]
        } else {
            DOMAIN[axis][1]
        };
        let bottom = 1000. * 9.81 * (level - deep).abs();
        let largest = state
            .pressure()
            .unwrap()
            .iter()
            .fold(0_f64, |m, p| m.max(*p));
        let inside = 1000. * 9.81 * 0.5 * 0.6;
        assert!(
            largest < bottom && largest > bottom - inside,
            "{largest} {bottom} {:?}",
            grid.counts()
        );
    }
}

#[test]
fn a_stream_with_a_surface_flows_through_unchanged() {
    let (speed, level) = (1.5, 1.04);
    let mut open = [[None; 2]; 3];
    open[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: speed,
            inflow: INFLOW,
        }),
        LAKE,
    ];
    let mut center = [0.72, 0.94, 0.77];
    let (_, mut tank) = tank((2, -1.), level, open, center);
    tank.set_outside_level(Some(level)).unwrap();
    // The body drifts with the stream, through its surface.
    let wall = |center: [f64; 3]| RigidWallVelocity {
        translation_m_s: [speed, 0., 0.],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: center,
    };
    let along = |axis: Axis| if axis == Axis::X { speed } else { 0. };
    tank.initialize_velocity(wall(center), |axis, _| along(axis))
        .unwrap();
    let mut water = [0.; 2];
    for _ in 0..12 {
        let report = tank.step_up_to(0.02, |_| wall(center), |_| false).unwrap();
        center[0] += speed * report.dt;
        let exchange = report.transport.open_exchange[0];
        let area = 4.5 * (level + 1.);
        water[0] += exchange[0].volume_in_m3[0] / area;
        water[1] += exchange[1].volume_out_m3[0] / area;
    }
    let distance = speed * tank.state().time();
    for water in water {
        assert!((water / distance - 1.).abs() < 1e-3, "{water} {distance}");
    }
    // Waves from the surface around the body stay small.
    let most = AXES.map(|a| fastest(&tank, a, along(a)));
    assert!(most.iter().all(|u| *u < 0.05 * speed), "{most:?}");
}

#[test]
fn a_higher_lake_fills_the_tank_to_its_level() {
    // A wide opening on one side and gas above.
    let mut open = [[None; 2]; 3];
    open[0][0] = LAKE;
    open[2][1] = LAKE;
    let (_, mut tank) = tank((2, -1.), 0.9, open, [0.86, 0.91, 0.77]);
    let area = 4. * 4.5;
    tank.set_outside_level(Some(1.1)).unwrap();
    let mut filled = Vec::new();
    let mut total = 0.;
    // Water swings about the new level. The longest standing wave with one
    // open end is four times as long as the tank.
    let period = 4. * 4. / (9.81_f64 * 2.).sqrt();
    while tank.state().time() < period {
        let r = tank.step_up_to(0.02, |_| STILL, |_| false).unwrap();
        let exchange = r.transport.open_exchange.iter().flatten();
        total += exchange
            .map(|side| side.volume_in_m3[0] - side.volume_out_m3[0])
            .sum::<f64>();
        filled.push(total / area);
    }
    let mean = filled.iter().sum::<f64>() / filled.len() as f64;
    assert!((mean - 0.2).abs() < 0.03, "{mean}");
    let most = filled.iter().fold(0_f64, |m, x| m.max(*x));
    assert!(filled[2] > 0. && most < 0.42, "{most} {:?}", &filled[..4]);
}

#[test]
fn a_level_needs_an_opening_and_gravity_along_an_axis() {
    let (_, mut closed) = tank((2, -1.), 1., [[None; 2]; 3], [0.86, 0.91, 0.77]);
    let error = closed.set_outside_level(Some(1.));
    assert_eq!(error, Err(VoxelMaterialError::InvalidSettings));
    assert_eq!(closed.set_outside_level(None), Ok(()));
    let mut open = [[None; 2]; 3];
    open[0][0] = LAKE;
    let (_, mut tank) = tank((2, 0.), 1., open, [0.86, 0.91, 0.77]);
    let error = tank.set_outside_level(Some(1.));
    assert_eq!(error, Err(VoxelMaterialError::InvalidSettings));
}
