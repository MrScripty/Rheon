use super::{CutCellGeometry, CutCellWall, Error, Fragments, State};

pub(super) struct WetWall {
    pub patch: CutCellWall,
    pub body: Option<usize>,
    pub fraction: f64,
    /// Part of a divided voxel that touches the patch, and its volume.
    pub part: usize,
    pub volume: f64,
}

/// Wall patches at one pose by index. Replaces a divided cell's original
/// triangles by the quadrature on the actual fluid controls. One triangle
/// can cross several control boundaries. Its centroid alone cannot identify
/// the fluid touching all of its area.
pub(super) struct WetWalls<'a> {
    state: &'a State,
    cut: &'a CutCellGeometry,
    divided: Option<&'a Fragments>,
}

impl<'a> WetWalls<'a> {
    pub fn new(
        state: &'a State,
        cut: &'a CutCellGeometry,
        fragments: Option<&'a Fragments>,
    ) -> Result<Self, Error> {
        let divided = if cut.has_split_cells() {
            let data = fragments.ok_or(Error::GeometryMismatch)?;
            if !data.geometry.matches_pose(cut) {
                return Err(Error::GeometryMismatch);
            }
            Some(data)
        } else {
            None
        };
        Ok(Self {
            state,
            cut,
            divided,
        })
    }

    /// Ordinary patches first, then those of the divided cells.
    pub fn len(&self) -> usize {
        self.cut.walls().len() + self.divided.map_or(0, |data| data.geometry.walls().len())
    }

    /// None if the other kind of patch covers this one.
    pub fn get(&self, i: usize) -> Result<Option<WetWall>, Error> {
        let cut = self.cut;
        if let Some(&patch) = cut.walls().get(i) {
            let used = self.divided.is_none() || !cut.has_split_cell(patch.cell);
            return Ok(used.then(|| WetWall {
                patch,
                body: cut.wall_body(i),
                fraction: self.state.liquid_fraction[patch.cell],
                part: 0,
                volume: cut.fluid_volumes()[patch.cell],
            }));
        }
        let data = self.divided.ok_or(Error::GeometryMismatch)?;
        let wall = &data.geometry.walls()[i - cut.walls().len()];
        let owner = wall.owner;
        if !cut.has_split_cell(owner.cell) {
            return Ok(None);
        }
        let row = data
            .geometry
            .cells()
            .binary_search_by_key(&owner.cell, |c| c.cell)
            .map_err(|_| Error::GeometryMismatch)?;
        Ok(Some(WetWall {
            patch: wall.shear_point(),
            body: cut.cell_body(owner.cell),
            fraction: data.fraction[row][owner.part],
            part: owner.part,
            volume: data.geometry.cells()[row].volume_m3[owner.part],
        }))
    }
}
