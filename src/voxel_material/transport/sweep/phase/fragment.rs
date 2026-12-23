//! PLIC on one side of a solid. Use only open subfaces of this part
//! to estimate its normal. A plane in one region never cuts its sibling.
mod layer;
use super::{
    COURANT_LIMIT, Error, Face, Rows, coordinate,
    geometric::{PatchPlane, through},
};
use crate::cut_cell::fragments::FragmentGeometry;
use crate::{
    cut_cell::{MAX_PARTS, fragments::FragmentOwner},
    voxel_material::{VoxelMaterialState as State, moving::fragments::Fragments},
};
use layer::Samples;
type Point = [f64; 3];
type Result<T> = std::result::Result<T, Error>;

pub(super) struct Plane<'a> {
    geometry: &'a FragmentGeometry,
    cell: usize,
    part: usize,
    center: Point,
    normal: Point,
    offset: f64,
    gas: bool,
    fraction: f64,
    volume: f64,
}

fn solve(
    mut a: f64,
    mut b: f64,
    target: f64,
    mut volume: impl FnMut(f64) -> Result<f64>,
) -> Result<f64> {
    for _ in 0..60 {
        let mid = a + 0.5 * (b - a);
        if mid == a || mid == b {
            break;
        }
        let v = volume(mid)?;
        if !v.is_finite() {
            return Err(Error::ArithmeticFailure);
        }
        if v == target {
            return Ok(mid);
        }
        if v < target {
            a = mid;
        } else {
            b = mid;
        }
    }
    Ok(b)
}

impl<'a> Plane<'a> {
    pub fn fit(rows: &'a Rows<'_, '_>, i: usize) -> Result<Option<Self>> {
        let graph = rows.graph;
        let old = &graph.parts.as_ref().ok_or(Error::GeometryMismatch)?.old;
        let geometry = &old.geometry;
        let k = i - graph.n;
        let part = k % MAX_PARTS;
        let f = graph.initial(rows.state, i);
        if f == 0. || f == 1. {
            return Ok(None);
        }
        let mut samples = Samples::default();
        for (id, p, high) in graph.contacts(i) {
            let (area, other) = if let Some(face) = geometry.faces().get(id) {
                (face.area_m2, if high { face.high } else { face.low })
            } else {
                let link = &geometry.links()[id - geometry.faces().len()];
                let owner = FragmentOwner {
                    cell: link.cell,
                    part: link.parts[usize::from(high)],
                };
                (link.area_m2, owner)
            };
            if area == 0. {
                continue;
            }
            let neighbor = p.nodes[usize::from(high)];
            let value = graph.initial(rows.state, neighbor);
            samples.add(p.axis.index(), high, area, other, value)?;
        }
        Self::from_neighbors(geometry, k / MAX_PARTS, part, f, &samples)
    }

    fn from_neighbors(
        geometry: &'a FragmentGeometry,
        index: usize,
        part: usize,
        f: f64,
        samples: &Samples,
    ) -> Result<Option<Self>> {
        let c = &geometry.cells()[index];
        let cell = c.cell;
        let volume = c.volume_m3[part];
        let grid = geometry.geometry();
        let h = grid.spacing();
        let mut normal = samples.normal(f, h);
        let scale = normal.into_iter().map(f64::abs).fold(0., f64::max);
        if scale == 0. {
            return Ok(None);
        }
        let gas = f > 0.5;
        let fraction = if gas { 1. - f } else { f };
        normal = normal.map(|v| if gas { -v / scale } else { v / scale });
        let center = grid
            .cell_position(coordinate(grid, cell))
            .ok_or(Error::GeometryMismatch)?;
        let fit = |normal: Point| {
            let mid = (0..3).map(|d| normal[d] * center[d]).sum::<f64>();
            let half = (0..3).map(|d| 0.5 * h[d] * normal[d].abs()).sum::<f64>();
            let offset = solve(mid - half, mid + half, volume * fraction, |s| {
                geometry
                    .plane_volume_m3(cell, part, normal, s)
                    .map_err(Error::MovingGeometry)
            })?;
            Ok(Self {
                geometry,
                cell,
                part,
                center,
                normal,
                offset,
                gas,
                fraction,
                volume,
            })
        };
        if let Some(level) = samples.level(cell, normal, gas, fit)? {
            return Ok(Some(level));
        }
        fit(normal).map(Some)
    }
    pub fn normal(&self) -> Point {
        self.normal
    }

    pub fn patch_plane(&self, new_volume: f64, amounts: [[f64; 2]; 3]) -> PatchPlane {
        let h = self.geometry.geometry().spacing();
        let n = std::array::from_fn(|d| self.normal[d] * h[d]);
        let shift = (0..3)
            .map(|d| self.normal[d] * (self.center[d] - 0.5 * h[d]))
            .sum::<f64>();
        let v = 0.5 * (self.volume + new_volume);
        PatchPlane {
            n,
            k: self.offset - shift,
            gas: self.gas,
            travel: amounts
                .map(|pair| through(pair.map(|x| x / v)).clamp(-COURANT_LIMIT, COURANT_LIMIT)),
        }
    }

    pub fn trace(&self, face: Face, target: f64, patch: &PatchPlane) -> Result<f64> {
        let h = self.geometry.geometry().spacing();
        let d = face.axis.index();
        let mut n = [0.; 3];
        n[d] = if face.high { -1. } else { 1. };
        let mean = n[d] * self.center[d];
        let wet = |s| {
            self.geometry
                .plane_volume_m3(self.cell, self.part, n, s)
                .map_err(Error::MovingGeometry)
        };
        let half = 0.5 * h[d];
        let part = if target <= 4096. * f64::EPSILON * self.geometry.geometry().cell_volume() {
            self.fraction
        } else {
            let offset = solve(mean - half, mean + half, target, wet)?;
            let fluid = wet(offset)?;
            // The slab already accounts for travel normal to the face.
            // As for an ordinary cut, move the plane halfway along the
            // transverse flow, clipping only this control's wet volume.
            let a = (d + 1) % 3;
            let b = (d + 2) % 3;
            let drift = patch.n[a] * patch.travel[a] + patch.n[b] * patch.travel[b];
            let amount = self
                .geometry
                .clip_volume_m3(
                    self.cell,
                    self.part,
                    self.normal,
                    self.offset + 0.5 * drift,
                    Some((n, offset)),
                )
                .map_err(Error::MovingGeometry)?;
            if fluid <= 0. || !amount.is_finite() {
                return Err(Error::ArithmeticFailure);
            }
            (amount / fluid)
                .clamp(0., 1.)
                .min(self.fraction * self.volume / target)
        };
        Ok(if self.gas { 1. - part } else { part })
    }
}

/// Reconstruct a parent on its *old* apertures when a new layout
/// subdivides the same wet component. A wall cannot supply a sample.
pub(in crate::voxel_material) fn fragment_plane(
    state: &State,
    old: &Fragments,
    row: usize,
    part: usize,
) -> Result<Option<(Point, f64, bool)>> {
    let geometry = &old.geometry;
    let cell = geometry.cells()[row].cell;
    let owner = FragmentOwner { cell, part };
    let f = old.fraction[row][part];
    if f == 0. || f == 1. {
        return Ok(None);
    }
    let mut samples = Samples::default();
    let mut add = |d: usize, high: bool, area: f64, other: FragmentOwner| -> Result<()> {
        if area > 0. {
            let value = match geometry
                .cells()
                .binary_search_by_key(&other.cell, |c| c.cell)
            {
                Ok(j) => old.fraction[j][other.part],
                Err(_) => state.liquid_fraction()[other.cell],
            };
            samples.add(d, high, area, other, value)?;
        }
        Ok(())
    };
    for face in geometry.faces() {
        if face.low == owner {
            add(face.axis.index(), true, face.area_m2, face.high)?;
        } else if face.high == owner {
            add(face.axis.index(), false, face.area_m2, face.low)?;
        }
    }
    for link in geometry
        .links()
        .iter()
        .filter(|l| l.cell == cell && l.parts.contains(&part))
    {
        let d = link.axis.index();
        let high = link.parts[0] == part;
        add(
            d,
            high,
            link.area_m2,
            FragmentOwner {
                cell,
                part: link.parts[usize::from(high)],
            },
        )?;
    }
    Ok(Plane::from_neighbors(geometry, row, part, f, &samples)?
        .map(|plane| (plane.normal, plane.offset, plane.gas)))
}
