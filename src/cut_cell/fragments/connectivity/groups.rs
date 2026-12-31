//! Pockets whose outline is not a rectangle. Bisect the voxel until each
//! box has a connectivity proof, then join boxes that share fluid at every
//! pose. Walls that meet at a sharp tilted edge converge to a line, so boxes
//! along it may never pass. Keep them once they are thin, attached to one
//! pocket. Their openings to other pockets remain explicit links with at
//! most the area of that box face.
use super::{Bounds, Error, ROUND, Result, Section, Walls, visible_edge};
use crate::{
    Axis,
    cut_cell::{
        MAX_PARTS,
        fragments::layout::{MAX_BOXES, Partition, Passage},
    },
};

// An unproven box must be this thin along two axes. It may span the voxel
// along the third, as a sharp edge does.
const THIN: f64 = 1. / 32.;
// Without boxes to spare accept a wider box where walls almost touch.
const COARSE: f64 = 1. / 8.;
// Largest total volume that a moving edge may have crossed. A plate through
// the voxel needs at least 1/32 at the smallest width, so it never passes.
const CROSSED: f64 = 1. / 64.;

#[derive(Clone, Copy, Default)]
struct Node {
    bounds: Option<Bounds>,
    volume: f64,
    wet: [bool; 2],
    /// Connected at every pose where it holds fluid, with a path between.
    proven: bool,
    /// Connected at both poses, but a wall may have passed between them.
    /// The fluid could then be on the other side.
    crossed: bool,
}

struct Tree<'a, 'm> {
    sections: &'a [Section<'m>],
    path: Option<&'a Passage>,
    nodes: [Node; MAX_BOXES],
    n: usize,
}

impl Tree<'_, '_> {
    fn inspect(&self, bounds: Bounds) -> Result<Node> {
        let mut node = Node {
            bounds: Some(bounds),
            volume: (0..3).map(|d| bounds.hi[d] - bounds.lo[d]).product(),
            wet: [false; 2],
            proven: true,
            crossed: false,
        };
        for (section, wet) in self.sections.iter().zip(&mut node.wet) {
            let walls = Walls::collect(section, bounds)?;
            // The volume takes much longer than the walls.
            *wet = walls.wet_corner() || section.volume(bounds)?.value > 0.;
            if *wet && !walls.connected(bounds) && !visible_edge(section, bounds)? {
                node.proven = false;
            }
        }
        if node.proven
            && node.wet == [true; 2]
            && let Some(path) = self.path
        {
            node.proven = path.shell_path(bounds, &self.sections[0])?;
            node.crossed = !node.proven;
        }
        Ok(node)
    }

    /// Bisect across the axis that proves the largest volume. Along an edge
    /// that gains nothing, so its boxes stay long and few.
    fn bisect(&self, parent: Bounds) -> Result<[Node; 2]> {
        let extent = |axis: Axis| parent.hi[axis.index()] - parent.lo[axis.index()];
        let whole: f64 = Axis::ALL.into_iter().map(extent).product();
        let mut axes = Axis::ALL;
        axes.sort_by(|&a, &b| extent(b).total_cmp(&extent(a)));
        let mut best: Option<(f64, [Node; 2])> = None;
        for axis in axes {
            if extent(axis) <= THIN {
                continue;
            }
            let d = axis.index();
            let at = 0.5 * (parent.lo[d] + parent.hi[d]);
            let half = |side| {
                let mut child = parent;
                child.restrict(axis, at, side);
                self.inspect(child)
            };
            let nodes = [half(0)?, half(1)?];
            let proven = nodes.iter().filter(|n| n.proven).map(|n| n.volume).sum();
            // The longest axis comes first and wins a tie.
            if best.as_ref().is_none_or(|&(p, _)| proven > p) {
                best = Some((proven, nodes));
            }
            // The boxes are dyadic, so this sum is exact.
            if proven == whole {
                break;
            }
        }
        best.map(|(_, nodes)| nodes).ok_or(Error::InvalidShell)
    }

    fn divide(&mut self, cell: usize) -> Result<()> {
        self.nodes[0] = self.inspect(Bounds::CELL)?;
        self.n = 1;
        let open =
            |node: &Node, width: f64| !node.proven && !node.bounds.is_some_and(|b| thin(b, width));
        // Divide the largest unproven box first.
        while let Some(i) = (0..self.n)
            .filter(|&i| open(&self.nodes[i], THIN))
            .reduce(|a, b| {
                if self.nodes[b].volume > self.nodes[a].volume {
                    b
                } else {
                    a
                }
            })
        {
            if self.n == MAX_BOXES {
                break;
            }
            let parent = self.nodes[i].bounds.ok_or(Error::InvalidShell)?;
            let [low, high] = self.bisect(parent)?;
            self.nodes[i] = low;
            self.nodes[self.n] = high;
            self.n += 1;
        }
        // Only walls that almost touch justify an unproven box. After a
        // possible crossing the fluid may be on the other side, so bound
        // the total volume of those boxes.
        let nodes = &self.nodes[..self.n];
        let crossed = nodes.iter().filter(|n| n.crossed);
        if nodes.iter().any(|n| open(n, COARSE)) || crossed.map(|n| n.volume).sum::<f64>() > CROSSED
        {
            return Err(Error::UnresolvedCell { cell });
        }
        Ok(())
    }

    fn openings(&self, partition: &Partition) -> Result<Vec<([usize; 2], [f64; 2])>> {
        let mut links = Vec::new();
        for i in 0..self.n {
            for j in 0..self.n {
                let Some((axis, at, window)) = partition.window([i, j]) else {
                    continue;
                };
                let mut area = [0.; 2];
                for (section, a) in self.sections.iter().zip(&mut area) {
                    *a = section.aperture(window, axis, at)?.value;
                }
                if area.iter().any(|&a| a > ROUND) {
                    links.push(([i, j], area));
                }
            }
        }
        Ok(links)
    }
}

/// At most `width` along two axes.
fn thin(bounds: Bounds, width: f64) -> bool {
    (0..3)
        .filter(|&d| bounds.hi[d] - bounds.lo[d] <= width)
        .count()
        >= 2
}

fn root(parent: &[usize; MAX_BOXES], mut i: usize) -> usize {
    while parent[i] != i {
        i = parent[i];
    }
    i
}

pub(in crate::cut_cell::fragments) fn choose(
    sections: &[Section<'_>],
    cell: usize,
    path: Option<&Passage>,
) -> Result<Partition> {
    let mut tree = Tree {
        sections,
        path,
        nodes: [Node::default(); MAX_BOXES],
        n: 0,
    };
    tree.divide(cell)?;
    let n = tree.n;
    let poses = sections.len();
    let mut result = Partition::boxes(
        std::array::from_fn(|i| tree.nodes[i].bounds.unwrap_or(Bounds::CELL)),
        n,
    );
    let links = tree.openings(&result)?;

    // Fluid regions at each pose. An unproven box cannot relay a link.
    let mut region = [std::array::from_fn::<_, MAX_BOXES, _>(|i| i); 2];
    for (k, parent) in region.iter_mut().enumerate().take(poses) {
        for ([i, j], area) in &links {
            if area[k] > ROUND && tree.nodes[*i].proven && tree.nodes[*j].proven {
                let (a, b) = (root(parent, *i), root(parent, *j));
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    let key = |i: usize| -> [usize; 2] {
        std::array::from_fn(|k| if k < poses { root(&region[k], i) } else { 0 })
    };

    // Boxes in one region at every pose form a pocket. Record its keys.
    let mut pockets: [[usize; 2]; MAX_PARTS] = [[0; 2]; MAX_PARTS];
    let mut count = 0;
    let mut part: [Option<usize>; MAX_BOXES] = [None; MAX_BOXES];
    for (i, slot) in part.iter_mut().enumerate().take(n) {
        let node = tree.nodes[i];
        if !node.proven || !node.wet[..poses].iter().all(|&w| w) {
            continue;
        }
        let k = key(i);
        *slot = match pockets[..count].iter().position(|&p| p == k) {
            Some(j) => Some(j),
            None => {
                if count == MAX_PARTS {
                    return Err(Error::UnresolvedCell { cell });
                }
                pockets[count] = k;
                count += 1;
                Some(count - 1)
            }
        };
    }
    // Attach the remaining wet boxes through their widest opening. A box
    // without a neighbor in a pocket starts one of its own.
    loop {
        let mut best: Option<(f64, usize, usize)> = None;
        for (ends, area) in &links {
            for [i, j] in [*ends, [ends[1], ends[0]]] {
                let size = area[0] + area[1];
                if part[i].is_none()
                    && let Some(p) = part[j]
                    && best.is_none_or(|(a, ..)| size > a)
                {
                    best = Some((size, i, p));
                }
            }
        }
        if let Some((_, i, p)) = best {
            part[i] = Some(p);
            continue;
        }
        let Some(i) = (0..n).find(|&i| part[i].is_none() && tree.nodes[i].wet != [false; 2]) else {
            break;
        };
        if count == MAX_PARTS {
            return Err(Error::UnresolvedCell { cell });
        }
        part[i] = Some(count);
        count += 1;
    }
    if count < 2 {
        // All fluid communicates at every pose. The boxes supplied that
        // proof, which the whole voxel alone does not have.
        return Ok(Partition::whole());
    }
    for (i, (part, node)) in part.iter().zip(&tree.nodes).enumerate().take(n) {
        result.assign(i, part.unwrap_or(0), node.proven);
    }
    result.parts = count;
    Ok(result)
}
