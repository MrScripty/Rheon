//! Fill from a world plane. Only the plane's intersection with the
//! *fluid* contributes water. A cut can remove the entire selected
//! region even when the plane crosses the Cartesian box.
use super::{
    Bounds, CutCellGeometry, Error, FragmentGeometry, MAX_PARTS, Point, ROUND, Result, Scale,
    clip::tetrahedron, shell::Shell,
};
use crate::cut_cell::{Sum, coordinate};
use std::array;

#[derive(Clone, Copy)]
struct Plane {
    n: Point,
    offset: f64,
    low: f64,
    high: f64,
}

impl Plane {
    fn lattice(normal: Point, offset_m: f64, scale: &Scale) -> Result<Self> {
        let largest = normal.into_iter().map(f64::abs).fold(0., f64::max);
        if largest == 0. || !offset_m.is_finite() || normal.iter().any(|x| !x.is_finite()) {
            return Err(Error::InsufficientPrecision);
        }
        // Divide the whole equation by an exact power of two. Retain
        // the product tails when displacing a remote world origin.
        let unit = f64::from_bits(largest.max(f64::MIN_POSITIVE).to_bits() & (0x7ff << 52));
        let mut shift = Sum::default();
        shift.add(offset_m / unit);
        let spans: Point = array::from_fn(|d| {
            let a = normal[d] / unit;
            let product = a * scale.origin[d];
            shift.add(-product);
            shift.add(-a.mul_add(scale.origin[d], -product));
            a * scale.h[d]
        });
        let size = spans.into_iter().map(f64::abs).fold(0., f64::max);
        if !size.is_normal() {
            return Err(Error::InsufficientPrecision);
        }
        let n = spans.map(|x| x / size);
        let mut offset = shift.value() / size;
        let mut active = (0..3).filter(|&d| normal[d] != 0.);
        if let (Some(d), None) = (active.next(), active.next()) {
            // Use the same incidence convention as the mesh for a
            // horizontal waterline or another coordinate-aligned plane.
            let mut p = scale.origin;
            p[d] = offset_m / normal[d];
            offset = n[d] * scale.lattice(p)[d];
        }
        if !offset.is_finite() {
            return Err(Error::InsufficientPrecision);
        }
        Ok(Self {
            n,
            offset,
            low: n.into_iter().map(|x| x.min(0.)).sum(),
            high: n.into_iter().map(|x| x.max(0.)).sum(),
        })
    }

    fn local(&self, p: [usize; 3]) -> f64 {
        let mut k = self.offset;
        for (x, n) in p.into_iter().zip(self.n) {
            k = (-n).mul_add(x as f64, k);
        }
        k
    }

    // Six equal tetrahedra share the main diagonal. Index them by the
    // first and second axes traversed along a path from 000 to 111.
    fn full_cell(&self, k: f64) -> f64 {
        let end = k - self.n.into_iter().sum::<f64>();
        let mut total = Sum::default();
        for i in 0..3 {
            let a = k - self.n[i];
            for j in [(i + 1) % 3, (i + 2) % 3] {
                total.add(tetrahedron([k, a, a - self.n[j], end]));
            }
        }
        (total.value() / 6.).clamp(0., 1.)
    }

    fn fraction(&self, shell: &Shell<'_>, p: [usize; 3], bounds: Bounds, wet: f64) -> Result<f64> {
        let k = self.local(p);
        if wet == 1. && bounds == Bounds::CELL && k > self.low && k < self.high {
            return Ok(self.full_cell(k));
        }
        self.pocket(shell, p, std::iter::once(bounds), wet)
    }

    /// Fraction over disjoint boxes that together hold `wet`.
    fn pocket(
        &self,
        shell: &Shell<'_>,
        p: [usize; 3],
        boxes: impl Iterator<Item = Bounds>,
        wet: f64,
    ) -> Result<f64> {
        let k = self.local(p);
        if wet == 0. || k <= self.low {
            return Ok(0.);
        }
        if k >= self.high {
            return Ok(1.);
        }
        // Measure both sides so the smaller phase is resolved directly
        // and their sum can be checked against the accepted wet volume.
        let section = shell.local(p)?;
        let mut water = 0.;
        let mut air = 0.;
        for bounds in boxes {
            water += section.clip_volume(bounds, self.n, k)?;
            air += section.clip_volume(bounds, self.n.map(|x| -x), -k)?;
        }
        let volume = water + air;
        if !volume.is_normal() || (volume - wet).abs() > 16. * ROUND {
            return Err(Error::InsufficientPrecision);
        }
        Ok(water / volume)
    }
}

impl CutCellGeometry {
    /// Populate trial storage only. The caller publishes the volume
    /// average of the controls for cells with a partition. `other` can give
    /// a cell a plane of its own.
    pub(crate) fn half_space_fractions(
        &self,
        normal: Point,
        offset_m: f64,
        other: impl Fn([usize; 3]) -> Option<(Point, f64)>,
        cells: &mut [f64],
        parts: Option<(&FragmentGeometry, &mut [[f64; MAX_PARTS]])>,
    ) -> Result<()> {
        let grid = self.geometry();
        if cells.len() != grid.cell_len() {
            return Err(Error::UnsupportedGrid);
        }
        let scale = Scale::new(grid)?;
        let plane = Plane::lattice(normal, offset_m, &scale)?;
        let shell = Shell::new(self.source_mesh(), &scale)?;
        let full = grid.cell_volume();
        let own = |p| match other(p) {
            Some((normal, offset_m)) => Plane::lattice(normal, offset_m, &scale),
            None => Ok(plane),
        };
        for (i, (f, &wet)) in cells.iter_mut().zip(self.fluid_volumes()).enumerate() {
            let p = coordinate(grid.counts(), i);
            *f = own(p)?.fraction(&shell, p, Bounds::CELL, wet / full)?;
        }
        if let Some((geometry, rows)) = parts {
            if rows.len() != geometry.cells.len() || !geometry.matches_pose(self) {
                return Err(Error::InvalidShell);
            }
            for ((c, partition), row) in geometry.cells.iter().zip(&geometry.partitions).zip(rows) {
                let p = coordinate(grid.counts(), c.cell);
                let plane = own(p)?;
                let mut water = Sum::default();
                for (j, f) in row.iter_mut().enumerate() {
                    let wet = c.volume_m3[j] / full;
                    *f = plane.pocket(&shell, p, partition.members(j), wet)?;
                    water.add(*f * wet);
                }
                let expected = cells[c.cell] * (self.fluid_volumes()[c.cell] / full);
                if (expected - water.value()).abs() > 16. * ROUND {
                    return Err(Error::InsufficientPrecision);
                }
            }
        }
        Ok(())
    }
}
