//! Geometry and pressure reactions for an expansion spanning periodic Z.
use super::{Axis, Duct, Error, LayeredSstSimulation, Mesh, Profile};
use crate::voxel_material::acceleration::Total;

/// Fixed no-slip step occupying cells i < lip and j < height, across Z.
/// The lip is at x = lip × dx. The upstream floor is at y[height].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ledge {
    pub lip: usize,
    pub height: usize,
}

/// Forces on the exposed step, in newtons. All vectors use X, Y, Z.
/// The outlet fixes the pressure datum. The two pressure entries are
/// alternative measurements and must never be summed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepLoad {
    /// Adjacent modified cell pressure integrated against minus the
    /// wall normal. Its negative enters the free fluid momentum balance.
    pub pressure_reaction_n: [f64; 3],
    /// Linear extrapolation of modified pressure to the physical wall.
    pub pressure_trace_n: [f64; 3],
    /// Molecular shear on the upstream floor, including the inlet half panel.
    pub ledge_shear_n: [f64; 3],
    /// Molecular shear on the vertical face.
    pub riser_shear_n: [f64; 3],
}

impl LayeredSstSimulation {
    /// Use a step with at least two downstream and two overhead cells.
    /// The lid may be no slip or free slip. Set `developed = false`.
    /// Supply a full-height inlet profile. U and W below the ledge and
    /// V up to and including its height must vanish. Scalar entries below
    /// the ledge initialize the downstream fluid only.
    pub fn new_with_backward_step(
        duct: Duct<'_>,
        initial: Profile<'_>,
        step: Ledge,
        memory_limit: usize,
    ) -> Result<Self, Error> {
        Self::build(duct, initial, None, Some(step), memory_limit)
    }
}

impl Mesh {
    pub(super) fn floor(&self, i: usize) -> usize {
        self.step.filter(|s| i < s.lip).map_or(0, |s| s.height)
    }

    pub(super) fn solid(&self, [i, j, _]: [usize; 3]) -> bool {
        j < self.floor(i)
    }

    pub(super) fn blocked(&self, a: Axis, [i, j, _]: [usize; 3]) -> bool {
        self.step.is_some_and(|s| {
            i < s.lip + usize::from(a == Axis::X) && j < s.height + usize::from(a == Axis::Y)
        })
    }
}

impl Ledge {
    pub(super) fn validate(self, duct: &Duct<'_>, u: &[f64]) -> Result<(), Error> {
        let ny = duct.y.len() - 1;
        let h = self.height;
        if duct.developed
            || self.lip == 0
            || self.lip > duct.nx - 2
            || h == 0
            || h > ny - 2
            || u.chunks_exact(ny).any(|r| r[..h].iter().any(|&x| x != 0.))
        {
            return Err(Error::InvalidSettings);
        }
        Ok(())
    }

    pub(super) fn load(
        self,
        m: &Mesh,
        p: &[f64],
        [ledge_shear_n, riser_shear_n]: [[f64; 3]; 2],
    ) -> Result<StepLoad, Error> {
        let mut reaction = [Total::default(); 2];
        let mut trace = [Total::default(); 2];
        let h = self.height;
        let ratio = 0.5 * m.h[h] / m.spacing_y(h + 1);
        for k in 0..m.nz {
            for j in 0..h {
                let c = m.grid.cell_unchecked([self.lip, j, k]);
                let area = m.h[j] * m.dz;
                reaction[0].add(-area * p[c]);
                trace[0].add(-area * (p[c] + 0.5 * (p[c] - p[c + 1])));
            }
            for i in 0..self.lip {
                let c = m.grid.cell_unchecked([i, h, k]);
                let area = m.dx * m.dz;
                reaction[1].add(-area * p[c]);
                trace[1].add(-area * (p[c] + ratio * (p[c] - p[c + m.nx])));
            }
        }
        Ok(StepLoad {
            pressure_reaction_n: [reaction[0].result()?, reaction[1].result()?, 0.],
            pressure_trace_n: [trace[0].result()?, trace[1].result()?, 0.],
            ledge_shear_n,
            riser_shear_n,
        })
    }
}
