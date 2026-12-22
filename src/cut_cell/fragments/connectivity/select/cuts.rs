//! Candidate positions only. Every retained child has an independent
//! connectivity proof, including when the candidate list fills.
use super::super::{Axis, Bounds, ROUND, Result, Section, interior};
use std::array;

const EVENTS: usize = 32;
pub(super) const LIMIT: usize = 3 * (EVENTS + 5);

#[derive(Clone, Copy)]
pub(super) struct Plane {
    axis: Axis,
    offset: f64,
}

impl Plane {
    pub(super) fn split(self, parent: Bounds) -> [Bounds; 2] {
        array::from_fn(|side| {
            let mut child = parent;
            child.restrict(self.axis, self.offset, side);
            child
        })
    }
}

// Keep the clipped wall extrema at each pose. A narrow gap between
// extrema can be the only cut that keeps an inclined cap in one piece.
struct Events {
    x: [f64; EVENTS],
    len: usize,
    gap: [f64; 2],
}

impl Events {
    fn add(&mut self, x: f64) {
        if self.len > EVENTS {
            return;
        }
        let values = &self.x[..self.len];
        if values.iter().any(|q| (q - x).abs() <= ROUND) {
            return;
        }
        if self.len < EVENTS {
            let i = values.partition_point(|q| *q < x);
            self.x.copy_within(i..self.len, i + 1);
            self.x[i] = x;
        }
        self.len += 1;
    }
}

pub(super) struct Cuts {
    planes: [Plane; LIMIT],
    n: usize,
}

impl Cuts {
    pub(super) fn iter(&self) -> impl Iterator<Item = Plane> + '_ {
        self.planes[..self.n].iter().copied()
    }

    fn add(&mut self, axis: Axis, offset: f64) {
        let offset = Bounds::cut_position(offset);
        if !self
            .iter()
            .any(|p| p.axis == axis && (p.offset - offset).abs() <= ROUND)
        {
            self.planes[self.n] = Plane { axis, offset };
            self.n += 1;
        }
    }

    pub(super) fn new(sections: &[Section<'_>], bounds: Bounds) -> Result<Self> {
        let mut events: [Events; 3] = array::from_fn(|d| {
            let mut x = [0.; EVENTS];
            x[0] = bounds.lo[d];
            x[1] = bounds.hi[d];
            Events {
                x,
                len: 2,
                gap: [bounds.lo[d], bounds.hi[d]],
            }
        });
        for section in sections {
            section.facets(bounds, |normal, vertices| {
                if let Some(wall) = interior(bounds, vertices) {
                    for (d, entry) in events.iter_mut().enumerate() {
                        entry.add(wall.lo[d]);
                        entry.add(wall.hi[d]);
                        // Two inclined flanks can leave a gap between
                        // their supporting planes at an edge, beyond the
                        // clipped triangles. Include those events too.
                        if normal[d] != 0. {
                            for corner in 0..4 {
                                let mut x = vertices[0][d];
                                for bit in 0..2 {
                                    let j = (d + bit + 1) % 3;
                                    let at = if corner & (1 << bit) == 0 {
                                        bounds.lo[j]
                                    } else {
                                        bounds.hi[j]
                                    };
                                    x -= normal[j] * (at - vertices[0][j]) / normal[d];
                                }
                                if x > bounds.lo[d] && x < bounds.hi[d] {
                                    entry.add(x);
                                }
                            }
                        }
                        if normal[d] < 0. {
                            entry.gap[0] = entry.gap[0].max(wall.hi[d]);
                        } else if normal[d] > 0. {
                            entry.gap[1] = entry.gap[1].min(wall.lo[d]);
                        }
                    }
                }
                Ok(())
            })?;
        }
        let mut cuts = Self {
            planes: [Plane {
                axis: Axis::X,
                offset: 0.,
            }; LIMIT],
            n: 0,
        };
        for fraction in [0.5, 0.25, 0.75, 0.125, 0.875] {
            for axis in Axis::ALL {
                let d = axis.index();
                let width = bounds.hi[d] - bounds.lo[d];
                if width > 8. * ROUND {
                    cuts.add(axis, bounds.lo[d] + fraction * width);
                }
            }
        }
        for (axis, events) in Axis::ALL.into_iter().zip(&events) {
            let [a, b] = events.gap;
            if b - a > 4. * ROUND {
                cuts.add(axis, (a + b) * 0.5);
            }
        }
        for (axis, events) in Axis::ALL.into_iter().zip(&events) {
            // Fall back to center, quarters and the common gap on very
            // finely tessellated surfaces, independent of traversal order.
            if events.len <= EVENTS {
                for pair in events.x[..events.len].windows(2) {
                    if pair[1] - pair[0] > 4. * ROUND {
                        cuts.add(axis, 0.5 * (pair[0] + pair[1]));
                    }
                }
            }
        }
        let score = |p: &Plane| {
            let d = p.axis.index();
            ((p.offset - bounds.lo[d]) / (bounds.hi[d] - bounds.lo[d]) - 0.5).abs()
        };
        // Visit coarse cuts before close variants of the center
        // plane. The two sides of an inclined separator can require
        // different secondary cuts near an edge.
        let coarse = |p: &Plane| matches!(score(p), 0. | 0.25 | 0.375);
        cuts.planes[..cuts.n].sort_unstable_by(|a, b| {
            coarse(b)
                .cmp(&coarse(a))
                .then_with(|| score(a).total_cmp(&score(b)))
                .then_with(|| a.axis.index().cmp(&b.axis.index()))
                .then_with(|| a.offset.total_cmp(&b.offset))
        });
        Ok(cuts)
    }
}
