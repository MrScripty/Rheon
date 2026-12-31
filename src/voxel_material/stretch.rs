//! Voxels that grow towards the outer walls of a tank.
//!
//! A core of equal voxels holds the bodies. Outside of it every layer is
//! wider than the last one by a constant ratio. The cut geometry only knows a
//! lattice of equal voxels that agrees with the world inside the core. All
//! other voxels are free of solids, so their real sizes enter as factors on
//! volumes, areas and distances. Every factor is one in the core.
use super::{VoxelMaterialError as Error, VoxelMaterialState as State};
use crate::{Axis, CutCellGeometry, GridGeometry};
use std::sync::Arc;

type Point = [f64; 3];
type Cell = [usize; 3];

/// Layers of the core that must stay free of solids beside wider voxels.
const CLEARANCE: f64 = 3.;
/// Neighbors differ by less than this, so all rules for equal voxels hold up.
const MAX_GROWTH: f64 = 1.5;
/// Longest edge of a voxel in the core over the shortest one.
const MAX_RATIO: f64 = 8. * (1. + 1e-9);

/// Factors on the sizes of the lattice.
#[derive(Debug, PartialEq)]
pub(crate) struct Stretch {
    /// Width of each layer.
    width: [Vec<f64>; 3],
    /// Distance between the voxel centres on both sides of a face. At an end
    /// it is the width of the last voxel.
    gap: [Vec<f64>; 3],
    /// Position of each layer of faces in m.
    planes: [Vec<f64>; 3],
    /// First and end layer of the core.
    core: [[usize; 2]; 3],
}

/// A core of equal voxels in a larger box. See [Self::new].
#[derive(Debug, Clone, PartialEq)]
pub struct StretchedGrid {
    lattice: GridGeometry,
    stretch: Arc<Stretch>,
}

/// Widths, outwards, of the fewest layers that fill `distance` and grow by a
/// constant ratio of at most `growth`. All in units of the core spacing.
fn layers(distance: f64, growth: f64) -> Result<Vec<f64>, Error> {
    if distance.abs() < 1e-9 {
        return Ok(Vec::new());
    }
    let filled = |ratio: f64, n: usize| (1..=n).map(|k| ratio.powi(k as i32)).sum::<f64>();
    let n = (1..=1000)
        .find(|&n| filled(growth, n) >= distance * (1. - 1e-12))
        .ok_or(Error::InvalidSettings)?;
    let [mut low, mut high] = [1. / growth, growth];
    if filled(low, n) > distance {
        // Too close for one layer.
        return Err(Error::InvalidSettings);
    }
    for _ in 0..100 {
        let ratio = 0.5 * (low + high);
        if filled(ratio, n) < distance {
            low = ratio;
        } else {
            high = ratio;
        }
    }
    let ratio = 0.5 * (low + high);
    let widths = (1..=n).map(|k| ratio.powi(k as i32)).collect::<Vec<_>>();
    let scale = distance / widths.iter().sum::<f64>();
    Ok(widths.into_iter().map(|w| w * scale).collect())
}

impl StretchedGrid {
    /// Fill the box `domain` with voxels. Those in the box `core` are cubes
    /// with edges of `spacing_m`. Outside of it each layer is wider than the
    /// one before by up to the factor `growth`, from above 1 to 1.5. Both
    /// boxes hold the low and high end of each axis in m. The core measures a
    /// whole number of voxels and may reach the ends of the domain.
    ///
    /// A ratio of 1.1 costs little accuracy. The flow outside of the core is
    /// resolved more coarsely, so keep wakes and surfaces of interest inside.
    pub fn new(
        spacing_m: f64,
        core: [[f64; 2]; 3],
        domain: [[f64; 2]; 3],
        growth: f64,
    ) -> Result<Self, Error> {
        Self::with_spacing([spacing_m; 3], core, domain, growth)
    }

    /// The same with a spacing for each axis, up to a ratio of 8. The flow along
    /// a wing or a blade changes slowly, so voxels can be longer in that
    /// direction.
    pub fn with_spacing(
        spacing_m: [f64; 3],
        core: [[f64; 2]; 3],
        domain: [[f64; 2]; 3],
        growth: f64,
    ) -> Result<Self, Error> {
        let largest = spacing_m.into_iter().fold(0., f64::max);
        let sound = spacing_m
            .iter()
            .all(|h| h.is_normal() && *h > 0. && largest <= MAX_RATIO * h)
            && growth > 1.
            && growth <= MAX_GROWTH;
        if !sound || core.iter().chain(&domain).flatten().any(|x| !x.is_finite()) {
            return Err(Error::InvalidSettings);
        }
        let mut width: [Vec<f64>; 3] = Default::default();
        let mut range = [[0; 2]; 3];
        let mut origin = [0.; 3];
        for d in 0..3 {
            let [low, high] = core[d];
            let spacing_m = spacing_m[d];
            let cells = ((high - low) / spacing_m).round();
            let whole = ((high - low) / spacing_m - cells).abs() < 1e-6;
            if !whole || !(1. ..=1e4).contains(&cells) {
                return Err(Error::InvalidSettings);
            }
            let below = (low - domain[d][0]) / spacing_m;
            let above = (domain[d][1] - high) / spacing_m;
            if below < -1e-6 || above < -1e-6 {
                return Err(Error::InvalidSettings);
            }
            let mut widths = layers(below, growth)?;
            widths.reverse();
            range[d][0] = widths.len();
            widths.resize(widths.len() + cells as usize, 1.);
            range[d][1] = widths.len();
            widths.extend(layers(above, growth)?);
            origin[d] = low - range[d][0] as f64 * spacing_m;
            width[d] = widths;
        }
        let counts = [0, 1, 2].map(|d| width[d].len() as u64);
        let lattice =
            GridGeometry::new(counts, spacing_m, origin).map_err(|_| Error::InvalidSettings)?;
        Ok(Self {
            stretch: Arc::new(Stretch::new(&lattice, width, range)),
            lattice,
        })
    }

    /// Voxels per axis.
    pub fn counts(&self) -> [usize; 3] {
        self.lattice.counts()
    }

    pub fn cell_len(&self) -> usize {
        self.lattice.cell_len()
    }

    /// Equal voxels with the same counts. They agree with this grid in the
    /// core only. The indices of voxels and faces are the same.
    pub fn lattice(&self) -> &GridGeometry {
        &self.lattice
    }

    /// Positions of the voxel boundaries along an axis in m.
    pub fn planes_m(&self, axis: Axis) -> &[f64] {
        &self.stretch.planes[axis.index()]
    }

    /// Centre of a voxel, or None outside of the grid.
    pub fn cell_center_m(&self, cell: [usize; 3]) -> Option<[f64; 3]> {
        self.lattice.cell_index(cell)?;
        Some([0, 1, 2].map(|d| self.stretch.middle(d, cell[d])))
    }

    /// Centre of a voxel face, or None outside of the grid.
    pub fn face_center_m(&self, axis: Axis, face: [usize; 3]) -> Option<[f64; 3]> {
        self.lattice.face_index(axis, face)?;
        Some([0, 1, 2].map(|d| {
            if d == axis.index() {
                self.stretch.planes[d][face[d]]
            } else {
                self.stretch.middle(d, face[d])
            }
        }))
    }

    /// Volume of a voxel, or None outside of the grid.
    pub fn cell_volume_m3(&self, cell: [usize; 3]) -> Option<f64> {
        self.lattice.cell_index(cell)?;
        Some(self.lattice.cell_volume() * self.stretch.size(cell))
    }

    pub(super) fn stretch(&self) -> Arc<Stretch> {
        self.stretch.clone()
    }
}

impl Stretch {
    /// `width` is 1 for all layers in the range `core`.
    pub fn new(lattice: &GridGeometry, width: [Vec<f64>; 3], core: [[usize; 2]; 3]) -> Self {
        let gap = width.each_ref().map(|w| {
            let n = w.len();
            let mut gap = vec![w[0]; n + 1];
            for i in 1..n {
                gap[i] = 0.5 * w[i - 1] + 0.5 * w[i];
            }
            gap[n] = w[n - 1];
            gap
        });
        let [x, y, z] = [0, 1, 2].map(|d| {
            let [first, end] = core[d];
            let h = lattice.spacing()[d];
            // The core agrees with the lattice in every bit.
            let mut plane = (0..=width[d].len())
                .map(|i| lattice.origin()[d] + i as f64 * h)
                .collect::<Vec<_>>();
            for i in (0..first).rev() {
                plane[i] = plane[i + 1] - width[d][i] * h;
            }
            for i in end..width[d].len() {
                plane[i + 1] = plane[i] + width[d][i] * h;
            }
            plane
        });
        Self {
            width,
            gap,
            planes: [x, y, z],
            core,
        }
    }

    fn middle(&self, d: usize, i: usize) -> f64 {
        0.5 * self.planes[d][i] + 0.5 * self.planes[d][i + 1]
    }

    /// Position of a layer of faces in m.
    pub fn plane(&self, d: usize, i: usize) -> f64 {
        self.planes[d][i]
    }

    /// Volume of a voxel.
    pub fn size(&self, p: Cell) -> f64 {
        self.width[0][p[0]] * self.width[1][p[1]] * self.width[2][p[2]]
    }

    pub fn width(&self, d: usize, i: usize) -> f64 {
        self.width[d][i]
    }

    pub fn gap(&self, d: usize, i: usize) -> f64 {
        self.gap[d][i]
    }

    pub fn widths(&self, d: usize) -> &[f64] {
        &self.width[d]
    }

    pub fn gaps(&self, d: usize) -> &[f64] {
        &self.gap[d]
    }

    /// Area of a face across `d`.
    pub fn area(&self, d: usize, p: Cell) -> f64 {
        let [a, b] = [(d + 1) % 3, (d + 2) % 3];
        self.width[a][p[a]] * self.width[b][p[b]]
    }

    /// Volume between the centres on both sides of a face.
    pub fn dual(&self, d: usize, p: Cell) -> f64 {
        self.gap[d][p[d]] * self.area(d, p)
    }

    /// [Self::area] of the faces of a row from `p` on.
    pub fn areas(&self, d: usize, p: Cell, out: &mut [f64]) {
        if d == 0 {
            return out.fill(self.area(d, p));
        }
        let side = self.width[3 - d][p[3 - d]];
        for (area, width) in out.iter_mut().zip(&self.width[0][p[0]..]) {
            *area = side * width;
        }
    }

    /// [Self::dual] of the faces of a row from `p` on.
    pub fn duals(&self, d: usize, p: Cell, out: &mut [f64]) {
        self.areas(d, p, out);
        if d == 0 {
            for (dual, gap) in out.iter_mut().zip(&self.gap[0][p[0]..]) {
                *dual *= gap;
            }
        } else {
            let gap = self.gap[d][p[d]];
            out.iter_mut().for_each(|dual| *dual *= gap);
        }
    }

    /// Number of core voxels with the same volume as the domain.
    pub fn total(&self) -> f64 {
        let sum = |d: usize| self.width[d].iter().sum::<f64>();
        sum(0) * sum(1) * sum(2)
    }

    pub fn in_core(&self, p: Cell) -> bool {
        (0..3).all(|d| (self.core[d][0]..self.core[d][1]).contains(&p[d]))
    }

    /// The plane `normal` · x = `offset` as seen by a voxel outside of the core
    /// that takes its place in the lattice for the real one.
    pub fn plane_in_lattice(
        &self,
        grid: &GridGeometry,
        p: Cell,
        (normal, offset): (Point, f64),
    ) -> Option<(Point, f64)> {
        if self.in_core(p) {
            return None;
        }
        let mut shifted = offset;
        for d in 0..3 {
            let low = grid.origin()[d] + p[d] as f64 * grid.spacing()[d];
            shifted -= normal[d] * (self.planes[d][p[d]] - self.width[d][p[d]] * low);
        }
        Some(([0, 1, 2].map(|d| normal[d] * self.width[d][p[d]]), shifted))
    }

    /// Whether every solid keeps its distance to wider voxels.
    pub fn holds(&self, cut: &CutCellGeometry) -> bool {
        let grid = cut.geometry();
        (0..cut.body_count()).all(|id| {
            cut.body_source(id).is_some_and(|mesh| {
                let (low, high): (Point, Point) = mesh.bounds();
                (0..3).all(|d| {
                    let at = |x: f64| (x - grid.origin()[d]) / grid.spacing()[d];
                    let [first, end] = self.core[d];
                    // Beside an outer wall the cut has rules of its own.
                    (first == 0 || at(low[d]) >= first as f64 + CLEARANCE)
                        && (end == grid.counts()[d] || at(high[d]) <= end as f64 - CLEARANCE)
                })
            })
        })
    }
}

impl State {
    /// Volume of a voxel in units of the lattice.
    pub(crate) fn size(&self, p: Cell) -> f64 {
        self.stretch.as_ref().map_or(1., |s| s.size(p))
    }

    /// Position of a plane between two layers, or of an end, in m.
    pub(crate) fn plane_m(&self, d: usize, i: usize) -> f64 {
        self.stretch.as_ref().map_or_else(
            || self.grid.origin()[d] + i as f64 * self.grid.spacing()[d],
            |s| s.plane(d, i),
        )
    }

    /// Position of the middle of a layer in m.
    pub(crate) fn middle_m(&self, d: usize, i: usize) -> f64 {
        0.5 * self.plane_m(d, i) + 0.5 * self.plane_m(d, i + 1)
    }

    /// Centre of a face in m.
    pub(crate) fn face_middle_m(&self, axis: Axis, p: Cell) -> Point {
        std::array::from_fn(|d| {
            if d == axis.index() {
                self.plane_m(d, p[d])
            } else {
                self.middle_m(d, p[d])
            }
        })
    }

    /// Share of the low voxel in the distance across a face.
    pub(crate) fn low_share(&self, d: usize, low: usize, high: usize) -> f64 {
        self.stretch.as_ref().map_or(0.5, |s| {
            let [a, b] = [s.width(d, low), s.width(d, high)];
            a / (a + b)
        })
    }

    /// Volume of the domain in m³, including solids.
    pub(crate) fn domain_volume(&self) -> f64 {
        let cells = self
            .stretch
            .as_ref()
            .map_or(self.grid.cell_len() as f64, |s| s.total());
        self.grid.cell_volume() * cells
    }

    /// Turn fluxes per lattice area into speeds. The pressure solver works on
    /// the lattice, where only the densities and these speeds carry the sizes.
    pub(crate) fn unscale(&self, velocity: &mut [Vec<f64>; 3]) {
        let Some(stretch) = &self.stretch else {
            return;
        };
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = self.grid.face_counts(axis);
            let result = crate::parallel::try_for_each_chunk_mut(
                &mut velocity[d],
                crate::observation::CalculationStage::FieldUpdate,
                2048,
                |start, speeds| {
                    crate::parallel::for_each_row_mut(speeds, start, dims, |_, p, speeds| {
                        let mut areas = [0.; 64];
                        for (part, speeds) in speeds.chunks_mut(areas.len()).enumerate() {
                            let p = [p[0] + part * areas.len(), p[1], p[2]];
                            let areas = &mut areas[..speeds.len()];
                            stretch.areas(d, p, areas);
                            for (u, area) in speeds.iter_mut().zip(areas) {
                                *u /= *area;
                            }
                        }
                        Ok::<_, std::convert::Infallible>(())
                    })
                },
            );
            match result {
                Ok(()) => (),
                Err(never) => match never {},
            }
            // Scaling back can change the last bit of a prescribed speed.
            for side in [0, 1] {
                let open = self.open.0[d][side];
                if open.and_then(|face| face.prescribed_speed(side)).is_none() {
                    continue;
                }
                let n = self.grid.counts();
                let [a, b] = [(d + 1) % 3, (d + 2) % 3];
                for i in 0..n[a] * n[b] {
                    let mut p = [0; 3];
                    [p[d], p[a], p[b]] = [side * n[d], i % n[a], i / n[a]];
                    let face = self.grid.face_unchecked(axis, p);
                    velocity[d][face] = self.velocity[d][face];
                }
            }
        }
    }
}

/// Widths that grow in the given number of layers at each end.
#[cfg(test)]
pub(crate) fn sample(lattice: &GridGeometry, wide: [[usize; 2]; 3]) -> Arc<Stretch> {
    let counts = lattice.counts();
    let core = [0, 1, 2].map(|d| [wide[d][0], counts[d] - wide[d][1]]);
    let width = [0, 1, 2].map(|d| {
        let away = |i: usize| core[d][0].saturating_sub(i) + (i + 1).saturating_sub(core[d][1]);
        (0..counts[d])
            .map(|i| 1.2_f64.powi(away(i) as i32))
            .collect()
    });
    Arc::new(Stretch::new(lattice, width, core))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_fill_the_box_and_grow_steadily() {
        let grid = StretchedGrid::new(
            0.125,
            [[0., 2.], [1., 2.], [0., 1.]],
            [[-3., 9.], [1., 7.5], [0., 1.]],
            1.2,
        )
        .unwrap();
        let mut volume = 1.;
        for axis in Axis::ALL {
            let planes = grid.planes_m(axis);
            assert_eq!(planes.len(), grid.counts()[axis.index()] + 1);
            let widths = planes.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
            for pair in widths.windows(2) {
                let ratio = pair[1] / pair[0];
                assert!(ratio < 1.2001 && ratio > 1. / 1.2001, "{ratio}");
            }
            volume *= planes[planes.len() - 1] - planes[0];
        }
        assert!((volume - 12. * 6.5).abs() < 1e-9);
        assert!((grid.planes_m(Axis::X)[0] + 3.).abs() < 1e-12);
        let cells = grid.lattice();
        let sum = (0..grid.cell_len())
            .map(|i| {
                let p = super::super::coordinate(cells, i);
                grid.cell_volume_m3(p).unwrap()
            })
            .sum::<f64>();
        assert!((sum - volume).abs() < 1e-9);
        // The core agrees with the lattice in every bit.
        for i in 0..grid.cell_len() {
            let p = super::super::coordinate(cells, i);
            if grid.stretch.in_core(p) {
                let face = cells.face_position(Axis::X, p).unwrap()[0];
                assert_eq!(grid.planes_m(Axis::X)[p[0]], face);
            }
        }
    }

    #[test]
    fn a_grid_without_wider_layers_has_only_unit_factors() {
        let whole = [[0., 1.]; 3];
        let grid = StretchedGrid::new(0.25, whole, whole, 1.1).unwrap();
        assert_eq!(grid.counts(), [4; 3]);
        assert_eq!(grid.stretch.total(), 64.);
        let widths = (0..3).flat_map(|d| grid.stretch.widths(d));
        assert!(widths.copied().all(|w| w == 1.));
    }

    #[test]
    fn unusable_boxes_are_rejected() {
        let core = [[0., 1.]; 3];
        for (h, domain, growth) in [
            (0.3, [[0., 1.]; 3], 1.1),
            (0.25, [[0.5, 1.]; 3], 1.1),
            (0.25, [[-0.1, 1.]; 3], 1.1),
            (0.25, [[-3., 1.]; 3], 1.),
            (0.25, [[-3., 1.]; 3], 1.6),
            (f64::NAN, [[-3., 1.]; 3], 1.1),
        ] {
            assert!(StretchedGrid::new(h, core, domain, growth).is_err());
        }
    }
}
