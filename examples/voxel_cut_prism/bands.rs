//! Conservatively divide each rectangular wall patch among eight equal-area
//! bands. Use the patch-mean pressure and shear, including on split patches.
use super::{Case, Result, SIDE, Shape};
use rheon::{CutCellGeometry, CutCellWall, voxel_material::CutWallLoad};

pub(super) type Forces = [[f64; 2]; 8];

struct Patch {
    area: f64,
    pressure_weight: f64,
    shares: [f64; 8],
}

pub(super) struct Bands {
    patches: Vec<Patch>,
    pub min_wet_fraction: f64,
}

pub(super) fn shares(case: &Case, wall: &CutCellWall, dz: f64) -> Result<[f64; 8]> {
    let [ax, ay, az] = wall.area_vector_m2;
    let [x, y, _] = wall.centroid_m;
    if az != 0. {
        return Err("periodic prism has an end cap".into());
    }
    let r = case.shape.radius();
    // The projection of a side patch onto X has width |A_y| / dz.
    // Express the patch's interval in the units of the requested bands.
    let (first, end, center, width) = match case.shape {
        Shape::Diamond => {
            let pitch = r / 4.;
            (
                0,
                8,
                4. + (x - case.center()) / pitch,
                ay.abs() / dz / pitch,
            )
        }
        Shape::Square if ax == 0. => {
            // Horizontal walls from the inlet to the outlet end of the prism.
            let pitch = SIDE / 4.;
            (
                4,
                8,
                6. + (x - case.center()) / pitch,
                ay.abs() / dz / pitch,
            )
        }
        Shape::Square => {
            // Fold the upper half about the centreline, traversing the
            // upstream wall outwards and the downstream wall inwards.
            let pitch = SIDE / 4.;
            let q = (y - 0.5).abs() / pitch;
            let width = ax.abs() / dz / pitch;
            if ax < 0. {
                (0, 2, q, width)
            } else {
                (2, 4, 4. - q, width)
            }
        }
    };
    let half = width * 0.5;
    if !width.is_normal()
        || center - half < first as f64 - 1e-10
        || center + half > end as f64 + 1e-10
    {
        return Err("wall patch outside its face".into());
    }
    // Cut once at each internal boundary. Working relative to the patch
    // centre avoids cancellation for a very short intersection.
    let mut result = [0.; 8];
    let mut left = 0.;
    for (offset, part) in result[first..end - 1].iter_mut().enumerate() {
        let boundary = (first + offset + 1) as f64;
        let right = (0.5 + (boundary - center) / width).clamp(0., 1.);
        *part = right - left;
        left = right;
    }
    result[end - 1] = 1. - left;
    Ok(result)
}

impl Bands {
    pub fn new(case: &Case, cut: &CutCellGeometry) -> Result<Self> {
        let mut patches = Vec::with_capacity(cut.walls().len());
        let mut area_by_band = [0.; 8];
        for wall in cut.walls() {
            let [ax, ay, _] = wall.area_vector_m2;
            let area = ax.hypot(ay);
            let shares = shares(case, wall, cut.geometry().spacing()[2])?;
            for (total, part) in area_by_band.iter_mut().zip(shares) {
                *total += area * part;
            }
            patches.push(Patch {
                area,
                pressure_weight: -ax,
                shares,
            });
        }
        if !area_by_band
            .into_iter()
            .all(|a| (a - SIDE / 2.).abs() <= 1e-11)
        {
            return Err("each wall band must cover one eighth of the prism".into());
        }
        let min_wet_fraction = cut
            .fluid_volumes()
            .iter()
            .copied()
            .filter(|&v| v > 0.)
            .fold(f64::INFINITY, f64::min)
            / cut.geometry().cell_volume();
        if !(min_wet_fraction > 0. && min_wet_fraction <= 1.) {
            return Err("invalid minimum wet fraction".into());
        }
        Ok(Self {
            patches,
            min_wet_fraction,
        })
    }

    pub fn forces(&self, loads: &[CutWallLoad]) -> Result<Forces> {
        if loads.len() != self.patches.len() {
            return Err("missing wall loads".into());
        }
        let mut forces = [[0.; 2]; 8];
        for (patch, load) in self.patches.iter().zip(loads) {
            let pressure = patch.pressure_weight * load.pressure_pa;
            let shear = patch.area * load.shear_pa[0];
            for ([p, s], weight) in forces.iter_mut().zip(patch.shares) {
                *p += weight * pressure;
                *s += weight * shear;
            }
        }
        Ok(forces)
    }
}
