//! Wall-normal finite volumes on independent tangential MAC columns.
//! The plate controls and the three-dimensional operator share the spatial discretization.
#[cfg(test)]
use super::planar::strip::{Column, columns};
use super::{Axis, VoxelMaterialState as State};
use super::{VoxelMaterialError as Error, checked};

mod partition;
use partition::{Partition, partition};

// N-1 partitioned tangential dual volumes and one ordinary neighbour.
// Everything below is per unit wall area. The outer neighbour takes the
// opposite interface impulse in the same solve, not a prescribed speed.
struct Layer<const N: usize> {
    parent: usize,
    width: f64,
    // Distance from previous centre (wall for the first layer).
    distance: f64,
    // Interpolate d(u_normal)/d(tangent) from the coarse interfaces.
    // The first entry is the fixed value at the stationary wall.
    transverse: [f64; N],
    deviation: f64,
    // Thomas elimination scratch.
    upper: f64,
    upper_im: f64,
    speed_im: f64,
    speed: f64,
}

struct Strip<const N: usize> {
    layers: Vec<Layer<N>>,
    depth: [f64; N],
    rho: f64,
    mu: f64,
}

struct Advance<const N: usize> {
    means: [f64; N],
    impulse: f64,
    // Conjugate impulses for the transverse strain samples. Multiply by
    // the transpose of the signed difference used for each sample.
    transverse: [f64; N],
    dissipation: f64,
    damping: f64,
    // Radau body-force work and its sum of absolute contributions (J/m²).
    source_work: f64,
    source_scale: f64,
    work: crate::voxel_material::viscosity::WorkRoundoff,
}

impl<const N: usize> Strip<N> {
    #[cfg(test)]
    fn new(column: &Column<N>, area: f64, rho: f64, mu: f64, split: usize) -> Self {
        assert!((1..=32).contains(&split) && area > 0. && rho > 0. && mu > 0.);
        let mut strip = Self {
            layers: Vec::with_capacity((N - 1) * split + 1),
            depth: [0.; N],
            rho,
            mu,
        };
        strip
            .reset(partition(column.mass_kg, area * rho, column.wet, split, None).unwrap())
            .unwrap();
        strip
    }

    fn reset(&mut self, parents: [Partition; N]) -> Result<(), Error> {
        self.depth = parents.map(|p| p.depth);
        let layers = &mut self.layers;
        layers.clear();
        if layers.capacity() < parents.iter().map(|p| p.len()).sum() {
            return Err(Error::CapacityOverflow);
        }
        let mut previous = 0.;
        for (parent, part) in parents.into_iter().enumerate() {
            for i in 0..part.len() {
                let (width, r) = part.layer(i);
                let mut transverse = [0.; N];
                transverse[parent] = 1. - r;
                if parent + 1 < N {
                    transverse[parent + 1] = r;
                }
                layers.push(Layer {
                    parent,
                    width,
                    distance: 0.5 * (width + previous),
                    transverse,
                    deviation: 0.,
                    upper: 0.,
                    upper_im: 0.,
                    speed_im: 0.,
                    speed: 0.,
                });
                previous = width;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn shear(&self, first: f64) -> f64 {
        self.mu * (first + self.layers[0].deviation) / self.layers[0].distance
    }

    // Keep only zero-mean deviations between steps. A new MAC velocity
    // translates the whole corresponding profile by exactly its increment.
    fn restrict(&mut self) -> [f64; N] {
        let mut means = [0.; N];
        for l in &self.layers {
            means[l.parent] += l.width * l.speed;
        }
        for (mean, depth) in means.iter_mut().zip(self.depth) {
            *mean /= depth;
        }
        for l in &mut self.layers {
            l.deviation = l.speed - means[l.parent];
        }
        means
    }

    // delta is the velocity increment from pressure and all remaining
    // explicit rows. The inputs share precisely the masses split above.
    // Solve for the stage v = (1-theta) u_old + theta u_new. Each internal
    // flux has opposite signs in the two adjacent equations.
    #[cfg(test)]
    fn advance(
        &mut self,
        old: [f64; N],
        delta: [f64; N],
        cross: [f64; N],
        dt: f64,
        theta: f64,
    ) -> Result<Advance<N>, Error> {
        let factor = super::multiply(super::multiply(self.mu, theta)?, dt)?;
        let mut next = 0.;
        let mut previous = (0., 0.);
        let strain = |l: &Layer<N>| dot(l.transverse, cross);
        for i in 0..self.layers.len() {
            let (right, cr) = self
                .layers
                .get(i + 1)
                .map_or((0., 0.), |l| (factor / l.distance, strain(l)));
            let l = &mut self.layers[i];
            let left = factor / l.distance;
            let mass = self.rho * l.width;
            let rhs = mass * (old[l.parent] + l.deviation + theta * delta[l.parent])
                + factor * (cr - strain(l));
            let pivot = mass + right + left * (1. - previous.0);
            if !pivot.is_normal() || pivot <= 0. {
                return Err(Error::ArithmeticFailure);
            }
            l.upper = right / pivot;
            l.speed = (rhs + left * previous.1) / pivot;
            previous = (l.upper, l.speed);
        }
        for l in self.layers.iter_mut().rev() {
            l.speed += l.upper * next;
            next = l.speed;
        }
        let mut result = Advance {
            means: [0.; N],
            impulse: dt * self.mu * next / self.layers[0].distance,
            transverse: [0.; N],
            dissipation: 0.,
            damping: 0.,
            source_work: 0.,
            source_scale: 0.,
            work: Default::default(),
        };
        let mut left = 0.;
        for l in &mut self.layers {
            let gradient = (l.speed - left) / l.distance + strain(l);
            let integrated = dt * self.mu * l.distance * gradient;
            result.dissipation += gradient * integrated;
            for (j, w) in result.transverse.iter_mut().zip(l.transverse) {
                *j += w * integrated;
            }
            left = l.speed;
            let before = old[l.parent] + l.deviation;
            let change = (l.speed - before) / theta;
            result.damping += (theta - 0.5) * self.rho * l.width * change * change;
            l.speed = before + change;
        }
        result.means = self.restrict();
        checked(result.dissipation)?;
        checked(result.damping)?;
        checked(result.impulse)?;
        for value in result.means.into_iter().chain(result.transverse) {
            checked(value)?;
        }
        Ok(result)
    }
}

fn first_count(wet: f64, split: usize) -> usize {
    (wet * split as f64).round().clamp(1., split as f64) as usize
}

fn dot<const N: usize>(a: [f64; N], b: [f64; N]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod plate;
mod radau;
#[cfg(test)]
mod scatter;
pub(in crate::voxel_material) mod solver;
