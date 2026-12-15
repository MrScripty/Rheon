//! Evaluate the solver's pressure functionals on supplied Cartesian data.
//! Repeat the prescribed plane in Z and check that the first layer alone
//! gives the full integral after scaling by the span.
use super::{Case, Result, bands};
use std::io::{Read, Write};

pub(super) fn evaluate(case: &Case, input: impl Read) -> Result<Vec<u8>> {
    let n = case.n;
    let size = 2 * n * n;
    let limit = (64 * size + 1) as u64;
    let mut text = String::new();
    if input.take(limit).read_to_string(&mut text)? as u64 == limit {
        return Err("oversized pressure input".into());
    }
    let samples = text
        .split_whitespace()
        .map(str::parse::<f64>)
        .take(size + 1)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if samples.len() != size || samples.iter().any(|v| !v.is_finite()) {
        return Err("expected 2*N*N finite pressures in Pa".into());
    }
    let cut = case.geometry()?;
    let sim = case.simulation(&cut)?;
    let mut layer = Vec::new();
    let result = sim
        .state()
        .visit_cut_pressure_for(&samples.repeat(4), |wall, row| {
            if wall.cell < size {
                layer.push((*wall, row));
            }
        })?;
    let total = result.total;
    if 4 * layer.len() != total.patches {
        return Err("unequal wall counts in the periodic span".into());
    }
    let mut data = Vec::new();
    writeln!(
        data,
        "i,j,x_m,y_m,sx_m2,sy_m2,quadratic_area_m2,cell_n,linear_n,quadratic_n,applied_n,b0,b1,b2,b3,b4,b5,b6,b7"
    )?;
    let terms = |r: rheon::voxel_material::CutPressureForces| {
        [r.cell_n[0], r.linear_n[0], r.quadratic_n[0], r.applied_n[0]]
    };
    let mut sums = [0.; 4];
    let mut bounds = [0.; 4];
    for (wall, row) in layer {
        let [x, y, _] = wall.centroid_m;
        let [sx, sy, _] = wall.area_vector_m2;
        write!(
            data,
            "{},{},{x:.17e},{y:.17e}",
            wall.cell % (2 * n),
            wall.cell / (2 * n)
        )?;
        for a in [sx, sy, row.quadratic_area_m2] {
            write!(data, ",{:.17e}", 4. * a)?;
        }
        for (i, f) in terms(row).into_iter().enumerate() {
            sums[i] += 4. * f;
            bounds[i] += 4. * f.abs();
            write!(data, ",{:.17e}", 4. * f)?;
        }
        for share in bands::shares(case, &wall, 0.25)? {
            write!(data, ",{share:.17e}")?;
        }
        writeln!(data)?;
    }
    for (i, value) in terms(total).into_iter().enumerate() {
        if !bounds[i].is_finite() || (sums[i] - value).abs() > 1e-12 * (1. + bounds[i]) {
            return Err("pressure force varies across the repeated planes".into());
        }
    }
    Ok(data)
}
