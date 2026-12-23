use super::{CutCellGeometry, CutCellWall, Error, Fragments, State};

pub(super) struct WetWall {
    pub patch: CutCellWall,
    pub body: Option<usize>,
    pub fraction: f64,
}

// Replace a divided cell's original triangles by the quadrature on the
// actual fluid controls. One triangle can cross several control boundaries.
// Its centroid alone cannot identify the fluid touching all of its area.
pub(super) fn at_pose<'a>(
    state: &'a State,
    cut: &'a CutCellGeometry,
    fragments: Option<&'a Fragments>,
) -> Result<impl Iterator<Item = Result<WetWall, Error>> + 'a, Error> {
    let divided = if cut.has_split_cells() {
        let data = fragments.ok_or(Error::GeometryMismatch)?;
        if !data.geometry.matches_pose(cut) {
            return Err(Error::GeometryMismatch);
        }
        Some(data)
    } else {
        None
    };
    let ordinary = cut
        .walls()
        .iter()
        .enumerate()
        .filter(move |(_, patch)| divided.is_none() || !cut.has_split_cell(patch.cell))
        .map(move |(id, &patch)| {
            Ok(WetWall {
                patch,
                body: cut.wall_body(id),
                fraction: state.liquid_fraction[patch.cell],
            })
        });
    let split = divided.into_iter().flat_map(move |data| {
        let cells = data.geometry.cells();
        data.geometry
            .walls()
            .iter()
            .filter(move |wall| cut.has_split_cell(wall.owner.cell))
            .map(move |wall| {
                let owner = wall.owner;
                let row = cells
                    .binary_search_by_key(&owner.cell, |c| c.cell)
                    .map_err(|_| Error::GeometryMismatch)?;
                Ok(WetWall {
                    patch: wall.shear_point(),
                    body: cut.cell_body(owner.cell),
                    fraction: data.fraction[row][owner.part],
                })
            })
    });
    Ok(ordinary.chain(split))
}
