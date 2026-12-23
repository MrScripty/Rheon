//! Classify both half footprints of each wall component. Eligibility is
//! reproduced only on request. The actual retained lines decide ownership.
use super::{
    Axis, Error, Layout, Plane, State, buffer, coordinate, footprints, pairs, pieces_of, shifted,
};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::voxel_material::viscosity::cut) enum Region {
    Refined,
    Edge,
    Margin,
    Conflict,
    Other,
}

pub(in crate::voxel_material::viscosity::cut) type Shares = [[Region; 2]; 3];

// A face between cells [lo, hi] consumes lo's high half and hi's low half.
// A footprint split across mesh triangles gets the same label on each piece.
fn assign(
    cut: &crate::CutCellGeometry,
    pieces: &[usize],
    table: &mut [Shares],
    cells: [usize; 2],
    component: usize,
    region: Region,
) -> Result<(), Error> {
    for (side, cell) in cells.into_iter().enumerate() {
        for &id in pieces_of(cut, pieces, cell) {
            let slot = &mut table[id][component][1 - side];
            if region == Region::Refined && *slot != Region::Conflict {
                return Err(Error::GeometryMismatch);
            }
            *slot = region;
        }
    }
    Ok(())
}

pub(in crate::voxel_material::viscosity::cut) fn classify(
    state: &State,
    layout: &Layout,
    edges: bool,
    used: &mut usize,
    limit: usize,
) -> Result<Vec<Shares>, Error> {
    let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
    let grid = cut.geometry();
    let mut table = buffer(cut.walls().len(), used, limit)?;
    let (pieces, all) = footprints(state, cut, 3, true, limit - *used)?;
    for w in cut.walls() {
        let mut axes = (0..3).filter(|&d| w.area_vector_m2[d] != 0.);
        let (Some(n), None) = (axes.next(), axes.next()) else {
            return Err(Error::UnsupportedWallStripAudit);
        };
        let plane = Plane {
            state,
            cut,
            normal: Axis::ALL[n],
            step: if w.area_vector_m2[n] > 0. { 1 } else { -1 },
            pieces: &pieces,
        };
        let p = coordinate(grid, w.cell);
        let wet = cut.fluid_volumes()[w.cell] / grid.cell_volume();
        let complete = |i| plane.covers(i, w.centroid_m[n], wet);
        let whole = complete(w.cell);
        let mut shares = [[Region::Other; 2]; 3];
        for t in [(n + 1) % 3, (n + 2) % 3] {
            for (side, offset) in [-1, 1].into_iter().enumerate() {
                let neighbor = shifted(p, t, offset).and_then(|q| grid.cell_index(q));
                if !whole || neighbor.is_some_and(|i| !complete(i)) {
                    shares[t][side] = Region::Edge;
                }
            }
        }
        table.push(shares);
    }
    // Mark eligible pairs as overlaps until ownership is confirmed.
    // A deliberately omitted pair uses the ordinary fallback. It passed
    // both the margin policy and the original overlap check.
    let mut candidates = 0;
    let mut excluded = 0;
    for pair in pairs(grid, &all) {
        let region = if !edges && !pair.margin {
            Region::Margin
        } else if layout.is_excluded(&pair) {
            excluded += 1;
            Region::Other
        } else {
            candidates += 1;
            Region::Conflict
        };
        assign(
            cut,
            &pieces,
            &mut table,
            pair.cells,
            pair.tangent.index(),
            region,
        )?;
    }
    if candidates != layout.lines.len() + layout.conflicts || excluded != layout.excluded() {
        return Err(Error::GeometryMismatch);
    }
    for line in &layout.lines {
        assign(
            cut,
            &pieces,
            &mut table,
            line.cells,
            line.t,
            Region::Refined,
        )?;
    }
    Ok(table)
}
