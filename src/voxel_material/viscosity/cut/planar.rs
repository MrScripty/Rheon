//! Optional tangential wall strain for a plane perpendicular to a grid axis.
//! All rows use the ordinary strain accumulator, including its mass-scaled
//! stability bound and transpose scatter to the momentum equation.
use super::{
    Axis, CutCellGeometry, CutCellWall, CutWallStencil, Dof, Sample, VoxelMaterialError as Error,
    VoxelMaterialState as State, WallSample, coordinate, divide, multiply,
};

#[cfg(test)]
mod averages_tests;
pub(in crate::voxel_material::viscosity) mod strip;

type Cell = [usize; 3];
const TOL: f64 = 1e-9;

pub(super) struct Stencil {
    normal: usize,
    inner: Cell,
    second: Cell,
    sample: WallSample,
    cut_weight: f64,
    // Extrapolation ratios and dimensionless curvature weights.
    inner_ratio: f64,
    d1: f64,
    inner_correction: f64,
    outer_correction: f64,
}

impl Stencil {
    pub(super) fn new(
        state: &State,
        cut: &CutCellGeometry,
        wall: &CutCellWall,
        anchor: Sample,
    ) -> Option<Self> {
        let n = wall.area_vector_m2.iter().position(|&v| v != 0.)?;
        let tangents = [(n + 1) % 3, (n + 2) % 3];
        let phase = state.liquid_fraction[wall.cell];
        if tangents.iter().any(|&d| wall.area_vector_m2[d] != 0.) || (phase != 0. && phase != 1.) {
            return None;
        }
        let step = if wall.area_vector_m2[n] > 0. { 1 } else { -1 };
        let grid = cut.geometry();
        let h = grid.spacing();
        let inner = coordinate(grid, wall.cell);
        let f = cut.fluid_volumes()[wall.cell] / grid.cell_volume();
        let aligned = f == 1.;
        let (first, distance) = anchor;
        let d1 = distance / h[n];
        let target = if aligned { 0.5 } else { f + 0.5 };
        if f <= TOL
            || (!aligned && f >= 1. - TOL)
            || (d1 - target).abs() > TOL
            || wall.centroid_m[n].abs() * 32. * f64::EPSILON > TOL * h[n]
        {
            return None;
        }
        let mut next = inner;
        next[n] = inner[n].checked_add_signed(step)?;
        if first != if aligned { inner } else { next } {
            return None;
        }
        let mut second = first;
        second[n] = first[n].checked_add_signed(step)?;
        if cut.source_mesh().policy() == crate::MeshPolicy::TwoSidedSurface
            && !cut.source_mesh().visible_from_wall(
                wall.centroid_m,
                grid.cell_position(second)?,
                distance + h[n],
            )
        {
            return None;
        }

        // The wet part must span both tangential directions. Check the actual
        // apertures, including the back face, before using a partially open
        // MAC face whose nominal sample position may lie inside the solid.
        let aperture = |d: usize, p| {
            let axis = Axis::ALL[d];
            let area = h[(d + 1) % 3] * h[(d + 2) % 3];
            Some(cut.open_areas(axis)[grid.face_index(axis, p)?] / area)
        };
        let mut back = inner;
        back[n] += usize::from(step < 0);
        if aperture(n, back)? != 0. {
            return None;
        }
        for (q, wet) in [(inner, f), (first, 1.), (second, 1.)] {
            let i = grid.cell_index(q)?;
            if state.liquid_fraction[i] != phase
                || (wet == 1. && cut.fluid_volumes()[i] != grid.cell_volume())
            {
                return None;
            }
            if q != second {
                let mut front = q;
                front[n] += usize::from(step > 0);
                if (aperture(n, front)? - 1.).abs() > TOL {
                    return None;
                }
            }
            for d in tangents {
                for side in [-1, 1] {
                    let mut neighbour = q;
                    neighbour[d] = q[d].checked_add_signed(side)?;
                    let mut face = q;
                    face[d] += usize::from(side > 0);
                    if state.liquid_fraction[grid.cell_index(neighbour)?] != phase
                        || !state.interior_face(Axis::ALL[d], face)
                        || (aperture(d, face)? - wet).abs() > TOL
                    {
                        return None;
                    }
                }
            }
        }

        let (d0, cut_weight, inner_correction, outer_correction) =
            if state.uses_averaged_wall_traction() {
                // The cut sample integrates over [0,f] and the first full
                // one over [f,f+1]. Their linear moments are f/2 and f+1/2.
                // Scale the cut contribution by f so it vanishes in a sliver.
                let t = if aligned { 0. } else { f };
                let inner = t * t / (1. + t);
                let outer = (d1 * d1 + 1. / 12.) / (d1 * (d1 + 1.) - 1. / 12.);
                (0.5 * t, t, inner, outer)
            } else {
                let d0 = (d1 - 1.).max(0.);
                let t = if aligned {
                    0.
                } else {
                    2. * f * (d1 - d0) / (1. + f)
                };
                (d0, t, t * d0 / d1, d1 / (d1 + 1.))
            };
        let sample = WallSample {
            anchor,
            distance: (1. - cut_weight) * distance + cut_weight * (d0 * h[n]),
            stencil: if aligned {
                CutWallStencil::PlanarExtrapolation
            } else {
                CutWallStencil::PlanarBlend { cut_weight }
            },
        };
        Some(Self {
            normal: n,
            inner,
            second,
            sample,
            cut_weight,
            inner_ratio: if state.uses_averaged_wall_traction() {
                cut_weight / (1. + cut_weight)
            } else {
                d0
            },
            d1,
            inner_correction,
            outer_correction,
        })
    }

    pub(super) fn apply(
        self,
        state: &State,
        mu_area: f64,
        mut visit: impl FnMut(&[Dof; 4], f64, &[(Axis, f64)]) -> Result<(), Error>,
    ) -> Result<WallSample, Error> {
        let base = divide(mu_area, self.sample.distance)?;
        let t = self.cut_weight;
        for d in [(self.normal + 1) % 3, (self.normal + 2) % 3] {
            let pair = |q: Cell| -> Result<[Dof; 2], Error> {
                let mut high = q;
                high[d] += 1;
                Ok([
                    Dof::sample(state, d, q, 0.5)?,
                    Dof::sample(state, d, high, 0.5)?,
                ])
            };
            let first = pair(self.sample.anchor.0)?;
            let inner = if t == 0. { first } else { pair(self.inner)? };
            let second = pair(self.second)?;
            let mut row = |a: [Dof; 2], b: [Dof; 2], w: f64, stiffness: f64| {
                let mut dofs = [a[0], a[1], b[0], b[1]];
                let mut speed = 0.;
                for (i, dof) in dofs.iter_mut().enumerate() {
                    dof.coefficient = multiply(dof.coefficient, if i < 2 { 1. - w } else { w })?;
                    speed = state.viscous_sum(
                        speed
                            + state
                                .viscous_product(dof.coefficient, state.velocity[d][dof.index])?,
                    )?;
                }
                // Coefficients sum to one, so this is also the net scatter.
                visit(
                    &dofs,
                    stiffness,
                    &[(Axis::ALL[d], state.viscous_product(stiffness, speed)?)],
                )
            };
            row(first, inner, t, base)?;
            // E_ij = (d_j u_i - d_i u_j)/(d_j-d_i) vanishes for linear
            // shear. For u=x² the point sample gives -d_i d_j. Using wet
            // means gives -f(1+f)/3 at 01 and 1/12-d1(d1+1) at 12.
            // The positive weight -mean_i(x²)/E_ij cancels that sample's
            // curvature in the net load and keeps the transpose scatter.
            row(
                first,
                second,
                -self.d1,
                multiply(base, (1. - t) * self.outer_correction)?,
            )?;
            if self.inner_ratio > 0. {
                row(
                    inner,
                    first,
                    -self.inner_ratio,
                    multiply(base, self.inner_correction)?,
                )?;
            }
        }
        Ok(self.sample)
    }
}
