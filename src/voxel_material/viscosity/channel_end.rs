//! End planes of an axially developed duct. Continue the mixed X/Y
//! and X/Z stresses to the openings with zero axial derivatives of
//! tangential velocity. This is separate from a traction-free reservoir.
use super::{
    Dof, MaterialViscosityWorkspace as Workspace, VoxelMaterialError as Error,
    VoxelMaterialState as State, checked, divide, multiply, upper,
};
use crate::voxel_material::{OpenFace, acceleration::Total};

pub(super) struct Edge {
    side: usize,
    tangent: usize,
    plane: [[usize; 3]; 2],
    transverse: [usize; 3],
    pub(super) cells: [usize; 2],
    pub(super) slope: f64,
}

// One transverse MAC sample at the first/last X centre and two
// streamwise samples on the end itself. The span seam occurs once.
pub(super) fn edges(
    state: &State,
    mut visit: impl FnMut(Edge) -> Result<(), Error>,
) -> Result<(), Error> {
    let grid = state.geometry();
    let [nx, ny, nz] = grid.counts();
    for side in 0..2 {
        for tangent in [1, 2] {
            let h = grid.spacing()[tangent];
            for z in 0..nz {
                for y in usize::from(tangent == 1)..ny {
                    let mut high = [side * (nx - 1), y, z];
                    let mut low = high;
                    low[tangent] =
                        state
                            .periodic
                            .previous(tangent, high[tangent], grid.counts()[tangent]);
                    let cells = [grid.cell_unchecked(low), grid.cell_unchecked(high)];
                    let transverse = high;
                    low[0] = side * nx;
                    high[0] = side * nx;
                    let u = |p| state.velocity[0][grid.face_unchecked(crate::Axis::X, p)];
                    visit(Edge {
                        side,
                        tangent,
                        plane: [low, high],
                        transverse,
                        cells,
                        slope: divide(u(high) - u(low), h)?,
                    })?;
                }
            }
        }
    }
    Ok(())
}

impl Workspace {
    pub(in crate::voxel_material) fn enable_end_shear(
        &mut self,
        state: &State,
    ) -> Result<(), Error> {
        let model = self.sst.as_mut().ok_or(Error::InvalidSettings)?;
        if state.generation() != 0
            || state.solid().is_some()
            || state.periodic_axes() != [false, false, true]
            || state.no_slip_walls.0 != [[false; 2], [true; 2], [false; 2]]
            || !matches!(
                state.open.0[0],
                [
                    Some(OpenFace::VelocityInlet { .. }),
                    Some(OpenFace::Pressure { .. })
                ]
            )
        {
            return Err(Error::UnsupportedDevelopedEnds);
        }
        model.end_shear = true;
        Ok(())
    }

    fn end_shear(&self) -> bool {
        self.sst.as_ref().is_some_and(|m| m.end_shear)
    }

    fn end_load(&self, state: &State, edge: &Edge) -> Result<(f64, f64), Error> {
        let [a, b] = edge.cells.map(|i| self.bulk_viscosity(state, i));
        let lo = a.min(b);
        let mu = divide(2. * lo, 1. + lo / a.max(b))?;
        let [_, dy, dz] = state.geometry().spacing();
        let area_mu = multiply(mu, multiply(dy, dz)?)?;
        let force = multiply(area_mu, edge.slope)?;
        Ok((mu, if edge.side == 0 { -force } else { force }))
    }

    pub(in crate::voxel_material) fn end_shear_impulse(
        &self,
        state: &State,
        dt: f64,
    ) -> Result<[[f64; 3]; 2], Error> {
        let mut sums = [[Total::default(); 3]; 2];
        let mut result = [[0.; 3]; 2];
        if self.end_shear() {
            edges(state, |edge| {
                sums[edge.side][edge.tangent].add(self.end_load(state, &edge)?.1);
                Ok(())
            })?;
            for (side, totals) in result.iter_mut().zip(sums) {
                for (component, total) in side.iter_mut().zip(totals) {
                    *component = multiply(dt, total.result()?)?;
                }
            }
        }
        Ok(result)
    }

    pub(super) fn assemble_end_shear(&mut self, state: &State) -> Result<(), Error> {
        if !self.end_shear() {
            return Ok(());
        }
        let grid = state.geometry();
        let [_, dy, dz] = grid.spacing();
        edges(state, |edge| {
            let (mu, force) = self.end_load(state, &edge)?;
            let b = edge.tangent;
            let inv = divide(1., grid.spacing()[b])?;
            // The outermost mixed-strain quadrature point owns half
            // a cell. Retain the two U samples in the positive form.
            let row = [
                Dof::sample(state, 0, edge.plane[0], -inv)?,
                Dof::sample(state, 0, edge.plane[1], inv)?,
            ];
            self.strain(state, &row, multiply(mu, 0.5 * grid.cell_volume())?)?;

            // The area traction acts on the adjacent transverse mass.
            // Its work is a boundary supply, never an SST source.
            let v = Dof::sample(state, b, edge.transverse, 1.)?;
            let work = self
                .power_roundoff
                .product(force, state.velocity[b][v.index])?;
            self.prescribed_power = checked(self.prescribed_power + work)?;
            self.strain_work_scale = upper(self.strain_work_scale + work.abs())?;
            self.ku[b][v.index] = checked(self.ku[b][v.index] - force)?;
            // Add the free outlet coupling to the absolute row bound.
            // The fixed inlet traction has no free U column.
            for u in row {
                if u.mass > 0. {
                    let stiffness = upper(multiply(multiply(mu, multiply(dy, dz)?)?, inv)?)?;
                    let coupling = upper(divide(
                        divide(stiffness, u.mass.sqrt().next_down())?,
                        v.mass.sqrt().next_down(),
                    )?)?;
                    self.row_bound[b][v.index] = upper(self.row_bound[b][v.index] + coupling)?;
                }
            }
            Ok(())
        })
    }
}
