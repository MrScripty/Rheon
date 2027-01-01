//! Voxels that a thin part of a body divides, such as the tail of a wing.
//!
//! A cell holds one pressure. If it held the fluid on both sides of a thin
//! tail, the pressures there would meet and the wing would lose lift. So it
//! keeps one side, and the openings of the other side close. Neighbors keep
//! the same side where they can, or the fluid could not pass between them.
use crate::cut_cell::{
    CutCellError, CutCellGeometry,
    fragments::{FragmentGeometry, FragmentLayout, FragmentOwner},
};
use crate::{Axis, CutCellWall};
use std::collections::{BTreeMap, BTreeSet};

/// Passes over the divided cells for neighbors to agree.
const PASSES: usize = 8;

/// Openings and walls after the choice.
pub(super) struct Sides {
    /// Area in m² of each face next to a divided cell.
    pub open: BTreeMap<(usize, usize), f64>,
    /// Walls of each side of the divided cells. The first value tells
    /// whether the cell keeps that side.
    pub walls: Vec<(bool, CutCellWall)>,
    /// The divided cells.
    pub cells: BTreeSet<usize>,
}

impl Sides {
    pub fn new(cut: &CutCellGeometry, limit: usize) -> Result<Option<Self>, CutCellError> {
        if !cut.has_split_cells() {
            return Ok(None);
        }
        let parts = FragmentLayout::new(&[cut], limit)?.at(cut, limit)?;
        Ok(Some(Self::choose(&parts)))
    }

    fn choose(parts: &FragmentGeometry) -> Self {
        let cells = parts.cells();
        let row = |cell: usize| cells.binary_search_by_key(&cell, |c| c.cell).ok();
        // Parts that meet inside of a cell are one side.
        let mut side: Vec<[usize; crate::cut_cell::MAX_PARTS]> =
            vec![std::array::from_fn(|k| k); cells.len()];
        for link in parts.links() {
            if let Some(c) = row(link.cell).filter(|_| link.area_m2 > 0.) {
                let [a, b] = link.parts.map(|p| side[c][p]);
                for s in &mut side[c] {
                    if *s == a.max(b) {
                        *s = a.min(b);
                    }
                }
            }
        }
        let size = |c: usize, s: usize| {
            let volumes = cells[c].volume_m3.iter().zip(&side[c]);
            volumes.filter(|v| *v.1 == s).map(|v| v.0).sum::<f64>()
        };
        let widest = |c: usize, score: &dyn Fn(usize) -> f64| {
            let all = 0..crate::cut_cell::MAX_PARTS;
            all.fold((0, f64::NEG_INFINITY), |best, s| {
                let value = score(s);
                if side[c].contains(&s) && value > best.1 {
                    (s, value)
                } else {
                    best
                }
            })
            .0
        };
        let mut keep: Vec<usize> = (0..cells.len())
            .map(|c| widest(c, &|s| size(c, s)))
            .collect();
        let mut faces = vec![Vec::new(); cells.len()];
        for f in parts.faces() {
            for (own, other) in [(f.low, f.high), (f.high, f.low)] {
                if let Some(c) = row(own.cell) {
                    faces[c].push((side[c][own.part], other, f.area_m2));
                }
            }
        }
        let width = parts.geometry().spacing()[0];
        let kept = |keep: &[usize], p: FragmentOwner| {
            row(p.cell).is_none_or(|c| side[c][p.part] == keep[c])
        };
        for _ in 0..PASSES {
            let mut changed = false;
            for c in 0..cells.len() {
                let best = widest(c, &|s| {
                    let open = faces[c].iter().filter(|f| f.0 == s && kept(&keep, f.1));
                    size(c, s) / width + open.map(|f| f.2).sum::<f64>()
                });
                changed |= best != keep[c];
                keep[c] = best;
            }
            if !changed {
                break;
            }
        }
        let mut open = BTreeMap::new();
        for f in parts.faces() {
            let area = if kept(&keep, f.low) && kept(&keep, f.high) {
                f.area_m2
            } else {
                0.
            };
            *open.entry((f.axis.index(), f.face)).or_insert(0.) += area;
        }
        let walls = parts.walls().iter().map(|w| {
            let c = row(w.owner.cell);
            let own = c.map_or(0, |c| side[c][w.owner.part]);
            (c.is_none_or(|c| own == keep[c]), w.shear_point())
        });
        Self {
            open,
            walls: walls.collect(),
            cells: cells.iter().map(|c| c.cell).collect(),
        }
    }

    /// Opening of a face, if a divided cell touches it.
    pub fn area_m2(&self, axis: Axis, face: usize) -> Option<f64> {
        self.open.get(&(axis.index(), face)).copied()
    }
}
