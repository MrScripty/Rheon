//! Fixed rectangular controls for all supplied poses. A divider that
//! moves through the dry core of an upright prism is the only exception.
mod crossing;
use super::{
    Axis, Bounds, Budget, CutCellGeometry, Error, FragmentLayout, MAX_PARTS, ROUND, Result, Scale,
    Source, Split, connectivity, piece::Piece, shell::Section,
};
use crate::cut_cell::{coordinate, swept::BodyMotion};
pub(super) use crossing::Passage;

/// Disjoint boxes covering one voxel. Boxes with the same part hold one
/// connected pocket of fluid, so its outline need not be a rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Partition {
    pub boxes: [Bounds; MAX_BOXES],
    part: [u8; MAX_BOXES],
    /// One bit per box without a connectivity proof. Such a box has
    /// reached the smallest size at a sharp edge.
    unproven: u128,
    /// Number of boxes in use.
    pub count: usize,
    /// Number of pockets, at most `MAX_PARTS`.
    pub parts: usize,
}

/// Bound the storage of one divided voxel and the work of its patches.
pub(super) const MAX_BOXES: usize = 128;

impl Partition {
    fn halves(axis: Axis, at: f64) -> Self {
        let mut boxes = [Bounds::CELL; MAX_BOXES];
        boxes[0].restrict(axis, at, 0);
        boxes[1].restrict(axis, at, 1);
        Self::separate(boxes, 2)
    }

    /// Every box is a pocket of its own.
    fn separate(boxes: [Bounds; MAX_BOXES], count: usize) -> Self {
        Self {
            boxes,
            part: std::array::from_fn(|i| i as u8),
            unproven: 0,
            count,
            parts: count,
        }
    }

    /// The entire voxel as one pocket, without a proof for its box alone.
    pub(super) fn whole() -> Self {
        let mut whole = Self::boxes([Bounds::CELL; MAX_BOXES], 1);
        whole.assign(0, 0, false);
        whole
    }

    /// Boxes to be assigned to pockets.
    pub(super) fn boxes(boxes: [Bounds; MAX_BOXES], count: usize) -> Self {
        Self::separate(boxes, count)
    }

    pub(super) fn assign(&mut self, index: usize, part: usize, proven: bool) {
        self.part[index] = part as u8;
        self.unproven |= u128::from(!proven) << index;
    }

    pub(super) fn proven(&self, index: usize) -> bool {
        self.unproven >> index & 1 == 0
    }

    pub(super) fn part(&self, index: usize) -> usize {
        usize::from(self.part[index])
    }

    /// Boxes of one pocket.
    pub(super) fn members(&self, part: usize) -> impl Iterator<Item = Bounds> + '_ {
        (0..self.count)
            .filter(move |&i| self.part(i) == part)
            .map(|i| self.boxes[i])
    }

    pub(super) fn prism_plane(&self) -> Result<(Axis, f64)> {
        if self.count == 2 {
            for axis in Axis::ALL {
                let x = self.boxes[0].hi[axis.index()];
                if x < 1. && x == self.boxes[1].lo[axis.index()] {
                    return Ok((axis, x));
                }
            }
        }
        Err(Error::InvalidShell)
    }

    /// Return a positive transverse window. An edge or a point carries
    /// no volume. Extend in the normal direction for the aperture query.
    pub(super) fn window(&self, [lo, hi]: [usize; 2]) -> Option<(Axis, f64, Bounds)> {
        let a = self.boxes[lo];
        let b = self.boxes[hi];
        for axis in Axis::ALL {
            let d = axis.index();
            if a.hi[d] != b.lo[d] {
                continue;
            }
            let mut window = Bounds::CELL;
            if window.intersect_face(a, axis) && window.intersect_face(b, axis) {
                return Some((axis, a.hi[d], window));
            }
        }
        None
    }
}

impl Bounds {
    pub(super) fn intersect_face(&mut self, other: Self, axis: Axis) -> bool {
        for d in 0..3 {
            if d != axis.index() {
                self.lo[d] = self.lo[d].max(other.lo[d]);
                self.hi[d] = self.hi[d].min(other.hi[d]);
                if self.lo[d] >= self.hi[d] {
                    return false;
                }
            }
        }
        true
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Separator {
    pub cell: usize,
    /// For a prism, the projected groups prevent a left opening from
    /// changing into a different pocket on the next pose.
    strip: Option<Split>,
    fixed: Option<Position>,
}

#[derive(Debug, PartialEq)]
enum Position {
    Plane(f64),
    Crossing(Axis, f64),
    Adaptive(usize),
}

impl Separator {
    pub(super) fn single_strip(&self) -> bool {
        self.strip.is_some()
    }

    pub(super) fn controls(&self, source: &Source, adaptive: &[Partition]) -> Result<Partition> {
        let cell = self.cell;
        if let Some(Position::Crossing(axis, at)) = self.fixed {
            return Ok(Partition::halves(axis, at));
        }
        if let Some(Position::Adaptive(i)) = self.fixed {
            return adaptive
                .get(i)
                .copied()
                .ok_or(Error::UnresolvedCell { cell });
        }
        let first = self.strip.ok_or(Error::UnresolvedCell { cell })?;
        let local = source.find(cell).and_then(|d| d.strip);
        let at = if let Some(Position::Plane(x)) = self.fixed {
            x
        } else {
            let s = local.ok_or(Error::UnresolvedCell { cell })?;
            0.5 * (s.gap[0] + s.gap[1])
        };
        if local.is_some_and(|s| {
            s.axis != first.axis || s.sides != first.sides || at < s.gap[0] || at > s.gap[1]
        }) {
            return Err(Error::UnresolvedCell { cell });
        }
        Ok(Partition::halves(first.axis, at))
    }

    /// Find one division that suits every pose.
    fn common(&self, poses: &[&CutCellGeometry], path: Option<&Passage>) -> Result<Division> {
        let cell = self.cell;
        let shell = !poses[0].fragments().is_prism();
        let mut all_split = true;
        let mut gap = [0f64, 1f64];
        if let Some(first) = self.strip {
            for pose in poses {
                let Some(division) = pose.fragments().find(cell) else {
                    all_split = false;
                    continue;
                };
                let Some(s) = division
                    .strip
                    .filter(|s| s.axis == first.axis && s.sides == first.sides)
                else {
                    return self.subdivide(poses, path);
                };
                gap[0] = gap[0].max(s.gap[0]);
                gap[1] = gap[1].min(s.gap[1]);
            }
            if gap[1] - gap[0] > ROUND || (shell && gap[1] == gap[0]) {
                let mut at = 0.5 * (gap[0] + gap[1]);
                if shell {
                    at = Bounds::cut_position(at);
                    if at < gap[0] || at > gap[1] {
                        return self.subdivide(poses, path);
                    }
                }
                if !all_split {
                    for pose in poses.iter().filter(|p| p.fragments().find(cell).is_none()) {
                        at = align(pose, cell, first.axis, gap, at)?;
                    }
                }
                let cut = Partition::halves(first.axis, at);
                if shell && !all_split {
                    // A connected neighbor pose may have its own undercut
                    // inside one of the halves. Try a different layout.
                    for pose in poses {
                        let local = section(pose, cell)?;
                        for &b in &cut.boxes[..cut.count] {
                            match connectivity::check_part(&local, b, cell) {
                                Err(Error::UnresolvedCell { .. }) => {
                                    return self.subdivide(poses, path);
                                }
                                result => result?,
                            }
                        }
                    }
                }
                // Two split prism ends have a separate dry-strip
                // certificate in the prism sweep.
                if let Some(path) = path
                    && (shell || !all_split)
                    && !path.accepts(poses, &cut)?
                {
                    return self.subdivide(poses, Some(path));
                }
                return Ok(Division::Plane(at));
            }
            if all_split && !shell {
                return Ok(Division::Strip);
            }
        }
        self.subdivide(poses, path)
    }

    fn subdivide(&self, poses: &[&CutCellGeometry], path: Option<&Passage>) -> Result<Division> {
        let cell = self.cell;
        let counts = poses[0].geometry().counts();
        let p = coordinate(counts, cell);
        let inner = std::array::from_fn(|d| [p[d] > 0, p[d] + 1 < counts[d]]);
        let partition = match poses {
            [p] => divide(&[section(p, cell)?], cell, None, inner)?,
            [a, b] => divide(&[section(a, cell)?, section(b, cell)?], cell, path, inner)?,
            _ => return Err(Error::UnresolvedCell { cell }),
        };
        Ok(Division::Boxes(Box::new(partition)))
    }

    fn divide(
        &mut self,
        division: Division,
        adaptive: &mut Vec<Partition>,
        budget: &mut Budget,
    ) -> Result<()> {
        match division {
            Division::Strip => {}
            Division::Plane(at) => self.fixed = Some(Position::Plane(at)),
            Division::Boxes(partition) => {
                self.strip = None;
                self.fixed = Some(Position::Adaptive(adaptive.len()));
                budget.push(adaptive, *partition)?;
            }
        }
        Ok(())
    }
}

/// How to divide one voxel at every pose.
enum Division {
    /// Keep the strip that each prism pose already has.
    Strip,
    Plane(f64),
    Boxes(Box<Partition>),
}

/// Voxels divided together. This bounds the partitions held at a time.
const VOXELS: usize = 256;

/// Two boxes have the fewest patches to integrate. Otherwise join small
/// boxes into pockets. That costs far less than the harder proofs for two
/// boxes or a search for three or four. Both hardly ever succeed where the
/// others fail, so they come last.
fn divide(
    sections: &[Section<'_>],
    cell: usize,
    path: Option<&Passage>,
    inner: [[bool; 2]; 3],
) -> Result<Partition> {
    let boxes = |limit, joins| {
        connectivity::choose(sections, cell, limit, joins, path).map(|(boxes, count)| {
            let mut all = [Bounds::CELL; MAX_BOXES];
            all[..count].copy_from_slice(&boxes[..count]);
            Partition::separate(all, count)
        })
    };
    let unresolved = |r: &Result<Partition>| matches!(r, Err(Error::UnresolvedCell { .. }));
    let mut result = boxes(2, false);
    if unresolved(&result) {
        result = connectivity::groups::choose(sections, cell, path);
    }
    if unresolved(&result) {
        // Pressure and fluid pass around the edge through the next voxel.
        // Treat both sides as one pocket instead of rejecting the step.
        let mut outside = true;
        for section in sections {
            outside = outside && connectivity::meets_outside(section, inner)?;
        }
        if outside {
            return Ok(Partition::whole());
        }
        result = boxes(2, true);
    }
    if unresolved(&result) {
        result = boxes(MAX_PARTS, true);
    }
    result
}

/// A plate entering a cell can create a pocket behind it. Centering the
/// divider in the final plate alone may put *old* fluid from ahead into
/// that new pocket. Prefer a cut buried in solid at both endpoints.
fn align(
    pose: &CutCellGeometry,
    cell: usize,
    axis: Axis,
    gap: [f64; 2],
    center: f64,
) -> Result<f64> {
    let p = coordinate(pose.geometry().counts(), cell);
    let scale = Scale::new(pose.geometry())?;
    let piece = pose.fragments().local(pose.source_mesh(), &scale, p)?;
    let buried = |at: f64, side: usize| -> Result<bool> {
        let b = Partition::halves(axis, at).boxes[side];
        Ok(piece.volume(b)?.value == 0. && piece.aperture(Bounds::CELL, axis, at)?.value == 0.)
    };
    for (side, edge) in gap.into_iter().enumerate() {
        if buried(center, side)? {
            return Ok(center);
        }
        if !buried(edge, side)? {
            continue;
        }
        let mut trial = center;
        for _ in 0..16 {
            trial = 0.5 * (trial + edge);
            let at = if pose.fragments().is_prism() {
                trial
            } else {
                Bounds::cut_position(trial)
            };
            if at > gap[0] && at < gap[1] && buried(at, side)? {
                return Ok(at);
            }
        }
        if pose.fragments().is_prism() || Bounds::cut_position(edge) == edge {
            return Ok(edge);
        }
    }
    Ok(center)
}

fn section(pose: &CutCellGeometry, cell: usize) -> Result<Section<'_>> {
    let p = coordinate(pose.geometry().counts(), cell);
    let scale = Scale::new(pose.geometry())?;
    match pose.fragments().local(pose.source_mesh(), &scale, p)? {
        Piece::Shell(s) => Ok(s),
        _ => Err(Error::UnresolvedCell { cell }),
    }
}

impl FragmentLayout {
    pub(crate) fn new(poses: &[&CutCellGeometry], limit: usize) -> Result<Self> {
        Self::with_motion(poses, &[], limit)
    }

    pub(crate) fn with_motion(
        poses: &[&CutCellGeometry],
        motions: &[BodyMotion],
        limit: usize,
    ) -> Result<Self> {
        let grid = poses.first().ok_or(Error::InvalidShell)?.geometry();
        let shell = !poses[0].fragments().is_prism();
        let mut budget = Budget { limit, used: 0 };
        let mut cuts = Vec::new();
        let mut adaptive = Vec::new();
        let mut total = 0usize;
        for pose in poses {
            if grid != pose.geometry() || shell == pose.fragments().is_prism() {
                return Err(Error::UnsupportedGrid);
            }
            total = total
                .checked_add(pose.fragments().splits.len())
                .ok_or(Error::CapacityOverflow)?;
        }
        budget.reserve(&mut cuts, total)?;
        for pose in poses {
            for d in &pose.fragments().splits {
                budget.push(
                    &mut cuts,
                    Separator {
                        cell: d.cell,
                        strip: d.strip,
                        fixed: None,
                    },
                )?;
            }
        }
        if let [old, next] = poses {
            crossing::add(old, next, motions, &mut cuts, &mut budget)?;
        }
        cuts.sort_unstable_by_key(|s| s.cell);
        cuts.dedup_by_key(|s| s.cell);
        // Voxels do not depend on each other. Store them in order.
        for cuts in cuts.chunks_mut(VOXELS) {
            let divisions = crate::parallel::map_costly(cuts.len(), |i| {
                let cut = &cuts[i];
                if cut.fixed.is_some() {
                    return Ok(None);
                }
                let path = Passage::new(poses, cut.cell, motions)?;
                cut.common(poses, path.as_ref()).map(Some)
            });
            for (cut, division) in cuts.iter_mut().zip(divisions) {
                if let Some(division) = division? {
                    cut.divide(division, &mut adaptive, &mut budget)?;
                }
            }
        }
        Ok(Self {
            grid: grid.clone(),
            cuts,
            adaptive,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.cuts.is_empty()
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.cuts.capacity() * size_of::<Separator>()
            + self.adaptive.capacity() * size_of::<Partition>()
    }
}
