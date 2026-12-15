//! Public weighted projection on a sealed anisotropic grid. Compute every
//! footprint and both endpoint moments directly from the rectangular solid.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, OperatorError,
    PressureSettings,
    voxel_material::{
        CutPressureWeights, Inflow, MaterialPair, MaterialProjectionWorkspace as Workspace,
        MaterialProperties, OpenFace, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
    },
};
use std::array;

type Point = [usize; 3];
type Fields = [Vec<f64>; 3];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: Point = [16, 18, 20];
const H: [f64; 3] = [0.125, 0.0625, 0.09375];
const ORIGIN: [f64; 3] = [-0.5, 1.25, -2.];
// The low Z and high Y walls lie on faces. Low Y is half wet.
const LOW: [f64; 3] = [6.25, 7.5, 8.];
const HIGH: [f64; 3] = [9.125, 10., 12.25];
const DT: f64 = 1. / 64.;
const LIMIT: usize = 64 << 20;
const SOLVE: PressureSettings = PressureSettings {
    relative_residual: 2e-13,
    absolute_residual: 1e-14,
    divergence_limit: 1e-8,
    max_iterations: 2000,
};

fn geometry(shift: f64, shear: f64) -> CutCellGeometry {
    let grid = GridGeometry::new(N.map(|n| n as u64), H, ORIGIN).unwrap();
    let vertices = (0..8)
        .map(|i| {
            let mut p = array::from_fn(|d| {
                let t = if i & (1 << d) == 0 { LOW[d] } else { HIGH[d] };
                ORIGIN[d] + t * H[d]
            });
            p[0] += H[0] * (shift + if i & 2 == 0 { 0. } else { shear });
            p
        })
        .collect();
    let mesh = CollisionMesh::new(
        vertices,
        vec![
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
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap()
}

fn model(cut: &CutCellGeometry, phase: f64, physics: VoxelMaterialPhysics<'_>) -> Simulation {
    let grid = cut.geometry();
    let liquid = MaterialProperties::new(4., 0.).unwrap();
    let gas = MaterialProperties::new(1.5, 0.).unwrap();
    Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(liquid, gas),
        &vec![phase; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: SOLVE,
            memory_limit: LIMIT,
        },
        physics,
        PressureBackend::Cpu,
        cut,
    )
    .unwrap()
}

fn point(i: usize, [nx, ny, _]: Point) -> Point {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

fn overlap(q: Point, d: usize) -> f64 {
    let left = q[d] as f64;
    ((left + 1.).min(HIGH[d]) - left.max(LOW[d])).max(0.)
}

// Integrate rays independently of patch clipping and MAC indexing. The
// minimum-norm solution is affine in i. Solve its two scalar equations.
fn face(q: Point, d: usize, links: usize) -> (f64, f64) {
    let b = (d + 1) % 3;
    let c = (d + 2) % 3;
    let footprint = overlap(q, b) * overlap(q, c);
    let x = q[d] as f64;
    let area = H[b] * H[c];
    let (w, i) = if x < LOW[d] {
        let first = LOW[d].ceil() - 1.;
        (LOW[d] - first, first - x)
    } else if x > HIGH[d] {
        let first = HIGH[d].floor() + 1.;
        (first - HIGH[d], x - first)
    } else {
        return (area * (1. - footprint), 1.);
    };
    if i >= links as f64 {
        return (area, 1.);
    }
    let s1 = (0..links).sum::<usize>() as f64;
    let s2 = (0..links).map(|j| j * j).sum::<usize>() as f64;
    let slope = (-(links as f64) * w * w / 2. - s1 * (w - 0.5)) / (links as f64 * s2 - s1 * s1);
    let intercept = (w - 0.5 - s1 * slope) / links as f64;
    (area, 1. + footprint * (intercept + i * slope))
}

#[test]
fn every_link_and_the_global_wet_volume_and_first_moment_match_the_box() {
    let cut = geometry(0., 0.);
    let grid = cut.geometry();
    let extents: [f64; 3] = array::from_fn(|d| H[d] * N[d] as f64);
    let volume = extents.iter().product::<f64>();
    let solid = (0..3).map(|d| H[d] * (HIGH[d] - LOW[d])).product::<f64>();
    for links in [3, 4, 6] {
        let weights = CutPressureWeights::new(&cut, links, LIMIT).unwrap();
        for (d, axis) in AXES.into_iter().enumerate() {
            let scale = weights.scale(axis);
            assert_eq!(scale.len(), grid.face_len(axis));
            let mut wet = 0.;
            let mut moment = 0.;
            for (i, &t) in scale.iter().enumerate() {
                let q = point(i, grid.face_counts(axis));
                let (area, expected) = face(q, d, links);
                assert!(
                    t > 0. && (t - expected).abs() < 3e-14,
                    "{axis:?} {q:?}: {t} vs {expected}"
                );
                assert!((cut.open_areas(axis)[i] - area).abs() < 1e-15);
                let outer = q[d] == 0 || q[d] == N[d];
                if outer || area == 0. {
                    assert_eq!(t, 1.);
                }
                // Outer walls retain prescribed half volumes. The first
                // moment is the integrated pressure reaction for p=x_d²/2.
                let prism = area * H[d] * t * if outer { 0.5 } else { 1. };
                wet += prism;
                moment += prism * q[d] as f64 * H[d];
            }
            let expected = 0.5 * (volume * extents[d] - solid * (LOW[d] + HIGH[d]) * H[d]);
            assert!((wet - (volume - solid)).abs() < 5e-13);
            assert!((moment - expected).abs() < 5e-13);
        }
    }
}

// A single circulation has equal physical volume flux on four faces.
// One is partially open and two intersect the normal wall stencil.
fn circulation(d: usize, q: Point, area: f64) -> f64 {
    let rate = 1. / 16384.;
    match (d, q) {
        (0, [6, 7, 9]) | (1, [6, 8, 9]) => rate / area,
        (0, [6, 8, 9]) | (1, [5, 8, 9]) => -rate / area,
        _ => 0.,
    }
}

const G: [f64; 3] = [0.75, -1.25, 0.5];
const CURVATURE: [f64; 3] = [0.5, -0.25, 0.875];

fn predictor(grid: &GridGeometry, quadratic: bool, moving: bool) -> Fields {
    array::from_fn(|d| {
        let axis = AXES[d];
        (0..grid.face_len(axis))
            .map(|i| {
                let q = point(i, grid.face_counts(axis));
                let (area, scale) = face(q, d, 6);
                if q[d] == 0 || q[d] == N[d] || area == 0. {
                    return 0.;
                }
                let a = if quadratic {
                    CURVATURE[d] * q[d] as f64 * H[d]
                } else {
                    G[d]
                };
                let speed = if moving { circulation(d, q, area) } else { 0. };
                speed + DT * scale * a
            })
            .collect()
    })
}

fn solve_manufactured(backend: PressureBackend, phase: f64, rho: f64) {
    let cut = geometry(0., 0.);
    let grid = cut.geometry();
    let owner = model(&cut, phase, Default::default());
    let state = owner.state();
    let weights = CutPressureWeights::new(&cut, 6, LIMIT).unwrap();
    let mut ws = Workspace::new_with_backend(state, LIMIT, backend).unwrap();
    for (quadratic, moving) in [(false, false), (true, false), (true, true)] {
        let star = predictor(grid, quadratic, moving);
        let result = ws
            .project_cut_weighted(
                state,
                &weights,
                star.each_ref().map(Vec::as_slice),
                DT,
                SOLVE,
                || false,
            )
            .unwrap();
        assert!(result.report().actual_divergence_max <= SOLVE.divergence_limit);
        let pressure = |q: Point| {
            (0..3)
                .map(|d| {
                    let x = (q[d] as f64 + 0.5) * H[d];
                    rho * if quadratic {
                        0.5 * CURVATURE[d] * x * x
                    } else {
                        G[d] * x
                    }
                })
                .sum::<f64>()
        };
        let offset = result.pressure()[0] - pressure([0; 3]);
        for (i, &p) in result.pressure().iter().enumerate() {
            let q = point(i, N);
            if (0..3).any(|d| overlap(q, d) < 1.) {
                assert!((p - offset - pressure(q)).abs() < 1e-9, "cell {q:?}");
            }
        }
        let mut work = 0.;
        for (d, axis) in AXES.into_iter().enumerate() {
            for (i, &v) in result.velocity(axis).iter().enumerate() {
                let q = point(i, grid.face_counts(axis));
                let (area, scale) = face(q, d, 6);
                let exact = if moving { circulation(d, q, area) } else { 0. };
                assert!((v - exact).abs() < 1e-10, "{axis:?} face {q:?}");
                // Stored mass rho A h T acts on speeds divided by T.
                work += rho * area * H[d] / scale * v * (v - star[d][i]);
            }
        }
        assert!(work.abs() < 1e-12);
    }
}

#[test]
fn linear_and_quadratic_heads_recover_nominal_pressure_and_physical_flux() {
    solve_manufactured(PressureBackend::Cpu, 1., 4.);
    solve_manufactured(PressureBackend::Multigrid, 0., 1.5);
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_recovers_weighted_heads_and_cut_face_circulation() {
    solve_manufactured(PressureBackend::Cuda, 1., 4.);
    solve_manufactured(PressureBackend::CudaMultigrid, 0., 1.5);
}

#[test]
fn failed_candidates_do_not_publish_or_contaminate_the_next_solve() {
    let cut = geometry(0., 0.);
    let owner = model(&cut, 1., Default::default());
    let state = owner.state();
    let fractions = state.liquid_fraction().to_vec();
    let weights = CutPressureWeights::new(&cut, 6, LIMIT).unwrap();
    let star = predictor(cut.geometry(), true, true);
    let input = star.each_ref().map(Vec::as_slice);
    let mut ws = Workspace::new(state, LIMIT).unwrap();
    let bytes = ws.allocated_bytes();
    let mut calls = 0;
    assert!(matches!(
        ws.project_cut_weighted(state, &weights, input, DT, SOLVE, || {
            calls += 1;
            calls > 2
        }),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        ws.project_cut_weighted(state, &weights, input, 0., SOLVE, || false),
        Err(Error::Operator(OperatorError::InvalidTimeStep))
    ));
    let mut fresh = Workspace::new(state, LIMIT).unwrap();
    let expected = fresh
        .project_cut_weighted(state, &weights, input, DT, SOLVE, || false)
        .unwrap();
    let retry = ws
        .project_cut_weighted(state, &weights, input, DT, SOLVE, || false)
        .unwrap();
    assert_eq!(retry.pressure(), expected.pressure());
    for axis in AXES {
        assert_eq!(retry.velocity(axis), expected.velocity(axis));
        assert!(state.velocity(axis).iter().all(|&v| v == 0.));
    }
    assert_eq!(ws.allocated_bytes(), bytes);
    assert_eq!(state.liquid_fraction(), fractions);
    assert_eq!(state.generation(), 0);
    assert_eq!(state.time(), 0.);
    assert!(state.pressure().is_none());
}

#[test]
fn settings_clearance_orientation_and_array_budget_are_checked() {
    let cut = geometry(0., 0.);
    for links in [0, 2, usize::MAX] {
        assert!(matches!(
            CutPressureWeights::new(&cut, links, LIMIT),
            Err(Error::InvalidSettings)
        ));
    }
    for other in [geometry(-0.5, 0.), geometry(0., 0.25)] {
        assert!(matches!(
            CutPressureWeights::new(&other, 6, LIMIT),
            Err(Error::UnsupportedPressureBalance)
        ));
    }
    let bytes = AXES
        .into_iter()
        .map(|a| cut.geometry().face_len(a) * size_of::<f64>())
        .sum::<usize>();
    let weights = CutPressureWeights::new(&cut, 6, bytes).unwrap();
    assert_eq!(weights.allocated_bytes(), bytes);
    for limit in [0, bytes - 1] {
        assert_eq!(
            CutPressureWeights::new(&cut, 6, limit).err(),
            Some(Error::BufferLimit {
                required: bytes,
                limit
            })
        );
    }
}

#[test]
fn geometry_and_phase_restrictions_apply_even_to_a_zero_predictor() {
    let cut = geometry(0., 0.);
    let weights = CutPressureWeights::new(&cut, 6, LIMIT).unwrap();
    let zero = AXES.map(|a| vec![0.; cut.geometry().face_len(a)]);
    let check = |owner: Simulation, error| {
        let state = owner.state();
        let mut ws = Workspace::new(state, LIMIT).unwrap();
        let result = ws.project_cut_weighted(
            state,
            &weights,
            zero.each_ref().map(Vec::as_slice),
            DT,
            SOLVE,
            || false,
        );
        assert_eq!(result.err(), Some(error));
    };
    check(
        model(&geometry(0.125, 0.), 1., Default::default()),
        Error::GeometryMismatch,
    );
    check(
        model(&cut, 0.5, Default::default()),
        Error::UnsupportedPressureBalance,
    );
    let periodic = VoxelMaterialPhysics {
        periodic_axes: [false, true, false],
        ..Default::default()
    };
    check(model(&cut, 1., periodic), Error::UnsupportedPressureBalance);
    let mut open = VoxelMaterialPhysics::default();
    open.open_boundaries.0[0][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 300.,
        },
    });
    check(model(&cut, 1., open), Error::UnsupportedPressureBalance);
}

#[test]
fn weighted_reaction_matches_the_integrated_gradient_independent_of_datum() {
    let cut = geometry(0., 0.);
    let grid = cut.geometry();
    let centre: [f64; 3] = array::from_fn(|d| ORIGIN[d] + (LOW[d] + HIGH[d]) * H[d] / 2.);
    let volume = (0..3).map(|d| (HIGH[d] - LOW[d]) * H[d]).product::<f64>();
    for k in [3, 4, 6] {
        let weights = CutPressureWeights::new(&cut, k, LIMIT).unwrap();
        let mut p = vec![0.; grid.cell_len()];
        for gauge in [0., -512., 16.] {
            for (i, value) in p.iter_mut().enumerate() {
                if cut.fluid_volumes()[i] == 0. {
                    *value = f64::NAN;
                    continue;
                }
                let q = point(i, N);
                let x = grid.cell_position(q).unwrap();
                *value = gauge
                    + (0..3)
                        .map(|d| x[d] * (G[d] + 0.5 * CURVATURE[d] * x[d]))
                        .sum::<f64>();
            }
            for (d, v) in weights
                .pressure_force_n(&p)
                .unwrap()
                .into_iter()
                .enumerate()
            {
                let exact = -volume * (G[d] + CURVATURE[d] * centre[d]);
                assert!(
                    (v - exact).abs() < 5e-13,
                    "axis {d}, links {k}, force {v}, expected {exact}"
                );
            }
        }
        assert_eq!(
            weights.pressure_force_n(&p[1..]),
            Err(Error::LengthMismatch)
        );
        p[0] = f64::INFINITY;
        assert_eq!(weights.pressure_force_n(&p), Err(Error::ArithmeticFailure));
    }
}
