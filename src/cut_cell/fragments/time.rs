//! Integrate actual wet face openings during an upright rigid motion.
mod events;
mod integrate;
mod phase;
use super::{
    Axis, Bounds, CutCellGeometry, Error, FragmentGeometry, GridGeometry, Point, ROUND, Rectangle,
    Result,
};
use crate::cut_cell::coordinate;
use std::array;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SweptAperture {
    /// Time-averaged open area in square metres.
    pub area_m2: f64,
    /// Mean world position weighted by open area and time.
    pub centroid_m: Point,
    /// Mean fraction of the step, weighted by open area. For simultaneous
    /// translation and rotation evaluate rigid speed at the centroid with
    /// the pivot translated by this fraction of the total displacement.
    pub time_fraction: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct ApertureSweep {
    // The projected state already holds this immutable cut throughout the
    // sweep. Share its payload instead of copying all grid strides here.
    source: CutCellGeometry,
    start: Rectangle,
    finish: Rectangle,
    pivot_m: Point,
    displacement_m: Point,
    angle_rad: f64,
    swept: Bounds,
    support: [[f64; 3]; 4],
    drift: f64,
}

enum Footprint {
    Outside,
    Inside,
    Uncertain,
}

#[derive(Clone, Copy)]
struct Embedded {
    cell: usize,
    axis: Axis,
    part: usize,
}

#[derive(Clone, Copy)]
struct Window {
    p: [usize; 3],
    axis: Axis,
    at: f64,
    bounds: Bounds,
    embedded: [Option<Embedded>; 2],
}

impl ApertureSweep {
    fn grid(&self) -> &GridGeometry {
        self.source.geometry()
    }

    /// Constant translation and right-handed rotation around Y through a
    /// translating pivot. Displacements and angle cover the entire step.
    pub(crate) fn new(
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        pivot_m: Point,
        displacement_m: Point,
        angle_rad: f64,
    ) -> Result<Self> {
        if old.geometry() != next.geometry() {
            return Err(Error::UnsupportedGrid);
        }
        if pivot_m
            .iter()
            .chain(&displacement_m)
            .any(|v| !v.is_finite())
            || !angle_rad.is_finite()
        {
            return Err(Error::InsufficientPrecision);
        }
        let mut sweep = Self {
            source: old.clone(),
            start: old.fragments().rectangle()?,
            finish: next.fragments().rectangle()?,
            pivot_m,
            displacement_m,
            angle_rad,
            swept: Bounds::CELL,
            support: [[0.; 3]; 4],
            drift: 0.,
        };
        let check = sweep.rectangle(1.);
        let close = |a: f64, b: f64| (a - b).abs() <= 16. * ROUND;
        if !check
            .y
            .into_iter()
            .zip(sweep.finish.y)
            .all(|(a, b)| close(a, b))
            || !check
                .corners
                .into_iter()
                .flatten()
                .zip(sweep.finish.corners.into_iter().flatten())
                .all(|(a, b)| close(a, b))
        {
            return Err(Error::InvalidShell);
        }
        // A corner's second time derivative is bounded by angle² times
        // its radius. Pad both endpoint boxes by the maximum chord error.
        let h = sweep.grid().spacing();
        let origin = sweep.grid().origin();
        let radius = sweep
            .start
            .corners
            .into_iter()
            .map(|[x, z]| {
                (origin[0] + x * h[0] - pivot_m[0]).hypot(origin[2] + z * h[2] - pivot_m[2])
            })
            .fold(0f64, f64::max);
        for (k, d) in [0, 2].into_iter().enumerate() {
            let pad = (radius * angle_rad * angle_rad * 0.125) / h[d] + 16. * ROUND;
            if !pad.is_finite() {
                return Err(Error::InsufficientPrecision);
            }
            let xs = sweep
                .start
                .corners
                .iter()
                .chain(&sweep.finish.corners)
                .map(|p| p[k]);
            sweep.swept.lo[d] = xs.clone().fold(f64::INFINITY, f64::min) - pad;
            sweep.swept.hi[d] = xs.fold(f64::NEG_INFINITY, f64::max) + pad;
        }
        sweep.swept.lo[1] = sweep.start.y[0].min(sweep.finish.y[0]) - 16. * ROUND;
        sweep.swept.hi[1] = sweep.start.y[1].max(sweep.finish.y[1]) + 16. * ROUND;
        // Every material point travels at most this lattice distance from
        // midstep. The same bound therefore holds for the Hausdorff distance
        // between the convex horizontal cross sections at these two times.
        let travel = displacement_m[0].hypot(displacement_m[2]) + angle_rad.abs() * radius;
        sweep.drift = 0.5 * travel / h[0].min(h[2]) + 64. * ROUND;
        sweep.support = sweep.rectangle(0.5).local([0; 3])?.edges.map(|e| {
            let [x, z] = e.normal;
            [x, z, x * e.a[0] + z * e.a[1]]
        });
        Ok(sweep)
    }

    fn rectangle(&self, s: f64) -> Rectangle {
        let h = self.grid().spacing();
        let origin = self.grid().origin();
        let (sn, cs) = (0.5 * self.angle_rad * s).sin_cos();
        let t = self.displacement_m;
        let corners = self.start.corners.map(|[x, z]| {
            let rx = origin[0] + x * h[0] - self.pivot_m[0];
            let rz = origin[2] + z * h[2] - self.pivot_m[2];
            [
                x + (s * t[0] + 2. * sn * (cs * rz - sn * rx)) / h[0],
                z + (s * t[2] - 2. * sn * (cs * rx + sn * rz)) / h[2],
            ]
        });
        Rectangle {
            corners,
            y: self.start.y.map(|y| y + s * t[1] / h[1]),
        }
    }

    fn cartesian(&self, axis: Axis, face: usize) -> Result<Window> {
        if face >= self.grid().face_len(axis) {
            return Err(Error::UnsupportedGrid);
        }
        Ok(Window {
            p: coordinate(self.grid().face_counts(axis), face),
            axis,
            at: 0.,
            bounds: Bounds::CELL,
            embedded: [None; 2],
        })
    }

    pub(crate) fn face(&self, axis: Axis, face: usize) -> Result<SweptAperture> {
        self.integrate(self.cartesian(axis, face)?)
    }

    fn touches(&self, bounds: Bounds) -> bool {
        (0..3).all(|j| bounds.hi[j] >= self.swept.lo[j] && bounds.lo[j] <= self.swept.hi[j])
    }

    // A separating half-space of the expanded midpoint rectangle excludes
    // contact. Membership in its erosion guarantees coverage at every time.
    fn footprint(&self, b: Bounds) -> Footprint {
        if !self.touches(b) {
            return Footprint::Outside;
        }
        let mut inside = true;
        for [x, z, k] in self.support {
            let [a, c] = [b.lo[0] * x, b.hi[0] * x];
            let [p, q] = [b.lo[2] * z, b.hi[2] * z];
            if a.min(c) + p.min(q) > k + self.drift {
                return Footprint::Outside;
            }
            inside &= a.max(c) + p.max(q) < k - self.drift;
        }
        if inside {
            Footprint::Inside
        } else {
            Footprint::Uncertain
        }
    }

    /// A negative result certifies the full face stays outside the swept
    /// solid, including the arc between its endpoint positions. Invalid
    /// indices go through the ordinary checked integration path.
    pub(crate) fn may_cross(&self, axis: Axis, face: usize) -> bool {
        let Ok(window) = self.cartesian(axis, face) else {
            return true;
        };
        self.touches(window.world_lattice())
    }

    fn check(&self, old: &FragmentGeometry, next: &FragmentGeometry) -> Result<()> {
        if old.geometry() != self.grid()
            || next.geometry() != self.grid()
            || old.cut.fragments().rectangle()? != self.start
            || next.cut.fragments().rectangle()? != self.finish
        {
            return Err(Error::InvalidShell);
        }
        Ok(())
    }

    pub(crate) fn fragment_face(
        &self,
        old: &FragmentGeometry,
        next: &FragmentGeometry,
        index: usize,
    ) -> Result<SweptAperture> {
        self.integrate(self.window(old, next, index)?)
    }

    fn window(
        &self,
        old: &FragmentGeometry,
        next: &FragmentGeometry,
        index: usize,
    ) -> Result<Window> {
        self.check(old, next)?;
        let a = old.faces().get(index).ok_or(Error::UnsupportedGrid)?;
        let b = next.faces().get(index).ok_or(Error::UnsupportedGrid)?;
        if (a.axis, a.face, a.low, a.high) != (b.axis, b.face, b.low, b.high) {
            return Err(Error::InvalidShell);
        }
        let mut window = self.cartesian(a.axis, a.face)?;
        for (side, owner) in [a.low, a.high].into_iter().enumerate() {
            let cell = owner.cell;
            let Ok(i) = old.cells().binary_search_by_key(&cell, |c| c.cell) else {
                continue;
            };
            let (axis, offset) = old.partitions[i].prism_plane()?;
            if next.cells.get(i).is_none_or(|c| c.cell != cell)
                || next.partitions[i].prism_plane()?.0 != axis
            {
                return Err(Error::InvalidShell);
            }
            if axis == a.axis {
                continue;
            }
            if offset == next.partitions[i].prism_plane()?.1 {
                window.bounds.restrict(axis, offset, owner.part);
            } else if old.cells[i].is_split && next.cells[i].is_split {
                window.embedded[side] = Some(Embedded {
                    cell,
                    axis,
                    part: owner.part,
                });
            } else {
                return Err(Error::UnresolvedCell { cell });
            }
        }
        Ok(window)
    }

    pub(crate) fn link(
        &self,
        old: &FragmentGeometry,
        next: &FragmentGeometry,
        index: usize,
    ) -> Result<SweptAperture> {
        self.check(old, next)?;
        let a = old.links().get(index).ok_or(Error::UnsupportedGrid)?;
        let b = next.links().get(index).ok_or(Error::UnsupportedGrid)?;
        let (axis, offset) = old.partitions[index].prism_plane()?;
        if a.cell != b.cell || next.partitions[index].prism_plane()?.0 != axis {
            return Err(Error::InvalidShell);
        }
        if offset != next.partitions[index].prism_plane()?.1 {
            if !old.cells[index].is_split || !next.cells[index].is_split {
                return Err(Error::UnresolvedCell { cell: a.cell });
            }
            return Ok(SweptAperture {
                area_m2: 0.,
                centroid_m: array::from_fn(|d| 0.5 * (a.centroid_m[d] + b.centroid_m[d])),
                time_fraction: 0.5,
            });
        }
        self.integrate(Window {
            p: coordinate(self.grid().counts(), a.cell),
            axis,
            at: offset,
            bounds: Bounds::CELL,
            embedded: [None; 2],
        })
    }
}
