//! Constant surface tension on the same faces and density weights as pressure.

use super::{
    MaterialPair, VoxelMaterialError, VoxelMaterialState, allocate, capacity, check_limit, checked,
    coordinate, divide, finite, multiply, payload,
};
use crate::{Axis, GridGeometry, periodic::PeriodicAxes, solid_mask::SolidView};
use std::{f64::consts::PI, mem::size_of};

// Seven cells along the height direction and a 3×3 cross section.
const HEIGHT_RADIUS: isize = 3;

/// Static contact angles measured through the liquid, in degrees. Index by
/// `[X/Y/Z][low/high]`. `None` retains the ordinary wall curvature stencil.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WallContactAngles(pub [[Option<f64>; 2]; 3]);

impl WallContactAngles {
    pub fn is_empty(self) -> bool {
        self.0.iter().flatten().all(Option::is_none)
    }

    pub fn validate(
        self,
        periodic_axes: [bool; 3],
        surface_tension: f64,
    ) -> Result<(), VoxelMaterialError> {
        for axis in Axis::ALL {
            let d = axis.index();
            for (side, angle) in self.0[d].into_iter().enumerate() {
                if let Some(angle) = angle
                    && (periodic_axes[d]
                        || !surface_tension.is_finite()
                        || surface_tension <= 0.0
                        || !(angle > 0.0 && angle < 180.0)
                        || !ContactWall::new(angle, side == 1).cotangent.is_finite())
                {
                    return Err(VoxelMaterialError::InvalidWallContactAngle {
                        axis,
                        high: side == 1,
                    });
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct ContactWall {
    high: bool,
    cosine: f64,
    cotangent: f64,
}

impl ContactWall {
    fn new(angle: f64, high: bool) -> Self {
        let cosine = (90.0 - angle).to_radians().sin();
        Self {
            high,
            cosine,
            cotangent: cosine / angle.to_radians().sin(),
        }
    }

    // Fraction increases into the liquid, so the interface normal has
    // component -cos(theta) in the direction pointing into the domain.
    fn normal(self) -> f64 {
        if self.high { self.cosine } else { -self.cosine }
    }
}

pub(crate) struct SurfaceTensionWorkspace {
    coefficient: f64,
    wall_contact_angles: WallContactAngles,
    timestep_limit: f64,
    smooth: Vec<f64>,
    scratch: Vec<f64>,
    normal: [Vec<f64>; 3],
    height_curvature: Vec<Option<f64>>,
    allocated_bytes: usize,
}

impl SurfaceTensionWorkspace {
    pub(crate) fn minimum_payload(grid: &GridGeometry) -> Result<usize, VoxelMaterialError> {
        let heights = grid
            .cell_len()
            .checked_mul(size_of::<Option<f64>>())
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        payload(5, 0, grid)?
            .checked_add(heights)
            .ok_or(VoxelMaterialError::CapacityOverflow)
    }

    pub(crate) fn new(
        grid: &GridGeometry,
        materials: MaterialPair,
        coefficient: f64,
        wall_contact_angles: WallContactAngles,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        check_limit(Self::minimum_payload(grid)?, limit)?;
        let h = grid.spacing().into_iter().fold(f64::INFINITY, f64::min);
        // Half the explicit capillary-wave step based on the shortest cell size.
        let average_density = 0.5 * materials.liquid().density() + 0.5 * materials.gas().density();
        let per_length = divide(average_density, coefficient)?;
        let dt = multiply(0.5, multiply(h, multiply(per_length / PI, h)?.sqrt())?)?;
        if !dt.is_normal() || dt <= 0.0 {
            return Err(VoxelMaterialError::ArithmeticFailure);
        }
        let n = grid.cell_len();
        let smooth = allocate(n)?;
        let scratch = allocate(n)?;
        let normal = [allocate(n)?, allocate(n)?, allocate(n)?];
        let mut height_curvature = Vec::new();
        height_curvature
            .try_reserve_exact(n)
            .map_err(|_| VoxelMaterialError::AllocationFailed)?;
        height_curvature.resize(n, None);
        let heights = height_curvature
            .capacity()
            .checked_mul(size_of::<Option<f64>>())
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        let allocated_bytes = capacity(normal.iter().chain([&smooth, &scratch]))?
            .checked_add(heights)
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        check_limit(allocated_bytes, limit)?;
        Ok(Self {
            coefficient,
            wall_contact_angles,
            timestep_limit: dt,
            smooth,
            scratch,
            normal,
            height_curvature,
            allocated_bytes,
        })
    }

    pub(crate) fn coefficient(&self) -> f64 {
        self.coefficient
    }

    pub(crate) fn wall_contact_angles(&self) -> WallContactAngles {
        self.wall_contact_angles
    }

    pub(crate) fn timestep_limit(&self) -> f64 {
        self.timestep_limit
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    pub(crate) fn apply(
        &mut self,
        state: &mut VoxelMaterialState,
        dt: f64,
        geometric: bool,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        // A plane-invariant interface has the same curvature next to a
        // neutral slip end as in the interior. Switching to the filtered
        // fallback only on those two ends drives a spurious transverse flow.
        // Keep the original stencil for recorded donor simulations.
        let mut spans = [false; 3];
        if geometric {
            spans = state.tank_spans(state.velocity.each_ref().map(Vec::as_slice));
            for (span, angles) in spans.iter_mut().zip(self.wall_contact_angles.0) {
                *span &= angles == [None; 2];
            }
        }
        let stencil = InterfaceStencil {
            grid: &state.grid,
            spans,
            periodic: state.periodic,
            solid: state.solid(),
            walls: (!self.wall_contact_angles.is_empty()).then(|| {
                self.wall_contact_angles.0.map(|[low, high]| {
                    [
                        low.map(|a| ContactWall::new(a, false)),
                        high.map(|a| ContactWall::new(a, true)),
                    ]
                })
            }),
        };
        let grid = &state.grid;
        let periodic = state.periodic;
        let fraction = &state.liquid_fraction;
        let h = grid.spacing();
        self.estimate(&stencil, fraction, geometric, &mut cancel)?;
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, nz] = grid.face_counts(axis);
            for z in 0..nz {
                if cancel() {
                    return Err(VoxelMaterialError::Cancelled);
                }
                for y in 0..ny {
                    for x in 0..nx {
                        let p = [x, y, z];
                        if !state.interior_face(axis, p) {
                            continue;
                        }
                        let right = grid.cell_unchecked(p);
                        let mut lower = p;
                        lower[d] = periodic.previous(d, p[d], grid.counts()[d]);
                        let left = grid.cell_unchecked(lower);
                        let jump = fraction[right] - fraction[left];
                        if jump == 0.0 {
                            continue;
                        }
                        let curvature =
                            match (self.height_curvature[left], self.height_curvature[right]) {
                                (Some(a), Some(b)) => 0.5 * a + 0.5 * b,
                                (Some(a), None) | (None, Some(a)) => a,
                                (None, None) => {
                                    0.5 * self.scratch[left] + 0.5 * self.scratch[right]
                                }
                            };
                        // Same face density and denominator as pressure correction.
                        let rho = 0.5 * state.materials.density(fraction[left])
                            + 0.5 * state.materials.density(fraction[right]);
                        let denominator = multiply(rho, h[d])?;
                        let delta = if geometric {
                            // A fully discharged film can leave an extremely
                            // small fraction gradient. Keep gradual underflow
                            // through the force calculation. As in momentum
                            // transport, only normal or zero velocity updates
                            // enter the next stage. The fractions are intact.
                            let impulse =
                                finite(dt * (self.coefficient * curvature * jump / denominator))?;
                            if impulse.is_subnormal() {
                                continue;
                            }
                            impulse
                        } else {
                            let pressure_jump =
                                multiply(multiply(self.coefficient, curvature)?, jump)?;
                            multiply(dt, divide(pressure_jump, denominator)?)?
                        };
                        let i = grid.face_unchecked(axis, p);
                        state.velocity[d][i] = checked(state.velocity[d][i] + delta)?;
                    }
                }
            }
            periodic.copy_seam(grid, axis, &mut state.velocity[d]);
        }
        Ok(())
    }

    fn estimate(
        &mut self,
        stencil: &InterfaceStencil<'_>,
        fraction: &[f64],
        geometric: bool,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        let n = stencil.grid.cell_len();
        let h = stencil.grid.spacing();
        let row = stencil.grid.counts()[0];
        self.smooth.copy_from_slice(fraction);
        for d in 0..3 {
            for i in 0..n {
                if i.is_multiple_of(row) && cancel() {
                    return Err(VoxelMaterialError::Cancelled);
                }
                let p = coordinate(stencil.grid, i);
                let lo = self.smooth[stencil.index_at(p, d, -1)];
                let hi = self.smooth[stencil.index_at(p, d, 1)];
                self.scratch[i] = 0.25 * lo + 0.5 * self.smooth[i] + 0.25 * hi;
            }
            std::mem::swap(&mut self.scratch, &mut self.smooth);
        }
        let check = |value| {
            if geometric {
                finite(value)
            } else {
                checked(value)
            }
        };
        for i in 0..n {
            if i.is_multiple_of(row) && cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let p = coordinate(stencil.grid, i);
            let gradient: [f64; 3] = std::array::from_fn(|d| {
                let lo = self.smooth[stencil.index_at(p, d, -1)];
                let hi = self.smooth[stencil.index_at(p, d, 1)];
                0.5 * (hi - lo) / h[d]
            });
            let norm = check(gradient[0].hypot(gradient[1]).hypot(gradient[2]))?;
            // Normalize in scaled coordinates when the length itself
            // has insufficient significant bits for a relative quotient.
            let (gradient, norm) = if norm.is_subnormal() {
                let v = gradient.map(|x| x / f64::MIN_POSITIVE);
                (v, v[0].hypot(v[1]).hypot(v[2]))
            } else {
                (gradient, norm)
            };
            for (field, value) in self.normal.iter_mut().zip(gradient) {
                field[i] = if norm == 0.0 {
                    0.0
                } else {
                    check(value / norm)?
                };
            }
        }
        for (i, &f) in fraction.iter().enumerate() {
            if i.is_multiple_of(row) && cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let p = coordinate(stencil.grid, i);
            self.scratch[i] = 0.0;
            self.height_curvature[i] = None;
            if stencil.solid_cell(p) {
                continue;
            }
            // Only face-adjacent fraction changes can enter the force.
            if (0..3).all(|d| {
                fraction[stencil.index_at(p, d, -1)] == f
                    && fraction[stencil.index_at(p, d, 1)] == f
            }) {
                continue;
            }
            let normal = self.normal.each_ref().map(|axis| axis[i]);
            let walls = stencil.contact_walls(p);
            self.height_curvature[i] = stencil.height_curvature(fraction, p, normal, walls)?;
            if self.height_curvature[i].is_some() {
                continue;
            }
            self.scratch[i] = check(
                -(0..3)
                    .map(|d| {
                        let lo = self.normal[d][stencil.index_at(p, d, -1)];
                        let hi = self.normal[d][stencil.index_at(p, d, 1)];
                        if let Some(wall) = walls[d]
                            && (0..3).any(|a| a != d && normal[a] != 0.0)
                        {
                            return if wall.high {
                                (wall.normal() - 0.5 * (lo + normal[d])) / h[d]
                            } else {
                                (0.5 * (hi + normal[d]) - wall.normal()) / h[d]
                            };
                        }
                        0.5 * (hi - lo) / h[d]
                    })
                    .sum::<f64>(),
            )?;
        }
        Ok(())
    }
}

struct InterfaceStencil<'a> {
    grid: &'a GridGeometry,
    spans: [bool; 3],
    periodic: PeriodicAxes,
    solid: Option<SolidView<'a>>,
    walls: Option<[[Option<ContactWall>; 2]; 3]>,
}

impl InterfaceStencil<'_> {
    fn solid_cell(&self, p: [usize; 3]) -> bool {
        self.solid.is_some_and(|solid| solid.contains_cell(p))
    }
    fn contact_walls(&self, p: [usize; 3]) -> [Option<ContactWall>; 3] {
        let Some(walls) = self.walls else {
            return [None; 3];
        };
        let counts = self.grid.counts();
        std::array::from_fn(|d| {
            let high = p[d] + 1 == counts[d];
            if p[d] == 0 || high {
                walls[d][usize::from(high)]
            } else {
                None
            }
        })
    }

    fn coordinate_at(&self, mut p: [usize; 3], axis: usize, offset: isize) -> [usize; 3] {
        let count = self.grid.counts()[axis] as isize;
        let index = p[axis] as isize + offset;
        p[axis] = if self.periodic.0[axis] {
            index.rem_euclid(count) as usize
        } else {
            index.clamp(0, count - 1) as usize
        };
        p
    }

    fn index_at(&self, p: [usize; 3], axis: usize, offset: isize) -> usize {
        let q = self.coordinate_at(p, axis, offset);
        self.grid
            .cell_unchecked(if self.solid_cell(q) { p } else { q })
    }

    fn height_curvature(
        &self,
        fraction: &[f64],
        p: [usize; 3],
        normal: [f64; 3],
        walls: [Option<ContactWall>; 3],
    ) -> Result<Option<f64>, VoxelMaterialError> {
        let mut axes = [0, 1, 2];
        axes.sort_by(|&a, &b| normal[b].abs().total_cmp(&normal[a].abs()));
        let contact = walls.iter().position(Option::is_some);
        if let Some(wall_axis) = contact {
            let order = axes.iter().position(|&d| d == wall_axis).unwrap();
            axes[order..].rotate_left(1);
        }
        let [vertical, u, v] = axes;
        if normal[vertical] == 0.0 {
            return Ok(None);
        }
        let counts = self.grid.counts();
        let radius = HEIGHT_RADIUS as usize;
        // Height columns must straddle the interface without sampling across
        // a solid wall or visiting the same periodic cell twice.
        if counts[vertical] < 2 * radius + 1 {
            return Ok(None);
        }
        for (axis, span) in [(vertical, radius), (u, 1), (v, 1)] {
            if (axis == v && contact.is_some()) || (axis != vertical && self.spans[axis]) {
                continue;
            }
            if !self.periodic.0[axis] && (p[axis] < span || p[axis] + span >= counts[axis]) {
                return Ok(None);
            }
        }
        let rising = normal[vertical] > 0.0;
        let h = self.grid.spacing();
        let mut heights = [[0.0; 3]; 3];
        for (j, row) in heights.iter_mut().enumerate() {
            if walls[v].is_some_and(|wall| j == if wall.high { 2 } else { 0 }) {
                continue;
            }
            for (i, height) in row.iter_mut().enumerate() {
                let q = self.coordinate_at(p, u, i as isize - 1);
                let q = self.coordinate_at(q, v, j as isize - 1);
                let mut previous = if rising { 0.0 } else { 1.0 };
                let mut sum = 0.0;
                for offset in -HEIGHT_RADIUS..=HEIGHT_RADIUS {
                    let sample = self.coordinate_at(q, vertical, offset);
                    if self.solid_cell(sample) {
                        return Ok(None);
                    }
                    let f = fraction[self.grid.cell_unchecked(sample)];
                    if (offset == -HEIGHT_RADIUS && f != previous)
                        || (rising && f < previous)
                        || (!rising && f > previous)
                    {
                        return Ok(None);
                    }
                    previous = f;
                    sum += f;
                }
                if previous != f64::from(u8::from(rising)) {
                    return Ok(None);
                }
                *height = sum * h[vertical];
            }
        }
        if let Some(wall) = walls[v] {
            // Extrapolate the other tangential slope to the wall, then
            // prescribe the wall-normal slope of the integrated liquid height.
            let interior = if wall.high { heights[0] } else { heights[2] };
            let adjacent = heights[1];
            let ghost = if wall.high { 2 } else { 0 };
            let wall_heights =
                std::array::from_fn::<_, 3, _>(|i| 1.5 * adjacent[i] - 0.5 * interior[i]);
            let [a, b, c] = wall_heights;
            let slopes =
                [-3.0 * a + 4.0 * b - c, c - a, a - 4.0 * b + 3.0 * c].map(|s| s / (2.0 * h[u]));
            let rise = h[v] * wall.cotangent;
            for ((height, adjacent), slope) in heights[ghost].iter_mut().zip(adjacent).zip(slopes) {
                *height = checked(adjacent + rise * 1.0_f64.hypot(slope))?;
            }
        }
        let hu = (heights[1][2] - heights[1][0]) / (2.0 * h[u]);
        let hv = (heights[2][1] - heights[0][1]) / (2.0 * h[v]);
        let huu = (heights[1][0] + heights[1][2] - 2.0 * heights[1][1]) / (h[u] * h[u]);
        let hvv = (heights[0][1] + heights[2][1] - 2.0 * heights[1][1]) / (h[v] * h[v]);
        let huv =
            (heights[2][2] - heights[2][0] - heights[0][2] + heights[0][0]) / (4.0 * h[u] * h[v]);
        let scale = 1.0 + hu * hu + hv * hv;
        let curvature = -((1.0 + hv * hv) * huu + (1.0 + hu * hu) * hvv - 2.0 * hu * hv * huv)
            / (scale * scale.sqrt());
        checked(curvature).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oblique_planar_height_columns_keep_zero_curvature_at_a_matching_wall_angle() {
        let grid = GridGeometry::new([12; 3], [0.4, 0.5, 0.6], [0.0; 3]).unwrap();
        let h = grid.spacing();
        for v in 0..3 {
            let u = (v + 1) % 3;
            let vertical = (v + 2) % 3;
            let stencil = InterfaceStencil {
                grid: &grid,
                spans: [false; 3],
                periodic: PeriodicAxes::default(),
                solid: None,
                walls: None,
            };
            for high in [false, true] {
                let wall = ContactWall::new(65.0, high);
                let u_slope: f64 = 0.23;
                let v_slope = if high {
                    wall.cotangent
                } else {
                    -wall.cotangent
                } * u_slope.hypot(1.0);
                let mut p = [5; 3];
                p[v] = if high { 11 } else { 0 };
                let fractions = (0..grid.cell_len())
                    .map(|i| {
                        let q = coordinate(&grid, i);
                        // These columns have the exact integrated height of the
                        // plane over each footprint, including mixed cells.
                        let height = 5.5 * h[vertical]
                            + u_slope * (q[u] as f64 - p[u] as f64) * h[u]
                            + v_slope * (q[v] as f64 - p[v] as f64) * h[v];
                        (height / h[vertical] - q[vertical] as f64).clamp(0.0, 1.0)
                    })
                    .collect::<Vec<_>>();
                let mut normal = [0.0; 3];
                normal[vertical] = -1.0;
                normal[u] = u_slope;
                normal[v] = v_slope;
                let mut walls = [None; 3];
                walls[v] = Some(wall);
                let curvature = stencil
                    .height_curvature(&fractions, p, normal, walls)
                    .unwrap()
                    .unwrap();
                assert!(curvature.abs() < 1e-12, "{curvature}");
                walls[v] = Some(ContactWall::new(115.0, high));
                let curvature = stencil
                    .height_curvature(&fractions, p, normal, walls)
                    .unwrap()
                    .unwrap();
                assert!(curvature > 0.1, "{curvature}");
            }
        }
    }
}
