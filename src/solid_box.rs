//! A full-cell rectangular obstruction in the connected voxel fluid domain.
use crate::{Axis, GridGeometry, ObstacleError, TriangleSurface};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolidBox {
    lower: [usize; 3],
    upper: [usize; 3],
}

impl SolidBox {
    // Only FloorBlock can carry this shape. It has one dry panel at Y−,
    // unlike the through-periodic box that shares its indexing routines.
    pub(crate) fn on_floor(
        grid: &GridGeometry,
        lower: [usize; 3],
        upper: [usize; 3],
    ) -> Option<Self> {
        (lower[1] == 0
            && lower[0] > 0
            && lower[2] > 0
            && (0..3).all(|d| lower[d] < upper[d] && upper[d] < grid.counts()[d]))
        .then_some(Self { lower, upper })
    }

    /// Bounds are grid plane indices. Solid cells occupy `[lower, upper)`.
    pub fn new(
        grid: &GridGeometry,
        lower: [usize; 3],
        upper: [usize; 3],
    ) -> Result<Self, ObstacleError> {
        Self::new_with_periodic_axes(grid, lower, upper, [false; 3])
    }

    /// Permit the box to occupy a full periodic extent along one axis.
    /// The other two axes require an outer layer of fluid on both sides.
    pub fn new_with_periodic_axes(
        grid: &GridGeometry,
        lower: [usize; 3],
        upper: [usize; 3],
        periodic_axes: [bool; 3],
    ) -> Result<Self, ObstacleError> {
        let solid = Self { lower, upper };
        if !solid.fits(grid, periodic_axes) {
            return Err(ObstacleError::CellAlignedSolidBounds);
        }
        Ok(solid)
    }

    /// Use an existing closed axis-aligned box mesh when its planes coincide
    /// with grid faces to floating-point precision.
    pub fn from_surface(
        grid: &GridGeometry,
        mesh: &TriangleSurface,
    ) -> Result<Self, ObstacleError> {
        let (lo, hi) = crate::static_obstacle::admit_box(mesh)?;
        let origin = grid.origin();
        let spacing = grid.spacing();
        let mut lower = [0; 3];
        let mut upper = [0; 3];
        for d in 0..3 {
            for (world, index) in [(lo[d], &mut lower[d]), (hi[d], &mut upper[d])] {
                let plane = ((world - origin[d]) / spacing[d]).round();
                if !(1.0..grid.counts()[d] as f64).contains(&plane) {
                    return Err(ObstacleError::CellAlignedSolidBounds);
                }
                let coordinate = origin[d] + plane * spacing[d];
                let tolerance = 4.0 * f64::EPSILON * (world.abs() + coordinate.abs() + spacing[d]);
                if (world - coordinate).abs() > tolerance || tolerance >= 0.125 * spacing[d] {
                    return Err(ObstacleError::CellAlignedSolidBounds);
                }
                *index = plane as usize;
            }
        }
        Self::new(grid, lower, upper)
    }

    pub(crate) fn fits(self, grid: &GridGeometry, periodic_axes: [bool; 3]) -> bool {
        let counts = grid.counts();
        // With two spanned axes a box could separate the fluid into
        // components. The rectangular flux tree requires a path around it.
        if self.lower.into_iter().filter(|&lo| lo == 0).count() > 1 {
            return false;
        }
        (0..3).all(|d| {
            if self.lower[d] == 0 {
                periodic_axes[d] && self.upper[d] == counts[d]
            } else {
                self.lower[d] < self.upper[d] && self.upper[d] < counts[d]
            }
        })
    }

    /// The axis on which the solid continues across both periodic faces.
    pub fn spanning_axis(self) -> Option<Axis> {
        Axis::ALL
            .into_iter()
            .find(|axis| self.lower[axis.index()] == 0)
    }

    pub fn bounds(self) -> ([usize; 3], [usize; 3]) {
        (self.lower, self.upper)
    }

    pub fn contains_cell(self, cell: [usize; 3]) -> bool {
        (0..3).all(|d| (self.lower[d]..self.upper[d]).contains(&cell[d]))
    }

    pub(crate) fn cells(self) -> impl Iterator<Item = [usize; 3]> {
        indices(self.lower, self.upper)
    }

    pub(crate) fn blocked_faces(self, axis: Axis) -> impl Iterator<Item = [usize; 3]> {
        let mut hi = self.upper;
        hi[axis.index()] += 1;
        indices(self.lower, hi)
    }

    pub fn blocks_face(self, axis: Axis, face: [usize; 3]) -> bool {
        let normal = axis.index();
        (0..3).all(|d| (self.lower[d]..self.upper[d] + usize::from(d == normal)).contains(&face[d]))
    }

    pub(crate) fn center(self, grid: &GridGeometry) -> [f64; 3] {
        std::array::from_fn(|d| {
            grid.origin()[d] + 0.5 * (self.lower[d] + self.upper[d]) as f64 * grid.spacing()[d]
        })
    }

    pub(crate) fn panels<E>(
        self,
        on_floor: bool,
        mut visit: impl FnMut(Axis, bool, [usize; 3], [usize; 3]) -> Result<(), E>,
    ) -> Result<(), E> {
        for axis in Axis::ALL {
            let d = axis.index();
            if self.lower[d] == 0 && !on_floor {
                continue;
            }
            let a = (d + 1) % 3;
            let b = (d + 2) % 3;
            for high in [false, true] {
                if !high && self.lower[d] == 0 {
                    continue;
                }
                for j in self.lower[b]..self.upper[b] {
                    for i in self.lower[a]..self.upper[a] {
                        let mut face = [0; 3];
                        face[d] = if high { self.upper[d] } else { self.lower[d] };
                        face[a] = i;
                        face[b] = j;
                        let mut fluid = face;
                        fluid[d] -= usize::from(!high);
                        visit(axis, high, face, fluid)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn indices(lo: [usize; 3], hi: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (lo[2]..hi[2])
        .flat_map(move |z| (lo[1]..hi[1]).flat_map(move |y| (lo[0]..hi[0]).map(move |x| [x, y, z])))
}
