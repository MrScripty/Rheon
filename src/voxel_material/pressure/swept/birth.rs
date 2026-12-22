//! Pressure inertia at newly uncovered faces. A newly opened fluid
//! control has no pre-existing density. Extrapolate from old fluid via
//! the actual open apertures. Never sample through the body or use an
//! average of two regions separated by the body.
use super::{Axis, Error, Sweep, checked, coordinate, divide, multiply};
use crate::CutCellError;
use crate::cut_cell::fragments::FragmentOwner as Owner;

#[derive(Default)]
struct Samples {
    mass_per_length: f64,
    area: f64,
}

impl Samples {
    fn add(&mut self, area: f64, density: f64) -> Result<(), Error> {
        self.mass_per_length = checked(self.mass_per_length + multiply(area, density)?)?;
        self.area = checked(self.area + area)?;
        Ok(())
    }

    fn mean(&self) -> Result<Option<f64>, Error> {
        if self.area == 0. {
            return Ok(None);
        }
        divide(self.mass_per_length, self.area).map(Some)
    }
}

impl Sweep<'_> {
    pub(super) fn partition(&self, cell: usize) -> Option<usize> {
        self.fragments?
            .old
            .cells()
            .binary_search_by_key(&cell, |r| r.cell)
            .ok()
    }

    fn prior_density(&self, owner: Owner) -> Option<f64> {
        if let Some(data) = self.fragments
            && let Some(i) = self.partition(owner.cell)
        {
            return (data.old.cells()[i].volume_m3[owner.part] > 0.).then(|| {
                self.state
                    .materials()
                    .density(data.fractions[i][owner.part])
            });
        }
        self.state.density(owner.cell)
    }

    // Only the closest nonempty layer contributes. A sweep moves a vertex
    // at most half a cell. A diagonal donor can be three Cartesian faces
    // away. If this stencil has no fluid, require a shorter interval or
    // finer geometry instead of injecting an arbitrary material.
    pub(in crate::voxel_material::pressure) fn birth_density(
        &self,
        [lo, hi]: [Owner; 2],
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        for depth in 1..=3 {
            let mut samples = Samples::default();
            self.gather(lo, hi, depth, &mut samples, cancel)?;
            self.gather(hi, lo, depth, &mut samples, cancel)?;
            if let Some(rho) = samples.mean()? {
                return Ok(rho);
            }
        }
        Err(Error::MovingGeometry(CutCellError::UnresolvedCell {
            cell: lo.cell,
        }))
    }

    fn gather(
        &self,
        owner: Owner,
        from: Owner,
        depth: u8,
        samples: &mut Samples,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let mut visit = |other, area, cancel: &mut _| -> Result<(), Error> {
            if area <= 0. || other == from {
                return Ok(());
            }
            if let Some(rho) = self.prior_density(other) {
                samples.add(area, rho)?;
            } else if depth > 1 {
                let mut next = Samples::default();
                self.gather(other, owner, depth - 1, &mut next, cancel)?;
                if let Some(rho) = next.mean()? {
                    samples.add(area, rho)?;
                }
            }
            Ok(())
        };
        let partition = self.partition(owner.cell);
        if let Some(data) = self.fragments {
            for (i, f) in data.next.faces().iter().enumerate() {
                if i % 1024 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                if f.low == owner {
                    visit(f.high, f.area_m2, cancel)?;
                } else if f.high == owner {
                    visit(f.low, f.area_m2, cancel)?;
                }
            }
            if partition.is_some() {
                for (i, link) in data.next.links().iter().enumerate() {
                    if i % 1024 == 0 && cancel() {
                        return Err(Error::Cancelled);
                    }
                    if link.cell != owner.cell {
                        continue;
                    }
                    let [a, b] = link.parts;
                    let part = if owner.part == a {
                        b
                    } else if owner.part == b {
                        a
                    } else {
                        continue;
                    };
                    visit(Owner { part, ..owner }, link.area_m2, cancel)?;
                }
                return Ok(());
            }
        }
        let grid = self.state.geometry();
        let p = coordinate(grid, owner.cell);
        let periodic = self.state.periodic;
        for axis in Axis::ALL {
            let d = axis.index();
            let n = grid.counts()[d];
            for side in 0..2 {
                let mut face = p;
                face[d] += side;
                if !periodic.0[d] && (face[d] == 0 || face[d] == n) {
                    continue;
                }
                let mut q = p;
                q[d] = if side == 0 {
                    periodic.previous(d, p[d], n)
                } else {
                    periodic.next(d, p[d], n)
                };
                let cell = grid.cell_unchecked(q);
                if self.partition(cell).is_none() {
                    let area = self.next.open_areas(axis)[grid.face_unchecked(axis, face)];
                    visit(Owner { cell, part: 0 }, area, cancel)?;
                }
            }
        }
        Ok(())
    }
}
