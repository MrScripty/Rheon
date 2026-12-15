//! Pressure correction for the three zero-mean modes of each 2x2 tile.
//! The mean velocity is still supplied by the global projection.
use super::{
    Error, Pressures, SubfaceMethod, Tile, WallBlock, checked, divide, multiply, slopes, sum,
};

/// Pressure response of fine normal velocities relative to each tile's
/// mean. All work terms use the final velocity at the end of the step.
#[derive(Clone, Copy, Debug)]
pub struct SubfacePressure {
    /// Largest unresolved change in a fine normal deviation.
    pub maximum_m_s: f64,
    /// Area-weighted RMS of the unresolved changes.
    pub rms_m_s: f64,
    /// Work of the pressure impulse delivered to the fine half masses.
    pub applied_work_j: f64,
    /// Work on the additional coarse half mass carried by normal
    /// deviations in the full-span paired metric. Zero otherwise.
    /// Excluded from work on the original stored velocities.
    pub coarse_deviation_work_j: f64,
    /// Work of the unresolved deviation impulse. Includes the coarse
    /// half mass for full-span pressure, just the fine half otherwise.
    pub residual_work_j: f64,
    /// Interface pressure variation times fine velocity variation,
    /// integrated in space and time. The coarse cell only sees the mean.
    /// Zero with mass-adjoint subface pressure. The hydrostatic option
    /// includes only the transverse gravity head in this trace.
    pub trace_work_j: f64,
    /// Tangential coarse flux correction, when enabled. The trace above
    /// is measured on fine faces before deducting this returned work.
    pub moment_transfer: Option<super::MomentTransfer>,
    /// Maximum speed correction from imposing the three flux moments
    /// before the final projection. None without balanced initialization.
    pub moment_correction_max_m_s: Option<f64>,
    /// With a balanced inlet, area-weighted RMS after removing the
    /// reaction of the first-moment constraints in the mass norm.
    /// The ordinary RMS above always includes that reaction.
    pub free_rms_m_s: Option<f64>,
}

// Remove a common speed before averaging to retain small differences
// and avoid adding a rounding error proportional to the through-flow.
pub(in crate::voxel_material::step::refinement) fn deviations(
    values: [f64; 4],
) -> Result<[f64; 4], Error> {
    let shift = values.map(|u| u - values[0]);
    let mean = multiply(0.25, sum(shift.into_iter())?)?;
    let mut offsets = shift;
    for u in &mut offsets {
        *u = checked(*u - mean)?;
    }
    Ok(offsets)
}

pub(super) struct Sample {
    method: SubfaceMethod,
    d: usize,
    indices: [usize; 4],
    speed: [f64; 4],
    applied: [f64; 4],
    residual: [f64; 4],
    trace_impulse: [f64; 4],
    spacing: [f64; 3],
    overlap: f64,
}

impl SubfaceMethod {
    // Centre-to-centre spacing is 3H/4. In the mass-adjoint update only
    // a fine half mass carries the deviation, at distance H/4. The same
    // length ratio enters both the target and the relaxation conductance.
    fn span_quarters(self) -> f64 {
        match self {
            Self::Reconstructed | Self::FullSpan | Self::Matched => 3.,
            Self::MassAdjoint | Self::Hydrostatic | Self::Moment { .. } => 1.,
        }
    }
}

impl Pressures<'_> {
    pub(super) fn subfaces(
        &self,
        tile: &Tile,
        predictor: &[Vec<f64>; 3],
        method: SubfaceMethod,
        gravity: [f64; 3],
    ) -> Result<Sample, Error> {
        let d = tile.axis.index();
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        let h = self.parent.grid.spacing();
        let indices = tile
            .children
            .map(|q| self.fine.grid.face_unchecked(tile.axis, q));
        // Compare only with the deviations entering the projection.
        // Viscous impulse is already included in the initial predictor.
        let speed = deviations(indices.map(|i| self.fine.velocity[d][i]))?;
        let start = deviations(indices.map(|i| predictor[d][i]))?;
        let area_dt = || multiply(self.dt, 0.25 * tile.signed_area);
        let exterior = match method {
            SubfaceMethod::Reconstructed
            | SubfaceMethod::Moment { .. }
            | SubfaceMethod::FullSpan
            | SubfaceMethod::Matched => {
                Some((slopes(self.parent, self.coarse, tile.exterior)?, area_dt()?))
            }
            SubfaceMethod::MassAdjoint => None,
            SubfaceMethod::Hydrostatic => {
                // The predictor already includes gravity. Remove just the
                // known transverse head from the interval pressure. Use
                // parent periodicity even when the child ends inside it.
                let mut head = [0.; 3];
                for t in [a, b] {
                    if !self.parent.periodic.0[t] {
                        head[t] = multiply(0.25 * h[t], multiply(self.rho, gravity[t])?)?;
                    }
                }
                if head == [0.; 3] {
                    None
                } else {
                    Some((head, area_dt()?))
                }
            }
        };
        let signed_dt = self.dt.copysign(tile.signed_area);
        let distance = 0.25 * method.span_quarters() * h[d];
        let scale = divide(signed_dt, multiply(self.rho, distance)?)?;
        let mut applied = [0.; 4];
        let mut residual = [0.; 4];
        let mut trace_impulse = [0.; 4];
        for k in 0..4 {
            let inner = tile.deviation[k];
            let jump = if let Some((slope, area_dt)) = exterior {
                // Compare pressure at the same transverse location.
                let outer = checked(
                    (if k & 1 == 0 { -slope[a] } else { slope[a] })
                        + (if k & 2 == 0 { -slope[b] } else { slope[b] }),
                )?;
                let jump = checked(inner - outer)?;
                let trace = if matches!(
                    method,
                    SubfaceMethod::Hydrostatic
                        | SubfaceMethod::Moment { .. }
                        | SubfaceMethod::FullSpan
                        | SubfaceMethod::Matched
                ) {
                    outer
                } else {
                    checked(inner - divide(jump, 3.)?)?
                };
                trace_impulse[k] = multiply(area_dt, trace)?;
                jump
            } else {
                // The exterior mean does no work on zero-sum variations.
                checked(inner)?
            };
            let target = multiply(scale, jump)?;
            applied[k] = checked(speed[k] - start[k])?;
            residual[k] = checked(target - applied[k])?;
        }
        Ok(Sample {
            method,
            d,
            indices,
            speed,
            applied,
            residual,
            trace_impulse,
            spacing: [h[d], h[a], h[b]],
            overlap: overlap(self.block, d, tile.children[0]),
        })
    }
}

impl Sample {
    pub(super) fn store_residual(&self, dest: &mut [Vec<f64>; 3]) {
        for (i, r) in self.indices.into_iter().zip(self.residual) {
            dest[self.d][i] = r;
        }
    }

    pub(super) fn update(&self, dest: &mut [Vec<f64>; 3]) -> Result<(), Error> {
        let change = relaxation(self.method, self.residual, self.spacing, self.overlap)?;
        for (k, delta) in change.into_iter().enumerate() {
            dest[self.d][self.indices[k]] = checked(self.speed[k] + delta)?;
        }
        Ok(())
    }
}

// A tangential link in the boundary layer can also be used by
// the tile on a perpendicular plane at a block edge.
pub(super) fn overlap(block: WallBlock, d: usize, first: [usize; 3]) -> f64 {
    let n = block.fine_counts();
    let edge = [(d + 1) % 3, (d + 2) % 3]
        .into_iter()
        .any(|t| block.lower()[t] != 0 && (first[t] == 0 || first[t] + 2 == n[t]));
    if edge { 2. } else { 1. }
}

pub(super) fn conductance(method: SubfaceMethod, normal: f64, tangent: f64) -> Result<f64, Error> {
    let r = divide(normal, tangent)?;
    multiply(method.span_quarters(), multiply(r, r)?)
}

// A stripe sends weights summing to 1/4 to the coarse links. At
// most two one-sided weights (sum <= 1/2) meet on a link. The
// coarse mass is four stripe masses, so its extra response is
// bounded by 4 * (1/4) * (1/2) = 1/2 in the same spacing units.
pub(super) fn stripe_overlap(method: SubfaceMethod, overlap: f64) -> f64 {
    if matches!(
        method,
        SubfaceMethod::Moment { .. } | SubfaceMethod::FullSpan | SubfaceMethod::Matched
    ) {
        overlap + 0.5
    } else {
        overlap
    }
}

pub(super) fn weight(g: f64, overlap: f64) -> Result<f64, Error> {
    divide(g, checked(g + overlap)?)
}

// A zero-sum normal rate can be balanced entirely by the four
// tangential links between the adjacent 2x2 fine cells. In the three
// sign modes, the local graph conductances are proportional to 1/Ha²,
// 1/Hb² and their sum. Use this local upper bound on pressure response
// to damp the iteration, particularly on thin cells.
fn relaxation(
    method: SubfaceMethod,
    residual: [f64; 4],
    [normal, a, b]: [f64; 3],
    overlap: f64,
) -> Result<[f64; 4], Error> {
    let x = conductance(method, normal, a)?;
    let y = conductance(method, normal, b)?;
    let mut change = [0.; 4];
    let stripe = stripe_overlap(method, overlap);
    for (signs, g, shared) in [
        ([-1., 1., -1., 1.], x, stripe),
        ([-1., -1., 1., 1.], y, stripe),
        ([1., -1., -1., 1.], checked(x + y)?, overlap),
    ] {
        let component = sum(residual.into_iter().zip(signs).map(|(r, s)| r * s))?;
        let weight = weight(g, shared)?;
        let value = multiply(0.25 * weight, component)?;
        for (u, sign) in change.iter_mut().zip(signs) {
            *u = checked(*u + sign * value)?;
        }
    }
    Ok(change)
}

#[derive(Default)]
pub(super) struct Audit {
    maximum: f64,
    squares: f64,
    applied: f64,
    coarse: f64,
    residual: f64,
    trace: f64,
}

impl Audit {
    pub(super) fn add(&mut self, sample: &Sample, mass: f64, area: f64) -> Result<(), Error> {
        // In one tile the coarse half has eight times each individual
        // fine half mass, so the four fine masses each own 1/12.
        let half = divide(mass, 12.)?;
        for k in 0..4 {
            let r = sample.residual[k];
            self.maximum = self.maximum.max(r.abs());
            self.squares = checked(self.squares + multiply(0.25 * area, multiply(r, r)?)?)?;
            let u = sample.speed[k];
            let momentum = multiply(half, u)?;
            let applied = multiply(momentum, sample.applied[k])?;
            self.applied = checked(self.applied + applied)?;
            let paired = if matches!(
                sample.method,
                SubfaceMethod::FullSpan | SubfaceMethod::Matched
            ) {
                self.coarse = checked(self.coarse + multiply(2., applied)?)?;
                multiply(3., momentum)?
            } else {
                momentum
            };
            self.residual = checked(self.residual + multiply(paired, r)?)?;
            self.trace = checked(self.trace + multiply(u, sample.trace_impulse[k])?)?;
        }
        Ok(())
    }

    pub(super) fn finish(
        self,
        area: f64,
        adjustment: Option<f64>,
        free_rms_m_s: Option<f64>,
    ) -> Result<SubfacePressure, Error> {
        Ok(SubfacePressure {
            maximum_m_s: self.maximum,
            rms_m_s: divide(self.squares, area)?.sqrt(),
            applied_work_j: self.applied,
            coarse_deviation_work_j: self.coarse,
            residual_work_j: self.residual,
            trace_work_j: self.trace,
            moment_transfer: None,
            moment_correction_max_m_s: adjustment,
            free_rms_m_s,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod span_tests;
