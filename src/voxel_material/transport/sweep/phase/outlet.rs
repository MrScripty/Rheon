//! A material front can follow the end of an aligned translating wall.
//! Use this model only when the measured phase content matches the
//! end plane and the outgoing slab stays on one side of it.
use super::{Axis, Face, Rows, geometric::contact::Front};
use crate::{cut_cell::MAX_PARTS, voxel_material::moving::Walls};

const ROUND: f64 = 4096. * f64::EPSILON;

#[derive(Clone, Copy)]
pub(super) struct Profile {
    axis: Axis,
    high: bool,
    water: f64,
}

impl Profile {
    pub(super) fn fit(rows: &Rows<'_, '_>, id: usize, walls: Walls<'_>) -> Option<Self> {
        let graph = rows.graph;
        let state = rows.state;
        let f = graph.initial(state, id);
        if f == 0. || f == 1. {
            return None;
        }
        let prior = graph.parts.as_ref().map(|p| p.old);
        let cell = if id < graph.n {
            id
        } else {
            let c = &prior?.geometry.cells()[(id - graph.n) / MAX_PARTS];
            if c.is_split {
                return None;
            }
            c.cell
        };
        let cut = state.cut_cell_geometry()?;
        let wall = walls.get(cut.cell_body(cell)).ok()?;
        let u = wall.translation_m_s;
        let d = u.iter().position(|&v| v != 0.)?;
        if wall.angular_velocity_rad_s != [0.; 3] || (0..3).any(|j| j != d && u[j] != 0.) {
            return None;
        }
        let axis = Axis::ALL[d];
        let high = u[d] > 0.;
        let front = Front::fit(state, prior, cell, axis)?;
        let h = state.geometry().spacing()[d];
        let travel = u[d].abs() * rows.dt / h;
        if travel > front.depth[usize::from(high)] + ROUND {
            return None;
        }
        // A separating flow or a cross-current requires ordinary PLIC.
        for face in rows.edges(id) {
            if face.axis != axis {
                if face.rate.abs() * rows.dt > ROUND * state.geometry().cell_volume() {
                    return None;
                }
                continue;
            }
            let velocity = if let Some(patch) = face.patch {
                graph.panels[patch].speed
            } else {
                let area = cut.open_areas(axis)[face.index];
                if area == 0. {
                    return None;
                }
                face.rate / area
            };
            if (velocity - u[d]).abs() * rows.dt > ROUND * h {
                return None;
            }
        }
        Some(Self {
            axis,
            high,
            water: front.water[usize::from(high)],
        })
    }

    pub(super) fn trace(self, rows: &Rows<'_, '_>, face: Face) -> Option<f64> {
        if self.axis != face.axis || self.high != face.high {
            return None;
        }
        // The other cell witnesses the phase on a specific aperture.
        // An internal link never connects two neighboring columns.
        if let Some(patch) = face.patch {
            rows.graph.panels[patch].face?;
            return Some(rows.graph.initial(rows.state, face.other));
        }
        Some(self.water)
    }
}
