//! Manufactured mass-orthogonal projection with X pressure ends, Y walls
//! and a Z seam. The predictor uses interval intersections of the prism.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProjectionWorkspace as Workspace, MaterialProperties,
        OpenBoundaries, OpenFace, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
    },
};

type Point = [usize; 3];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: usize = 8;
const H: [f64; 3] = [0.125, 0.0625, 0.09375];
const BOX: [[f64; 2]; 3] = [[2.25, 5.75], [2.5, 5.5], [2.125, 5.25]];
const RHO: f64 = 2.;
const DT: f64 = 1. / 64.;
const LIMIT: usize = 32 << 20;
const SOLVE: PressureSettings = PressureSettings {
    relative_residual: 2e-13,
    absolute_residual: 1e-14,
    divergence_limit: 1e-8,
    max_iterations: 2000,
};

fn model(fraction: f64) -> Simulation {
    let grid = GridGeometry::new([N as u64; 3], H, [0.; 3]).unwrap();
    let corners = (0_usize..8)
        .map(|i| std::array::from_fn(|d| H[d] * BOX[d][(i >> d) & 1]))
        .collect();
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
    let mesh = CollisionMesh::new(corners, triangles, MeshPolicy::ConvexSolid).unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut open = OpenBoundaries::default();
    open.0[0] = [0., 2.].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 300.,
            },
        })
    });
    let mut liquid = vec![1.; grid.cell_len()];
    liquid[grid.cell_index([2, 2, 3]).unwrap()] = fraction;
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    Simulation::new_with_cut_cells(
        grid,
        MaterialPair::new(fluid, fluid),
        &liquid,
        VoxelMaterialConfig {
            pressure: SOLVE,
            gravity: [1., 0., 0.],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            open_boundaries: open,
            ..Default::default()
        },
        PressureBackend::Cpu,
        &cut,
    )
    .unwrap()
}

fn coordinate(i: usize, [nx, ny, _]: Point) -> Point {
    [i % nx, i / nx % ny, i / nx / ny]
}

fn wet(q: Point, face: Option<usize>) -> f64 {
    let mut solid = 1.;
    for (d, [lo, hi]) in BOX.into_iter().enumerate() {
        let a = q[d] as f64;
        if face == Some(d) {
            if !(lo..hi).contains(&a) {
                return 1.;
            }
        } else {
            solid *= ((a + 1.).min(hi) - a.max(lo)).max(0.);
        }
    }
    1. - solid
}

fn pressure(q: Point) -> f64 {
    let [x, y, z] = q.map(|i| i as f64 + 0.5);
    x / 4. + x * (N as f64 - x) * (1. + y / 8. + z / 16.) / 16.
}

// Return (mass, target speed, predictor). The four loop faces carry
// equal flux magnitudes, including the quarter-open Y face.
fn link(d: usize, q: Point) -> (f64, f64, f64) {
    let volume = H.iter().product::<f64>();
    let area = wet(q, Some(d)) * volume / H[d];
    let end = q[d] == 0 || q[d] == N;
    if area == 0. || (end && d == 1) {
        return (0., 0., 0.);
    }
    let mut left = q;
    let mut right = q;
    left[d] = (q[d] + N - 1) % N;
    right[d] %= N;
    let (jump, halves) = match (d, q[d]) {
        (0, 0) => (pressure(right), 1.),
        (0, N) => (2. - pressure(left), 1.),
        _ => (
            pressure(right) - pressure(left),
            wet(left, None) + wet(right, None),
        ),
    };
    let mass = RHO * volume * halves / 2.;
    let rate = match (d, q) {
        (0, [2, 2, 3]) | (1, [2, 3, 3]) => 1. / 4096.,
        (0, [2, 3, 3]) | (1, [1, 3, 3]) => -1. / 4096.,
        _ => 0.,
    };
    let u = rate / area;
    (mass, u, u + DT * area * jump / mass)
}

fn check(backend: PressureBackend) {
    let sim = model(1.);
    let s = sim.state();
    let grid = s.geometry();
    let mut ws = Workspace::new_with_backend(s, LIMIT, backend).unwrap();
    let bytes = ws.allocated_bytes();
    let mut star = AXES.map(|a| vec![0.; grid.face_len(a)]);
    let mut gravity = star.clone();
    for (d, field) in star.iter_mut().enumerate() {
        for (i, u) in field.iter_mut().enumerate() {
            let q = coordinate(i, grid.face_counts(AXES[d]));
            let (mass, _, predictor) = link(d, q);
            *u = predictor;
            if d == 0 && mass > 0. {
                gravity[d][i] = DT;
            }
        }
    }
    let predictor = star.each_ref().map(Vec::as_slice);
    let solved = ws
        .project_cut_mass_adjoint(s, predictor, DT, SOLVE, || false)
        .unwrap();
    let u = AXES.map(|axis| solved.velocity(axis));
    let p = solved.pressure();
    for (i, &value) in p.iter().enumerate() {
        let q = coordinate(i, grid.counts());
        if wet(q, None) > 0. {
            assert!((value - pressure(q)).abs() < 1e-9, "{q:?} {value}");
        }
    }
    let (mut before, mut after, mut removed) = (0., 0., 0.);
    for (d, field) in u.iter().enumerate() {
        for (i, &speed) in field.iter().enumerate() {
            let q = coordinate(i, grid.face_counts(AXES[d]));
            let (m, expected, input) = link(d, q);
            assert!((speed - expected).abs() < 1e-10, "{d} {q:?} {speed}");
            if d == 2 && q[d] == N {
                continue; // duplicate seam
            }
            before += 0.5 * m * input.powi(2);
            after += 0.5 * m * speed.powi(2);
            removed += 0.5 * m * (input - speed).powi(2);
        }
    }
    assert!(after > 0. && removed > 0.);
    assert!((before - after - removed).abs() < 1e-10 * before);
    let work = s.cut_mass_adjoint_work_for(p, u).unwrap();
    // The mixed XY pressure difference is 1/32 Pa, so the loop
    // exchanges 1/(32*4096) W between axes with zero net work.
    assert!((work.free_power_w[0] - 1. / 131072.).abs() < 1e-10);
    assert!((work.free_power_w[1] + 1. / 131072.).abs() < 1e-10);
    assert!(work.free_power_w.iter().sum::<f64>().abs() < 1e-10);
    assert_eq!(work.abs_defect_power_w, [0.; 3]);
    let standard = s.cut_pressure_work_for(p, u).unwrap();
    // In loop order the inertial-to-flux area ratios are
    // 13/16, 7/4, 5/8 and 1. Their weighted jump is 27/128 Pa.
    assert!((standard.free_power_w.iter().sum::<f64>() + 27. / (128. * 4096.)).abs() < 1e-10);

    // Uniform gravity is a standard pressure gradient. It ceases to be
    // one in the changed metric, even with the same two reservoir pressures.
    let body = gravity.each_ref().map(Vec::as_slice);
    let drift = ws
        .project_cut_mass_adjoint(s, body, DT, SOLVE, || false)
        .unwrap();
    assert!(
        AXES.iter()
            .any(|&a| drift.velocity(a).iter().any(|v| v.abs() > 1e-5))
    );
    let mut polls = 0;
    assert!(matches!(
        ws.project_cut_mass_adjoint(s, predictor, DT, SOLVE, || {
            polls += 1;
            polls > 1
        }),
        Err(Error::Cancelled)
    ));
    let rest = ws.project(s, body, DT, SOLVE, || false).unwrap();
    for axis in AXES {
        assert!(rest.velocity(axis).iter().all(|v| v.abs() < 1e-10));
    }
    for (i, &p) in rest.pressure().iter().enumerate() {
        let q = coordinate(i, grid.counts());
        if wet(q, None) > 0. {
            assert!((p - RHO * H[0] * (q[0] as f64 + 0.5)).abs() < 1e-9);
        }
    }
    assert_eq!(ws.allocated_bytes(), bytes);
    assert!(s.pressure().is_none());
}

#[test]
fn cut_gradient_recovers_pressure_and_preserves_circulation() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        check(backend);
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_cut_gradient_recovers_pressure_and_preserves_circulation() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        check(backend);
    }
}

#[test]
fn mixed_wet_cell_rejects_comparison_even_at_equal_density() {
    let sim = model(0.5);
    let s = sim.state();
    let mut ws = Workspace::new(s, LIMIT).unwrap();
    let fields = AXES.map(|a| vec![0.; s.geometry().face_len(a)]);
    let u = fields.each_ref().map(Vec::as_slice);
    assert!(matches!(
        ws.project_cut_mass_adjoint(s, u, DT, SOLVE, || false),
        Err(Error::UnsupportedPressureBalance)
    ));
    ws.project(s, u, DT, SOLVE, || false).unwrap();
}
