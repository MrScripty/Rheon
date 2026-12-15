//! Frozen tangential acceleration in rectangular bands beside the bracket.
//! voxel_wall_response cpu-mg|cuda-mg N
//! Each row projects one independent predictor from rest. Density is
//! 1 kg/m³ and acceleration is -1 m/s² along Y (X wall) or X (Y/Z walls).
#[path = "support/pressure_geometry.rs"]
mod pressure_geometry;

use pressure_geometry::{LIMIT, SETTINGS};
use rheon::{
    Axis, CutCellGeometry,
    voxel_material::{
        Inflow, MaterialPair, MaterialProjectionWorkspace, MaterialProperties, OpenBoundaries,
        OpenFace, PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation,
    },
};
use std::{error::Error, io::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const HEADER: &str = "backend,n,normal,depth_m,volume_m3,applied_n,cell_n,linear_n,quadratic_n,divergence_s_inv,iterations";
const SOLID: f64 = 0.44 * 0.21 * (0.58 + 0.37);
const DT: f64 = 0.001;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const DEPTHS: [f64; 2] = [1. / 32., 1. / 128.];

fn initial(n: usize, backend: PressureBackend) -> Result<Simulation> {
    let cut = pressure_geometry::geometry(n, 0.)?;
    let grid = cut.geometry().clone();
    let fluid = MaterialProperties::new(1., 0.)?;
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: DT,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let mut sim = Simulation::new_with_cut_cells(
        grid,
        MaterialPair::new(fluid, fluid),
        &vec![1.; n.pow(3)],
        VoxelMaterialConfig {
            pressure: SETTINGS,
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            open_boundaries: open,
            ..Default::default()
        },
        backend,
        &cut,
    )?;
    // Clear the initial through-flow while retaining a zero-pressure outlet.
    sim.enable_inlet_ramp(DT)?;
    if AXES
        .iter()
        .any(|&a| sim.state().velocity(a).iter().any(|&v| v != 0.))
    {
        return Err("expected an inlet ramp starting at rest".into());
    }
    Ok(sim)
}

// At a tangential velocity face the dual interval in the driven
// direction is centred on i*h. The other two start at i*h.
fn overlaps(n: usize, interval: [f64; 2], staggered: bool) -> Vec<(usize, f64)> {
    let [lo, hi] = interval.map(|x| x * n as f64 + if staggered { 0.5 } else { 0. });
    (0..n)
        .filter_map(|i| {
            let w = (hi.min((i + 1) as f64) - lo.max(i as f64)) / n as f64;
            // Decimal bracket planes can coincide with a grid face to roundoff.
            (w > 8. * f64::EPSILON).then_some((i, w))
        })
        .collect()
}

fn predictor(cut: &CutCellGeometry, normal: usize, depth: f64, field: &mut [f64]) -> Result<f64> {
    let (bounds, footprint) = match normal {
        0 => (
            [[0.21 - depth, 0.21], [0.50, 0.75], [0.3125, 0.6875]],
            0.25 * 0.375,
        ),
        1 => (
            [[0.25, 0.75], [0.21 - depth, 0.21], [0.3125, 0.6875]],
            0.5 * 0.375,
        ),
        2 => (
            [[0.25, 0.75], [0.25, 0.375], [0.28 - depth, 0.28]],
            2. * 0.5 * 0.125,
        ),
        _ => unreachable!(),
    };
    let tangent = usize::from(normal == 0);
    let axis = AXES[tangent];
    let grid = cut.geometry();
    let n = grid.counts()[0];
    let h = grid.spacing()[0];
    let [xs, ys, mut zs] = std::array::from_fn(|d| overlaps(n, bounds[d], d == tangent));
    if normal == 2 {
        zs.extend(overlaps(n, [0.72, 0.72 + depth], false));
    }
    field.fill(0.);
    let mut total = 0.;
    for (k, z) in zs {
        for &(j, y) in &ys {
            for &(i, x) in &xs {
                let hi = [i, j, k];
                let mut lo = hi;
                lo[tangent] -= 1;
                let f = grid.face_index(axis, hi).unwrap();
                let wet = |p| cut.fluid_volumes()[grid.cell_index(p).unwrap()];
                let mass = 0.5 * (wet(lo) + wet(hi));
                let volume = x * y * z;
                let aperture = h * cut.open_areas(axis)[f];
                // The support avoids changes in wall shape along the link.
                // The two incident half-cell masses should give A*h here.
                let tol = 1e-10 * grid.cell_volume();
                if aperture <= 0. || volume > aperture + tol || (mass - aperture).abs() > tol {
                    return Err("band intersects an unexpected solid or dual mass".into());
                }
                field[f] = -DT * volume / aperture;
                total -= mass * field[f] / DT;
            }
        }
    }
    if !total.is_finite() || (total - footprint * depth).abs() > 1e-10 * footprint * depth {
        return Err("band impulse does not match the specified volume".into());
    }
    Ok(total)
}

fn run(mut args: impl Iterator<Item = String>, mut out: impl Write) -> Result<()> {
    let backend = args.next().ok_or("expected cpu-mg or cuda-mg")?;
    let solver = match backend.as_str() {
        "cpu-mg" => PressureBackend::Multigrid,
        "cuda-mg" => PressureBackend::CudaMultigrid,
        _ => return Err("expected cpu-mg or cuda-mg".into()),
    };
    let n: usize = args.next().ok_or("expected voxels per metre")?.parse()?;
    if !(32..=256).contains(&n) || args.next().is_some() {
        return Err("expected a single grid edge from 32 to 256".into());
    }
    let sim = initial(n, solver)?;
    let state = sim.state();
    let cut = state.cut_cell_geometry().ok_or("missing bracket")?;
    let mut workspace = MaterialProjectionWorkspace::new_with_backend(state, LIMIT, solver)?;
    // One reusable driven component. The cubic grid has equal face counts.
    let mut field = vec![0.; state.geometry().face_len(Axis::X)];
    writeln!(out, "{HEADER}")?;
    for depth in DEPTHS {
        for (normal, name) in ["x", "y", "z"].into_iter().enumerate() {
            let volume = predictor(cut, normal, depth, &mut field)?;
            let mut input = AXES.map(|a| state.velocity(a));
            input[usize::from(normal == 0)] = &field;
            let projected = workspace.project(state, input, DT, SETTINGS, || false)?;
            let load = state.cut_pressure_balance_for(projected.pressure())?.total;
            let report = projected.report();
            let values = [
                depth,
                volume,
                load.applied_n[0],
                load.cell_n[0],
                load.linear_n[0],
                load.quadratic_n[0],
                report.actual_divergence_max,
            ];
            if !values.iter().all(|v| v.is_finite()) {
                return Err("nonfinite wall response".into());
            }
            write!(out, "{backend},{n},{name}")?;
            for v in values {
                write!(out, ",{v:.17e}")?;
            }
            writeln!(out, ",{}", report.pressure.iterations)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    run(std::env::args().skip(1), std::io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(backend: &str) -> Vec<[f64; 7]> {
        let mut out = Vec::new();
        run([backend, "32"].into_iter().map(str::to_owned), &mut out).unwrap();
        let csv = String::from_utf8(out).unwrap();
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some(HEADER));
        let mut rows = Vec::new();
        for depth in DEPTHS {
            for (normal, footprint) in [("x", 3. / 32.), ("y", 3. / 16.), ("z", 1. / 8.)] {
                let mut fields = lines.next().unwrap().split(',');
                for expected in [backend, "32", normal] {
                    assert_eq!(fields.next(), Some(expected));
                }
                let row: [f64; 7] =
                    std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
                assert_eq!(row[0], depth);
                assert!((row[1] - depth * footprint).abs() < 1e-15);
                assert!(row[2..6].iter().all(|&f| f > 0.));
                assert!(row[6] < 1e-9);
                assert!(fields.next().unwrap().parse::<usize>().unwrap() > 0);
                assert!(fields.next().is_none());
                rows.push(row);
            }
        }
        assert!(lines.next().is_none());
        rows
    }

    #[test]
    fn band_clips_partial_layers_and_staggered_endpoints() {
        let cut = pressure_geometry::geometry(32, 0.).unwrap();
        let grid = cut.geometry();
        let mut field = vec![0.; grid.face_len(Axis::X)];
        // Column endpoints lie on tangent faces, halving the applied
        // fraction. Wet thickness is 0.72h beside X/Y and 0.96h beside Z.
        for (normal, axis, start, next, wet) in [
            (0, Axis::Y, [6, 16, 10], [5, 16, 10], 0.72),
            (1, Axis::X, [8, 6, 10], [8, 5, 10], 0.72),
            (2, Axis::X, [8, 8, 8], [8, 8, 7], 0.96),
            (2, Axis::X, [8, 8, 23], [8, 8, 24], 0.96),
        ] {
            for depth in DEPTHS {
                predictor(&cut, normal, depth, &mut field).unwrap();
                let value = |p| -field[grid.face_index(axis, p).unwrap()] / DT;
                let length = 32. * depth;
                assert!((value(start) - 0.5 * (length / wet).min(1.)).abs() < 1e-13);
                assert!((value(next) - 0.5 * (length - wet).max(0.)).abs() < 1e-13);
                let mut interior = start;
                interior[usize::from(axis == Axis::Y)] += 1;
                assert!((value(interior) - 2. * value(start)).abs() < 1e-13);
            }
        }
    }

    #[test]
    fn pressure_only_load_matches_wet_momentum_and_reflection() {
        let rows = rows("cpu-mg");
        let solver = PressureBackend::Multigrid;
        let sim = initial(32, solver).unwrap();
        let state = sim.state();
        let cut = state.cut_cell_geometry().unwrap();
        let grid = state.geometry();
        let mut ws = MaterialProjectionWorkspace::new_with_backend(state, LIMIT, solver).unwrap();
        let mut field = vec![0.; grid.face_len(Axis::X)];
        for (index, row) in rows.iter().enumerate() {
            let normal = index % 3;
            predictor(cut, normal, row[0], &mut field).unwrap();
            let mut input = AXES.map(|a| state.velocity(a));
            input[if normal == 0 { 1 } else { 0 }] = &field;
            let result = ws.project(state, input, DT, SETTINGS, || false).unwrap();
            let p = result.pressure();
            let u = result.velocity(Axis::X);
            let w = result.velocity(Axis::Z);
            let mut pressure_rate = 0.;
            for (i, &wet) in cut.fluid_volumes().iter().enumerate() {
                // Each incident X face carries half this cell's wet mass.
                let f = grid
                    .face_index(Axis::X, [i % 32, i / 32 % 32, i / 1024])
                    .unwrap();
                pressure_rate +=
                    0.5 * wet * ((u[f] - input[0][f]) + (u[f + 1] - input[0][f + 1])) / DT;
                let mirrored = i % 1024 + (31 - i / 1024) * 1024;
                assert!((p[i] - p[mirrored]).abs() < 1e-10);
                assert!((w[i] + w[mirrored + 1024]).abs() < 1e-12);
            }
            // The outlet contributes no pressure. Zero inlet velocity
            // fixes zero net flux across each plane for aperture volumes.
            let inlet = p.iter().step_by(32).sum::<f64>() / 1024.;
            let drive = if normal == 0 { 0. } else { -row[1] };
            assert!((inlet - pressure_rate - row[2]).abs() < 1e-10);
            assert!((inlet + drive - row[3]).abs() < 1e-10);
        }
        assert_eq!(state.time(), 0.);
        assert_eq!(state.generation(), 0);
    }

    #[test]
    fn invalid_options_fail_before_emitting_any_rows() {
        for args in [
            "",
            "cpu-mg",
            "cpu 32",
            "cpu-mg n",
            "cpu-mg 31",
            "cuda-mg 257",
            "cpu-mg 32 x",
        ] {
            let mut out = Vec::new();
            assert!(
                run(args.split_whitespace().map(str::to_owned), &mut out).is_err(),
                "{args}"
            );
            assert!(out.is_empty());
        }
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires a CUDA device"]
    fn cuda_matches_cpu_for_both_depths_and_all_walls() {
        for (gpu, cpu) in rows("cuda-mg").into_iter().zip(rows("cpu-mg")) {
            for (a, b) in gpu.into_iter().zip(cpu) {
                assert!((a - b).abs() < 1e-10, "{a} vs {b}");
            }
        }
    }
}
