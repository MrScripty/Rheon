//! Geometry for a donor connected around the end of a thin wall.
use super::{Axis, Bounds, CutCellGeometry, ROUND, Scale};
use crate::cut_cell::coordinate;

impl CutCellGeometry {
    /// Distance from an outlet to the end of a straight extrusion, in
    /// cell widths. The opposite end must be completely open. Every
    /// intervening facet must be parallel to the axis or on the same
    /// terminating plane. An area check alone would admit a tapered wall.
    pub(crate) fn extrusion_depth(
        &self,
        cell: usize,
        axis: Axis,
        high: bool,
        open_area_m2: f64,
    ) -> Option<f64> {
        let d = axis.index();
        let sign = if high { 1. } else { -1. };
        let p = coordinate(self.geometry().counts(), cell);
        let scale = Scale::new(self.geometry()).ok()?;
        let mut incoming = p;
        incoming[d] += usize::from(!high);
        let inlet = self.open_areas(axis)[self.geometry().face_unchecked(axis, incoming)];
        if inlet != scale.face[d] || !(0. < open_area_m2 && open_area_m2 < inlet) {
            return None;
        }
        let piece = self.fragments().local(self.source_mesh(), &scale, p).ok()?;
        let mut depth = None;
        let mut area = 0.;
        let mut valid = true;
        piece
            .walls(Bounds::CELL, |normal, patch| {
                if normal[d].abs() <= ROUND {
                    return Ok(());
                }
                let length = (f64::from(high) - patch.center()[d]) * sign;
                valid &= normal[d] * sign < 0.
                    && (0..3).all(|j| j == d || normal[j].abs() <= ROUND)
                    && (0. ..1.).contains(&length)
                    && length > ROUND
                    && (length - *depth.get_or_insert(length)).abs() <= ROUND;
                area += patch.value;
                Ok(())
            })
            .ok()?;
        let length = depth?;
        let wet = self.fluid_volumes()[cell] / self.geometry().cell_volume();
        (valid
            && (area + open_area_m2 / inlet - 1.).abs() <= ROUND
            && (wet + area * length - 1.).abs() <= ROUND)
            .then_some(length)
    }
}
