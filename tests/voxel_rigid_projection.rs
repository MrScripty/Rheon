//! Analytic overlap and rigid flux for a box with six partly filled
//! wall layers. Compute the targets without consulting the clipped mesh.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, OperatorError,
    PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProjectionWorkspace as Workspace, MovingCutTank, OpenFace,
        PressureBackend, RigidWallVelocity as Wall, SolidMotion, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics as Physics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState as State,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: usize = 8;
const H: [f64; 3] = [0.125, 0.0625, 0.09375];
const ORIGIN: [f64; 3] = [-0.75, 0.25, -0.125];
const BOX: [[f64; 2]; 3] = [[2.25, 5.75], [2.5, 5.5], [2.125, 5.25]];
const VOLUME: f64 = H[0] * H[1] * H[2];
const LIMIT: usize = 32 << 20;
const DT: f64 = 1. / 64.;
const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-12,
    absolute_residual: 1e-13,
    divergence_limit: 1e-8,
    max_iterations: 2500,
};
const WALL: Wall = Wall {
    translation_m_s: [0.125, -0.05, 0.07],
    angular_velocity_rad_s: [0.4, -0.6, 0.3],
    pivot_m: [-0.2, 0.35, 0.18],
};
type Point = [usize; 3];

fn point(i: usize, [nx, ny, _]: Point) -> Point {
    [i % nx, i / nx % ny, i / nx / ny]
}

fn setup(mut physics: Physics, prism: bool) -> Simulation {
    let grid = GridGeometry::new([N as u64; 3], H, ORIGIN).unwrap();
    let mut bounds = BOX;
    if prism {
        bounds[2] = [0., N as f64];
        physics.periodic_axes[2] = true;
    }
    let vertices = (0_usize..8)
        .map(|i| std::array::from_fn(|d| ORIGIN[d] + H[d] * bounds[d][(i >> d) & 1]))
        .collect();
    let mesh = box_mesh(vertices);
    let cut = if prism {
        CutCellGeometry::from_periodic_prism(&grid, &mesh, Axis::Z, LIMIT)
    } else {
        CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT)
    }
    .unwrap();
    let fraction: Vec<_> = (0..grid.cell_len())
        .map(|i| (3.75 - (i / N % N) as f64).clamp(0., 1.))
        .collect();
    Simulation::new_with_cut_cells(
        grid,
        MaterialPair::water_air(),
        &fraction,
        VoxelMaterialConfig {
            pressure: SETTINGS,
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        physics,
        PressureBackend::Cpu,
        &cut,
    )
    .unwrap()
}

fn box_mesh(vertices: Vec<[f64; 3]>) -> CollisionMesh {
    let triangles = vec![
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
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

// For a face the coordinate along d is fixed. The other two intervals
// measure its intersection with the solid. The area is the complement.
fn overlap(p: Point, d: usize) -> (f64, f64) {
    let lo = (p[d] as f64).max(BOX[d][0]);
    let hi = (p[d] as f64 + 1.).min(BOX[d][1]);
    (H[d] * (hi - lo).max(0.), ORIGIN[d] + 0.5 * H[d] * (hi + lo))
}

fn aperture(p: Point, d: usize) -> f64 {
    let mut area = VOLUME / H[d];
    if (BOX[d][0]..BOX[d][1]).contains(&(p[d] as f64)) {
        area -= overlap(p, (d + 1) % 3).0 * overlap(p, (d + 2) % 3).0;
    }
    area
}

// Derivative of the volume occupied by the box in one cell. Each end
// sweeps out its overlap rectangle times its mean outward speed.
fn displaced(p: Point) -> f64 {
    let [(dx, x), (dy, y), (dz, z)] = [0, 1, 2].map(|d| overlap(p, d));
    let [a, b, c] = WALL.pivot_m;
    let [u, v, w] = WALL.translation_m_s;
    let [r, s, t] = WALL.angular_velocity_rad_s;
    let side = |d: usize| {
        let [lo, hi] = BOX[d].map(|value| f64::from(value.floor() as usize == p[d]));
        hi - lo
    };
    side(0) * dy * dz * (u + s * (z - c) - t * (y - b))
        + side(1) * dx * dz * (v + t * (x - a) - r * (z - c))
        + side(2) * dx * dy * (w + r * (y - b) - s * (x - a))
}

fn sealed(backend: PressureBackend) {
    let sim = setup(Physics::default(), false);
    let s = sim.state();
    let g = s.geometry();
    let mut ws = Workspace::new_with_backend(s, LIMIT, backend).unwrap();
    let bytes = ws.allocated_bytes();
    let input = AXES.map(|axis| s.velocity(axis));
    assert!(input.iter().flat_map(|v| v.iter()).all(|&v| v == 0.));
    let projected = ws
        .project_rigid_wall(s, input, WALL, DT, SETTINGS, || false)
        .unwrap();
    if matches!(
        backend,
        PressureBackend::Cuda | PressureBackend::CudaMultigrid
    ) {
        let mut cpu = Workspace::new(s, LIMIT).unwrap();
        let reference = cpu
            .project_rigid_wall(s, input, WALL, DT, SETTINGS, || false)
            .unwrap();
        let offset = projected.pressure()[0] - reference.pressure()[0];
        let mut dp = 0f64;
        let mut du = 0f64;
        for (i, (&p, &q)) in projected
            .pressure()
            .iter()
            .zip(reference.pressure())
            .enumerate()
        {
            if s.density(i).is_some() {
                dp = dp.max((p - q - offset).abs());
            }
        }
        for axis in AXES {
            for (a, b) in projected
                .velocity(axis)
                .iter()
                .zip(reference.velocity(axis))
            {
                du = du.max((a - b).abs());
            }
        }
        eprintln!("{backend:?} CPU differences {dp:e} Pa, {du:e} m/s");
        assert!(dp < 1e-7 && du < 1e-9);
    }
    let report = projected.report();
    let mut measured: f64 = 0.;
    let mut work = 0.;
    let mut metric = 0.;
    for (i, &p) in projected.pressure().iter().enumerate() {
        let lo = point(i, g.counts());
        let volume = VOLUME - (0..3).map(|d| overlap(lo, d).0).product::<f64>();
        if volume == 0. {
            assert!(s.density(i).is_none());
            continue;
        }
        let mut balance = -displaced(lo);
        work += DT * p * displaced(lo);
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut hi = lo;
            hi[d] += 1;
            let velocity = |q| projected.velocity(axis)[g.face_index(axis, q).unwrap()];
            let area = aperture(hi, d);
            let u = velocity(hi);
            balance += area * u - aperture(lo, d) * velocity(lo);
            if hi[d] == N || area == 0. {
                assert_eq!(u, 0.);
                continue;
            }
            // The projection metric is rho*h*A. Transport separately
            // uses a half-sum of adjacent wet masses on these links.
            let rho = 0.5 * (s.density(i).unwrap() + s.density(g.cell_index(hi).unwrap()).unwrap());
            metric += rho * H[d] * area * u * u;
        }
        measured = measured.max(balance.abs() / volume);
    }
    assert!(work > 0. && metric > 0.);
    assert!((work - metric).abs() < 1e-9 * work, "{work} {metric}");
    assert!(measured < SETTINGS.divergence_limit, "{measured:e}");
    assert!((report.actual_divergence_max - measured).abs() < 5e-13);
    assert!(report.pressure.predicted_divergence_max < SETTINGS.divergence_limit);
    eprintln!(
        "{backend:?} peak residual {measured:e} 1/s, pressure work error {:e} J",
        (work - metric).abs()
    );
    // Reproject an almost admissible input. The sealed compatibility
    // check now sees a residual many orders below either flux alone.
    let saved = AXES.map(|axis| projected.velocity(axis).to_vec());
    let replay = ws
        .project_rigid_wall(
            s,
            saved.each_ref().map(Vec::as_slice),
            WALL,
            DT,
            SETTINGS,
            || false,
        )
        .unwrap();
    for (axis, field) in AXES.into_iter().zip(saved) {
        for (&speed, expected) in replay.velocity(axis).iter().zip(field) {
            assert!((speed - expected).abs() < 1e-9);
        }
    }
    assert_eq!(ws.allocated_bytes(), bytes);
    assert_eq!(s.generation(), 0);
    assert!(s.pressure().is_none());
    assert!(s.solid_frame().is_none());
}

#[test]
fn rotating_box_displaces_both_phases_and_balances_pressure_work() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        sealed(backend);
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_rotating_box_displaces_both_phases_and_balances_pressure_work() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        sealed(backend);
    }
}

#[test]
fn initializing_a_rigid_velocity_does_not_apply_physical_end_pressures() {
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [9., 1.].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 0.,
                temperature_kelvin: 293.15,
            },
        })
    });
    for speed in [0., 0.25] {
        let mut tank = MovingCutTank::new(setup(physics, false)).unwrap();
        let wall = Wall {
            translation_m_s: [speed, 0., 0.],
            angular_velocity_rad_s: [0.; 3],
            ..WALL
        };
        let report = tank
            .initialize_velocity(wall, |a, _| if a == Axis::X { speed } else { 0. })
            .unwrap();
        let state = tank.state();
        assert_eq!(state.time(), 0.);
        assert_eq!(state.pressure(), None);
        assert_eq!(report.pressure.iterations, 0);
        for (d, axis) in AXES.into_iter().enumerate() {
            for (i, &u) in state.velocity(axis).iter().enumerate() {
                let p = point(i, state.geometry().face_counts(axis));
                let expected = if d == 0 && aperture(p, d) > 0. {
                    speed
                } else {
                    0.
                };
                assert_eq!(u, expected);
            }
        }
    }
}

#[test]
fn imposed_pressure_gradient_recovers_uniform_motion_through_a_partial_aperture() {
    let mut physics = Physics::default();
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 293.15,
    };
    let speed = 0.25;
    let exit = 5.;
    let slope = 8.;
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: speed,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: exit,
            inflow,
        }),
    ];
    let sim = setup(physics, false);
    let s = sim.state();
    let g = s.geometry();
    let wall = Wall {
        translation_m_s: [speed, 0., 0.],
        angular_velocity_rad_s: [0.; 3],
        ..WALL
    };
    let mut ws = Workspace::new_with_backend(s, LIMIT, PressureBackend::Multigrid).unwrap();
    let mut star = AXES.map(|axis| vec![0.; g.face_len(axis)]);
    for (i, u) in star[0].iter_mut().enumerate() {
        let q = point(i, g.face_counts(Axis::X));
        if aperture(q, 0) == 0. {
            continue;
        }
        *u = speed;
        if q[0] > 0 {
            let rho = s
                .density(g.cell_index([q[0] - 1, q[1], q[2]]).unwrap())
                .unwrap();
            *u -= DT * slope / rho;
        }
    }
    let out = ws
        .project_rigid_wall(
            s,
            star.each_ref().map(Vec::as_slice),
            wall,
            DT,
            SETTINGS,
            || false,
        )
        .unwrap();
    for (i, &p) in out.pressure().iter().enumerate() {
        if s.density(i).is_some() {
            let target = exit + slope * H[0] * ((N - i % N) as f64 - 0.5);
            assert!((p - target).abs() < 1e-7, "{i} {p} {target}");
        }
    }
    for (d, axis) in AXES.into_iter().enumerate() {
        for (i, &u) in out.velocity(axis).iter().enumerate() {
            let q = point(i, g.face_counts(axis));
            let target = if d == 0 && aperture(q, d) > 0. {
                speed
            } else {
                0.
            };
            assert!((u - target).abs() < 1e-9, "{d} {q:?} {u}");
        }
    }
}

#[test]
fn cancellation_and_invalid_motion_leave_the_ordinary_projection_usable() {
    let sim = setup(Physics::default(), true);
    let s = sim.state();
    let mut ws = Workspace::new(s, LIMIT).unwrap();
    let input = AXES.map(|axis| s.velocity(axis));
    let wall = Wall {
        angular_velocity_rad_s: [0., 0., 1.],
        ..WALL
    };
    let mut calls = 0;
    assert!(matches!(
        ws.project_rigid_wall(s, input, wall, DT, SETTINGS, || {
            calls += 1;
            calls > 1
        }),
        Err(Error::Cancelled)
    ));
    for bad in [
        WALL, // angular velocity tilts the periodic extrusion
        Wall {
            pivot_m: [f64::NAN; 3],
            ..wall
        },
        Wall {
            translation_m_s: [f64::INFINITY; 3],
            ..wall
        },
        Wall {
            angular_velocity_rad_s: [0., 0., f64::NAN],
            ..wall
        },
    ] {
        assert!(matches!(
            ws.project_rigid_wall(s, input, bad, DT, SETTINGS, || false),
            Err(Error::InvalidSolidMotion)
        ));
    }
    assert!(matches!(
        ws.project_rigid_wall(s, input, wall, 0., SETTINGS, || false),
        Err(Error::Operator(OperatorError::InvalidTimeStep))
    ));
    let mut blocked = input[0].to_vec();
    let index = s.geometry().face_index(Axis::X, [4, 3, 1]).unwrap();
    blocked[index] = 0.1;
    assert!(matches!(
        ws.project_rigid_wall(s,[&blocked,input[1],input[2]],wall,DT,SETTINGS, ||false),
        Err(Error::Operator(OperatorError::NonZeroWallVelocity { axis:Axis::X, index:i })) if i == index
    ));
    let valid = ws
        .project_rigid_wall(s, input, wall, DT, SETTINGS, || false)
        .unwrap();
    assert!(valid.velocity(Axis::X).iter().any(|u| u.abs() > 0.01));
    let zero = Wall {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        ..wall
    };
    for result in [Some(zero), None] {
        let projected = match result {
            Some(w) => ws.project_rigid_wall(s, input, w, DT, SETTINGS, || false),
            None => ws.project(s, input, DT, SETTINGS, || false),
        }
        .unwrap();
        assert!(projected.pressure().iter().all(|&p| p == 0.));
        for axis in AXES {
            assert_eq!(projected.velocity(axis), s.velocity(axis));
        }
    }
    let moving = setup(
        Physics {
            periodic_axes: [true, false, false],
            solid_motion: SolidMotion::Prescribed {
                initial_velocity_m_s: [0.; 3],
                acceleration_m_s2: [0.1, 0., 0.],
            },
            ..Default::default()
        },
        false,
    );
    assert!(matches!(
        ws.project_rigid_wall(moving.state(), input, wall, DT, SETTINGS, || false),
        Err(Error::InvalidSolidMotion)
    ));
}

#[test]
fn rigid_wall_uses_ordinary_workspace_and_requires_a_cut() {
    let sim = setup(Physics::default(), false);
    let s = sim.state();
    let budget = s.allocated_bytes() + Workspace::new(s, LIMIT).unwrap().allocated_bytes();
    assert!(matches!(
        Workspace::new(s, budget - 1),
        Err(Error::BufferLimit { .. })
    ));
    let mut ws = Workspace::new(s, budget).unwrap();
    let input = AXES.map(|axis| s.velocity(axis));
    ws.project_rigid_wall(s, input, WALL, DT, SETTINGS, || false)
        .unwrap();
    assert_eq!(s.allocated_bytes() + ws.allocated_bytes(), budget);
    let empty = State::new(
        s.geometry().clone(),
        s.materials(),
        s.liquid_fraction(),
        LIMIT,
    )
    .unwrap();
    assert!(matches!(
        ws.project_rigid_wall(&empty, input, WALL, DT, SETTINGS, || false),
        Err(Error::GeometryMismatch)
    ));
}

// At 45 degrees, x-z fixes the transverse coordinate a, and x+z
// fixes the radial coordinate r. Intersect each side with the cell
// and integrate the linear outward speed exactly in blade coordinates.
fn paddle_rate([i, j, k]: Point, omega: f64) -> f64 {
    const H: f64 = 1. / 60.;
    let [x, y, z] = [i, j, k].map(|n| n as f64 * H);
    let dy = ((y + H).min(0.16) - y.max(0.02)).max(0.);
    let [a, b] = [x, z].map(|v| std::f64::consts::SQRT_2 * (v - 0.4));
    let width = std::f64::consts::SQRT_2 * H;
    let moment = |lo: f64, hi: f64| 0.5 * (hi + lo) * (hi - lo).max(0.);
    // a = constant. Along this edge the normal velocity is ±ω r.
    let side = |s: f64| {
        moment(
            0.04_f64.max(a + s).max(b - s),
            0.24_f64.min(a + width + s).min(b + width - s),
        )
    };
    // r = constant. Along the ends the velocity is ∓ω a.
    let end = |r: f64| {
        moment(
            (-0.025_f64).max(r - a - width).max(b - r),
            0.025_f64.min(r - a).min(b + width - r),
        )
    };
    omega * dy * (side(0.025) - side(-0.025) - end(0.24) + end(0.04))
}

#[test]
#[ignore = "release-mode 48 × 18 × 48 paddle geometry"]
fn instantaneous_blade_displacement_at_quarter_cycle() {
    use std::f64::consts::{FRAC_1_SQRT_2, PI};
    const BUDGET: usize = 256 << 20;
    let grid = GridGeometry::at_cell_density([48, 18, 48], 60, [0.; 3]).unwrap();
    let vertices = (0_usize..8)
        .map(|i| {
            let r = [0.04, 0.24][i & 1];
            let y = [0.02, 0.16][(i >> 1) & 1];
            let a = [-0.025, 0.025][(i >> 2) & 1];
            [
                0.4 + FRAC_1_SQRT_2 * (r - a),
                y,
                0.4 + FRAC_1_SQRT_2 * (r + a),
            ]
        })
        .collect();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &box_mesh(vertices), BUDGET).unwrap();
    let fraction: Vec<_> = (0..grid.cell_len())
        .map(|i| (0.095 * 60.0 - (i / 48 % 18) as f64).clamp(0., 1.))
        .collect();
    let sim = Simulation::new_with_cut_cells(
        grid,
        MaterialPair::water_air(),
        &fraction,
        VoxelMaterialConfig {
            pressure: SETTINGS,
            gravity: [0.; 3],
            memory_limit: BUDGET,
        },
        Physics::default(),
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    let s = sim.state();
    let water = cut
        .fluid_volumes()
        .iter()
        .zip(s.liquid_fraction())
        .map(|(v, f)| v * f)
        .sum::<f64>();
    assert!((water - 0.06005).abs() < 1e-12);
    let omega = PI * PI / 2.;
    let wall = Wall {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0., -omega, 0.],
        pivot_m: [0.4, 0., 0.4],
    };
    let mut ws = Workspace::new_with_backend(s, BUDGET, PressureBackend::Multigrid).unwrap();
    let projected = ws
        .project_rigid_wall(
            s,
            AXES.map(|axis| s.velocity(axis)),
            wall,
            1. / 240.,
            SETTINGS,
            || false,
        )
        .unwrap();
    let grid = s.geometry();
    let mut peak: f64 = 0.;
    let mut total = 0.;
    let mut positive = 0.;
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        let lo = point(i, grid.counts());
        let expected = paddle_rate(lo, omega);
        total += expected;
        positive += expected.max(0.);
        if volume == 0. {
            assert!(expected.abs() < 1e-15);
            continue;
        }
        let measured = AXES
            .into_iter()
            .enumerate()
            .map(|(d, axis)| {
                let mut hi = lo;
                hi[d] += 1;
                let rate = |q| {
                    let face = grid.face_index(axis, q).unwrap();
                    projected.velocity(axis)[face] * cut.open_areas(axis)[face]
                };
                rate(hi) - rate(lo)
            })
            .sum::<f64>();
        peak = peak.max((measured - expected).abs() / volume);
    }
    eprintln!(
        "Blade sweeps {positive:e} m³/s, peak residual {peak:e} 1/s, {:?}",
        projected.report()
    );
    assert!(total.abs() < 1e-14 && positive > 0.01);
    assert!(peak < SETTINGS.divergence_limit);
}
