//! Pockets whose outline is not a rectangle. Bisect the voxel until each
//! box has a connectivity proof, then join boxes that share fluid at every
//! pose. Walls that meet at a sharp tilted edge converge to a point, so a
//! box at that point may never pass. At the smallest size keep it, attached
//! to one pocket. Its openings to other pockets remain explicit links with
//! at most the area of that box face.
use super::{Bounds, Error, ROUND, Result, Section, Walls, visible_edge};
use crate::{
    Axis,
    cut_cell::{
        MAX_PARTS,
        fragments::layout::{MAX_BOXES, Partition, Passage},
    },
};

// Fifteen bisections reach 1/32 of the voxel along each axis.
const DEPTH: u8 = 15;
// Without boxes to spare accept an unproven box from 1/8 of the voxel.
const COARSEST: u8 = 9;

#[derive(Clone, Copy, Default)]
struct Node {
    bounds: Option<Bounds>,
    depth: u8,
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
    fn inspect(&self, bounds: Bounds, depth: u8) -> Result<Node> {
        let mut node = Node {
            bounds: Some(bounds),
            depth,
            wet: [false; 2],
            proven: true,
            crossed: false,
        };
        for (section, wet) in self.sections.iter().zip(&mut node.wet) {
            *wet = section.volume(bounds)?.value > 0.;
            if *wet
                && !Walls::collect(section, bounds)?.connected(bounds)
                && !visible_edge(section, bounds)?
            {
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

    fn divide(&mut self, cell: usize) -> Result<()> {
        self.nodes[0] = self.inspect(Bounds::CELL, 0)?;
        self.n = 1;
        // Divide the largest unproven box first. Walls can almost touch
        // along a whole edge, and the boxes there share one budget.
        while let Some(i) = (0..self.n)
            .filter(|&i| !self.nodes[i].proven && self.nodes[i].depth < DEPTH)
            .min_by_key(|&i| self.nodes[i].depth)
        {
            let node = self.nodes[i];
            if self.n == MAX_BOXES {
                if node.depth < COARSEST {
                    return Err(Error::UnresolvedCell { cell });
                }
                break;
            }
            let parent = node.bounds.ok_or(Error::InvalidShell)?;
            let axis = Axis::ALL[usize::from(node.depth) % 3];
            let d = axis.index();
            let at = 0.5 * (parent.lo[d] + parent.hi[d]);
            let [low, high] = [0, 1].map(|side| {
                let mut child = parent;
                child.restrict(axis, at, side);
                child
            });
            self.nodes[i] = self.inspect(low, node.depth + 1)?;
            self.nodes[self.n] = self.inspect(high, node.depth + 1)?;
            self.n += 1;
        }
        // A moving sharp edge always passes through some box along its line.
        // Accept that at the smallest size only, where all boxes together
        // hold at most 0.4% of the voxel. A plate that crosses the voxel
        // needs 1024 such boxes and must take a shorter step.
        if self.nodes[..self.n]
            .iter()
            .any(|n| n.crossed && n.depth < DEPTH)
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
        let mut whole = Partition::boxes([Bounds::CELL; MAX_BOXES], 1);
        whole.assign(0, 0, false);
        return Ok(whole);
    }
    for (i, (part, node)) in part.iter().zip(&tree.nodes).enumerate().take(n) {
        result.assign(i, part.unwrap_or(0), node.proven);
    }
    result.parts = count;
    Ok(result)
}
