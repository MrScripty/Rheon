//! A Cartesian donor sees only the parts that touch its old open face.
//! The neighboring cell's display average can include an isolated pocket.
use super::{Fragments, MAX_PARTS};
use crate::cut_cell::fragments::FragmentGeometry;

#[derive(Clone, Copy, Default)]
pub(super) struct Visible<'a> {
    cell: usize,
    old: Option<&'a Fragments>,
}

impl<'a> Visible<'a> {
    pub(super) fn new(cell: usize, old: Option<&'a Fragments>) -> Self {
        Self {
            cell,
            old: old.filter(|parts| parts.geometry.cut().has_split_cells()),
        }
    }

    /// A connected cell temporarily subdivided for the next pose still
    /// supplies its ordinary sample. For a split neighbor, collect every
    /// positive aperture even when its volume flux vanishes or reverses.
    pub(super) fn patches(self, other: usize) -> Option<Patches<'a>> {
        let old = self.old?;
        let geometry = &old.geometry;
        let cells = geometry.cells();
        let row = cells.binary_search_by_key(&other, |c| c.cell).ok()?;
        if !cells[row].is_split {
            return None;
        }
        // Partitioned cells have exterior clearance, so no periodic wrap
        // can reverse the order of adjacent Cartesian cell indices.
        let low = self.cell.min(other);
        let high = self.cell.max(other);
        let mut area = [0.; MAX_PARTS];
        for i in geometry.face_owners(low, high) {
            let face = &geometry.faces()[i];
            if face.low.cell == low && face.high.cell == high && face.area_m2 > 0. {
                let owner = if other == low { face.low } else { face.high };
                area[owner.part] += face.area_m2;
            }
        }
        Some(Patches {
            geometry,
            row,
            area,
            fractions: &old.fraction[row],
        })
    }
}

pub(super) struct Patches<'a> {
    pub geometry: &'a FragmentGeometry,
    row: usize,
    area: [f64; MAX_PARTS],
    fractions: &'a [f64; MAX_PARTS],
}

pub(super) struct Sample {
    pub part: usize,
    pub weight: f64,
    pub fraction: f64,
    pub volume_m3: f64,
}

impl Patches<'_> {
    pub(super) fn samples(&self) -> impl Iterator<Item = Sample> {
        let total = self.area.iter().sum::<f64>();
        let cell = &self.geometry.cells()[self.row];
        self.area
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, area)| area > 0.)
            .map(move |(part, area)| Sample {
                part,
                weight: area / total,
                fraction: self.fractions[part],
                volume_m3: cell.volume_m3[part],
            })
    }

    pub(super) fn mean(&self) -> Option<f64> {
        // Keep a uniform mixture exact. Otherwise use positive terms so
        // that a small water aperture is not lost to cancellation.
        let mut samples = self.samples();
        let first = samples.next()?;
        let mut uniform = true;
        let mut mean = first.weight * first.fraction;
        for s in samples {
            uniform &= s.fraction == first.fraction;
            mean += s.weight * s.fraction;
        }
        Some(if uniform {
            first.fraction
        } else {
            mean.min(1.)
        })
    }
}
