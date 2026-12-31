//! Turbulent friction of the layer on each wall patch.
//!
//! Voxels are far wider than the thin sheet beside a wall in which most of the
//! speed changes. The law of the wall gives the friction from the speed at some
//! distance. A thin sliver next to the wall must not supply that speed: flow
//! across the voxels refills it, and the short distance then raises the
//! friction several times. So the speed belongs to a point one voxel away from
//! the wall. It is a mean over the faces around that point by the mass they
//! carry, and the friction acts on the same faces with the same weights. The
//! force along the wall opposes this mean speed, so it only takes energy.
use super::super::super::super::upper;
use super::super::Workspace;
use super::{Axis, Error, Near, Point, TASK, coordinate, dot, wall_law};
use crate::voxel_material::{carried_mass, checked, finite, finite_product};

/// Distance of the speeds from the wall in voxels.
const AWAY: f64 = 1.;

/// Rise of the friction over the linear profile up to which both rules mix.
const VISCOUS: f64 = 0.25;

/// One face that feels the friction of a patch.
struct Hold {
    axis: usize,
    index: usize,
    position: Point,
    /// Share in the mean speed along the axis.
    weight: f64,
}

pub(super) struct Layer {
    patch: usize,
    /// Share of the friction that does not follow the linear profile.
    share: f64,
    /// Force per speed.
    stiffness: f64,
    /// Mean speed along the wall, relative to it.
    slip: Point,
    holds: Vec<Hold>,
}

impl Near<'_> {
    pub(super) fn find_layers(&mut self) -> Result<(), Error> {
        if !self.turbulent {
            return Ok(());
        }
        let this = &*self;
        let count = this.patches.len();
        let parts = crate::parallel::map_costly(count.div_ceil(TASK), |k| {
            (k * TASK..count.min((k + 1) * TASK))
                .filter_map(|i| this.turbulent(i).transpose())
                .collect::<Result<Vec<_>, _>>()
        });
        let mut layers = Vec::new();
        for part in parts {
            layers.extend(part?);
        }
        for layer in &layers {
            self.patches[layer.patch].linear = 1. - layer.share;
        }
        self.layers = layers;
        Ok(())
    }

    /// The layer on a patch, unless the profile is linear there.
    fn turbulent(&self, patch: usize) -> Result<Option<Layer>, Error> {
        let data = &self.patches[patch];
        let h = self.edges_m(coordinate(self.state.geometry(), data.wall.cell));
        let materials = self.state.materials;
        let mu = materials.viscosity(data.fraction);
        if mu == 0. {
            return Ok(None);
        }
        let away = AWAY * (h[0] * h[1] * h[2]).cbrt();
        let center = data.wall.centroid_m;
        let point: Point = std::array::from_fn(|j| center[j] + away * data.normal[j]);
        let mut holds = Vec::with_capacity(24);
        let mut speed = [0.; 3];
        let mut distance = 0.;
        for (d, speed) in speed.iter_mut().enumerate() {
            let along = 0.5 * (1. - data.normal[d] * data.normal[d]);
            let first = holds.len();
            let mean = self.around_point(d, point, (data.normal, center), &mut holds)?;
            let total = holds[first..].iter().map(|hold| hold.weight).sum::<f64>();
            if total == 0. {
                if along < 1e-9 {
                    continue;
                }
                // Too little fluid beside the wall.
                return Ok(None);
            }
            for hold in &mut holds[first..] {
                hold.weight /= total;
                let wall = self.wall_speed(Some(data.body), d, hold.position)?;
                *speed += hold.weight * (self.state.velocity[d][hold.index] - wall);
            }
            distance += along * mean / total;
        }
        let across = dot(speed, data.normal);
        let slip: Point = std::array::from_fn(|d| speed[d] - across * data.normal[d]);
        let kinematic = mu / materials.density(data.fraction);
        let factor = wall_law::factor(dot(slip, slip).sqrt() * distance / kinematic);
        // The linear rule beside the wall is more accurate where the flow is
        // slow. It ends at about ten widths of the viscous sheet.
        let share = ((factor - 1.) / VISCOUS).min(1.);
        let share = share * share * (3. - 2. * share);
        if share == 0. {
            return Ok(None);
        }
        Ok(Some(Layer {
            patch,
            share,
            stiffness: checked(share * factor * mu * data.area / distance)?,
            slip,
            holds,
        }))
    }

    /// Faces across an axis around a point on the open side of a wall, with
    /// the mass they carry times their part in linear interpolation. Returns
    /// the sum of their distances from the wall with the same weights.
    fn around_point(
        &self,
        d: usize,
        point: Point,
        (normal, center): (Point, Point),
        holds: &mut Vec<Hold>,
    ) -> Result<f64, Error> {
        let grid = self.state.geometry();
        let (n, h, origin) = (grid.counts(), grid.spacing(), grid.origin());
        let periodic = self.state.periodic;
        let middle: Point = std::array::from_fn(|j| if j == d { 0. } else { 0.5 });
        let place: Point = match &self.state.stretch {
            None => std::array::from_fn(|j| (point[j] - origin[j]) / h[j] - middle[j]),
            Some(stretch) => std::array::from_fn(|j| stretch.place(j, point[j], j != d)),
        };
        let mut sum = 0.;
        'corners: for corner in 0..8 {
            let mut part = 1.;
            let mut p = [0; 3];
            let mut shift = [0.; 3];
            for j in 0..3 {
                let low = place[j].floor();
                let up = f64::from(corner >> j & 1);
                part *= 1. - (place[j] - low - up).abs();
                let at = low + up;
                let len = n[j] as f64;
                let end = if j == d { len } else { len - 1. };
                let inside = if periodic.0[j] {
                    at.rem_euclid(len)
                } else {
                    at
                };
                if !(0. ..=end).contains(&inside) {
                    continue 'corners;
                }
                shift[j] = (at - inside) * h[j];
                p[j] = inside as usize;
            }
            let axis = Axis::ALL[d];
            let mass = carried_mass(self.state, axis, p)?;
            if part <= 0. || mass <= 0. {
                continue;
            }
            let index = grid.face_unchecked(axis, p);
            let (first, faces) = &self.faces[d];
            let position: Point = match faces.binary_search(&index) {
                Ok(i) => self.sites[first + i].position,
                Err(_) => self.state.face_middle_m(axis, p),
            };
            let position = std::array::from_fn(|j| position[j] + shift[j]);
            let offset = std::array::from_fn(|j| position[j] - center[j]);
            let distance = dot(normal, offset);
            // The other side of a thin plate.
            if distance <= 0. {
                continue;
            }
            let weight = part * mass;
            sum += weight * distance;
            holds.push(Hold {
                axis: d,
                index,
                position,
                weight,
            });
        }
        Ok(sum)
    }

    /// Add the forces, losses and loads of all layers.
    pub(super) fn add_layers(&self, ws: &mut Workspace) -> Result<(), Error> {
        let center = self.cut.solid_centroid_m();
        for layer in &self.layers {
            let patch = &self.patches[layer.patch];
            let force = layer.slip.map(|speed| layer.stiffness * speed);
            let loss = dot(force, layer.slip);
            ws.dissipation = checked(ws.dissipation + loss)?;
            let mut scale = 0.;
            for hold in &layer.holds {
                let (d, force) = (hold.axis, force[hold.axis] * hold.weight);
                let entry = &mut ws.ku[d][hold.index];
                *entry = checked(*entry + force)?;
                let speed = self.state.velocity[d][hold.index];
                let wall = self.wall_speed(Some(patch.body), d, hold.position)?;
                scale += hold.weight * (speed.abs() + wall.abs());
                // The projection onto the wall adds up to √3 per row.
                let mass = carried_mass(self.state, Axis::ALL[d], self.face(d, hold.index))?;
                let bound = &mut ws.row_bound[d][hold.index];
                *bound = upper(*bound + 2. * layer.stiffness * hold.weight / mass)?;
                ws.prescribed_power = checked(ws.prescribed_power - force * wall)?;
                let arm = std::array::from_fn(|j| hold.position[j] - center[j]);
                for load in [&mut ws.wall_reaction, &mut ws.body_reactions[patch.body]] {
                    load.apply_with(Axis::ALL[d], force, arm, finite, finite_product)?;
                }
            }
            ws.strain_work_scale = upper(ws.strain_work_scale + layer.stiffness * scale * scale)?;
            ws.cut_shear_totals.add(
                self.state,
                &patch.wall,
                patch.fraction,
                patch.area,
                force,
                None,
            );
        }
        Ok(())
    }

    fn face(&self, d: usize, index: usize) -> [usize; 3] {
        let [nx, ny, _] = self.state.geometry().face_counts(Axis::ALL[d]);
        [index % nx, index / nx % ny, index / (nx * ny)]
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{H, MU, REST, RHO, parts, tilted};
    use super::super::{Marks, Near};
    use super::*;
    use crate::voxel_material::moving::Walls;

    #[test]
    fn friction_does_not_depend_on_the_angle_of_the_wall() {
        for angle in [0_f64, 0.3, 0.6, 0.25 * std::f64::consts::PI, 1.2] {
            for turn in [0_f64, 0.7, 1.6] {
                // Water that slides along the plate at an angle to its edges.
                let (sin, cos) = angle.sin_cos();
                let speed = 1.5e4 * MU / RHO / H;
                let [a, b] = [speed * turn.cos(), speed * turn.sin()];
                let flow = [a * cos, a * sin, b];
                let (mut state, normal) = tilted(angle);
                for (d, speeds) in state.velocity.iter_mut().enumerate() {
                    speeds.fill(flow[d]);
                }
                let cut = state.cut_cell_geometry().unwrap();
                let marks = Marks::new(cut).unwrap();
                let parts = parts(&state);
                let near =
                    Near::new(&state, cut, Walls(&[REST]), parts.as_ref(), &marks, true).unwrap();
                let mut count = 0;
                for layer in &near.layers {
                    let patch = &near.patches[layer.patch];
                    if dot(patch.normal, normal) < 0.999 {
                        continue;
                    }
                    count += 1;
                    let away = (0..3).map(|d| {
                        let holds = layer.holds.iter().filter(|hold| hold.axis == d);
                        let offset = holds.map(|hold| {
                            let from: Point = std::array::from_fn(|j| {
                                hold.position[j] - patch.wall.centroid_m[j]
                            });
                            hold.weight * dot(from, normal)
                        });
                        0.5 * (1. - normal[d] * normal[d]) * offset.sum::<f64>()
                    });
                    let away = away.sum::<f64>();
                    assert!((0.7..1.4).contains(&(away / H)), "{}", away / H);
                    for (slip, flow) in layer.slip.iter().zip(flow) {
                        let share = layer.stiffness * slip / patch.area;
                        let nu = MU / RHO;
                        let factor = wall_law::factor(speed * away / nu);
                        let expected = MU * flow / away * factor;
                        assert!(
                            (share - expected).abs() < 1e-9 * speed,
                            "{share} {expected}"
                        );
                    }
                }
                assert!(count > 10, "{count}");
            }
        }
    }
}
