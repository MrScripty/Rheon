//! Transpose of the quarter-cell pressure interpolation. A signed stripe
//! of fine normal velocities contributes flux across the adjacent coarse
//! tangential links. Only interior links carry that redistribution.
use super::super::Interface;
use super::{
    Axis, Error, Iterations, Pressures, Simulation, State, WallBlock, checked, deviations, divide,
    moments, multiply,
};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

// Coarse pressure cells at the ends of a tangential difference and the
// weight for a quarter-cell increment. Pressure and flux use one stencil.
pub(super) fn span(parent: &State, p: [usize; 3], d: usize) -> ([usize; 3], [usize; 3], f64) {
    let n = parent.grid.counts()[d];
    let mut lo = p;
    let mut hi = p;
    if p[d] > 0 || parent.periodic.0[d] {
        lo[d] = parent.periodic.previous(d, p[d], n);
    }
    if p[d] + 1 < n || parent.periodic.0[d] {
        hi[d] = parent.periodic.next(d, p[d], n);
    }
    let weight = if lo == p || hi == p { 0.25 } else { 0.125 };
    (lo, hi, weight)
}

// Pair differences before summing so that a uniform through-flow cancels
// exactly. Dividing the signed subface area by the coarse tangential
// area gives H_t / (4 H_d). Emit the periodic seam only at index zero.
pub(in crate::voxel_material::step::refinement) fn stencil(
    parent: &State,
    exterior: [usize; 3],
    axis: Axis,
    sign: f64,
    velocity: [f64; 4],
    mut add: impl FnMut(Axis, [usize; 3], f64) -> Result<(), Error>,
) -> Result<(), Error> {
    let d = axis.index();
    let h = parent.grid.spacing();
    let [a, b, c, e] = velocity;
    let stripes = [
        checked(checked(b - a)? + checked(e - c)?)?,
        checked(checked(c - a)? + checked(e - b)?)?,
    ];
    for (i, stripe) in stripes.into_iter().enumerate() {
        let t = (d + 1 + i) % 3;
        let (lo, hi, weight) = span(parent, exterior, t);
        let scale = multiply(0.25 * sign * weight, divide(h[t], h[d])?)?;
        let change = multiply(scale, stripe)?;
        if lo != exterior {
            add(Axis::ALL[t], exterior, change)?;
        }
        if hi != exterior {
            add(Axis::ALL[t], hi, change)?;
        }
    }
    Ok(())
}

/// Tangential part of the pressure transfer on the uncovered coarse grid.
/// The impulse uses changes in fine velocity since the pressure predictor.
/// Work instead uses the full end-of-step velocity, like the pressure trace.
#[derive(Clone, Copy, Debug, Default)]
pub struct MomentTransfer {
    /// Coarse pressure differences paired with the returned flux in J.
    pub returned_work_j: f64,
    /// Work of the tangential impulse on the stored coarse velocities.
    /// This uses the ordinary diagonal velocity masses, in J.
    pub staggered_work_j: f64,
    /// Interface work residual when the coarse velocity conjugate to
    /// pressure excludes the returned flux. Full-span pressure also
    /// includes the work on the extra normal deviation mass. Compare with
    /// [crate::voxel_material::RefinedStepReport::pressure_work_residual_j]
    /// on the original staggered masses.
    pub paired_residual_j: f64,
    /// Net change on coarse staggered masses, in world XYZ N·s.
    pub impulse_ns: [f64; 3],
    /// Largest absolute net velocity correction on a coarse link in m/s.
    pub change_max_m_s: f64,
}

fn outside(block: WallBlock, axis: Axis, mut p: [usize; 3]) -> ([usize; 3], f64) {
    let d = axis.index();
    if p[d] == block.low[d] {
        p[d] -= 1;
        (p, -1.)
    } else {
        (p, 1.)
    }
}

// Every tangential link is on an exterior plane of precisely one block
// side. Within that plane visit the lower link of each cell and the far
// end of the final cell on a partial row. A full periodic row owns the
// seam at its lower end.
fn links(
    state: &State,
    block: WallBlock,
    mut visit: impl FnMut(Axis, usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let n = state.grid.counts();
    block.visit(|axis, p, _| {
        let (q, _) = outside(block, axis, p);
        for t in [(axis.index() + 1) % 3, (axis.index() + 2) % 3] {
            let tangent = Axis::ALL[t];
            let mut link = |point| {
                if !state.interior_face(tangent, point) {
                    return Err(Error::UnsupportedWallRefinement);
                }
                visit(tangent, state.grid.face_unchecked(tangent, point))
            };
            if q[t] != 0 || state.periodic.0[t] {
                link(q)?;
            }
            if q[t] + 1 == block.high[t] && block.high[t] < n[t] {
                let mut end = q;
                end[t] += 1;
                link(end)?;
            }
        }
        Ok(())
    })
}

// On the two exterior planes of a periodic slab, a constant velocity
// around a complete tangential row is divergence-free and orthogonal to
// every periodic pressure gradient. There is one such null mode per row.
// All its links have the same dual mass. Subtract the mean once on the
// canonical faces before copying seams or measuring energy.
pub(in crate::voxel_material::step::refinement) fn remove_row_means(
    state: &State,
    block: WallBlock,
    values: &mut [Vec<f64>; 3],
) -> Result<(), Error> {
    let d = block
        .low
        .iter()
        .position(|&i| i != 0)
        .ok_or(Error::UnsupportedPeriodicFlow)?;
    let n = state.grid.counts();
    for plane in [block.low[d] - 1, block.high[d]] {
        for t in [(d + 1) % 3, (d + 2) % 3] {
            let other = 3 - d - t;
            let field = &mut values[t];
            for j in 0..n[other] {
                let index = |i| {
                    let mut p = [0; 3];
                    p[d] = plane;
                    p[other] = j;
                    p[t] = i;
                    state.grid.face_unchecked(Axis::ALL[t], p)
                };
                let net = super::sum((0..n[t]).map(|i| field[index(i)]))?;
                let mean = divide(net, n[t] as f64)?;
                for i in 0..n[t] {
                    let q = index(i);
                    field[q] = checked(field[q] - mean)?;
                }
            }
        }
    }
    Ok(())
}

// Assemble the complete return T w before measuring any paired velocity.
// Use canonical faces only. The caller owns scratch for the whole stage.
pub(in crate::voxel_material::step::refinement) fn offsets(
    outer: &State,
    inner: &State,
    block: WallBlock,
    zero_mean: bool,
    scratch: &mut [Vec<f64>; 3],
    stage: super::super::Stage,
    cancel: &mut impl FnMut(super::super::Stage) -> bool,
) -> Result<(), Error> {
    for component in scratch.iter_mut() {
        if cancel(stage) {
            return Err(Error::Cancelled);
        }
        component.fill(0.);
    }
    let mut count = 0usize;
    block.visit(|axis, mut p, children| {
        if count.is_multiple_of(4096) && cancel(stage) {
            return Err(Error::Cancelled);
        }
        count += 1;
        let d = axis.index();
        let sign = if p[d] == block.low[d] {
            p[d] -= 1;
            -1.
        } else {
            1.
        };
        let u = children.map(|q| inner.velocity(axis)[inner.grid.face_unchecked(axis, q)]);
        stencil(outer, p, axis, sign, u, |t, face, value| {
            let entry = &mut scratch[t.index()][outer.grid.face_unchecked(t, face)];
            *entry = checked(*entry + value)?;
            Ok(())
        })
    })?;
    if zero_mean {
        remove_row_means(outer, block, scratch)?;
    }
    Ok(())
}

// Rebuild from the unmodified predictor at every iteration. Otherwise
// the same first moment would be counted again at every pressure pass.
// A balanced inlet removes a global stripe before imposing the speeds.
// Apply the same constraint here, without changing the raw iterate.
pub(in crate::voxel_material::step::refinement) fn apply(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    iterations: Iterations,
    first: bool,
) -> Result<f64, Error> {
    let (start, raw) = child.transport.subface_scratch();
    let interface = Interface {
        block,
        parent: &parent.candidate,
        flux: &parent.transport,
    };
    let correction = iterations
        .balanced
        .then(|| moments(interface, &child.candidate, iterations.offsets(raw)))
        .transpose()?;
    let state = &parent.state;
    let velocity = &mut parent.candidate.velocity;
    let (baseline, applied) = parent.transport.subface_scratch();
    links(state, block, |axis, i| {
        let d = axis.index();
        if first {
            baseline[d][i] = velocity[d][i];
        }
        applied[d][i] = 0.;
        Ok(())
    })?;
    block.visit(|axis, p, children| {
        let d = axis.index();
        let ids = children.map(|q| child.state.grid.face_unchecked(axis, q));
        let initial = deviations(ids.map(|i| start[d][i]))?;
        let next = deviations(ids.map(|i| raw[d][i]))?;
        let adjustment = match &correction {
            Some(c) => c.change(block, axis, p, children[0])?,
            None => [0.; 4],
        };
        let delta = std::array::from_fn(|k| next[k] - adjustment[k] - initial[k]);
        let (q, sign) = outside(block, axis, p);
        stencil(state, q, axis, sign, delta, |tangent, face, value| {
            let i = state.grid.face_unchecked(tangent, face);
            let u = &mut applied[tangent.index()][i];
            *u = checked(*u + value)?;
            Ok(())
        })
    })?;
    if iterations.zero_mean() {
        remove_row_means(state, block, applied)?;
    }
    let mut peak = 0_f64;
    links(state, block, |axis, i| {
        let d = axis.index();
        let after = checked(baseline[d][i] + applied[d][i])?;
        peak = peak.max(checked(after - velocity[d][i])?.abs());
        velocity[d][i] = after;
        applied[d][i] = checked(after - baseline[d][i])?;
        Ok(())
    })?;
    for axis in Axis::ALL {
        state
            .periodic
            .copy_seam(&state.grid, axis, &mut velocity[axis.index()]);
    }
    Ok(peak)
}

// Integrate on coarse links, independently of the fine-side slopes
// used in the subface pressure impulse. The two work sums must agree.
pub(super) fn audit(
    levels: &Pressures<'_>,
    applied: &[Vec<f64>; 3],
    velocity: &[Vec<f64>; 3],
    before_transfer_j: f64,
) -> Result<MomentTransfer, Error> {
    let mut result = MomentTransfer::default();
    let state = levels.parent;
    let grid = state.geometry();
    let mass = multiply(levels.rho, grid.cell_volume())?;
    links(state, levels.block, |axis, i| {
        let t = axis.index();
        let change = applied[t][i];
        result.change_max_m_s = result.change_max_m_s.max(change.abs());
        let impulse = multiply(mass, change)?;
        result.impulse_ns[t] = checked(result.impulse_ns[t] + impulse)?;
        result.staggered_work_j =
            checked(result.staggered_work_j + multiply(impulse, velocity[t][i])?)?;
        Ok(())
    })?;
    // The periodic row correction pairs to zero with pressure by
    // telescoping, so the original fine-side trace is still exact.
    levels.block.visit(|axis, p, children| {
        let (q, sign) = outside(levels.block, axis, p);
        let u = children
            .map(|pos| levels.fine.velocity(axis)[levels.fine.grid.face_unchecked(axis, pos)]);
        stencil(state, q, axis, sign, u, |tangent, face, value| {
            let t = tangent.index();
            let mut lo = face;
            lo[t] = state.periodic.previous(t, face[t], grid.counts()[t]);
            let jump = checked(
                levels.coarse[grid.cell_unchecked(face)] - levels.coarse[grid.cell_unchecked(lo)],
            )?;
            let area = divide(grid.cell_volume(), grid.spacing()[t])?;
            let rate = multiply(area, value)?;
            let work = multiply(levels.dt, multiply(rate, jump)?)?;
            result.returned_work_j = checked(result.returned_work_j + work)?;
            Ok(())
        })
    })?;
    result.paired_residual_j = checked(before_transfer_j - result.returned_work_j)?;
    Ok(result)
}
