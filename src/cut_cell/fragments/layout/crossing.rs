//! A solid can cover the last fluid on one side of a cell and uncover
//! fluid on the other in one step. Each pose then has one wet component
//! but their inventories must be independent over the interval.
use super::{
    Axis, Budget, CutCellGeometry, Error, Partition, Position, ROUND, Result, Scale, Separator,
    coordinate,
};
use crate::cut_cell::{
    fragments::{Bounds, Point, connectivity, piece::Piece, shell::Section},
    swept::BodyMotion,
};
use crate::voxel_material::ordered::in_order_by;

/// Voxels that a thread checks at a time.
const CELLS: usize = 64;

pub(in crate::cut_cell::fragments) struct Passage {
    scale: Scale,
    p: [usize; 3],
    motion: BodyMotion,
}

impl Passage {
    pub(super) fn new(
        poses: &[&CutCellGeometry],
        cell: usize,
        motions: &[BodyMotion],
    ) -> Result<Option<Self>> {
        let [old, next] = poses else { return Ok(None) };
        if motions.is_empty() || std::ptr::eq(old.fluid_volumes(), next.fluid_volumes()) {
            return Ok(None);
        }
        let owner = old
            .cell_body(cell)
            .or_else(|| next.cell_body(cell))
            .ok_or(Error::UnresolvedCell { cell })?;
        let motion = *motions.get(owner).ok_or(Error::InvalidShell)?;
        if motion.displacement_m == [0.; 3] && motion.rotation_rad == [0.; 3] {
            return Ok(None);
        }
        Ok(Some(Self {
            p: coordinate(old.geometry().counts(), cell),
            scale: Scale::new(old.geometry())?,
            motion,
        }))
    }

    /// A wet point at both poses can still change sides when a thin wall
    /// sweeps over it. Follow a material point of the rigid coordinate
    /// system instead. Its distance from the solid is constant. A positive
    /// wet volume inside the eroded box proves a path through the interval.
    fn connected(&self, b: Bounds, wet: impl Fn(Bounds) -> Result<bool>) -> Result<bool> {
        let test = |start: Bounds| -> Result<bool> {
            let [min, max] = self
                .motion
                .excursion(&self.scale, self.p, start.lo, start.hi);
            let core = Bounds {
                lo: std::array::from_fn(|d| start.lo[d].max(b.lo[d] - min[d])),
                hi: std::array::from_fn(|d| start.hi[d].min(b.hi[d] - max[d])),
            };
            if (0..3).any(|d| core.hi[d] - core.lo[d] <= ROUND) {
                return Ok(false);
            }
            wet(core)
        };
        if test(b)? {
            return Ok(true);
        }
        if self.motion.rotation_rad != [0.; 3] {
            // A rotating box can have opposite velocities at two corners.
            // Tighten the extrema over each octant before requesting a retry.
            for mask in 0..8 {
                let mut octant = b;
                for axis in Axis::ALL {
                    let d = axis.index();
                    octant.restrict(axis, (b.lo[d] + b.hi[d]) * 0.5, (mask >> d) & 1);
                }
                if test(octant)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The fluid need not follow the solid. When a tip travels along
    /// a narrow wedge, it can also leave one fixed corner wet. Verify
    /// the entire inverse trajectory in the initial mesh, including
    /// facets just outside the voxel.
    fn stationary(
        &self,
        b: Bounds,
        mask: u8,
        clear: impl Fn(Point, Point, Point) -> Result<bool>,
    ) -> Result<bool> {
        for corner in 0..8 {
            if mask & (1 << corner) == 0 {
                continue;
            }
            let q = std::array::from_fn(|d| {
                if corner & (1 << d) == 0 {
                    b.lo[d]
                } else {
                    b.hi[d]
                }
            });
            let [end, pad] = self.motion.inverse_chord(&self.scale, self.p, q);
            if end.iter().chain(&pad).any(|v| !v.is_finite()) {
                return Err(Error::InsufficientPrecision);
            }
            if clear(q, end, pad)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn corner(&self, b: Bounds, start: &Section<'_>) -> Result<bool> {
        self.stationary(b, connectivity::visible_corners(start, b)?, |x, y, p| {
            start.misses_surface(x, y, p)
        })
    }

    fn fixed(&self, b: Bounds, first: &Piece<'_>) -> Result<bool> {
        match first {
            Piece::Prism(c) => self.stationary(b, u8::MAX, |x, y, p| Ok(c.misses_solid(x, y, p))),
            Piece::Shell(s) => self.corner(b, s),
        }
    }

    pub(in crate::cut_cell::fragments) fn shell_path(
        &self,
        b: Bounds,
        start: &Section<'_>,
    ) -> Result<bool> {
        Ok(
            self.connected(b, |region| Ok(start.volume(region)?.value > 0.))?
                || self.corner(b, start)?,
        )
    }

    pub(super) fn accepts(&self, poses: &[&CutCellGeometry], cut: &Partition) -> Result<bool> {
        let [old, next] = poses else {
            return Err(Error::InvalidShell);
        };
        let [a, b] = [
            old.fragments()
                .local(old.source_mesh(), &self.scale, self.p)?,
            next.fragments()
                .local(next.source_mesh(), &self.scale, self.p)?,
        ];
        for &bounds in &cut.boxes[..cut.count] {
            if a.volume(bounds)?.value > 0.
                && b.volume(bounds)?.value > 0.
                && !self.connected(bounds, |region| Ok(a.volume(region)?.value > 0.))?
                && !self.fixed(bounds, &a)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(super) fn add(
    old: &CutCellGeometry,
    next: &CutCellGeometry,
    motions: &[BodyMotion],
    cuts: &mut Vec<Separator>,
    budget: &mut Budget,
) -> Result<()> {
    if std::ptr::eq(old.fluid_volumes(), next.fluid_volumes()) {
        return Ok(());
    }
    let grid = old.geometry();
    let scale = Scale::new(grid)?;
    let full = grid.cell_volume();
    let find = |cell: usize| -> Result<Option<Separator>> {
        let [a, b] = [old, next].map(|pose| pose.fluid_volumes()[cell]);
        if a == 0.
            || b == 0.
            || a == full
            || b == full
            || old.has_split_cell(cell)
            || next.has_split_cell(cell)
        {
            return Ok(None);
        }
        // Temporary cuts are also needed when two different notches
        // successively enter a voxel through adjacent faces. Comparing
        // opposite openings or total wet volume misses that case.
        let p = coordinate(grid.counts(), cell);
        let path = Passage::new(&[old, next], cell, motions)?;
        let first = || old.fragments().local(old.source_mesh(), &scale, p);
        if let Some(path) = &path {
            if path.connected(Bounds::CELL, |region| {
                // The start volume and the swept interior must intersect
                // when their sum exceeds the entire voxel.
                let core: f64 = (0..3).map(|d| region.hi[d] - region.lo[d]).product();
                Ok(a / full + core > 1. + 16. * ROUND || first()?.volume(region)?.value > 0.)
            })? || path.fixed(Bounds::CELL, &first()?)?
            {
                return Ok(None);
            }
        } else if !motions.is_empty() || a + b > (1. + 16. * ROUND) * full {
            return Ok(None);
        }
        let pieces = [
            first()?,
            next.fragments().local(next.source_mesh(), &scale, p)?,
        ];
        let position = separate(&pieces)?;
        if position.is_none() && path.is_none() {
            return Ok(None);
        }
        if old.spanning_axis().is_some() {
            return Err(Error::UnresolvedCell { cell });
        }
        // If there is no single plane, require a common subdivision
        // whose wet controls each have a certified path.
        Ok(Some(Separator {
            cell,
            strip: None,
            fixed: position,
        }))
    };
    // Few voxels are partly covered, but each of them is expensive.
    in_order_by(
        CELLS,
        cuts,
        old.fluid_volumes().len(),
        &mut || false,
        |_, cell| find(cell),
        |cuts, _, cut| cut.map_or(Ok(()), |cut| budget.push(cuts, cut)),
    )
}

fn separate([a, b]: &[Piece<'_>; 2]) -> Result<Option<Position>> {
    for x in [0.5, 0.25, 0.75, 0.125, 0.875] {
        for axis in Axis::ALL {
            let [low, high, ..] = Partition::halves(axis, x).boxes;
            if ((a.volume(low)?.value == 0. && b.volume(high)?.value == 0.)
                || (a.volume(high)?.value == 0. && b.volume(low)?.value == 0.))
                && a.aperture(Bounds::CELL, axis, x)?.value == 0.
                && b.aperture(Bounds::CELL, axis, x)?.value == 0.
            {
                return Ok(Some(Position::Crossing(axis, x)));
            }
        }
    }
    Ok(None)
}
