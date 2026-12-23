//! Pairs of triangles whose bounding boxes touch.
use super::{Bounds, Budget, ROUND, Result};
use std::array;

/// Triangles in a leaf at most.
const LEAF: usize = 4;

/// Balanced tree over sorted boxes. Children split the range of their
/// parent in the middle, so the nodes store nothing but their bounds.
pub(super) struct Tree<'a> {
    boxes: &'a [Bounds],
    nodes: Vec<Bounds>,
}

fn middle(range: [usize; 2]) -> usize {
    range[0] + (range[1] - range[0]) / 2
}

fn apart(a: &Bounds, b: &Bounds) -> bool {
    (0..3).any(|d| a.hi[d] + ROUND < b.lo[d] || b.hi[d] + ROUND < a.lo[d])
}

impl<'a> Tree<'a> {
    /// Reorder the boxes and build the tree.
    pub(super) fn new(boxes: &'a mut [Bounds], budget: &mut Budget) -> Result<Self> {
        let mut count = 1;
        let mut largest = boxes.len();
        while largest > LEAF {
            largest = largest.div_ceil(2);
            count = 2 * count + 1;
        }
        let mut nodes = budget.zeros::<Bounds>(count)?;
        split(boxes, &mut nodes, 0);
        Ok(Self { boxes, nodes })
    }

    /// Visit the triangles that follow the one at position `k` in the
    /// sorted order and may touch it, until `visit` returns false. Over all
    /// `k`, every pair occurs once. Returns the number of boxes compared.
    pub(super) fn later_neighbours(
        &self,
        k: usize,
        mut visit: impl FnMut(usize, usize) -> bool,
    ) -> usize {
        let own = &self.boxes[k];
        let mut compared = 0;
        // Two halves per level. A slice has fewer than 2^64 boxes.
        let mut stack = [(0, [0; 2]); 2 * usize::BITS as usize];
        stack[0] = (0, [0, self.boxes.len()]);
        let mut size = 1;
        while size > 0 {
            size -= 1;
            let (node, range) = stack[size];
            if range[1] <= k + 1 {
                continue;
            }
            compared += 1;
            if apart(own, &self.nodes[node]) {
                continue;
            }
            if range[1] - range[0] > LEAF {
                let mid = middle(range);
                stack[size] = (2 * node + 2, [mid, range[1]]);
                stack[size + 1] = (2 * node + 1, [range[0], mid]);
                size += 2;
                continue;
            }
            for other in &self.boxes[range[0].max(k + 1)..range[1]] {
                compared += 1;
                if !apart(own, other) && !visit(own.id, other.id) {
                    return compared;
                }
            }
        }
        compared
    }
}

fn split(boxes: &mut [Bounds], nodes: &mut [Bounds], node: usize) {
    let mut all = boxes[0];
    for b in &boxes[1..] {
        all.lo = array::from_fn(|d| all.lo[d].min(b.lo[d]));
        all.hi = array::from_fn(|d| all.hi[d].max(b.hi[d]));
    }
    nodes[node] = all;
    if boxes.len() <= LEAF {
        return;
    }
    let mut axis = 0;
    for d in 1..3 {
        if all.hi[d] - all.lo[d] > all.hi[axis] - all.lo[axis] {
            axis = d;
        }
    }
    let key = |b: &Bounds| b.lo[axis] + b.hi[axis];
    let mid = middle([0, boxes.len()]);
    boxes.select_nth_unstable_by(mid, |a, b| key(a).total_cmp(&key(b)).then(a.id.cmp(&b.id)));
    let (low, high) = boxes.split_at_mut(mid);
    split(low, nodes, 2 * node + 1);
    split(high, nodes, 2 * node + 2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_touching_pair_is_visited_once() {
        // Pseudo-random boxes of very different sizes, some of them equal.
        let mut seed = 1_u64;
        let mut random = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 40) as f64 / (1_u64 << 24) as f64
        };
        for count in [1, 2, LEAF, LEAF + 1, 37, 600] {
            let mut boxes: Vec<_> = (0..count)
                .map(|id| {
                    let size = 0.3 * random() * random() * random();
                    let lo = array::from_fn(|_| (16. * random()).floor() / 16.);
                    Bounds {
                        id,
                        lo,
                        hi: lo.map(|x| x + size),
                    }
                })
                .collect();
            let mut expected = Vec::new();
            for a in &boxes {
                for b in &boxes[a.id + 1..] {
                    if !apart(a, b) {
                        expected.push([a.id, b.id]);
                    }
                }
            }
            let mut budget = Budget {
                used: 0,
                limit: 1 << 20,
            };
            let tree = Tree::new(&mut boxes, &mut budget).unwrap();
            let mut found = Vec::new();
            for k in 0..count {
                tree.later_neighbours(k, |a, b| {
                    found.push([a.min(b), a.max(b)]);
                    true
                });
            }
            found.sort_unstable();
            assert!(count < 600 || expected.len() > count);
            assert_eq!(found, expected);
        }
    }
}
