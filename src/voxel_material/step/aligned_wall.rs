//! Per-panel stress and scalar diffusion on stationary, grid-aligned walls.
use super::{
    OpenMomentum, OpenSstSimulation, TrialObserver, VoxelMaterialError as Error,
    VoxelMaterialStage as Stage, VoxelMaterialState as State, VoxelMaterialStepReport as Step,
    check_limit, checked, divide, lower_plane, multiply,
};
use crate::{
    Axis,
    voxel_material::{solid_load::aligned_pressure, sst},
};

/// One wet no-slip panel. The unit normal points from the wall into the
/// fluid, along `axis` for `high` and against it otherwise. The force on
/// the wall is the panel area times (shear − pressure times normal).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlignedWallLoad {
    pub axis: Axis,
    pub high: bool,
    /// MAC face index. The normal index is 0 or N for an exterior wall.
    pub face: [usize; 3],
    /// Modified pressure extrapolated to the wall (Pa).
    pub pressure_pa: f64,
    /// Modified pressure at the adjacent fluid cell centre (Pa).
    pub cell_pressure_pa: f64,
    /// Tangential force per area on the wall (Pa), in world XYZ.
    /// Includes constrained inlet samples as in the integrated wall load.
    pub shear_pa: [f64; 3],
    /// Molecular k flux per area into the fluid (m³/s³).
    pub k_flux: f64,
    /// Molecular ω flux per area into the fluid (m/s²).
    pub omega_flux: f64,
}

fn panels(
    state: &State,
    mut visit: impl FnMut(Axis, bool, [usize; 3], [usize; 3]) -> Result<(), Error>,
) -> Result<(), Error> {
    if let Some(solid) = state.solid() {
        solid.panels(&mut visit)?;
    }
    let grid = state.geometry();
    for axis in Axis::ALL {
        let d = axis.index();
        for (side, enabled) in state.no_slip_walls.0[d].into_iter().enumerate() {
            if !enabled {
                continue;
            }
            for mut fluid in lower_plane(grid, d) {
                fluid[d] = side * (grid.counts()[d] - 1);
                if !state.solid_cell(fluid) {
                    let mut face = fluid;
                    face[d] += side;
                    visit(axis, side == 0, face, fluid)?;
                }
            }
        }
    }
    Ok(())
}

impl OpenSstSimulation {
    /// Advance as in [Self::step_with_open_momentum], returning the
    /// accepted no-slip loads on the solid and outer walls. Shear uses
    /// the pre-diffusion predictor, scalar fluxes use the old fields,
    /// and pressure is from this interval's projection. The output is
    /// charged to the memory limit during the step and owned by the caller
    /// on success. No partial loads are published on retry or cancellation.
    pub fn step_with_wall_loads(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(Step, OpenMomentum, Vec<AlignedWallLoad>), Error> {
        let mut audit = self.inner.open_audit()?;
        let state = self.state();
        let mut count = 0;
        panels(state, |_, _, _, _| {
            count += 1;
            Ok(())
        })?;
        let check = |n: usize| {
            let bytes = n
                .checked_mul(size_of::<AlignedWallLoad>())
                .and_then(|v| self.allocated_bytes().checked_add(v))
                .ok_or(Error::CapacityOverflow)?;
            check_limit(bytes, self.inner.config.memory_limit)
        };
        check(count)?;
        audit
            .aligned
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed)?;
        check(audit.aligned.capacity())?;
        let grid = state.geometry();
        let nu = audit.kinematic_viscosity()?;
        let (k, omega) = self.fields();
        panels(state, |axis, high, face, fluid| {
            let i = grid.cell_unchecked(fluid);
            let half = 0.5 * grid.spacing()[axis.index()];
            let wall = sst::wall_omega(nu, half).map_err(|_| Error::ArithmeticFailure)?;
            let rate = divide(nu, half)?;
            audit.aligned.push(AlignedWallLoad {
                axis,
                high,
                face,
                k_flux: multiply(-rate, k[i])?,
                omega_flux: multiply(rate, checked(wall - omega[i])?)?,
                shear_pa: [0.; 3],
                pressure_pa: 0.,
                cell_pressure_pa: 0.,
            });
            Ok(())
        })?;
        let step = self.inner.step_internal(
            requested_dt,
            &mut cancelled,
            Some(TrialObserver::Open(&mut audit)),
        )?;
        Ok((step, audit.result, audit.aligned))
    }
}

impl AlignedWallLoad {
    fn fluid(&self) -> [usize; 3] {
        let mut p = self.face;
        p[self.axis.index()] -= usize::from(!self.high);
        p
    }

    pub(super) fn sample_shear(&mut self, state: &State, mu: f64) -> Result<(), Error> {
        let grid = state.geometry();
        let speed = |axis: Axis, p| state.velocity(axis)[grid.face_unchecked(axis, p)];
        let p = self.fluid();
        let coefficient = divide(mu, grid.spacing()[self.axis.index()])?;
        for tangent in Axis::ALL {
            if tangent == self.axis {
                continue;
            }
            let d = tangent.index();
            let mut q = p;
            q[d] += 1;
            // Each endpoint covers half a panel at half a spacing.
            self.shear_pa[d] =
                multiply(coefficient, checked(speed(tangent, p) + speed(tangent, q))?)?;
        }
        Ok(())
    }

    pub(super) fn sample_pressure(&mut self, state: &State) -> Result<(), Error> {
        (self.cell_pressure_pa, self.pressure_pa) =
            aligned_pressure(state, self.axis, self.high, self.fluid())?;
        Ok(())
    }
}
