//! Which parts of the fluid connect through open faces.
//!
//! Neighbours in a row of voxels along X that connect form a run. A row that
//! no wall touches is a single run, so the work grows with the walls and not
//! with the volume.
use super::{Budget, CutCellError, Fields};
use crate::Axis;

/// Voxels `start..end` along X that connect to each other.
#[derive(Clone, Copy)]
struct Run {
    start: u32,
    end: u32,
    /// A run of the same region, or this run itself for the first one.
    parent: u32,
}

/// First run of the region that contains run `i`.
fn first(runs: &mut [Run], mut i: usize) -> usize {
    while runs[i].parent as usize != i {
        let above = runs[runs[i].parent as usize].parent;
        runs[i].parent = above;
        i = above as usize;
    }
    i
}

impl Fields {
    /// Check that the fluid is one region, or that every region reaches an
    /// outlet. `plain` marks rows of voxels full of fluid with open faces.
    pub(super) fn check_regions(
        &self,
        plain: &[bool],
        budget: &mut Budget,
    ) -> Result<(), CutCellError> {
        let grid = &self.grid;
        let [nx, ny, nz] = grid.counts();
        let rows = ny * nz;
        let mut runs = Vec::<Run>::new();
        budget.reserve(&mut runs, rows)?;
        let mut firsts = Vec::<u32>::new();
        budget.reserve(&mut firsts, rows + 1)?;
        for (row, &plain) in plain.iter().enumerate() {
            firsts.push(runs.len() as u32);
            let begin = row * nx;
            let mut add = |start: usize, end: usize| {
                let parent = runs.len() as u32;
                let [start, end] = [start, end].map(|x| (begin + x) as u32);
                budget.push(&mut runs, Run { start, end, parent })
            };
            if plain {
                add(0, nx)?;
                continue;
            }
            let face = grid.face_unchecked(Axis::X, [0, row % ny, row / ny]);
            let open = &self.areas[0][face..face + nx + 1];
            let wet = &self.volumes[begin..begin + nx];
            let mut x = 0;
            while x < nx {
                if wet[x] == 0. {
                    x += 1;
                    continue;
                }
                let start = x;
                x += 1;
                while x < nx && wet[x] != 0. && open[x] != 0. {
                    x += 1;
                }
                add(start, x)?;
            }
        }
        firsts.push(runs.len() as u32);
        let of = |row: usize| firsts[row] as usize..firsts[row + 1] as usize;

        // Join runs in rows next to each other.
        let mut regions = runs.len();
        for row in 0..rows {
            for (axis, back) in [(Axis::Y, 1), (Axis::Z, ny)] {
                let p = [0, row % ny, row / ny];
                if p[axis.index()] == 0 {
                    continue;
                }
                let face = grid.face_unchecked(axis, p);
                let open = &self.areas[axis.index()][face..face + nx];
                let begin = (row * nx) as u32;
                let behind = (back * nx) as u32;
                let [mut here, mut there] = [of(row), of(row - back)];
                while let (Some(&a), Some(&b)) = (runs.get(here.start), runs.get(there.start)) {
                    if here.is_empty() || there.is_empty() {
                        break;
                    }
                    let end = a.end.min(b.end + behind);
                    let start = a.start.max(b.start + behind);
                    if start < end
                        && open[(start - begin) as usize..(end - begin) as usize]
                            .iter()
                            .any(|&area| area != 0.)
                    {
                        let [i, j] = [here.start, there.start].map(|i| first(&mut runs, i));
                        if i != j {
                            runs[i.max(j)].parent = i.min(j) as u32;
                            regions -= 1;
                        }
                    }
                    // Go on with the run that follows the one that ends first.
                    if a.end == end {
                        here.start += 1;
                    } else {
                        there.start += 1;
                    }
                }
            }
        }

        self.check_dry_faces()?;
        let outlets = self.exterior.outlets;
        if outlets == super::Crossed::default() {
            return if regions <= 1 {
                Ok(())
            } else {
                Err(CutCellError::DisconnectedFluid)
            };
        }
        let mut drained = Vec::<bool>::new();
        budget.reserve(&mut drained, runs.len())?;
        drained.resize(runs.len(), false);
        for row in 0..rows {
            let [y, z] = [row % ny, row / ny];
            let begin = row * nx;
            let side = outlets[1][0] && y == 0
                || outlets[1][1] && y + 1 == ny
                || outlets[2][0] && z == 0
                || outlets[2][1] && z + 1 == nz;
            for i in of(row) {
                let Run { start, end, .. } = runs[i];
                if side
                    || outlets[0][0] && start as usize == begin
                    || outlets[0][1] && end as usize == begin + nx
                {
                    drained[first(&mut runs, i)] = true;
                }
            }
        }
        if (0..runs.len()).any(|i| runs[i].parent as usize == i && !drained[i]) {
            return Err(CutCellError::DisconnectedFluid);
        }
        Ok(())
    }

    /// An open face must not lead from fluid into a voxel without any.
    fn check_dry_faces(&self) -> Result<(), CutCellError> {
        let grid = &self.grid;
        let counts = grid.counts();
        for &i in &self.dry {
            let p = super::coordinate(counts, i as usize);
            for axis in Axis::ALL {
                let d = axis.index();
                for side in 0..2 {
                    let mut face = p;
                    face[d] += side;
                    if face[d] == 0
                        || face[d] == counts[d]
                        || self.areas[d][grid.face_unchecked(axis, face)] == 0.
                    {
                        continue;
                    }
                    let mut next = p;
                    next[d] = if side == 0 { p[d] - 1 } else { p[d] + 1 };
                    if self.volumes[grid.cell_unchecked(next)] > 0. {
                        return Err(CutCellError::InsufficientPrecision);
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
