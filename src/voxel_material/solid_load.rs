use super::{VoxelMaterialError, VoxelMaterialState, checked, divide, multiply};
use crate::Axis;

pub(super) mod balance;
pub(super) mod dual;
pub(super) mod quadratic;
pub use balance::{CutPressureBalance, CutPressureForces};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ForceTorque {
    pub force_n: [f64; 3],
    pub torque_n_m: [f64; 3],
}

impl ForceTorque {
    /// Accumulate one component of the force on the solid and its moment.
    pub(crate) fn apply(
        &mut self,
        axis: Axis,
        force: f64,
        arm: [f64; 3],
    ) -> Result<(), VoxelMaterialError> {
        self.apply_with(axis, force, arm, checked, multiply)
    }

    pub(super) fn apply_with(
        &mut self,
        axis: Axis,
        force: f64,
        arm: [f64; 3],
        checked: impl Fn(f64) -> Result<f64, VoxelMaterialError>,
        multiply: impl Fn(f64, f64) -> Result<f64, VoxelMaterialError>,
    ) -> Result<(), VoxelMaterialError> {
        let d = axis.index();
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        self.force_n[d] = checked(self.force_n[d] + force)?;
        self.torque_n_m[a] = checked(self.torque_n_m[a] + multiply(arm[b], force)?)?;
        self.torque_n_m[b] = checked(self.torque_n_m[b] - multiply(arm[a], force)?)?;
        Ok(())
    }
}

/// Interval pressure and tangential viscous reaction on the solid.
/// Both moments are about `center_m` in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolidLoad {
    pub center_m: [f64; 3],
    pub pressure: ForceTorque,
    pub viscosity: ForceTorque,
}

/// Tractions on one solid patch over an accepted interval, in geometry
/// order. Multiply `-pressure_pa` by the outward area vector and
/// `shear_pa` by its magnitude to recover the reported force in N.
/// The linear pressure distribution also contributes a moment about
/// the centroid, so centroid forces alone cannot recover exact torque.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CutWallLoad {
    /// Pressure reconstructed at the patch centroid.
    pub pressure_pa: f64,
    /// Pressure in the adjoining cell before spatial reconstruction.
    pub cell_pressure_pa: f64,
    /// Interval-mean tangential traction in world XYZ, including any
    /// implicit wall-strip impulses divided by the interval duration.
    pub shear_pa: [f64; 3],
}

struct PressureSlope {
    d: usize,
    low: usize,
    high: usize,
    centered: bool,
    offset_m: f64,
    spacing_m: f64,
}

// Interior pressures are Cartesian samples. Differentiate only across a
// shared open face. Both the reconstruction and its transpose must use
// the same one-sided difference at a blocking wall or grid boundary.
fn pressure_slopes(
    geometry: &crate::CutCellGeometry,
    wall: &crate::CutCellWall,
    mut visit: impl FnMut(PressureSlope) -> Result<(), VoxelMaterialError>,
) -> Result<(), VoxelMaterialError> {
    let grid = geometry.geometry();
    let cell = super::coordinate(grid, wall.cell);
    let x = grid
        .cell_position(cell)
        .ok_or(VoxelMaterialError::GeometryMismatch)?;
    for axis in Axis::ALL {
        let d = axis.index();
        let sample = |high: bool| {
            let mut q = cell;
            if high {
                q[d] += 1;
            } else {
                q[d] = q[d].checked_sub(1)?;
            }
            let neighbor = grid.cell_index(q)?;
            let face = if high { q } else { cell };
            (geometry.open_areas(axis)[grid.face_unchecked(axis, face)] > 0.0).then_some(neighbor)
        };
        let (low, high, centered) = match (sample(false), sample(true)) {
            (Some(a), Some(b)) => (a, b, true),
            (Some(a), None) => (a, wall.cell, false),
            (None, Some(b)) => (wall.cell, b, false),
            (None, None) => continue,
        };
        visit(PressureSlope {
            d,
            low,
            high,
            centered,
            offset_m: wall.centroid_m[d] - x[d],
            spacing_m: grid.spacing()[d],
        })?;
    }
    Ok(())
}

// Mean pressure and its first central moment per unit wall area.
pub(super) fn cut_pressure(
    state: &VoxelMaterialState,
    geometry: &crate::CutCellGeometry,
    wall: &crate::CutCellWall,
) -> Result<(f64, [f64; 3]), VoxelMaterialError> {
    let (mut pressure, gradient) = pressure_at(&state.pressure, geometry, wall)?;
    let mut moment = [0.; 3];
    for (entry, row) in moment.iter_mut().zip(wall.covariance_m2()) {
        *entry = super::sum_checked(row.into_iter().zip(gradient).map(|(a, g)| multiply(a, g)))?;
    }
    if let Some(layer) = state.pressure_layer {
        layer.wall(state, wall, &mut pressure, &mut moment)?;
    }
    Ok((pressure, moment))
}

fn pressure_at(
    samples: &[f64],
    geometry: &crate::CutCellGeometry,
    wall: &crate::CutCellWall,
) -> Result<(f64, [f64; 3]), VoxelMaterialError> {
    let mut pressure = samples[wall.cell];
    let mut gradient = [0.0; 3];
    pressure_slopes(geometry, wall, |s| {
        let delta = samples[s.high] - samples[s.low];
        gradient[s.d] = divide(if s.centered { 0.5 * delta } else { delta }, s.spacing_m)?;
        pressure = checked(pressure + multiply(s.offset_m, gradient[s.d])?)?;
        Ok(())
    })?;
    Ok((pressure, gradient))
}

/// Cell weights in m² whose dot product with the pressure field gives
/// the selected component of the pressure force on the solid in N.
pub(super) fn cut_pressure_transpose(
    state: &VoxelMaterialState,
    axis: Axis,
    mut select: impl FnMut(&crate::CutCellWall) -> bool,
    weights: &mut [f64],
) -> Result<(), VoxelMaterialError> {
    weights.fill(0.);
    if weights.len() != state.grid.cell_len() {
        return Err(VoxelMaterialError::GeometryMismatch);
    }
    let geometry = state
        .cut_cell_geometry()
        .ok_or(VoxelMaterialError::GeometryMismatch)?;
    for wall in geometry.walls() {
        let area = -wall.area_vector_m2[axis.index()];
        if !select(wall) || area == 0. {
            continue;
        }
        weights[wall.cell] = checked(weights[wall.cell] + area)?;
        pressure_slopes(geometry, wall, |s| {
            let factor = divide(s.offset_m, s.spacing_m)?;
            let weight = multiply(area, if s.centered { 0.5 * factor } else { factor })?;
            weights[s.low] = checked(weights[s.low] - weight)?;
            weights[s.high] = checked(weights[s.high] + weight)?;
            Ok(())
        })?;
    }
    Ok(())
}

// Return the cell sample and the extrapolated pressure on an aligned
// wall. The normal points into the fluid. The open SST audit and the
// integrated solid force use this same reconstruction.
pub(super) fn aligned_pressure(
    state: &VoxelMaterialState,
    axis: Axis,
    high: bool,
    fluid: [usize; 3],
) -> Result<(f64, f64), VoxelMaterialError> {
    let grid = &state.grid;
    let counts = grid.counts();
    let d = axis.index();
    let cell_pressure = state.pressure[grid.cell_unchecked(fluid)];
    // One-sided linear extrapolation through the adjacent fluid cells.
    // A one-cell gap next to an outer wall has only one sample.
    let neighbor = if state.periodic.0[d]
        || (if high {
            fluid[d] + 1 < counts[d]
        } else {
            fluid[d] > 0
        }) {
        let mut q = fluid;
        q[d] = if high {
            state.periodic.next(d, q[d], counts[d])
        } else {
            state.periodic.previous(d, q[d], counts[d])
        };
        if state.solid_cell(q) {
            cell_pressure
        } else {
            state.pressure[grid.cell_unchecked(q)]
        }
    } else {
        cell_pressure
    };
    Ok((
        cell_pressure,
        checked(cell_pressure + 0.5 * (cell_pressure - neighbor))?,
    ))
}

pub(crate) fn solid_load(
    state: &VoxelMaterialState,
    viscosity: ForceTorque,
) -> Result<Option<SolidLoad>, VoxelMaterialError> {
    let Some(solid) = state.solid() else {
        return Ok(None);
    };
    let grid = &state.grid;
    let center_m = solid.center(grid);
    let mut world_center = center_m;
    if let Some(frame) = state.solid_frame() {
        for (coordinate, shift) in world_center.iter_mut().zip(frame.translation_m) {
            *coordinate = checked(*coordinate + shift)?;
        }
    }
    let mut pressure = ForceTorque::default();
    if let Some(geometry) = state.cut_cell_geometry() {
        for wall in geometry.walls() {
            let (p, moment) = cut_pressure(state, geometry, wall)?;
            let arm = std::array::from_fn(|d| wall.centroid_m[d] - center_m[d]);
            for axis in Axis::ALL {
                let d = axis.index();
                pressure.apply(axis, multiply(-p, wall.area_vector_m2[d])?, arm)?;
                let a = (d + 1) % 3;
                let b = (d + 2) % 3;
                pressure.torque_n_m[d] = checked(
                    pressure.torque_n_m[d] + multiply(moment[b], wall.area_vector_m2[a])?
                        - multiply(moment[a], wall.area_vector_m2[b])?,
                )?;
            }
        }
        return Ok(Some(SolidLoad {
            center_m: world_center,
            pressure,
            viscosity,
        }));
    }
    solid.panels(|axis, high, face, fluid| {
        let d = axis.index();
        let wall_pressure = aligned_pressure(state, axis, high, fluid)?.1;
        let area = divide(grid.cell_volume(), grid.spacing()[d])?;
        let force = multiply(wall_pressure, if high { -area } else { area })?;
        let position = grid
            .face_position(axis, face)
            .ok_or(VoxelMaterialError::GeometryMismatch)?;
        pressure.apply(
            axis,
            force,
            std::array::from_fn(|a| position[a] - center_m[a]),
        )
    })?;
    Ok(Some(SolidLoad {
        center_m: world_center,
        pressure,
        viscosity,
    }))
}

#[cfg(test)]
mod transpose_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GridGeometry, SolidBox, voxel_material::MaterialPair};

    #[test]
    fn pressure_torque_refines_for_an_anisotropic_panel_grid() {
        // p = 100 + xy relative to the solid center gives a torque
        // ∫(y² - x²) dV about Z and zero net force by symmetry.
        let exact = 0.5 * 0.25 * 0.5 * (0.25_f64.powi(2) - 0.5_f64.powi(2)) / 12.0;
        let errors = [16_u64, 32].map(|n| {
            let h = 1.0 / n as f64;
            let grid = GridGeometry::new([n, n / 2, n], [h, 2.0 * h, h], [0.0; 3]).unwrap();
            let n = n as usize;
            let solid = SolidBox::new(
                &grid,
                [n / 4, 3 * n / 16, n / 4],
                [3 * n / 4, 5 * n / 16, 3 * n / 4],
            )
            .unwrap();
            let mut state = VoxelMaterialState::new_with_solid(
                grid.clone(),
                MaterialPair::water_air(),
                &vec![1.0; grid.cell_len()],
                [false; 3],
                Some(crate::solid_mask::OccupiedSolid::Box(solid)),
                32 << 20,
            )
            .unwrap();
            for (i, value) in state.pressure.iter_mut().enumerate() {
                let p = super::super::coordinate(&grid, i);
                if !solid.contains_cell(p) {
                    let [x, y, _] = grid.cell_position(p).unwrap();
                    *value = 100.0 + (x - 0.5) * (y - 0.5);
                }
            }
            let load = solid_load(&state, ForceTorque::default())
                .unwrap()
                .unwrap()
                .pressure;
            assert!(load.force_n.iter().all(|v| v.abs() < 1e-12));
            (load.torque_n_m[2] - exact).abs()
        });
        eprintln!("solid pressure torque errors {errors:?} N·m");
        assert!((errors[0] / errors[1] - 4.0).abs() < 1e-7);
    }
}
