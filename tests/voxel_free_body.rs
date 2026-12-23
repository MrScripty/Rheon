//! A rigid body driven by the fluid around it.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        ForceTorque, FreeBody, MaterialPair, MaterialProperties, MovingCutTank, PressureBackend,
        RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};

const G: f64 = 9.81;

fn config() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity: [0., -G, 0.],
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-14,
            divergence_limit: 1e-6,
            max_iterations: 2000,
        },
        memory_limit: 1 << 30,
    }
}

fn block(lo: [f64; 3], hi: [f64; 3]) -> CollisionMesh {
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| if i >> d & 1 == 0 { lo[d] } else { hi[d] }))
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
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

/// Subdivided octahedron with every vertex on the sphere.
fn sphere(center: [f64; 3], radius: f64, n: usize) -> CollisionMesh {
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut faces = Vec::new();
    for octant in 0..8_u32 {
        let sign: [f64; 3] = std::array::from_fn(|d| if octant >> d & 1 == 0 { 1. } else { -1. });
        let odd = octant.count_ones() % 2 == 1;
        let mut index = |i: usize, j: usize| {
            let p = [i as f64, j as f64, (n - i - j) as f64];
            let r = p.iter().map(|v| v * v).sum::<f64>().sqrt();
            let v = std::array::from_fn(|d| center[d] + sign[d] * radius * p[d] / r);
            vertices.iter().position(|x| *x == v).unwrap_or_else(|| {
                vertices.push(v);
                vertices.len() - 1
            })
        };
        for i in 0..n {
            for j in 0..n - i {
                let mut add = |t: [usize; 3]| {
                    faces.push(if odd { [t[0], t[2], t[1]] } else { t });
                };
                add([index(i, j), index(i + 1, j), index(i, j + 1)]);
                if i + j + 1 < n {
                    add([index(i + 1, j), index(i + 1, j + 1), index(i, j + 1)]);
                }
            }
        }
    }
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn tank(n: u64, mesh: &CollisionMesh, materials: MaterialPair, level: f64) -> MovingCutTank {
    tank_on(PressureBackend::Multigrid, n, mesh, materials, level)
}

fn tank_on(
    backend: PressureBackend,
    n: u64,
    mesh: &CollisionMesh,
    materials: MaterialPair,
    level: f64,
) -> MovingCutTank {
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid.clone(),
        materials,
        &vec![1.; grid.cell_len()],
        config(),
        VoxelMaterialPhysics::default(),
        backend,
        mesh,
    )
    .unwrap();
    if level < 1. {
        tank.initialize_liquid_half_space([0., 1., 0.], level)
            .unwrap();
    }
    tank
}

fn water() -> MaterialPair {
    let water = MaterialProperties::new(1000., 0.001).unwrap();
    MaterialPair::new(water, water)
}

fn none(_: &FreeBody, _: f64) -> ForceTorque {
    ForceTorque::default()
}

#[test]
fn uniform_block_has_exact_mass_properties_at_any_offset() {
    let mesh = block([10., -3., 2.], [10.5, -2., 2.25]);
    let b = FreeBody::uniform(&mesh, 800.).unwrap();
    assert!((b.mass_kg - 100.).abs() < 1e-10);
    for (a, e) in b.center_m.into_iter().zip([10.25, -2.5, 2.125]) {
        assert!((a - e).abs() < 1e-12);
    }
    let square = [0.25, 1., 0.0625];
    for i in 0..3 {
        for j in 0..3 {
            let expected = if i == j {
                100. * (square[(i + 1) % 3] + square[(i + 2) % 3]) / 12.
            } else {
                0.
            };
            assert!((b.inertia_kg_m2[i][j] - expected).abs() < 1e-10);
        }
    }
}

#[test]
fn neutrally_buoyant_body_stays_at_rest_off_the_grid_planes() {
    let mesh = block([0.33, 0.29, 0.37], [0.61, 0.64, 0.71]);
    let mut body = FreeBody::uniform(&mesh, 1000.).unwrap();
    let mut tank = tank(16, &mesh, water(), 1.);
    let start = body.center_m;
    for _ in 0..5 {
        tank.step_free_body_up_to(0.01, &mut body, none, |_| false)
            .unwrap();
    }
    let speed = body
        .velocity_m_s
        .into_iter()
        .fold(0., |m: f64, v| m.max(v.abs()));
    eprintln!(
        "neutral drift {speed:.3e} m/s, {:?}",
        body.angular_velocity_rad_s
    );
    assert!(speed < 1e-6, "{speed}");
    assert!((body.center_m[1] - start[1]).abs() < 1e-7);
}

#[test]
fn light_and_heavy_spheres_start_with_the_added_mass_of_the_fluid() {
    // Potential flow gives half the displaced mass in an unbounded fluid.
    // A concentric spherical wall at radius b raises the coefficient to
    // (1 + 2 q) / (2 (1 − q)) with q = (R/b)³. The box lies between its
    // inscribed and circumscribed spheres.
    let (radius, n) = (0.2, 32);
    let mesh = sphere([0.5; 3], radius, 8);
    for density in [10., 500., 2000.] {
        let mut body = FreeBody::uniform(&mesh, density).unwrap();
        let displaced = body.mass_kg * 1000. / density;
        let mut tank = tank(n, &mesh, water(), 1.);
        let dt = 1e-4;
        let step = tank
            .step_free_body_up_to(dt, &mut body, none, |_| false)
            .unwrap();
        let a = body.velocity_m_s[1] / dt;
        let coefficient = ((displaced - body.mass_kg) * G / a - body.mass_kg) / displaced;
        let bound = |b: f64| {
            let q = (radius / b).powi(3);
            (1. + 2. * q) / (2. * (1. - q))
        };
        eprintln!(
            "density {density}: a = {a:.4} m/s², added mass {coefficient:.4}, bounds {:.4} {:.4}, {} iterations",
            bound(0.75_f64.sqrt()),
            bound(0.5),
            step.fluid.projection.pressure.iterations
        );
        assert!((bound(0.75_f64.sqrt()) * 0.97..bound(0.5) * 1.03).contains(&coefficient));
        // Side loads vanish by symmetry.
        assert!(body.velocity_m_s[0].abs() < 1e-6 * body.velocity_m_s[1].abs());
        let total =
            step.pressure.force_n[1] + step.hydrostatic.force_n[1] + step.viscosity.force_n[1]
                - body.mass_kg * G;
        assert!((total * dt / body.mass_kg - body.velocity_m_s[1]).abs() < 1e-9 * a.abs());
    }
}

#[test]
fn guided_body_keeps_its_fixed_components() {
    let mesh = block([0.33, 0.29, 0.37], [0.61, 0.64, 0.71]);
    let mut body = FreeBody::uniform(&mesh, 200.).unwrap();
    body.free_translation = [true, false, true];
    body.free_rotation = [false; 3];
    let mut tank = tank(16, &mesh, water(), 1.);
    let push = |_: &FreeBody, _: f64| ForceTorque {
        force_n: [30., 0., 0.],
        torque_n_m: [0., 1., 0.],
    };
    tank.step_free_body_up_to(0.002, &mut body, push, |_| false)
        .unwrap();
    assert!(body.velocity_m_s[0] > 0.);
    assert_eq!(body.velocity_m_s[1], 0.);
    assert_eq!(body.angular_velocity_rad_s, [0.; 3]);
}

#[test]
fn floating_block_settles_at_the_draft_of_its_displaced_weight() {
    let mesh = block([0.28, 0.41, 0.28], [0.72, 0.65, 0.72]);
    let mut body = FreeBody::uniform(&mesh, 500.).unwrap();
    body.free_rotation = [false; 3];
    body.free_translation = [false, true, false];
    let mut tank = tank(16, &mesh, MaterialPair::water_air(), 0.5);
    let (area, height) = (0.44 * 0.44, 0.24);
    // Water volume fixes the level for a given displaced volume.
    let water = 0.5 - area * 0.09;
    let level = water + area * 0.5 * height;
    // At half the density of water the centre rests on the surface.
    let expected = level;
    let mut track = Vec::new();
    while tank.state().time() < 1.5 {
        // Critical damping of heave isolates the equilibrium.
        let step = tank
            .step_free_body_up_to(
                1. / 60.,
                &mut body,
                |b, _| ForceTorque {
                    force_n: [0., -400. * b.velocity_m_s[1], 0.],
                    torque_n_m: [0.; 3],
                },
                |_| false,
            )
            .unwrap();
        track.push((step.fluid.time, body.center_m[1]));
    }
    let y = track.last().unwrap().1;
    eprintln!(
        "centre {y:.5}, expected {expected:.5}, {} steps",
        track.len()
    );
    assert!((y - expected).abs() < 0.2 / 16., "{y} {expected}");
}

fn tilted(center: [f64; 3], half: [f64; 3], degrees: f64) -> CollisionMesh {
    let (s, c) = degrees.to_radians().sin_cos();
    let mesh = block(half.map(|v| -v), half);
    let vertices = mesh
        .vertices()
        .iter()
        .map(|&[x, y, z]| {
            [
                center[0] + c * x - s * y,
                center[1] + s * x + c * y,
                center[2] + z,
            ]
        })
        .collect();
    CollisionMesh::new(
        vertices,
        mesh.triangles().to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap()
}

#[test]
fn listing_raft_rights_itself_at_the_metacentric_rate() {
    // Small angle: restoring moment = m g GM sin θ, GM = I/V − BG.
    let (half, degrees) = ([0.25, 0.06, 0.2], 4.);
    let mesh = tilted([0.5, 0.5, 0.5], half, degrees);
    let mut body = FreeBody::uniform(&mesh, 500.).unwrap();
    // Hold the raft to measure the static moment of the resting water.
    let build = || tank(24, &mesh, MaterialPair::water_air(), 0.5);
    let mut held = body;
    held.free_translation = [false; 3];
    held.free_rotation = [false; 3];
    let step = build()
        .step_free_body_up_to(1e-4, &mut held, none, |_| false)
        .unwrap();
    // A half-submerged body floats at half its height, so BG = height / 4.
    let gm = (2. * half[0]).powi(2) / (12. * half[1]) - 0.5 * half[1];
    let theory = -body.mass_kg * G * gm * degrees.to_radians().sin();
    let moment = step.pressure.torque_n_m[2] + step.hydrostatic.torque_n_m[2];
    let lift = step.pressure.force_n[1] + step.hydrostatic.force_n[1];
    eprintln!(
        "righting moment {moment:.4} N m, theory {theory:.4} N m, lift / weight {:.5}",
        lift / (body.mass_kg * G)
    );
    assert!((moment / theory - 1.).abs() < 0.05);
    assert!((lift / (body.mass_kg * G) - 1.).abs() < 0.02);
    let mut tank = build();

    let mut angle = degrees.to_radians();
    let mut crossed = None;
    let mut peak = 0_f64;
    while tank.state().time() < 0.75 {
        let spin = body.angular_velocity_rad_s[2];
        let step = tank
            .step_free_body_up_to(1. / 120., &mut body, none, |_| false)
            .unwrap();
        angle += spin * step.fluid.dt;
        peak = peak.max(angle.abs());
        if angle < 0. && crossed.is_none() {
            crossed = Some(step.fluid.time);
        }
    }
    eprintln!(
        "upright after {crossed:?} s, final {:.3}°",
        angle.to_degrees()
    );
    assert!(crossed.is_some_and(|t| t < 0.6));
    assert!(peak < degrees.to_radians() * 1.02);
}

#[test]
fn a_body_at_one_percent_of_the_fluid_density_rises_smoothly() {
    let mesh = sphere([0.5, 0.3, 0.5], 0.12, 6);
    let mut body = FreeBody::uniform(&mesh, 10.).unwrap();
    let mut tank = tank(24, &mesh, water(), 1.);
    let mut last = 0.;
    let mut reversals = 0;
    let mut slope = 0.;
    while body.center_m[1] < 0.45 {
        let step = tank
            .step_free_body_up_to(1. / 240., &mut body, none, |_| false)
            .unwrap();
        let next = body.velocity_m_s[1] - last;
        reversals += usize::from(next * slope < 0.);
        slope = next;
        last = body.velocity_m_s[1];
        // Buoyant work bounds the kinetic energy of the body and the
        // least fluid that can move with it, half the displaced mass.
        let displaced = 100. * body.mass_kg;
        let work = (displaced - body.mass_kg) * G * (body.center_m[1] - 0.3);
        let kinetic = 0.5 * (body.mass_kg + 0.5 * displaced) * last * last;
        assert!(
            last > 0. && kinetic < work + 0.02 * displaced * G * 0.12,
            "{last}"
        );
        assert!(step.fluid.time < 1.);
    }
    eprintln!(
        "{last:.3} m/s after {:.3} s, {reversals} reversals",
        tank.state().time()
    );
    // A partitioned coupling at this mass ratio alternates every step.
    assert!(reversals < 12);
}

#[test]
fn cancelled_and_invalid_steps_preserve_the_body() {
    let mesh = block([0.33, 0.29, 0.37], [0.61, 0.64, 0.71]);
    let mut body = FreeBody::uniform(&mesh, 200.).unwrap();
    let mut tank = tank(12, &mesh, water(), 1.);
    let before = body;
    assert!(
        tank.step_free_body_up_to(0.002, &mut body, none, |s| {
            s == rheon::voxel_material::VoxelMaterialStage::BeforeCommit
        })
        .is_err()
    );
    assert_eq!(body, before);
    assert_eq!(tank.state().generation(), 0);
    body.inertia_kg_m2[0][0] = -1.;
    assert!(
        tank.step_free_body_up_to(0.002, &mut body, none, |_| false)
            .is_err()
    );
    body = before;
    tank.step_free_body_up_to(0.002, &mut body, none, |_| false)
        .unwrap();
    assert!(body.velocity_m_s[1] > 0.);
}

#[test]
fn walls_on_grid_planes_can_start_to_tilt() {
    // The end walls lie exactly on grid planes. A yaw far below one
    // voxel leaves slivers there that no endpoint geometry can resolve.
    let mesh = block([0.25, 0.29, 0.25], [0.75, 0.64, 0.75]);
    let h = 1. / 16.;
    for exponent in [3, 5, 8, 11, 14, 17] {
        let mut body = FreeBody::uniform(&mesh, 1000.).unwrap();
        let mut tank = tank(16, &mesh, water(), 1.);
        let dt = 0.01;
        body.angular_velocity_rad_s[1] = 10_f64.powi(-exponent) / dt;
        let start = body;
        let step = tank
            .step_free_body_up_to(dt, &mut body, none, |_| false)
            .unwrap_or_else(|e| panic!("1e-{exponent} rad: {e:?}"));
        for d in 0..3 {
            let shift = step.adjustment_m[d];
            assert!(shift.abs() <= 1.001e-3 * h);
            let expected = start.velocity_m_s[d] * step.fluid.dt + shift;
            assert!((body.center_m[d] - start.center_m[d] - expected).abs() < 1e-15);
        }
    }
    // A guided axis never moves, even to leave a grid plane.
    let mut body = FreeBody::uniform(&mesh, 1000.).unwrap();
    body.free_translation = [false; 3];
    body.angular_velocity_rad_s[1] = 1e-3;
    let center = body.center_m;
    let mut tank = tank(16, &mesh, water(), 1.);
    let _ = tank.step_free_body_up_to(0.01, &mut body, none, |_| false);
    assert_eq!(body.center_m, center);
}

#[test]
fn neighboring_voxels_agree_on_a_wall_leaving_their_common_plane() {
    // The voxel below the plane once rounded away the displacement that
    // the voxel above it kept, and the wall patch between them was lost.
    let (s, c) = 0.1_f64.sin_cos();
    let raft = block([-0.25, -0.06, -0.2], [0.25, 0.06, 0.2]);
    let vertices = raft
        .vertices()
        .iter()
        .map(|&[x, y, z]| [0.5 + x, 0.5 + c * y - s * z, 0.5 + s * y + c * z])
        .collect();
    let mesh = CollisionMesh::new(
        vertices,
        raft.triangles().to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    let dt = 0.01;
    for (translation, yaw) in [([0.; 3], 1e-4), ([1e-18, 0., 0.], 0.)] {
        let wall = RigidWallVelocity {
            translation_m_s: translation.map(|x: f64| x / dt),
            angular_velocity_rad_s: [0., yaw / dt, 0.],
            pivot_m: [0.5; 3],
        };
        tank(24, &mesh, water(), 1.)
            .step_bodies(dt, &[wall], |_| false)
            .unwrap_or_else(|e| panic!("{translation:?} {yaw}: {e:?}"));
    }
}

#[test]
fn a_pose_shift_leaves_no_momentum() {
    // Neutral buoyancy in water that moves with the body. A momentum from
    // the shift would grow as the step shrinks. The remaining velocity is
    // proportional to the spin and equal for all steps.
    const SPIN: f64 = 1e-6;
    let mesh = block([0.25, 0.29, 0.25], [0.75, 0.64, 0.75]);
    for dt in [1e-2, 1e-3, 1e-4, 1e-5] {
        let mut body = FreeBody::uniform(&mesh, 1000.).unwrap();
        let mut tank = tank(16, &mesh, water(), 1.);
        body.angular_velocity_rad_s[1] = SPIN;
        let wall = RigidWallVelocity {
            translation_m_s: [0.; 3],
            angular_velocity_rad_s: body.angular_velocity_rad_s,
            pivot_m: body.center_m,
        };
        tank.initialize_velocity(wall, |_, _| 0.).unwrap();
        let step = tank
            .step_free_body_up_to(dt, &mut body, none, |_| false)
            .unwrap();
        // The shortest step displaces the wall at 0.6 m/s.
        assert_eq!(step.fluid.dt, dt);
        assert!(step.adjustment_m.iter().all(|v| v.abs() > 1e-6));
        assert!(
            body.velocity_m_s.iter().all(|v| v.abs() < 1e-4 * SPIN),
            "{dt} s: {:?}",
            body.velocity_m_s
        );
        let spin = body.angular_velocity_rad_s;
        assert!((spin[1] - SPIN).abs() < 2e-3 * SPIN);
        assert!(spin[0].abs().max(spin[2].abs()) < 2e-3 * SPIN);
    }
}

/// V-shaped hull with a pointed bow, rolled about its long X axis.
fn hull(center: [f64; 3], roll: f64) -> CollisionMesh {
    let mut points = Vec::new();
    for x in [-0.25, 0.12] {
        points.extend([
            [x, 0.05, -0.11],
            [x, 0.05, 0.11],
            [x, -0.05, 0.0385],
            [x, -0.05, -0.0385],
        ]);
    }
    points.extend([[0.28, 0.05, 0.], [0.2, -0.05, 0.]]);
    let (s, c) = roll.sin_cos();
    let vertices = points
        .into_iter()
        .map(|[x, y, z]| {
            [
                center[0] + x,
                center[1] + c * y - s * z,
                center[2] + s * y + c * z,
            ]
        })
        .collect();
    let mut faces = vec![
        [0, 1, 2],
        [0, 2, 3],
        [4, 8, 5],
        [7, 6, 9],
        [5, 8, 9],
        [5, 9, 6],
        [8, 4, 7],
        [8, 7, 9],
    ];
    for i in 0..4 {
        let j = (i + 1) % 4;
        faces.extend([[i, i + 4, j + 4], [i, j + 4, j]]);
    }
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

#[test]
fn a_sharp_tilted_hull_can_move() {
    // Four boxes cannot separate the pockets at the tilted edges here.
    let mesh = hull([0.5, 0.531, 0.5], 0.12);
    let mut body = FreeBody::uniform(&mesh, 400.).unwrap();
    let weight = body.mass_kg * G;
    let mut tank = tank(32, &mesh, MaterialPair::water_air(), 0.5);
    for _ in 0..2 {
        let step = tank
            .step_free_body_up_to(1. / 128., &mut body, none, |_| false)
            .unwrap();
        let lift = (step.pressure.force_n[1] + step.hydrostatic.force_n[1]) / weight;
        // Released high in the water, it accelerates down below gravity.
        assert!(lift > 0.4 && lift < 0.8, "{lift}");
        assert!(
            step.fluid
                .cumulative_phase_errors_m3
                .iter()
                .all(|e| e.abs() < 1e-12)
        );
    }
    assert!(body.velocity_m_s[1] < 0.);
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_moves_a_sharp_hull_like_the_cpu() {
    // Split voxels and the coupled body both correct the pressure graph.
    let mesh = hull([0.5, 0.52, 0.5], 0.2);
    let run = |backend| {
        let mut body = FreeBody::uniform(&mesh, 400.).unwrap();
        let mut tank = tank_on(backend, 32, &mesh, MaterialPair::water_air(), 0.5);
        for _ in 0..4 {
            tank.step_free_body_up_to(1. / 128., &mut body, none, |_| false)
                .unwrap();
        }
        assert!(tank.fragments().count() > 0);
        (body, tank)
    };
    let (a, host) = run(PressureBackend::Multigrid);
    let (b, device) = run(PressureBackend::CudaMultigrid);
    let near = |x: [f64; 3], y: [f64; 3], limit: f64| {
        for (x, y) in x.into_iter().zip(y) {
            assert!((x - y).abs() < limit, "{x} and {y}");
        }
    };
    near(a.center_m, b.center_m, 1e-9);
    near(a.velocity_m_s, b.velocity_m_s, 1e-7);
    near(a.angular_velocity_rad_s, b.angular_velocity_rad_s, 1e-6);
    let fractions = [&host, &device].map(|t| t.state().liquid_fraction());
    for (x, y) in fractions[0].iter().zip(fractions[1]) {
        assert!((x - y).abs() < 1e-6, "{x} and {y}");
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_viscosity_turns_a_hull_in_oil_like_the_cpu() {
    // Friction dominates, so a missing or doubled wall term shows.
    let oil = MaterialProperties::new(900., 5.).unwrap();
    let air = MaterialProperties::new(1.2, 1.8e-5).unwrap();
    let mesh = hull([0.5, 0.52, 0.5], 0.2);
    let run = |device: bool| {
        let materials = MaterialPair::new(oil, air);
        let mut tank = tank_on(PressureBackend::Multigrid, 32, &mesh, materials, 0.5);
        if device {
            tank.enable_cuda_viscosity(1 << 30).unwrap();
        }
        assert_eq!(tank.uses_cuda_viscosity(), device);
        for _ in 0..4 {
            let speed = |_: usize, _: f64| RigidWallVelocity {
                translation_m_s: [0.2, 0., 0.1],
                angular_velocity_rad_s: [0.3, 1., 0.],
                pivot_m: [0.5, 0.52, 0.5],
            };
            tank.step_bodies_up_to(1. / 256., speed, |_| false).unwrap();
        }
        tank
    };
    let (host, device) = (run(false), run(true));
    let [a, b] = [&host, &device].map(|t| t.body_loads()[0].viscosity);
    let size = a.force_n.iter().map(|f| f.abs()).fold(0., f64::max);
    assert!(size > 0.1, "{a:?}");
    for (x, y) in a.force_n.into_iter().zip(b.force_n) {
        assert!((x - y).abs() < 1e-6 * size, "{a:?} and {b:?}");
    }
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let speeds = [&host, &device].map(|t| t.state().velocity(axis));
        for (x, y) in speeds[0].iter().zip(speeds[1]) {
            assert!((x - y).abs() < 1e-7, "{x} and {y}");
        }
    }
}

#[cfg(feature = "parallel")]
#[test]
fn cutting_solids_does_not_depend_on_the_number_of_threads() {
    use rheon::CutCellGeometry;

    let grid = GridGeometry::new([64; 3], [1. / 64.; 3], [0.; 3]).unwrap();
    // Each triangle of the slab covers far more cells than one of the ball.
    let slab = block([0.052, 0.061, 0.053], [0.948, 0.347, 0.951]);
    let ball = sphere([0.5, 0.67, 0.5], 0.213, 24);
    let run = |threads, limit| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| CutCellGeometry::from_closed_bodies(&grid, &[&slab, &ball], limit))
    };
    let one = run(1, 1 << 30).unwrap();
    assert!(one == run(5, 1 << 30).unwrap());
    let small = 6 << 20;
    let error = run(1, small).unwrap_err();
    assert_eq!(error, run(5, small).unwrap_err());
}
