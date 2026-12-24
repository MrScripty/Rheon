//! Transfer between two control layouts of the same accepted pose.
//! Only the actual wet intersection of a pair can exchange material.
//! In particular a change of part number carries no physical meaning.
use super::{
    Error, FragmentOwner, Fragments, MAX_PARTS, Mixture, Result, State, checked, concentration,
};
use crate::voxel_material::{
    finite, roundoff,
    transport::{fragment_plane, partition_fraction, partition_plane},
};

type Fractions = [f64; MAX_PARTS];

pub(in crate::voxel_material) fn distribute(
    alpha: f64,
    tag: f64,
    volume: Fractions,
    water: Fractions,
) -> Fractions {
    let label = concentration(tag, alpha);
    std::array::from_fn(|k| {
        if volume[k] == 0. {
            0.
        } else if water[k] == alpha {
            tag
        } else {
            (1. - water[k]) * label
        }
    })
}

/// Compare two measures of the same region. A sliver can round to zero in
/// one of them only.
fn closure(a: f64, b: f64, scale: f64) -> Result<()> {
    let actual = checked(a - b)?.abs();
    let budget = roundoff(65536, scale)?;
    if actual > budget {
        return Err(Error::Balance {
            stage: "overlap geometry",
            actual,
            budget,
        });
    }
    Ok(())
}

impl Fragments {
    pub(super) fn remap(
        &mut self,
        state: &State,
        previous: Option<&Self>,
        tags: Option<&[f64]>,
    ) -> Result<()> {
        for (i, c) in self.geometry.cells().iter().enumerate() {
            let alpha = state.liquid_fraction()[c.cell];
            let (water, tag) = if c.is_split
                && let Some(prior) = previous
            {
                let j = prior.split_index(c.cell).ok_or(Error::GeometryMismatch)?;
                if !self.geometry.is_shell() || self.geometry.same_partition(i, &prior.geometry, j)
                {
                    // The blade can slide its separator inside a certified
                    // dry strip without altering either wet region.
                    for (a, b) in c
                        .volume_m3
                        .into_iter()
                        .zip(prior.geometry.cells()[j].volume_m3)
                    {
                        closure(a, b, state.geometry().cell_volume())?;
                    }
                    (prior.fraction[j], prior.tag.as_ref().map(|t| t[j]))
                } else {
                    self.remap_cell(state, i, prior, j)?
                }
            } else {
                let water = if c.is_split {
                    c.volume_m3.map(|v| if v > 0. { alpha } else { 0. })
                } else {
                    partition_fraction(state, &self.geometry, i, previous)?
                };
                (
                    water,
                    tags.map(|values| distribute(alpha, values[c.cell], c.volume_m3, water)),
                )
            };
            self.fraction[i] = water;
            if let Some(values) = &mut self.tag {
                values[i] = tag.ok_or(Error::GeometryMismatch)?;
            }
        }
        self.sample(state)?;
        if let Some(prior) = previous {
            self.remap_apertures(prior)?;
        }
        Ok(())
    }

    fn remap_cell(
        &self,
        state: &State,
        row: usize,
        prior: &Self,
        old: usize,
    ) -> Result<(Fractions, Option<Fractions>)> {
        let source = &prior.geometry.cells()[old];
        let dest = &self.geometry.cells()[row];
        let scale = state.geometry().cell_volume();
        let cell = dest.cell;
        let mut sum = [0.; MAX_PARTS];
        let mut water = [0.; MAX_PARTS];
        let mut gas = [0.; MAX_PARTS];
        let mut first = [None; MAX_PARTS];
        let mut homogeneous = [true; MAX_PARTS];
        let mut labels = [Mixture::default(); MAX_PARTS];
        for part in 0..source.parts {
            let v = source.volume_m3[part];
            if v == 0. {
                continue;
            }
            let owner = FragmentOwner { cell, part };
            let mut overlap = [0.; MAX_PARTS];
            for (k, slot) in overlap.iter_mut().enumerate().take(dest.parts) {
                *slot = prior
                    .geometry
                    .overlap_m3(owner, &self.geometry, k, None)
                    .map_err(Error::MovingGeometry)?;
            }
            closure(v, overlap.iter().sum(), scale)?;
            let f = prior.fraction[old][part];
            let label = prior.tag.as_ref().map(|t| concentration(t[old][part], f));
            let phase = if overlap.iter().filter(|&&x| x > 0.).count() > 1
                && let Some((normal, offset, gas)) = fragment_plane(state, prior, old, part)?
            {
                partition_plane(overlap, v, f, gas, scale, |k| {
                    prior
                        .geometry
                        .overlap_m3(owner, &self.geometry, k, Some((normal, offset)))
                        .map_err(Error::MovingGeometry)
                })?
            } else {
                [f; MAX_PARTS]
            };
            for (k, amount) in overlap.into_iter().enumerate() {
                if amount > 0. {
                    sum[k] += amount;
                    water[k] += amount * phase[k];
                    gas[k] += amount * (1. - phase[k]);
                    if let Some(value) = label {
                        labels[k].add(amount * (1. - phase[k]), value);
                    }
                    homogeneous[k] &= *first[k].get_or_insert(phase[k]) == phase[k];
                }
            }
        }
        let mut result = [0.; MAX_PARTS];
        for k in 0..dest.parts {
            closure(sum[k], dest.volume_m3[k], scale)?;
            result[k] = if homogeneous[k] {
                // A sliver may have no overlap that is above rounding.
                first[k].unwrap_or(if dest.volume_m3[k] > 0. {
                    state.liquid_fraction()[cell]
                } else {
                    0.
                })
            } else {
                finite(water[k] / (water[k] + gas[k]))?
            };
            if !(0.0..=1.).contains(&result[k]) {
                return Err(Error::InvalidFraction { cell });
            }
        }
        let amount =
            |a: Fractions, b: Fractions| a.into_iter().zip(b).map(|(v, f)| v * f).sum::<f64>();
        // A residual can be subnormal even when both inventories are
        // normal. Phase and tag transfers use absolute error bounds.
        let actual =
            finite(amount(source.volume_m3, prior.fraction[old]) - amount(dest.volume_m3, result))?
                .abs();
        let budget = roundoff(65536, scale)?;
        if actual > budget {
            return Err(Error::Balance {
                stage: "fragment remap",
                actual,
                budget,
            });
        }
        let tag = if let Some(t) = &prior.tag {
            let values = std::array::from_fn(|k| (1. - result[k]) * labels[k].mean());
            let actual =
                finite(amount(source.volume_m3, t[old]) - amount(dest.volume_m3, values))?.abs();
            if actual > budget {
                return Err(Error::Balance {
                    stage: "fragment gas tag remap",
                    actual,
                    budget,
                });
            }
            Some(values)
        } else {
            None
        };
        Ok((result, tag))
    }

    fn remap_apertures(&mut self, prior: &Self) -> Result<()> {
        for (i, f) in self.geometry.faces().iter().enumerate() {
            if f.area_m2 == 0.
                || (self.split_index(f.low.cell).is_none()
                    && self.split_index(f.high.cell).is_none())
            {
                continue;
            }
            let mut rate = 0.;
            let mut area = 0.;
            let mut closed = 0.;
            let ids = [self.id(f.low), self.id(f.high)];
            for j in prior.geometry.face_candidates(f) {
                let g = &prior.geometry.faces()[j];
                if f.axis != g.axis || f.face != g.face {
                    continue;
                }
                let common = if self.geometry.is_shell() {
                    self.geometry
                        .overlap_m2(i, &prior.geometry, j)
                        .map_err(Error::MovingGeometry)?
                } else if ids == [prior.id(g.low), prior.id(g.high)] {
                    g.area_m2
                } else {
                    continue;
                };
                // Another partition may have closed a sliver of this opening.
                if g.area_m2 == 0. {
                    closed += common;
                } else {
                    rate += common * prior.velocity[j];
                    area += common;
                }
            }
            if self.geometry.is_shell() {
                let h = self.geometry.geometry().spacing()[f.axis.index()];
                closure(
                    f.area_m2,
                    area + closed,
                    self.geometry.geometry().cell_volume() / h,
                )?;
            } else if area <= 0. {
                return Err(Error::GeometryMismatch);
            }
            if area > 0. {
                self.velocity[i] = checked(rate / area)?;
            }
        }
        Ok(())
    }
}
