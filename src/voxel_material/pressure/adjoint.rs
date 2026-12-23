//! Solve the transpose system for a scalar pressure load. The open
//! finite-volume matrix uses integrated fluxes and is symmetric. Its
//! rows have not been divided by the wet volumes.
use super::{MaterialProjectionWorkspace, PressureOperator, open_boundary, projection_error};
use crate::PressureSettings;
use crate::voxel_material::{VoxelMaterialError as Error, VoxelMaterialState as State, checked};

impl MaterialProjectionWorkspace {
    // Borrow the regular pressure workspace only at setup. Neither the
    // bulk device state nor any accepted solution is the initial guess.
    pub(in crate::voxel_material) fn load_adjoint(
        &mut self,
        state: &State,
        assemble: impl FnOnce(&mut [f64]) -> Result<(), Error>,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(&[f64], f64), Error> {
        assemble(&mut self.rhs)?;
        if self.rhs.iter().all(|&v| v == 0.) {
            return Err(Error::UnsupportedPressureResponse);
        }
        // Only admitted for a pure fluid with matching reservoirs.
        let rho = state.materials.density(state.liquid_fraction[0]);
        for field in &mut self.face_density {
            field.fill(rho);
        }
        let operator = PressureOperator::with_periodic_face_densities(
            &self.grid,
            self.face_density.each_ref().map(Vec::as_slice),
            state.periodic,
        )?
        .with_solid(state.solid())
        .with_open_faces(open_boundary(state, false));
        if operator.has_gauge() {
            return Err(Error::UnsupportedPressureResponse);
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let prepared = operator.prepare_box(
            self.velocity.each_mut().map(Vec::as_mut_slice),
            &mut self.divergence,
        )?;
        // Unit interval for the adjoint residual divided by row volume.
        self.pressure
            .solve_rhs(&prepared, state, &self.rhs, 1., settings, cancelled)
            .map_err(projection_error)?;
        let adjoint = self.pressure.pressure();
        let mut prescribed = 0.;
        prepared.pressure_faces(|row, coefficient, boundary| {
            prescribed += adjoint[row] * coefficient * boundary;
            Ok(())
        })?;
        Ok((adjoint, checked(prescribed)?))
    }
}
