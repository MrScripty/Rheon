//! Sufficient connectivity tests for an oriented, closed triangle shell.
//! Only the clipped walls and the box under test enter the certificates.
//! Failure to prove a connection must never create a fluid link.
use super::{Axis, Bounds, Error, Point, ROUND, Result, Split, shell::Section};
use crate::cut_cell::WetPlane;
use std::array;

pub(super) mod groups;
mod select;
#[cfg(test)]
mod tests;

pub(super) use select::choose;

struct Walls {
    // Corners strictly on the wet side of every interior wall.
    visible: u8,
    // Full support of the interior walls, including walls parallel to an axis.
    extent: Bounds,
    // Per axis, last coordinate of a wall facing down and first coordinate
    // of a wall facing up. A positive gap is a candidate solid separator.
    gap: Bounds,
}

/// When a wet interior is known, every visible corner is accessible
/// by a straight segment. A strict margin to walls touching this box
/// from outside is checked separately along the motion.
pub(super) fn visible_corners(section: &Section<'_>, bounds: Bounds) -> Result<u8> {
    Ok(Walls::collect(section, bounds)?.visible)
}

fn interior(bounds: Bounds, vertices: &[Point]) -> Option<Bounds> {
    let mut patch = Bounds {
        lo: bounds.hi,
        hi: bounds.lo,
    };
    for v in vertices {
        for (d, &x) in v.iter().enumerate() {
            patch.lo[d] = patch.lo[d].min(x);
            patch.hi[d] = patch.hi[d].max(x);
        }
    }
    // A patch coincident with the boundary cannot cut the open box.
    (0..3)
        .all(|d| patch.hi[d] > bounds.lo[d] && patch.lo[d] < bounds.hi[d])
        .then_some(patch)
}

impl Walls {
    fn collect(section: &Section<'_>, bounds: Bounds) -> Result<Self> {
        let mut walls = Self {
            visible: u8::MAX,
            extent: Bounds {
                lo: bounds.hi,
                hi: bounds.lo,
            },
            gap: Bounds {
                lo: [f64::NEG_INFINITY; 3],
                hi: [f64::INFINITY; 3],
            },
        };
        section.facets(bounds, |normal, vertices| {
            let Some(patch) = interior(bounds, vertices) else {
                return Ok(());
            };
            let plane = WetPlane::new([0; 3], vertices[0], normal);
            for corner in 0..8 {
                let q = array::from_fn(|d| {
                    if corner & (1 << d) == 0 {
                        bounds.lo[d]
                    } else {
                        bounds.hi[d]
                    }
                });
                if !plane.strictly_wet(q) {
                    walls.visible &= !(1 << corner);
                }
            }
            for (d, n) in normal.into_iter().enumerate() {
                walls.extent.lo[d] = walls.extent.lo[d].min(patch.lo[d]);
                walls.extent.hi[d] = walls.extent.hi[d].max(patch.hi[d]);
                if n < 0. {
                    walls.gap.lo[d] = walls.gap.lo[d].max(patch.hi[d]);
                } else if n > 0. {
                    walls.gap.hi[d] = walls.gap.hi[d].min(patch.lo[d]);
                }
            }
            Ok(())
        })?;
        Ok(walls)
    }

    /// Whether a corner with fluid around it sees a wall. Without a wall the
    /// box can also be all solid.
    fn wet_corner(&self) -> bool {
        self.visible != 0 && (0..3).any(|d| self.extent.lo[d] < self.extent.hi[d])
    }

    fn connected(&self, bounds: Bounds) -> bool {
        // Every fluid point can see a common strictly exterior point.
        // This also covers uniform subcontrols with no interior wall.
        if self.visible != 0 {
            return true;
        }
        // Near a cap the side walls may hide all common corners. If
        // every outward normal is nonnegative in a direction, a wet
        // ray along it cannot enter solid. All such rays communicate
        // through a full open band beyond the last wall. Keep the sign
        // test exact so even a shallow overhang disqualifies this proof.
        (0..3).any(|d| {
            (self.gap.lo[d] == f64::NEG_INFINITY && bounds.hi[d] - self.extent.hi[d] > ROUND)
                || (self.gap.hi[d] == f64::INFINITY && self.extent.lo[d] - bounds.lo[d] > ROUND)
        })
    }
}

// A leaning tip can leave a narrow opening between the corners of
// one edge. Intersect that edge with all outward half-spaces, then
// verify its midpoint on every wall. Intersection arithmetic only
// proposes the point. Contact cannot certify an open passage.
fn visible_edge(section: &Section<'_>, bounds: Bounds) -> Result<bool> {
    let point = |edge: usize, x: f64| {
        let d = edge / 4;
        let mut p = bounds.lo;
        p[d] = x;
        for bit in 0..2 {
            let j = (d + bit + 1) % 3;
            if edge & (1 << bit) != 0 {
                p[j] = bounds.hi[j];
            }
        }
        p
    };
    let mut ranges: [[f64; 2]; 12] = array::from_fn(|i| [bounds.lo[i / 4], bounds.hi[i / 4]]);
    section.facets(bounds, |normal, vertices| {
        if interior(bounds, vertices).is_none() {
            return Ok(());
        }
        let plane = WetPlane::new([0; 3], vertices[0], normal);
        for (i, [lo, hi]) in ranges.iter_mut().enumerate() {
            let slope = normal[i / 4];
            if *lo >= *hi || slope == 0. {
                continue;
            }
            let crossing = *lo - plane.signed(point(i, *lo)) / slope;
            if slope > 0. {
                *lo = lo.max(crossing);
            } else {
                *hi = hi.min(crossing);
            }
        }
        Ok(())
    })?;
    let mut candidates: [Option<Point>; 12] = array::from_fn(|i| {
        let [lo, hi] = ranges[i];
        (hi - lo > ROUND).then(|| point(i, 0.5 * (lo + hi)))
    });
    if candidates.iter().all(Option::is_none) {
        return Ok(false);
    }
    section.facets(bounds, |normal, vertices| {
        if interior(bounds, vertices).is_some() {
            let plane = WetPlane::new([0; 3], vertices[0], normal);
            for p in &mut candidates {
                if p.is_some_and(|q| !plane.strictly_wet(q)) {
                    *p = None;
                }
            }
        }
        Ok(())
    })?;
    Ok(candidates.iter().any(Option::is_some))
}

// A tilted cap may have no common outward direction. A single plane
// can separate its flanks while leaving an open passage past the cap.
// A positive area joins two independently connected open regions. A
// point, an edge or a coincident blocking wall cannot establish a link.
// Try dyadic cuts as witnesses only, never as a sampling approximation
// to the solid. Each half must pass the direct proof without recursion.
fn joined(section: &Section<'_>, bounds: Bounds) -> Result<bool> {
    if visible_edge(section, bounds)? {
        return Ok(true);
    }
    let connected = |b| -> Result<bool> {
        Ok(Walls::collect(section, b)?.connected(b) || visible_edge(section, b)?)
    };
    for fraction in [0.5, 0.25, 0.75] {
        for axis in Axis::ALL {
            let d = axis.index();
            let offset = bounds.lo[d] + fraction * (bounds.hi[d] - bounds.lo[d]);
            let mut low = bounds;
            let mut high = bounds;
            low.restrict(axis, offset, 0);
            high.restrict(axis, offset, 1);
            if connected(low)?
                && connected(high)?
                && section.aperture(bounds, axis, offset)?.value > ROUND
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// How far beyond a face of the voxel a solid edge may end, in voxels.
const REACH: f64 = 1. / 8.;

/// Whether all fluid of a voxel meets a short way outside of one face.
/// The fluid on both sides of a solid edge does so if the edge ends at that
/// face or just beyond it. Look only through faces to `inner` voxels.
pub(super) fn meets_outside(section: &Section<'_>, inner: [[bool; 2]; 3]) -> Result<bool> {
    for (d, sides) in inner.into_iter().enumerate() {
        for (side, inner) in sides.into_iter().enumerate() {
            if !inner {
                continue;
            }
            let mut bounds = Bounds::CELL;
            if side == 0 {
                bounds.lo[d] = -REACH;
            } else {
                bounds.hi[d] = 1. + REACH;
            }
            if Walls::collect(section, bounds)?.connected(bounds) || visible_edge(section, bounds)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A common layout may also divide a cell that was connected at this
/// pose. Each retained control must be connected in its own right.
pub(super) fn check_part(section: &Section<'_>, bounds: Bounds, cell: usize) -> Result<()> {
    if Walls::collect(section, bounds)?.connected(bounds) || joined(section, bounds)? {
        Ok(())
    } else {
        Err(Error::UnresolvedCell { cell })
    }
}

pub(super) fn classify(section: &Section<'_>, cell: usize) -> Result<Option<Split>> {
    let walls = Walls::collect(section, Bounds::CELL)?;
    if walls.connected(Bounds::CELL) {
        return Ok(None);
    }
    for axis in Axis::ALL {
        let d = axis.index();
        let gap = [walls.gap.lo[d], walls.gap.hi[d]];
        if !gap[0].is_finite() || !gap[1].is_finite() || gap[1] - gap[0] <= ROUND {
            continue;
        }
        // A side wall parallel to the axis may still cut the candidate
        // strip. Prove the open strip has no boundary inside it. Then a
        // single cross-section distinguishes solid from an open passage.
        let mut clear = true;
        section.facets(Bounds::CELL, |_, vertices| {
            if let Some(patch) = interior(Bounds::CELL, vertices) {
                clear &= patch.hi[d] <= gap[0] || patch.lo[d] >= gap[1];
            }
            Ok(())
        })?;
        let offset = 0.5 * (gap[0] + gap[1]);
        if !clear || section.aperture(Bounds::CELL, axis, offset)?.value != 0. {
            continue;
        }
        for part in 0..2 {
            let mut bounds = Bounds::CELL;
            bounds.restrict(axis, offset, part);
            check_part(section, bounds, cell)?;
            if section.volume(bounds)?.value <= 0. {
                return Err(Error::UnresolvedCell { cell });
            }
        }
        return Ok(Some(Split {
            cell,
            axis,
            gap,
            // Shell parts are identified by the low and high sides of
            // a common fixed plane, never by triangle traversal order.
            sides: [1, 2],
        }));
    }
    if joined(section, Bounds::CELL)? {
        Ok(None)
    } else {
        Err(Error::UnresolvedCell { cell })
    }
}
