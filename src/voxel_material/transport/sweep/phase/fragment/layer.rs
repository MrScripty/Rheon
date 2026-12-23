//! Different wet shapes can report different fractions under one level
//! interface. Test a common plane against each connected control before
//! attributing these differences to a tilt.
use super::{Error, FragmentOwner, MAX_PARTS, Plane, Point, Result};

const ROUND_OFF: f64 = 4096. * f64::EPSILON;
// Each side can see every part of one adjacent voxel and every sibling.
// Patches between the same two controls on one side share a sample.
const CONTACTS: usize = 6 * MAX_PARTS + 6 * (MAX_PARTS - 1);

struct Sample {
    axis: usize,
    high: bool,
    area: f64,
    other: FragmentOwner,
    fraction: f64,
}

pub(super) struct Samples {
    data: [Option<Sample>; CONTACTS],
    len: usize,
}

impl Default for Samples {
    fn default() -> Self {
        Self {
            data: [const { None }; CONTACTS],
            len: 0,
        }
    }
}

impl Samples {
    pub fn add(
        &mut self,
        axis: usize,
        high: bool,
        area: f64,
        other: FragmentOwner,
        fraction: f64,
    ) -> Result<()> {
        if let Some(s) = self.data[..self.len]
            .iter_mut()
            .flatten()
            .find(|s| s.axis == axis && s.high == high && s.other == other)
        {
            s.area += area;
            return Ok(());
        }
        *self.data.get_mut(self.len).ok_or(Error::GeometryMismatch)? = Some(Sample {
            axis,
            high,
            area,
            other,
            fraction,
        });
        self.len += 1;
        Ok(())
    }

    fn iter(&self) -> impl Iterator<Item = &Sample> {
        self.data[..self.len].iter().flatten()
    }

    pub fn normal(&self, f: f64, h: Point) -> Point {
        let mut slopes = [[[0.; 2]; 2]; 3];
        for s in self.iter() {
            let face = &mut slopes[s.axis][usize::from(s.high)];
            face[0] += s.area * (s.fraction - f);
            face[1] += s.area;
        }
        std::array::from_fn(|d| {
            let mut weight = 0.;
            let mut slope = 0.;
            for (s, [delta, area]) in slopes[d].into_iter().enumerate() {
                if area > 0. {
                    slope += if s == 0 { delta / area } else { -delta / area };
                    weight += 1.;
                }
            }
            if weight > 0. {
                slope / weight / h[d]
            } else {
                0.
            }
        })
    }

    pub fn level<'a>(
        &self,
        cell: usize,
        normal: Point,
        gas: bool,
        fit: impl Fn(Point) -> Result<Plane<'a>>,
    ) -> Result<Option<Plane<'a>>> {
        if normal.iter().filter(|&&x| x != 0.).count() <= 1 {
            return Ok(None);
        }
        let mut found = None;
        for (d, slope) in normal.into_iter().enumerate() {
            if slope == 0. {
                continue;
            }
            // At least one open axial neighbor must be pure. Internal
            // links stay within this voxel and may themselves be mixed.
            let axial = |s: &Sample| s.axis == d && s.other.cell != cell;
            let measured = |s: &Sample| if gas { 1. - s.fraction } else { s.fraction };
            let mut witness = false;
            let resolved = self.iter().filter(|s| axial(s)).all(|s| {
                witness = true;
                let pure = f64::from(s.high == (slope < 0.));
                (measured(s) - pure).abs() <= ROUND_OFF
            });
            if !resolved || !witness {
                continue;
            }
            let mut n = [0.; 3];
            n[d] = slope.signum();
            let plane = fit(n)?;
            let tol = ROUND_OFF * plane.geometry.geometry().cell_volume();
            let target = plane.fraction * plane.volume;
            if target <= tol {
                continue;
            }
            let fitted = plane
                .geometry
                .plane_volume_m3(cell, plane.part, n, plane.offset)
                .map_err(Error::MovingGeometry)?;
            if (fitted - target).abs() > tol {
                continue;
            }
            let mut transverse = false;
            let mut matches = true;
            for s in self.iter().filter(|s| !axial(s)) {
                let (wet, predicted) = plane
                    .geometry
                    .sample_plane_volume_m3(s.other, n, plane.offset)
                    .map_err(Error::MovingGeometry)?;
                if (wet * measured(s) - predicted).abs() > tol {
                    matches = false;
                    break;
                }
                transverse |= s.axis != d && wet > tol;
            }
            if matches && transverse {
                // An ambiguous fit cannot select a preferred direction.
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(plane);
            }
        }
        Ok(found)
    }
}
