//! Resolve pressure loads on the same cut geometry and pressure field.
//! The patch split of the discrete impulse follows the local volume identity
//! in `dual`. Only the sum over the entire object is an independent reaction.
use super::{dual, pressure_at, quadratic};
use crate::voxel_material::{
    VoxelMaterialError as Error, VoxelMaterialState as State, checked, multiply,
};
use crate::{Axis, CutCellGeometry, CutCellWall};

/// Pressure forces on one group of planar fragments, in world XYZ.
/// All loads point from fluid to solid. Individual groups are sensitive
/// to the pressure reference. Compare like gauges across runs.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct CutPressureForces {
    pub patches: usize,
    /// Geometric area counted once per fragment, in m².
    pub area_m2: f64,
    /// Area with sufficient connected samples for the quadratic fit, in m².
    pub quadratic_area_m2: f64,
    /// Force from the neighbouring cell pressure, in N.
    pub cell_n: [f64; 3],
    /// Reported surface force with the standard linear extrapolation, in N.
    pub linear_n: [f64; 3],
    /// Force integrating the local quadratic over the fragment, in N.
    /// Uses linear reconstruction wherever a stencil is incomplete.
    pub quadratic_n: [f64; 3],
    /// Contribution to the pressure reaction inferred from the staggered
    /// momentum equation, in N. This need not equal surface traction.
    pub applied_n: [f64; 3],
}

/// Pressure loads grouped by the two tangential wall-strip footprints.
/// Mixed patches have some refined coverage but less than two full shares.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct CutPressureBalance {
    pub total: CutPressureForces,
    pub refined: CutPressureForces,
    pub mixed: CutPressureForces,
    pub unrefined: CutPressureForces,
}

impl State {
    /// Compare pressure integrations on the same stationary cut mesh.
    /// Provide Cartesian cell samples in Pa, e.g. [Self::pressure] after
    /// acceptance. A manufactured field can also be supplied before step 1.
    /// Dry values are ignored. The discrete reaction assumes one fluid and
    /// a fixed mesh with full exterior layers. This operation is read-only.
    pub fn cut_pressure_balance_for(&self, pressure: &[f64]) -> Result<CutPressureBalance, Error> {
        self.visit_cut_pressure_for(pressure, |_, _| {})
    }

    /// Evaluate [Self::cut_pressure_balance_for] and visit the contribution
    /// of each planar fragment in geometry order. Force components are in N.
    /// The applied contribution partitions a global momentum reaction.
    /// It is not a local measurement of normal traction. Surface integrals
    /// on part of a wall depend on the pressure datum.
    ///
    /// Discard any visited results on error. The field is checked before
    /// visiting, but later arithmetic can still fail.
    pub fn visit_cut_pressure_for(
        &self,
        pressure: &[f64],
        mut visit: impl FnMut(&CutCellWall, CutPressureForces),
    ) -> Result<CutPressureBalance, Error> {
        let cut = self.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        if pressure.len() != self.grid.cell_len() {
            return Err(Error::GeometryMismatch);
        }
        let phase = self.liquid_fraction[0];
        if self.frame.is_some() || (phase != 0. && phase != 1.) {
            return Err(Error::UnsupportedPressureBalance);
        }
        for (i, (&p, &v)) in pressure.iter().zip(cut.fluid_volumes()).enumerate() {
            if v > 0. {
                if self.liquid_fraction[i] != phase {
                    return Err(Error::UnsupportedPressureBalance);
                }
                checked(p)?;
            }
        }
        let mut total = Accumulator::default();
        let mut groups = [Accumulator::default(); 3];
        for wall in cut.walls() {
            let coverage = self.strips.as_ref().map_or(0., |layers| {
                layers.fraction(wall.cell).into_iter().sum::<f64>()
            });
            let group = if coverage == 0. {
                0
            } else if coverage == 2. {
                2
            } else {
                1
            };
            let linear = pressure_at(pressure, cut, wall)?.0;
            let mean = quadratic::mean(cut, wall, pressure)?;
            let area = wall.area_vector_m2;
            let wall_area = area[0].hypot(area[1]).hypot(area[2]);
            let mut row = CutPressureForces {
                patches: 1,
                area_m2: wall_area,
                quadratic_area_m2: if mean.is_some() { wall_area } else { 0. },
                applied_n: applied(cut, wall, pressure)?,
                ..Default::default()
            };
            for (d, a) in area.into_iter().enumerate() {
                row.cell_n[d] = multiply(-a, pressure[wall.cell])?;
                row.linear_n[d] = multiply(-a, linear)?;
                row.quadratic_n[d] = multiply(-a, mean.unwrap_or(linear))?;
            }
            total.add(row)?;
            groups[group].add(row)?;
            visit(wall, row);
        }
        Ok(CutPressureBalance {
            total: total.value,
            unrefined: groups[0].value,
            mixed: groups[1].value,
            refined: groups[2].value,
        })
    }
}

// Sum directly across fragments so cancellation within a closed solid
// does not depend on the grouping or the choice of wall stencil.
#[derive(Clone, Copy, Default)]
struct Accumulator {
    value: CutPressureForces,
    lost: CutPressureForces,
}

impl Accumulator {
    fn add(&mut self, row: CutPressureForces) -> Result<(), Error> {
        fn accumulate(x: &mut f64, lost: &mut f64, value: f64) -> Result<(), Error> {
            let y = checked(value - *lost)?;
            let next = checked(*x + y)?;
            *lost = checked((next - *x) - y)?;
            *x = next;
            Ok(())
        }
        let v = &mut self.value;
        let l = &mut self.lost;
        v.patches += 1;
        accumulate(&mut v.area_m2, &mut l.area_m2, row.area_m2)?;
        accumulate(
            &mut v.quadratic_area_m2,
            &mut l.quadratic_area_m2,
            row.quadratic_area_m2,
        )?;
        for (force, error, values) in [
            (&mut v.cell_n, &mut l.cell_n, row.cell_n),
            (&mut v.linear_n, &mut l.linear_n, row.linear_n),
            (&mut v.quadratic_n, &mut l.quadratic_n, row.quadratic_n),
            (&mut v.applied_n, &mut l.applied_n, row.applied_n),
        ] {
            for d in 0..3 {
                accumulate(&mut force[d], &mut error[d], values[d])?;
            }
        }
        Ok(())
    }
}

pub(in crate::voxel_material) fn applied(
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    pressure: &[f64],
) -> Result<[f64; 3], Error> {
    let mut force = [0.; 3];
    for (d, a) in wall.area_vector_m2.into_iter().enumerate() {
        force[d] = multiply(-a, pressure[wall.cell])?;
    }
    dual::weights(cut, wall, |d, lo, hi, w| {
        let jump = checked(pressure[hi] - pressure[lo])?;
        force[d] = checked(force[d] + multiply(w, jump)?)?;
        Ok(())
    })?;
    Ok(force)
}

// The transpose must use exactly the same open faces and distribution.
pub(in crate::voxel_material) fn transpose(
    state: &State,
    axis: Axis,
    rhs: &mut [f64],
) -> Result<(), Error> {
    let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
    if rhs.len() != state.grid.cell_len() {
        return Err(Error::GeometryMismatch);
    }
    rhs.fill(0.);
    let d = axis.index();
    for wall in cut.walls() {
        let i = wall.cell;
        rhs[i] = checked(rhs[i] - wall.area_vector_m2[d])?;
        dual::weights(cut, wall, |k, lo, hi, w| {
            if k == d {
                rhs[lo] = checked(rhs[lo] - w)?;
                rhs[hi] = checked(rhs[hi] + w)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}
