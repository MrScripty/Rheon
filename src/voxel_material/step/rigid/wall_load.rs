//! Forces of the fluid on the outer walls of a moving tank.
use super::{Error, ForceTorque, MovingCutTank, checked};
use crate::voxel_material::VoxelMaterialState as State;
use crate::{Axis, CutCellGeometry};

/// Load of water and air on one side of the tank during the last step.
/// Moments act about the origin of the coordinates. For another point c take
/// the moment minus c × force.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TankWallLoad {
    /// Pressure at the wall. As for the bodies, it is the sum of the pressure
    /// that moves the fluid during the step and the one at its end.
    pub pressure: ForceTorque,
    /// Friction along the wall. Zero for a wall without friction.
    pub friction: ForceTorque,
}

impl TankWallLoad {
    /// Sum of both contributions.
    pub fn total(&self) -> ForceTorque {
        let add = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|d| a[d] + b[d]);
        ForceTorque {
            force_n: add(self.pressure.force_n, self.friction.force_n),
            torque_n_m: add(self.pressure.torque_n_m, self.friction.torque_n_m),
        }
    }
}

/// One value for each of `[X/Y/Z][low/high]`.
pub(super) type Sides<T> = [[T; 2]; 3];

/// Load of a pressure field on the closed sides. Their area is the mean over
/// `poses`, because a body may pass through a wall. `gravity` completes the
/// weight of the fluid between the cell centres and the wall.
pub(super) fn pressure_on_sides(
    state: &State,
    poses: [&CutCellGeometry; 2],
    pressure: &[f64],
    gravity: [f64; 3],
) -> Result<Sides<ForceTorque>, Error> {
    let grid = state.geometry();
    let n = grid.counts();
    let mut loads = Sides::<ForceTorque>::default();
    for axis in Axis::ALL {
        let d = axis.index();
        let [a, b] = [(d + 1) % 3, (d + 2) % 3];
        for (side, load) in loads[d].iter_mut().enumerate() {
            if state.periodic.0[d] || state.open.0[d][side].is_some() {
                continue;
            }
            let sign = [-1., 1.][side];
            let mut face = [0; 3];
            face[d] = side * n[d];
            let mut cell = [0; 3];
            cell[d] = side * (n[d] - 1);
            let wall = state.plane_m(d, face[d]);
            let head = gravity[d] * (wall - state.middle_m(d, cell[d]));
            for j in 0..n[b] {
                for i in 0..n[a] {
                    for p in [&mut face, &mut cell] {
                        [p[a], p[b]] = [i, j];
                    }
                    let at = grid.face_unchecked(axis, face);
                    let [first, last] = poses.map(|cut| cut.open_areas(axis)[at]);
                    let mut area = 0.5 * (first + last);
                    if area == 0. {
                        continue;
                    }
                    if let Some(stretch) = &state.stretch {
                        area *= stretch.area(d, face);
                    }
                    let at = grid.cell_unchecked(cell);
                    let mut p = pressure[at];
                    if head != 0. {
                        p += head * state.materials.density(state.liquid_fraction()[at]);
                    }
                    let mut arm = [0.; 3];
                    arm[a] = state.middle_m(a, i);
                    arm[b] = state.middle_m(b, j);
                    let force = sign * p * area;
                    // The product of a small arm and force may underflow.
                    let finite = |x: f64| if x.is_finite() { Ok(x) } else { checked(x) };
                    load.apply_with(axis, force, arm, finite, |x, y| finite(x * y))?;
                }
            }
        }
    }
    Ok(loads)
}

/// Put the parts of a step together.
pub(super) fn combine(
    pressures: [Sides<ForceTorque>; 2],
    friction: Sides<ForceTorque>,
) -> Sides<TankWallLoad> {
    let [moving, end] = pressures;
    std::array::from_fn(|d| {
        std::array::from_fn(|side| TankWallLoad {
            pressure: TankWallLoad {
                pressure: moving[d][side],
                friction: end[d][side],
            }
            .total(),
            friction: friction[d][side],
        })
    })
}

impl MovingCutTank {
    /// Forces and moments of the last accepted step on the outer walls, as
    /// `[X/Y/Z][low/high]`. Zero before the first step, and on open and periodic
    /// sides. The parts of a wall that a body covers do not count.
    ///
    /// A closed tank without a free surface fixes the pressure only up to a
    /// constant. Then only the sum over all sides has a meaning.
    pub fn wall_loads(&self) -> &[[TankWallLoad; 2]; 3] {
        &self.wall_loads
    }
}
