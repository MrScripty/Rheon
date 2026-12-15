//! Split the known conservative acceleration from a pressure projection.
//! The factorization acts on dynamic pressure. The caller receives total Pa.
use super::{MaterialProjectionWorkspace, PressureData, ProjectedVelocity};
use crate::voxel_material::{
    VoxelMaterialError as Error, VoxelMaterialState as State, checked, coordinate, divide, multiply,
};
use crate::{Axis, OperatorError, PressureSettings, periodic::lower_plane};

impl MaterialProjectionWorkspace {
    /// Experimental cut projection with the hydrostatic head removed from
    /// the mass-adjoint solve. The predictor must already include gravity
    /// for this interval on free faces. Supply gravity in m/s², dt in seconds.
    /// Gravity on periodic axes is driving, so it stays in the predictor.
    ///
    /// Prescribed pressure ends are total pressures. The returned pressure
    /// includes the hydrostatic part, with a free constant in a sealed box.
    /// Residuals refer to the reduced system. The final velocity must still
    /// pass the usual divergence check. See [State::cut_hydrostatic_work_for]
    /// for the separate pressure and body-force terms.
    ///
    /// The mesh, pure-fluid and scratch requirements match
    /// [Self::project_cut_mass_adjoint]. This operation cannot commit a step.
    pub fn project_cut_hydrostatic<'a>(
        &'a mut self,
        state: &State,
        predictor: [&[f64]; 3],
        gravity_m_s2: [f64; 3],
        dt: f64,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, Error> {
        self.check_projection(state, &mut cancelled)?;
        if !dt.is_finite() || dt <= 0. {
            return Err(OperatorError::InvalidTimeStep.into());
        }
        let rho = state.pressure_work_density()?;
        let head = HydrostaticHead::new(state, rho, gravity_m_s2)?;
        let data = if head.gravity == [0.; 3] {
            PressureData::Physical
        } else {
            PressureData::Reduced(head)
        };
        self.mass_adjoint_densities(state, rho)?;
        self.project_with_densities(state, predictor, dt, settings, data, cancelled)
    }
}

#[derive(Clone, Copy)]
pub(in crate::voxel_material) struct HydrostaticHead {
    rho: f64,
    gravity: [f64; 3],
    // Pressure change across one full spacing.
    pub(in crate::voxel_material) jump: [f64; 3],
    offset: f64,
}

impl HydrostaticHead {
    pub(in crate::voxel_material) fn new(
        state: &State,
        rho: f64,
        mut gravity: [f64; 3],
    ) -> Result<Self, Error> {
        let mut jump = [0.; 3];
        for d in 0..3 {
            if !gravity[d].is_finite() {
                return Err(Error::InvalidSettings);
            }
            if state.periodic.0[d] {
                gravity[d] = 0.;
            }
            jump[d] = multiply(
                multiply(rho, checked(gravity[d])?)?,
                state.grid.spacing()[d],
            )?;
        }
        let mut head = Self {
            rho,
            gravity,
            jump,
            offset: 0.,
        };
        // A constant reservoir datum can be large relative to the dynamic
        // signal. Use the first pressure sample as the reference for q.
        if let Some((axis, side)) = state.open.pressure_anchor() {
            let d = axis.index();
            let mut p = [0; 3];
            p[d] = side * state.grid.counts()[d];
            let pressure = state.open.0[d][side]
                .and_then(|f| f.pressure())
                .ok_or(Error::InvalidSettings)?;
            head.offset = checked(pressure - head.value(p, Some(d))?)?;
        }
        Ok(head)
    }

    // Relative grid coordinates avoid subtracting a large world origin.
    fn value(self, p: [usize; 3], normal: Option<usize>) -> Result<f64, Error> {
        let mut value = 0.;
        for (d, i) in p.into_iter().enumerate() {
            let x = i as f64 + if Some(d) == normal { 0. } else { 0.5 };
            value = checked(value + multiply(x, self.jump[d])?)?;
        }
        Ok(value)
    }

    pub(super) fn reduce(
        self,
        state: &State,
        input: [&[f64]; 3],
        dt: f64,
        out: &mut [Vec<f64>; 3],
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        for axis in Axis::ALL {
            let d = axis.index();
            let delta = multiply(dt, self.gravity[d])?;
            let field = &mut out[d];
            field.copy_from_slice(input[d]);
            let n = grid.counts()[d];
            if delta != 0. {
                let stride = grid.counts()[..d].iter().product::<usize>();
                for (f, (&a, u)) in cut
                    .open_areas(axis)
                    .iter()
                    .zip(field.iter_mut())
                    .enumerate()
                {
                    let j = (f / stride) % (n + 1);
                    if j != 0 && j != n && a > 0. {
                        *u = checked(*u - delta)?;
                    }
                }
            }
            // q at a reservoir varies across the plane when gravity is
            // tangential. Fold this known per-face value into the normal
            // predictor before the homogeneous Dirichlet solve.
            for (side, sign) in [(0, 1.), (1, -1.)] {
                let Some(prescribed) = state.open.0[d][side].and_then(|f| f.pressure()) else {
                    continue;
                };
                let mass_per_area = multiply(self.rho, 0.5 * grid.spacing()[d])?;
                for mut p in lower_plane(grid, d) {
                    p[d] = side * n;
                    let q = checked(checked(prescribed - self.offset)? - self.value(p, Some(d))?)?;
                    let lift = multiply(sign * dt, divide(q, mass_per_area)?)?;
                    let f = grid.face_unchecked(axis, p);
                    field[f] = checked(checked(input[d][f] - delta)? + lift)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn restore(
        self,
        state: &State,
        dynamic: &[f64],
        total: &mut [f64],
    ) -> Result<(), Error> {
        let wet = state
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?
            .fluid_volumes();
        for (i, value) in total.iter_mut().enumerate() {
            if wet[i] == 0. {
                *value = 0.;
                continue;
            }
            let p = coordinate(&state.grid, i);
            *value = checked(checked(dynamic[i] + self.value(p, None)?)? + self.offset)?;
        }
        Ok(())
    }
}
