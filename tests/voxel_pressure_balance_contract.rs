//! Manufactured Cartesian pressure samples on the closed CAD bracket.
#![cfg(not(target_arch = "wasm32"))]

use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::import_mesh,
    voxel_material::{
        MaterialPair, MaterialProperties, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState as State,
    },
};
use std::path::Path;

type Vector = [f64; 3];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 2_usize.saturating_pow(33);
const TOL: f64 = 2e-11;

fn bracket(n: usize, offset: f64) -> Simulation {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let mut obj = import_mesh(&path, Default::default()).unwrap();
    let h = 1. / n as f64;
    for v in &mut obj.vertices {
        v[0] += offset * h;
    }
    let mesh =
        CollisionMesh::new(obj.vertices, obj.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([n as u64; 3], [h; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
    let fluid = MaterialProperties::new(1., 0.001).unwrap();
    let mut s = Simulation::new_with_cut_cells(
        grid,
        MaterialPair::new(fluid, fluid),
        &vec![1.; n.pow(3)],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
            gravity: [0.; 3],
        },
        Default::default(),
        PressureBackend::Cpu,
        &cut,
    )
    .unwrap();
    // Ownership is geometric. Keep the smallest profile allocation since
    // the manufactured fields never advance the accepted state.
    s.enable_edge_wall_strips_to_depth(2, 1. / 128.).unwrap();
    s
}

#[derive(Clone, Copy)]
enum Field {
    Affine,
    Quadratic,
}

impl Field {
    fn value(self, [x, y, z]: Vector) -> f64 {
        let p = 2. + 1.1 * x - 0.43 * y + 0.61 * z;
        match self {
            Self::Affine => p,
            Self::Quadratic => {
                p + 0.75 * x * x - 0.55 * y * y + 0.35 * z * z + 0.23 * x * y - 0.31 * y * z
                    + 0.47 * x * z
            }
        }
    }

    fn gradient(self, [x, y, z]: Vector) -> Vector {
        match self {
            Self::Affine => [1.1, -0.43, 0.61],
            Self::Quadratic => [
                1.1 + 1.5 * x + 0.23 * y + 0.47 * z,
                -0.43 - 1.1 * y + 0.23 * x - 0.31 * z,
                0.61 + 0.7 * z - 0.31 * y + 0.47 * x,
            ],
        }
    }

    // Two non-overlapping rectangular arms. The integral of an affine
    // gradient over each box is its volume times its value at the centre.
    fn exact(self, shift_m: f64) -> Vector {
        let shelf = self.gradient([0.50 + shift_m, 0.315, 0.50]);
        let upright = self.gradient([0.315 + shift_m, 0.605, 0.50]);
        std::array::from_fn(|d| -0.21 * 0.44 * (0.58 * shelf[d] + 0.37 * upright[d]))
    }

    fn samples(self, n: usize) -> Vec<f64> {
        let x = |i| (i as f64 + 0.5) / n as f64;
        (0..n.pow(3))
            .map(|i| self.value([x(i % n), x(i / n % n), x(i / n / n)]))
            .collect()
    }
}

// On the full box the interior pressure jumps telescope to the two
// exterior planes. Subtract those full-grid jumps from the active-face
// sum. Every face with an aperture carries half of each adjacent wet
// volume. Continuing p through dry cells is harmless in the telescoping sum.
fn applied(cut: &CutCellGeometry, p: &[f64]) -> Vector {
    let grid = cut.geometry();
    let n = grid.counts()[0];
    let wet = cut.fluid_volumes();
    let full = grid.cell_volume();
    std::array::from_fn(|d| {
        let stride = [1, n, n * n][d];
        let axis = AXES[d];
        let areas = cut.open_areas(axis);
        let mut force = 0.;
        for hi in stride..p.len() {
            if (hi / stride).is_multiple_of(n) {
                continue;
            }
            let lo = hi - stride;
            if wet[lo] == full && wet[hi] == full {
                continue;
            }
            let q = [hi % n, hi / n % n, hi / n / n];
            let active = if areas[grid.face_index(axis, q).unwrap()] > 0. {
                0.5 * (wet[lo] + wet[hi])
            } else {
                0.
            };
            force += (active - full) * (p[hi] - p[lo]);
        }
        force * n as f64
    })
}

#[derive(Default, Clone, Copy)]
struct Integral {
    patches: usize,
    area: f64,
    normal_area: Vector,
    cell: Vector,
    linear: Vector,
    quadratic: Vector,
}

fn integrals(s: &State, field: Field) -> [Integral; 4] {
    let cut = s.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let n = grid.counts()[0];
    let h = grid.spacing()[0];
    let mut totals = [Integral::default(); 4];
    for unit in s.cut_wall_units() {
        let u = unit.unwrap();
        let group = match u.strip_fraction.into_iter().sum::<f64>() {
            2. => 1,
            0. => 3,
            _ => 2,
        };
        let w = u.wall;
        let q = [w.cell % n, w.cell / n % n, w.cell / n / n];
        let x = grid.cell_position(q).unwrap();
        let cell = field.value(x);
        // The secant of a quadratic equals its analytical derivative at
        // the midpoint of the connected stencil, also for one-sided slopes.
        let mut linear = cell;
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut high = q;
            high[d] += 1;
            let open = |face| cut.open_areas(axis)[grid.face_index(axis, face).unwrap()] > 0.;
            let mut at = x;
            at[d] += match (open(q), open(high)) {
                (true, true) => 0.,
                (true, false) => -0.5 * h,
                (false, true) => 0.5 * h,
                (false, false) => continue,
            };
            linear += (w.centroid_m[d] - x[d]) * field.gradient(at)[d];
        }
        let mut mean = field.value(w.centroid_m);
        if let Field::Quadratic = field {
            let c = w.covariance_m2();
            mean += 0.75 * c[0][0] - 0.55 * c[1][1] + 0.35 * c[2][2] + 0.23 * c[0][1]
                - 0.31 * c[1][2]
                + 0.47 * c[0][2];
        }
        let [a, b, c] = w.area_vector_m2;
        for idx in [0, group] {
            let r = &mut totals[idx];
            r.patches += 1;
            r.area += a.hypot(b).hypot(c);
            for (d, da) in w.area_vector_m2.into_iter().enumerate() {
                r.normal_area[d] += da;
                r.cell[d] -= da * cell;
                r.linear[d] -= da * linear;
                r.quadratic[d] -= da * mean;
            }
        }
    }
    totals
}

fn near(actual: f64, expected: f64, tol: f64) {
    assert!(
        (actual - expected).abs() <= tol,
        "{actual:e} vs {expected:e} with tolerance {tol:e}"
    );
}

fn check(n: usize, offset: f64, sweep: bool) {
    let sim = bracket(n, offset);
    let s = sim.state();
    for (name, field) in [("affine", Field::Affine), ("quadratic", Field::Quadratic)] {
        let exact = field.exact(offset / n as f64);
        let expected = integrals(s, field);
        let mut p = field.samples(n);
        let face_force = applied(s.cut_cell_geometry().unwrap(), &p);
        let balance = s.cut_pressure_balance_for(&p).unwrap();
        near(balance.total.area_m2, 1.4198, TOL);
        let regions = [balance.refined, balance.mixed, balance.unrefined];
        near(
            regions.iter().map(|v| v.quadratic_area_m2).sum(),
            balance.total.quadratic_area_m2,
            TOL,
        );
        for d in 0..3 {
            near(expected[0].quadratic[d], exact[d], TOL);
            near(balance.total.quadratic_n[d], exact[d], TOL);
            if let Field::Affine = field {
                near(balance.total.linear_n[d], exact[d], TOL);
            }
            near(balance.total.applied_n[d], face_force[d], TOL);
            near(
                regions.iter().map(|r| r.applied_n[d]).sum(),
                face_force[d],
                TOL,
            );
        }
        let rows = [
            balance.total,
            balance.refined,
            balance.mixed,
            balance.unrefined,
        ];
        if !sweep {
            for (v, &volume) in p
                .iter_mut()
                .zip(s.cut_cell_geometry().unwrap().fluid_volumes())
            {
                // Dry values do not participate in any connected stencil.
                *v = if volume > 0. { *v + 8. } else { f64::NAN };
            }
            let shifted = s.cut_pressure_balance_for(&p).unwrap();
            let other = [
                shifted.total,
                shifted.refined,
                shifted.mixed,
                shifted.unrefined,
            ];
            for ((a, b), r) in rows.iter().zip(other).zip(expected) {
                for (x, y) in [
                    (a.cell_n, b.cell_n),
                    (a.linear_n, b.linear_n),
                    (a.quadratic_n, b.quadratic_n),
                    (a.applied_n, b.applied_n),
                ] {
                    for d in 0..3 {
                        near(y[d] - x[d], -8. * r.normal_area[d], TOL);
                    }
                }
            }
        }
        for ((label, row), oracle) in ["total", "refined", "mixed", "unrefined"]
            .into_iter()
            .zip(rows)
            .zip(expected)
        {
            assert_eq!(row.patches, oracle.patches);
            assert!(row.patches > 0);
            near(row.area_m2, oracle.area, TOL);
            // Each cut cell in these two-box fixtures has an open octant
            // with two axial steps per direction and three face diagonals.
            near(row.quadratic_area_m2, oracle.area, TOL);
            for d in 0..3 {
                near(row.cell_n[d], oracle.cell[d], TOL);
                near(row.linear_n[d], oracle.linear[d], TOL);
                near(row.quadratic_n[d], oracle.quadratic[d], TOL);
            }
            if sweep {
                let prefix = format!(
                    "BALANCE,{n},{offset},{name},{label},{},{:.17e},{:.17e}",
                    row.patches, row.area_m2, row.quadratic_area_m2
                );
                let values = [
                    exact,
                    row.cell_n,
                    row.linear_n,
                    row.quadratic_n,
                    row.applied_n,
                ]
                .into_iter()
                .flatten()
                .map(|x| format!("{x:.17e}"))
                .collect::<Vec<_>>();
                println!("{prefix},{}", values.join(","));
            }
        }
    }
    assert_eq!(s.generation(), 0);
    assert!(s.pressure().is_none());
}

#[test]
fn fixed_and_shifted_bracket_integrate_manufactured_pressure_without_stepping() {
    for offset in [0., 0.25] {
        check(16, offset, false);
    }
}

#[test]
#[ignore = "dense CAD pressure sweep, run in release mode with --nocapture"]
fn bracket_pressure_balance_density_sweep() {
    println!(
        "\nBALANCE,n,offset_x_cells,field,region,patches,area_m2,quadratic_area_m2,exact_x_n,exact_y_n,exact_z_n,cell_x_n,cell_y_n,cell_z_n,linear_x_n,linear_y_n,linear_z_n,quadratic_x_n,quadratic_y_n,quadratic_z_n,applied_x_n,applied_y_n,applied_z_n"
    );
    for n in [32, 48, 64, 96, 128, 192, 256] {
        check(n, 0., true);
    }
    for (n, offset) in [(96, 0.72), (96, -0.28), (128, 0.28), (128, -0.72)] {
        check(n, offset, true);
    }
}
