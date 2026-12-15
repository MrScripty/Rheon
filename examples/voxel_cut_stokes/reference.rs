//! Matched input for tools/stokes_reference.py. Pressure RMS removes
//! the wet-cell mean. All open face areas are equal on this aligned box.
use super::{AXES, Result, simulation};
use rheon::{
    CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, voxel_material::PressureBackend,
};
use std::fmt::Write;

const N: usize = 20;

fn box_cut() -> Result<CutCellGeometry> {
    let grid = GridGeometry::new([N as u64; 3], [1. / N as f64; 3], [0.; 3])?;
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| if i & (1 << d) == 0 { 0.4 } else { 0.6 }))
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
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid)?;
    Ok(CutCellGeometry::from_convex_mesh(
        &grid,
        &mesh,
        super::LIMIT,
    )?)
}

pub(super) fn run(backend: PressureBackend) -> Result<String> {
    let cut = box_cut()?;
    let grid = cut.geometry();
    let points = AXES.map(|axis| {
        let d = AXES.iter().position(|&a| a == axis).unwrap();
        let [nx, ny, _] = grid.face_counts(axis);
        cut.open_areas(axis)
            .iter()
            .enumerate()
            .filter_map(|(i, &area)| {
                let q = [i % nx, i / nx % ny, i / (nx * ny)];
                (area > 0. && q[d] > 0 && q[d] < N)
                    .then(|| (i, grid.face_position(axis, q).unwrap()))
            })
            .collect::<Vec<_>>()
    });
    let mut out = String::from(
        "method,step,speed_rms_m_s,speed_max_m_s,pressure_rms_pa,shear_x_n,shear_y_n,shear_z_n,dissipation_w\n",
    );
    let mut input = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    for (method, links) in [("mac", None), ("diagonal6", Some(6))] {
        let mut sim = simulation(&cut, backend, links)?;
        for step in 1..=4 {
            for (d, entries) in points.iter().enumerate() {
                for &(i, x) in entries {
                    input[d][i] = (step as f64 - 2.5)
                        * (x[(d + 1) % 3] + 0.3 * x[(d + 2) % 3].powi(2))
                        + super::G[d] / super::RHO;
                }
            }
            let r = sim.step(0.001, input.each_ref().map(Vec::as_slice), || false)?;
            let mut square = 0.;
            let mut peak = 0_f64;
            let mut count = 0;
            for (d, entries) in points.iter().enumerate() {
                let u = sim.velocity(AXES[d]);
                for &(i, _) in entries {
                    peak = peak.max(u[i].abs());
                    square += u[i] * u[i];
                    count += 1;
                }
            }
            let wet = sim
                .pressure()
                .unwrap()
                .iter()
                .zip(cut.fluid_volumes())
                .filter_map(|(&p, &v)| (v > 0.).then_some(p));
            let mean = wet.clone().sum::<f64>() / wet.clone().count() as f64;
            let pressure =
                (wet.clone().map(|p| (p - mean).powi(2)).sum::<f64>() / wet.count() as f64).sqrt();
            let [x, y, z] = r.viscosity.wall_reaction.force_n;
            writeln!(
                out,
                "{method},{step},{:.17e},{peak:.17e},{pressure:.17e},{x:.17e},{y:.17e},{z:.17e},{:.17e}",
                (square / count as f64).sqrt(),
                r.viscosity.dissipation
            )?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reversing_acceleration_matches_the_sparse_box_solve() -> Result<()> {
        // OpenBLAS single-threaded tools/stokes_reference.py, fourth interval.
        let result = run(PressureBackend::Multigrid)?;
        let rows: Vec<_> = result.lines().skip(1).collect();
        assert_eq!(rows.len(), 8);
        for (i, method, speed, pressure, shear, dissipation) in [
            (
                3,
                "mac",
                4.131830227331078e-7,
                1.1956305574305643,
                4.496598954278227e-7,
                8.864205784200353e-8,
            ),
            (
                7,
                "diagonal6",
                4.13239472181903e-7,
                1.1955962672341975,
                4.530856371997234e-7,
                8.865902549281201e-8,
            ),
        ] {
            let row: Vec<_> = rows[i].split(',').collect();
            assert_eq!(row[0], method);
            assert_eq!(row[1], "4");
            for (column, expected, tol) in [
                (2, speed, 1e-13),
                (4, pressure, 1e-10),
                (5, shear, 1e-14),
                (8, dissipation, 1e-14),
            ] {
                assert!((row[column].parse::<f64>()? - expected).abs() < tol);
            }
        }
        Ok(())
    }
}
