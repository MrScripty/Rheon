use super::{VoxelMaterialError, VoxelMaterialState, checked, divide, multiply};
use crate::Axis;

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
        let d = axis.index();
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        self.force_n[d] = checked(self.force_n[d] + force)?;
        self.torque_n_m[a] = checked(self.torque_n_m[a] + multiply(arm[b], force)?)?;
        self.torque_n_m[b] = checked(self.torque_n_m[b] - multiply(arm[a], force)?)?;
        Ok(())
    }
}

/// Interval pressure and explicit tangential viscous reaction on the solid.
/// Both moments are about `center_m` in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolidLoad {
    pub center_m: [f64; 3],
    pub pressure: ForceTorque,
    pub viscosity: ForceTorque,
}

// Reconstruct at each planar patch. Interior pressure unknowns remain
// Cartesian samples. Differentiate only across a shared open face, using a
// one-sided difference when the body or exterior blocks the other side.
fn cut_pressure(
    state: &VoxelMaterialState,
    geometry: &crate::CutCellGeometry,
    wall: &crate::CutCellWall,
) -> Result<(f64, [f64; 3]), VoxelMaterialError> {
    let grid = &state.grid;
    let cell = super::coordinate(grid, wall.cell);
    let x = grid
        .cell_position(cell)
        .ok_or(VoxelMaterialError::GeometryMismatch)?;
    let mut pressure = state.pressure[wall.cell];
    let mut gradient = [0.0; 3];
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
            (geometry.open_areas(axis)[grid.face_unchecked(axis, face)] > 0.0)
                .then_some(state.pressure[neighbor])
        };
        let delta = match (sample(false), sample(true)) {
            (Some(a), Some(b)) => 0.5 * (b - a),
            (Some(a), None) => state.pressure[wall.cell] - a,
            (None, Some(b)) => b - state.pressure[wall.cell],
            (None, None) => continue,
        };
        gradient[d] = divide(delta, grid.spacing()[d])?;
        pressure = checked(pressure + multiply(wall.centroid_m[d] - x[d], gradient[d])?)?;
    }
    Ok((pressure, gradient))
}

pub(crate) fn solid_load(
    state: &VoxelMaterialState,
    viscosity: ForceTorque,
) -> Result<Option<SolidLoad>, VoxelMaterialError> {
    let Some(solid) = state.solid() else {
        return Ok(None);
    };
    let grid = &state.grid;
    let counts = grid.counts();
    let center_m = solid.center(grid);
    let mut pressure = ForceTorque::default();
    if let Some(geometry) = state.cut_cell_geometry() {
        for wall in geometry.walls() {
            let (p, gradient) = cut_pressure(state, geometry, wall)?;
            let arm = std::array::from_fn(|d| wall.centroid_m[d] - center_m[d]);
            // The centroid integrates linear pressure exactly for force.
            // Moment also includes the quadratic term
            // -(covariance * grad p) x (area * normal).
            let mut moment = [0.0; 3];
            for (entry, row) in moment.iter_mut().zip(wall.covariance_m2()) {
                *entry =
                    super::sum_checked(row.into_iter().zip(gradient).map(|(a, g)| multiply(a, g)))?;
            }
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
            center_m,
            pressure,
            viscosity,
        }));
    }
    solid.panels(|axis, high, face, fluid| {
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
            if solid.contains_cell(q) {
                cell_pressure
            } else {
                state.pressure[grid.cell_unchecked(q)]
            }
        } else {
            cell_pressure
        };
        let wall_pressure = checked(cell_pressure + 0.5 * (cell_pressure - neighbor))?;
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
    let mut world_center = center_m;
    if let Some(frame) = state.solid_frame() {
        for (coordinate, shift) in world_center.iter_mut().zip(frame.translation_m) {
            *coordinate = checked(*coordinate + shift)?;
        }
    }
    Ok(Some(SolidLoad {
        center_m: world_center,
        pressure,
        viscosity,
    }))
}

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
