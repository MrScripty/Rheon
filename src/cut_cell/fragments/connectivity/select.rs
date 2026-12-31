//! Find one rectangular partition valid at all supplied poses. A wet
//! internal face becomes a physical link between two independent nodes.
mod cuts;

use super::{Bounds, Error, ROUND, Result, Section, Walls, check_part, visible_edge};
use crate::cut_cell::{MAX_PARTS, fragments::layout::Passage};
use cuts::{Cuts, Plane};

// Bound total trial cuts across the whole tree. Within one leaf count
// compare the first few valid proposals, ordered from the center out.
const MAX_TRIALS: usize = 800;
// Reserve a separate allowance for four leaves. A three-leaf search
// cannot find a tilted cap requiring two different cuts on each side.
const FOUR_TRIALS: usize = 1600;
const OPTIONS: usize = 3;

#[derive(Clone, Copy)]
struct Layout {
    leaves: [Bounds; MAX_PARTS],
    n: usize,
    least_wet: f64,
    smallest: f64,
}

impl Layout {
    fn leaf(bounds: Bounds, least_wet: f64) -> Self {
        let mut leaves = [Bounds::CELL; MAX_PARTS];
        leaves[0] = bounds;
        Self {
            leaves,
            n: 1,
            least_wet,
            smallest: (0..3).map(|d| bounds.hi[d] - bounds.lo[d]).product(),
        }
    }

    fn combine(mut self, other: Self) -> Self {
        let n = self.n + other.n;
        self.leaves[self.n..n].copy_from_slice(&other.leaves[..other.n]);
        self.n = n;
        self.least_wet = self.least_wet.min(other.least_wet);
        self.smallest = self.smallest.min(other.smallest);
        self
    }

    fn retain(self, best: &mut Option<Self>) {
        // Prefer a large minimum fluid control, then a balanced box
        // layout when the wet volumes tie inside a solid separator.
        if best.is_none_or(|b| {
            self.n < b.n
                || (self.n == b.n
                    && (self.least_wet > b.least_wet + ROUND
                        || ((self.least_wet - b.least_wet).abs() <= ROUND
                            && self.smallest > b.smallest + ROUND)))
        }) {
            *best = Some(self);
        }
    }
}

#[derive(Clone, Copy)]
enum Child {
    Dry,
    Wet(f64),
    Divide,
}

#[derive(Clone, Copy)]
struct Branch {
    plane: Plane,
    status: [Child; 2],
}

struct Search<'a, 'm> {
    sections: &'a [Section<'m>],
    cell: usize,
    remaining: usize,
    path: Option<&'a Passage>,
    /// Also try the costly proof that joins two halves of a box.
    joins: bool,
}

impl Search<'_, '_> {
    fn inspect(&self, bounds: Bounds, root: bool) -> Result<Child> {
        let mut any = false;
        let mut minimum = 1f64;
        for section in self.sections {
            // Try the additional two-box connectivity proof at the
            // root. Deeper in the search require a direct witness.
            if root && self.joins {
                match check_part(section, bounds, self.cell) {
                    Ok(()) => {}
                    Err(Error::UnresolvedCell { .. }) => return Ok(Child::Divide),
                    Err(error) => return Err(error),
                }
            } else if !Walls::collect(section, bounds)?.connected(bounds)
                && !visible_edge(section, bounds)?
            {
                return Ok(Child::Divide);
            }
            let volume = section.volume(bounds)?.value;
            any |= volume > 0.;
            minimum = minimum.min(volume);
        }
        if minimum > 0.
            && let Some(path) = self.path
            && !path.shell_path(bounds, &self.sections[0])?
        {
            return Ok(Child::Divide);
        }
        Ok(if any { Child::Wet(minimum) } else { Child::Dry })
    }

    fn fit(&mut self, bounds: Bounds, limit: usize, root: bool) -> Result<Option<Layout>> {
        let mut best = None;
        let mut pending = [None; cuts::LIMIT];
        let mut n = 0;
        let mut accepted = 0;
        for plane in Cuts::new(self.sections, bounds)?.iter() {
            if self.remaining == 0 || accepted >= OPTIONS {
                break;
            }
            self.remaining -= 1;
            let [low, high] = plane.split(bounds);
            let first = self.inspect(low, root)?;
            // Two boxes suffice only if both have a proof.
            if limit == 2 && !matches!(first, Child::Wet(_)) {
                continue;
            }
            let status = [first, self.inspect(high, root)?];
            match status {
                [Child::Wet(a), Child::Wet(b)] => {
                    accepted += 1;
                    Layout::leaf(low, a)
                        .combine(Layout::leaf(high, b))
                        .retain(&mut best);
                }
                [Child::Dry, _] | [_, Child::Dry] => {}
                _ if limit > 2 => {
                    pending[n] = Some(Branch { plane, status });
                    n += 1;
                }
                _ => {}
            }
        }
        if best.is_some() || limit == 2 {
            return Ok(best);
        }

        // A T junction needs one more cut. Four leaves can also be
        // obtained by bisecting each child of the root independently.
        for (needed, both, child_limit) in [(3, false, 2), (4, true, 2), (4, false, 3)] {
            if limit < needed {
                break;
            }
            if both {
                self.remaining = FOUR_TRIALS;
            }
            let mut accepted = 0;
            for branch in pending[..n].iter().flatten() {
                if accepted >= OPTIONS || self.remaining == 0 {
                    break;
                }
                if matches!(branch.status, [Child::Divide, Child::Divide]) != both {
                    continue;
                }
                let mut halves = [None; 2];
                for (i, child) in branch.plane.split(bounds).into_iter().enumerate() {
                    halves[i] = match branch.status[i] {
                        Child::Wet(v) => Some(Layout::leaf(child, v)),
                        Child::Divide => self.fit(child, child_limit, false)?,
                        Child::Dry => None,
                    };
                    if halves[i].is_none() {
                        break;
                    }
                }
                if let [Some(low), Some(high)] = halves {
                    accepted += 1;
                    low.combine(high).retain(&mut best);
                }
            }
            if best.is_some() {
                break;
            }
        }
        Ok(best)
    }
}

/// At most `limit` boxes. Without `joins` accept only boxes with a simple
/// proof that their fluid is connected, which is much cheaper.
pub(in crate::cut_cell::fragments) fn choose(
    sections: &[Section<'_>],
    cell: usize,
    limit: usize,
    joins: bool,
    path: Option<&Passage>,
) -> Result<([Bounds; MAX_PARTS], usize)> {
    let mut search = Search {
        sections,
        cell,
        remaining: MAX_TRIALS,
        path,
        joins,
    };
    let layout = search
        .fit(Bounds::CELL, limit, true)?
        .ok_or(Error::UnresolvedCell { cell })?;
    Ok((layout.leaves, layout.n))
}
