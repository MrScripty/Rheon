//! Conjugate gradients on one pressure field. The usual cut-cell
//! projection preconditions the full matrix, including wall couplings.
use super::{
    AXES, DT, Fields, Projection, Result, SETTINGS, State,
    metric::{Metric, Rule, links, zeros},
};
use rheon::{CutCellGeometry, PressureSettings};

pub(super) struct Solution {
    pub pressure: Vec<f64>,
    pub stored: Fields,
    pub outer: usize,
    pub inner: usize,
    pub residual: Residual,
}

#[derive(Clone, Copy)]
pub(super) struct Residual {
    pub integrated: f64,
    pub divergence: f64,
}

// Outward flow has the opposite sign of the pressure right hand side.
// Scale by dt only, keeping the system symmetric around partial volumes.
pub(super) fn rhs(cut: &CutCellGeometry, u: &Fields, out: &mut [f64]) -> Result<Residual> {
    out.fill(0.);
    links(cut, |d, f, lo, hi, area| {
        let flux = area * u[d][f];
        out[lo] -= flux;
        out[hi] += flux;
    });
    let mut divergence = 0_f64;
    let mut squared = 0.;
    for (v, &wet) in out.iter_mut().zip(cut.fluid_volumes()) {
        if wet > 0. {
            divergence = divergence.max(v.abs() / wet);
        } else if *v != 0. {
            return Err("flux crosses a dry cell".into());
        }
        *v /= DT;
        squared += *v * *v;
    }
    if !squared.is_finite() || !divergence.is_finite() {
        return Err("nonfinite flux residual".into());
    }
    Ok(Residual {
        integrated: squared.sqrt(),
        divergence,
    })
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut sum = 0.;
    let mut correction = 0.;
    for (&x, &y) in a.iter().zip(b) {
        let v = x * y - correction;
        let next = sum + v;
        correction = (next - sum) - v;
        sum = next;
    }
    sum
}

fn sub(a: &mut Fields, b: &Fields) {
    for (x, y) in a.iter_mut().flatten().zip(b.iter().flatten()) {
        *x -= y;
    }
}

pub(super) fn project(
    state: &State,
    metric: &Metric<'_>,
    ws: &mut Projection,
    input: &Fields,
) -> Result<Solution> {
    let cut = metric.cut;
    let n = cut.geometry().cell_len();
    let mut residual = vec![0.; n];
    if metric.wall.is_none() {
        // Exercise the native controls unchanged. The prism and MAC use
        // identical accelerations but assign different momentum to them.
        let fields = input.each_ref().map(Vec::as_slice);
        let direct = if let Some(t) = &metric.weights {
            let mut u = input.clone();
            metric.aperture(&mut u);
            ws.project_cut_weighted(
                state,
                t,
                u.each_ref().map(Vec::as_slice),
                DT,
                SETTINGS,
                || false,
            )?
        } else if metric.rule == Rule::Adjoint {
            ws.project_cut_mass_adjoint(state, fields, DT, SETTINGS, || false)?
        } else {
            ws.project(state, fields, DT, SETTINGS, || false)?
        };
        let mut stored = AXES.map(|axis| direct.velocity(axis).to_vec());
        let norms = rhs(cut, &stored, &mut residual)?;
        metric.to_stored(&mut stored);
        return Ok(Solution {
            pressure: direct.pressure().to_vec(),
            outer: 1,
            inner: direct.report().pressure.iterations,
            residual: norms,
            stored,
        });
    }
    let mut pressure = vec![0.; n];
    let mut direction = vec![0.; n];
    let mut product = vec![0.; n];
    let mut change = zeros(cut);
    let mut candidate = input.clone();
    metric.aperture(&mut candidate);
    let mut norms = rhs(cut, &candidate, &mut residual)?;
    let threshold = SETTINGS
        .absolute_residual
        .max(SETTINGS.relative_residual * norms.integrated);
    let mut inner = 0;
    let mut previous = 0.;
    for outer in 0..=60 {
        if norms.integrated <= threshold && norms.divergence <= SETTINGS.divergence_limit {
            // Reconstruct stored momentum directly from the pressure.
            // Never publish a preconditioner velocity as the answer.
            metric.correction(&pressure, &mut change);
            let mut stored = input.clone();
            sub(&mut stored, &change);
            return Ok(Solution {
                pressure,
                stored,
                outer,
                inner,
                residual: norms,
            });
        }
        if outer == 60 {
            break;
        }
        // The inner solve is used only to choose a search direction.
        let settings = PressureSettings {
            relative_residual: 1e-5,
            absolute_residual: 1e-17,
            divergence_limit: 0.01,
            ..SETTINGS
        };
        let pre = ws.project(
            state,
            candidate.each_ref().map(Vec::as_slice),
            DT,
            settings,
            || false,
        )?;
        inner += pre.report().pressure.iterations;
        let z = pre.pressure();
        let rz = dot(z, &residual);
        let beta = if outer == 0 { 0. } else { rz / previous };
        for (d, &p) in direction.iter_mut().zip(z) {
            *d = p + beta * *d;
        }
        metric.correction(&direction, &mut change);
        metric.aperture(&mut change);
        rhs(cut, &change, &mut product)?;
        let dad = dot(&direction, &product);
        if !rz.is_normal() || rz <= 0. || !dad.is_normal() || dad <= 0. {
            return Err(format!("pressure breakdown at pass {outer} ({rz}, {dad})").into());
        }
        let alpha = rz / dad;
        for (p, &d) in pressure.iter_mut().zip(&direction) {
            *p += alpha * d;
        }
        previous = rz;
        // Re-evaluate the complete flux from the original input each
        // pass. A recurred residual can hide error in nearly dry cells.
        metric.correction(&pressure, &mut change);
        candidate.clone_from(input);
        sub(&mut candidate, &change);
        metric.aperture(&mut candidate);
        norms = rhs(cut, &candidate, &mut residual)?;
    }
    Err(format!(
        "wet pressure did not converge, residual {}, divergence {}",
        norms.integrated, norms.divergence
    )
    .into())
}
