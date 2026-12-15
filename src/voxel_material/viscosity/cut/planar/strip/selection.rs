//! Optional selection over the surviving edge-strip layout.
use super::{Axis, Error, GridGeometry, Layout, Line, Pair, buffer, coordinate};

/// Two complete wall patches sharing a tangential velocity sample.
/// The strip covers half of each patch in this tangential component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallStripFootprint {
    /// Axis perpendicular to the wall.
    pub normal: Axis,
    /// True when the solid's outward normal points along the positive axis.
    pub positive: bool,
    /// Velocity component refined by this strip.
    pub tangent: Axis,
    /// Linear wall cell indices, in increasing tangential order.
    pub cells: [usize; 2],
    /// Centers of the full patches projected onto the wall, in cell order.
    pub centers_m: [[f64; 3]; 2],
}

impl WallStripFootprint {
    pub(in crate::voxel_material::viscosity::cut) fn new(
        grid: &GridGeometry,
        line: &Line,
    ) -> Result<Self, Error> {
        let n = line.n;
        let mut centers_m = [[0.; 3]; 2];
        for (center, cell) in centers_m.iter_mut().zip(line.cells) {
            *center = grid
                .cell_position(coordinate(grid, cell))
                .ok_or(Error::GeometryMismatch)?;
            // The stencil checked the plane against the common wet depth.
            // A triangle centroid would shift the patch along the wall.
            center[n] += line.sign * (0.5 - line.wet) * grid.spacing()[n];
        }
        Ok(Self {
            normal: Axis::ALL[n],
            positive: line.sign > 0.,
            tangent: Axis::ALL[line.t],
            cells: line.cells,
            centers_m,
        })
    }
}

// One signed plane per eligible cell. The high cell and the tangent
// uniquely identify a pair. Every cell indexes a resident f64 vector.
fn key(cells: [usize; 2], tangent: usize) -> usize {
    3 * cells[1] + tangent
}

impl Layout {
    pub(in crate::voxel_material::viscosity::cut) fn select(
        &mut self,
        grid: &GridGeometry,
        limit: usize,
        mut retain: impl FnMut(WallStripFootprint) -> bool,
    ) -> Result<(), Error> {
        // Only visit survivors of discard_conflicts. Pack the kept lines
        // in order, leaving every omission in the tail until its key is
        // recorded. The predicate runs once per line, without a mask.
        let mut kept = 0;
        for i in 0..self.lines.len() {
            if retain(WallStripFootprint::new(grid, &self.lines[i])?) {
                self.lines.swap(i, kept);
                kept += 1;
            }
        }
        if kept == 0 {
            return Err(Error::UnsupportedWallStrips);
        }
        let omitted = &self.lines[kept..];
        self.excluded = buffer(omitted.len(), &mut self.bytes, limit)?;
        self.excluded
            .extend(omitted.iter().map(|l| key(l.cells, l.t)));
        self.excluded.sort_unstable();
        self.lines.truncate(kept);
        Ok(())
    }

    pub(in crate::voxel_material::viscosity::cut) fn excluded(&self) -> usize {
        self.excluded.len()
    }

    pub(super) fn is_excluded(&self, pair: &Pair) -> bool {
        self.excluded
            .binary_search(&key(pair.cells, pair.tangent.index()))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout;
    use super::super::regions::{Region, classify};
    use super::*;
    use crate::voxel_material::viscosity::cut::reconstruction::alignment::empty_plate;

    const LIMIT: usize = 32 << 20;

    #[test]
    fn projected_centers_and_fallback_are_per_tangential_component() {
        let state = empty_plate(32, 0.375);
        let grid = state.geometry();
        let mut strips = layout(&state, true, LIMIT).unwrap();
        let audit = |strips: &Layout| classify(&state, strips, true, &mut 0, LIMIT).unwrap();
        let before = audit(&strips);
        let original: Vec<_> = strips.lines.iter().map(|l| (l.cells, l.t)).collect();
        let mut visited = Vec::new();
        let mut signs = [false; 2];
        strips
            .select(grid, LIMIT, |p| {
                let n = p.normal.index();
                let t = p.tangent.index();
                visited.push((p.cells, t));
                if p.normal == Axis::Y {
                    signs[usize::from(p.positive)] = true;
                }
                let level = if p.positive {
                    [0.75, 0.5, 0.75][n]
                } else {
                    0.25
                };
                for (cell, center) in p.cells.into_iter().zip(p.centers_m) {
                    let mut expected = grid.cell_position(coordinate(grid, cell)).unwrap();
                    expected[n] = level;
                    for (a, b) in center.into_iter().zip(expected) {
                        assert!((a - b).abs() < 1e-13);
                    }
                }
                p.tangent == Axis::X
            })
            .unwrap();
        assert_eq!(signs, [true; 2]);
        assert_eq!(visited, original);
        assert!(strips.excluded() > 0);
        assert_eq!(strips.lines.len() + strips.excluded(), original.len());
        assert!(
            strips
                .lines
                .iter()
                .map(|l| (l.cells, l.t))
                .eq(original.into_iter().filter(|&(_, t)| t == Axis::X.index()))
        );
        for (old, new) in before.iter().zip(audit(&strips)) {
            for t in 0..3 {
                for side in 0..2 {
                    let expected = match old[t][side] {
                        Region::Refined if t != Axis::X.index() => Region::Other,
                        other => other,
                    };
                    assert!(new[t][side] == expected);
                }
            }
        }
    }

    #[test]
    fn exclusion_payload_is_charged_only_for_omissions() {
        let state = empty_plate(16, 0.);
        let grid = state.geometry();
        let build = || layout(&state, true, LIMIT).unwrap();
        let mut all = build();
        let base = all.bytes;
        all.select(grid, base, |_| true).unwrap();
        assert_eq!(all.bytes, base);
        assert_eq!(all.excluded(), 0);
        assert_eq!(
            build().select(grid, base, |_| false),
            Err(Error::UnsupportedWallStrips)
        );
        let keep_all_but_first = || {
            let mut first = true;
            move |_: WallStripFootprint| !std::mem::take(&mut first)
        };
        let required = base + size_of::<usize>();
        let limit = required - 1;
        assert_eq!(
            build().select(grid, limit, keep_all_but_first()),
            Err(Error::BufferLimit { required, limit })
        );
        let mut partial = build();
        partial
            .select(grid, required, keep_all_but_first())
            .unwrap();
        assert_eq!(partial.bytes, required);
        assert_eq!(partial.excluded(), 1);
    }
}
