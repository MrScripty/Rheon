use super::{body::wall_stress, *};
use crate::{CollisionMesh, MeshPolicy};

/// A sphere of diameter 1 at the origin.
pub(super) fn sphere() -> CollisionMesh {
    let (rings, parts) = (16, 32);
    let mut vertices = vec![[0., 0., 0.5]];
    for r in 1..rings {
        let (ring, z) = (std::f64::consts::PI * r as f64 / rings as f64).sin_cos();
        for p in 0..parts {
            let (y, x) = (std::f64::consts::TAU * p as f64 / parts as f64).sin_cos();
            vertices.push([0.5 * ring * x, 0.5 * ring * y, 0.5 * z]);
        }
    }
    let bottom = vertices.len();
    vertices.push([0., 0., -0.5]);
    let at = |r: usize, p: usize| 1 + (r - 1) * parts + p % parts;
    let mut faces = Vec::new();
    for p in 0..parts {
        faces.push([0, at(1, p), at(1, p + 1)]);
        faces.push([bottom, at(rings - 1, p + 1), at(rings - 1, p)]);
        for r in 1..rings - 1 {
            let [a, b, c, d] = [at(r, p), at(r, p + 1), at(r + 1, p), at(r + 1, p + 1)];
            faces.extend([[a, c, d], [a, d, b]]);
        }
    }
    CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid).unwrap()
}

pub(super) fn around_sphere(cells: f64, boxes: u32) -> FlowGrid {
    let tank = [[-4., 8.], [-4., 4.], [-4., 4.]];
    FlowGrid::around([[-0.5, 0.5]; 3], tank, 1. / cells, boxes, 0.5).unwrap()
}

pub(super) fn laminar(reynolds: f64) -> FlowSettings {
    FlowSettings::new(1., 1., 1. / reynolds)
}

pub(super) const MEMORY: usize = 1 << 30;

#[test]
fn a_uniform_stream_passes_all_boxes_unchanged() {
    let grid = around_sphere(8., 2);
    assert_eq!(grid.boxes.len(), 2);
    let mut settings = laminar(100.);
    settings.eddy_constant = 0.5;
    let mut flow = VoxelFlow::new(&grid, &[], settings, MEMORY).unwrap();
    for _ in 0..5 {
        let step = flow.step(1.).unwrap();
        assert!(step.net_inflow < 1e-12);
    }
    for f in &flow.levels {
        let n = f.patch.shape.n;
        for (d, u) in f.u.iter().enumerate() {
            let given = if d == 0 { 1. } else { 0. };
            for k in 0..n[2] {
                for j in 0..n[1] {
                    for i in 0..n[0] {
                        let q = f.patch.shape.cell([i, j, k]);
                        assert!((u[q] - given).abs() < 1e-12);
                    }
                }
            }
        }
    }
}

/// Drag of a sphere from Schiller and Naumann's fit to many measurements.
fn sphere_drag(reynolds: f64) -> f64 {
    24. / reynolds * (1. + 0.15 * reynolds.powf(0.687))
}

#[test]
fn a_sphere_has_the_measured_drag_in_nested_boxes() {
    let mesh = sphere();
    let grid = around_sphere(16., 2);
    let mut flow = VoxelFlow::new(&grid, &[&mesh], laminar(100.), MEMORY).unwrap();
    while flow.time_s() < 6. {
        let step = flow.step(6. - flow.time_s()).unwrap();
        assert!(step.net_inflow < 1e-3, "{step:?}");
        assert!(step.iterations.iter().all(|&n| n < 20), "{step:?}");
    }
    let load = flow.loads()[0];
    let area = std::f64::consts::PI / 8.;
    let [drag, side, lift] = load.force_n().map(|f| f / area);
    let expected = sphere_drag(100.);
    assert!((drag / expected - 1.).abs() < 0.06, "{drag} for {expected}");
    assert!(side.abs().max(lift.abs()) < 1e-3 * drag);
    // The moment about any point follows from the force at the center.
    let moment = load.moment_nm([0., 2., 0.]);
    assert!((moment[2] / area - 2. * drag).abs() < 1e-3 * drag);
    let (pressure, speed) = flow.sample([-0.55, 0., 0.]).unwrap();
    assert!((0.3..0.7).contains(&pressure), "{pressure}");
    assert!(speed[0] < 0.5);
    assert!(flow.sample([9., 0., 0.]).is_none());
}

#[test]
fn a_body_passes_through_the_ends_of_boxes() {
    let mesh = sphere();
    let drag = |grid: &FlowGrid| {
        let mut flow = VoxelFlow::new(grid, &[&mesh], laminar(100.), MEMORY).unwrap();
        while flow.time_s() < 2. {
            let step = flow.step(2. - flow.time_s()).unwrap();
            assert!(step.net_inflow < 1e-3, "{step:?}");
        }
        let force = flow.loads()[0].force_n();
        assert!(force[1].abs().max(force[2].abs()) < 2e-2 * force[0]);
        force[0]
    };
    let whole = around_sphere(16., 2);
    let mut front = around_sphere(8., 1);
    front
        .refine(1, [[-0.75, 0.], [-0.75, 0.75], [-0.75, 0.75]])
        .unwrap();
    let mut ends = around_sphere(8., 1);
    for x in [-0.5, 0.5] {
        ends.refine(1, [[x - 0.25, x + 0.25], [-0.5, 0.5], [-0.5, 0.5]])
            .unwrap();
    }
    assert!(ends.cell_count() < whole.cell_count());
    let [coarse, front, ends, whole] = [&around_sphere(8., 1), &front, &ends, &whole].map(drag);
    // The thin slow layer at the front needs the small cubes most.
    assert!((front / whole - 1.).abs() < 0.04, "{front} for {whole}");
    // With large cubes at the sides the drag lies in between.
    assert!(coarse < ends && ends < whole, "{coarse} {ends} {whole}");
}

#[cfg(feature = "parallel")]
#[test]
fn results_do_not_depend_on_the_number_of_threads() {
    let mesh = sphere();
    let run = |threads| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            let mut settings = laminar(1e4);
            settings.eddy_constant = 0.5;
            let grid = around_sphere(12., 2);
            let mut flow = VoxelFlow::new(&grid, &[&mesh], settings, MEMORY).unwrap();
            for _ in 0..3 {
                flow.step(1.).unwrap();
            }
            (flow.loads().to_vec(), flow.levels.pop().unwrap().p)
        })
    };
    assert!(run(1) == run(3));
}

#[test]
fn settings_and_boxes_that_do_not_fit_are_rejected() {
    let good = around_sphere(8., 2);
    let new = |grid: &FlowGrid, settings| VoxelFlow::new(grid, &[], settings, MEMORY).err();
    for change in [
        |s: &mut FlowSettings| s.speed_m_s = 0.,
        |s: &mut FlowSettings| s.density_kg_m3 = f64::NAN,
        |s: &mut FlowSettings| s.kinematic_viscosity_m2_s = -1.,
        |s: &mut FlowSettings| s.courant = 1.3,
        |s: &mut FlowSettings| s.tolerance = 0.,
    ] {
        let mut settings = laminar(100.);
        change(&mut settings);
        assert_eq!(new(&good, settings), Some(FlowError::InvalidSettings));
    }
    // The inner box reaches past the one around it, or too close to its end.
    let n = 2 * (good.boxes[0].high[0] - good.boxes[0].low[0]);
    for (low, high) in [(4, n + 2), (4, n - 1), (1, n - 4), (8, 8)] {
        let mut grid = good.clone();
        grid.boxes[1].low[0] = low;
        grid.boxes[1].high[0] = high;
        assert_eq!(new(&grid, laminar(100.)), Some(FlowError::InvalidGrid));
    }
    let mut flow = VoxelFlow::new(&good, &[], laminar(100.), MEMORY).unwrap();
    assert_eq!(flow.step(0.).err(), Some(FlowError::InvalidSettings));
    // Boxes come after their parents and keep apart.
    let mut grid = good.clone();
    grid.boxes[0].parent = 2;
    assert_eq!(new(&grid, laminar(100.)), Some(FlowError::InvalidGrid));
    let mut grid = good.clone();
    let b = grid.boxes[1];
    grid.boxes.push(FlowBox {
        low: [b.high[0] + 1, b.low[1], b.low[2]],
        ..b
    });
    assert_eq!(new(&grid, laminar(100.)), Some(FlowError::InvalidGrid));
    assert!(grid.clone().refine(1, [[-0.1, 0.1]; 3]).is_err());
    // A body may not reach the inlet.
    let tank = FlowGrid::around(
        [[-0.5, 0.5]; 3],
        [[-0.4, 4.], [-2., 2.], [-2., 2.]],
        0.125,
        1,
        0.,
    );
    let cut = VoxelFlow::new(&tank.unwrap(), &[&sphere()], laminar(100.), MEMORY).err();
    assert!(matches!(cut, Some(FlowError::Geometry(_))), "{cut:?}");
}

#[test]
fn the_law_of_the_wall_joins_both_of_its_layers() {
    let nu = 1e-5;
    // Close to the wall the speed is proportional to the distance.
    let stress = wall_stress(0.01, 1e-3, nu);
    assert!((stress / (0.01 * nu / 1e-3) - 1.).abs() < 1e-3);
    // Far from it the logarithm holds.
    let friction = wall_stress(10., 0.1, nu).sqrt();
    let speed = (0.1 * friction / nu).ln() / 0.41 + 5.2;
    assert!((speed * friction / 10. - 1.).abs() < 1e-3);
}

#[test]
fn a_turning_grid_keeps_a_uniform_stream() {
    let grid = around_sphere(8., 2);
    let mut settings = laminar(100.);
    settings.turn = Some(FlowTurn {
        rate_rad_s: 3.,
        center_m: [0.3, -0.2],
    });
    let mut flow = VoxelFlow::new(&grid, &[], settings, MEMORY).unwrap();
    for _ in 0..5 {
        let step = flow.step(1.).unwrap();
        assert!(step.net_inflow < 1e-12);
    }
    for point in [[0., 0., 0.], [3., 2., 2.], [-0.9, 0.2, 0.4]] {
        let (_, u) = flow.sample(point).unwrap();
        assert!((u[0] - 1.).abs() < 1e-12 && u[1].abs().max(u[2].abs()) < 1e-12);
    }
}

/// Slow flow around a turning sphere has the torque 8πμR³ω. A Reynolds number
/// of 1 adds less than 0.1%.
#[test]
fn a_turning_sphere_has_the_exact_torque() {
    let mesh = sphere();
    let (rate, nu) = (2., 0.5);
    let mut settings = FlowSettings::new(0.1, 1., nu);
    settings.turn = Some(FlowTurn {
        rate_rad_s: rate,
        center_m: [0.; 2],
    });
    let mut flow = VoxelFlow::new(&around_sphere(12., 2), &[&mesh], settings, MEMORY).unwrap();
    while flow.time_s() < 0.6 {
        flow.step(0.6 - flow.time_s()).unwrap();
    }
    let load = flow.loads()[0];
    let torque = load.moment_nm([0.; 3]);
    let exact = -8. * std::f64::consts::PI * nu * 0.125 * rate;
    assert!(
        (torque[0] / exact - 1.).abs() < 0.05,
        "{torque:?} for {exact}"
    );
    assert!(torque[1].abs().max(torque[2].abs()) < 1e-3 * exact.abs());
}
