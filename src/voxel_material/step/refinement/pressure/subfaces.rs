//! Pressure correction for the three zero-mean modes of each 2x2 tile.
//! The mean velocity is still supplied by the global projection.
use super::{Error, Pressures, Tile, WallBlock, checked, divide, multiply, slopes, sum};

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
    /// Work of the remaining fine half-mass impulse residual.
    pub residual_work_j: f64,
    /// Interface pressure variation times fine velocity variation,
    /// integrated in space and time. The coarse cell only sees the mean.
    pub trace_work_j: f64,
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
    d: usize,
    indices: [usize; 4],
    speed: [f64; 4],
    applied: [f64; 4],
    residual: [f64; 4],
    trace_impulse: [f64; 4],
    spacing: [f64; 3],
    overlap: f64,
}

impl Pressures<'_> {
    pub(super) fn subfaces(&self, tile: &Tile, predictor: &[Vec<f64>; 3]) -> Result<Sample, Error> {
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
        let slope = slopes(self.parent, self.coarse, tile.exterior)?;
        let signed_dt = self.dt.copysign(tile.signed_area);
        let scale = divide(signed_dt, multiply(self.rho, 0.75 * h[d])?)?;
        let area_dt = multiply(self.dt, 0.25 * tile.signed_area)?;
        let mut applied = [0.; 4];
        let mut residual = [0.; 4];
        let mut trace_impulse = [0.; 4];
        for k in 0..4 {
            // The coarse centre is H/2 from the interface and the fine
            // centre H/4. Compare pressure at the same transverse location.
            let outer = checked(
                (if k & 1 == 0 { -slope[a] } else { slope[a] })
                    + (if k & 2 == 0 { -slope[b] } else { slope[b] }),
            )?;
            let inner = tile.deviation[k];
            let jump = checked(inner - outer)?;
            let target = multiply(scale, jump)?;
            applied[k] = checked(speed[k] - start[k])?;
            residual[k] = checked(target - applied[k])?;
            let trace = checked(inner - divide(jump, 3.)?)?;
            trace_impulse[k] = multiply(area_dt, trace)?;
        }
        Ok(Sample {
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
        let change = relaxation(self.residual, self.spacing, self.overlap)?;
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

pub(super) fn conductance(normal: f64, tangent: f64) -> Result<f64, Error> {
    let r = divide(normal, tangent)?;
    multiply(3., multiply(r, r)?)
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
    residual: [f64; 4],
    [normal, a, b]: [f64; 3],
    overlap: f64,
) -> Result<[f64; 4], Error> {
    let x = conductance(normal, a)?;
    let y = conductance(normal, b)?;
    let mut change = [0.; 4];
    for (signs, g) in [
        ([-1., 1., -1., 1.], x),
        ([-1., -1., 1., 1.], y),
        ([1., -1., -1., 1.], checked(x + y)?),
    ] {
        let component = sum(residual.into_iter().zip(signs).map(|(r, s)| r * s))?;
        let weight = weight(g, overlap)?;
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
            self.applied = checked(self.applied + multiply(momentum, sample.applied[k])?)?;
            self.residual = checked(self.residual + multiply(momentum, r)?)?;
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
            residual_work_j: self.residual,
            trace_work_j: self.trace,
            moment_correction_max_m_s: adjustment,
            free_rms_m_s,
        })
    }
}
