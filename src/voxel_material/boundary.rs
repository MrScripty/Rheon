use super::{VoxelMaterialError, VoxelMaterialState};
use crate::{Axis, GridGeometry};

/// Stationary no-slip exterior walls in `[X/Y/Z][low/high]` order.
/// An unselected solid face has free tangential slip.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "desktop", derive(serde::Serialize, serde::Deserialize))]
pub struct NoSlipWalls(pub [[bool; 2]; 3]);

impl NoSlipWalls {
    pub fn is_empty(self) -> bool {
        !self.0.into_iter().flatten().any(|enabled| enabled)
    }

    pub fn validate(
        self,
        periodic: [bool; 3],
        open: OpenBoundaries,
    ) -> Result<(), VoxelMaterialError> {
        for axis in Axis::ALL {
            let d = axis.index();
            for (side, enabled) in self.0[d].into_iter().enumerate() {
                if enabled && (periodic[d] || open.0[d][side].is_some()) {
                    return Err(VoxelMaterialError::InvalidNoSlipWall {
                        axis,
                        high: side == 1,
                    });
                }
            }
        }
        Ok(())
    }
}

/// Upstream material carried in from outside the box. Temperature is used
/// when the thermal model is enabled.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "desktop",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Inflow {
    pub liquid_fraction: f64,
    pub temperature_kelvin: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "desktop",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case", deny_unknown_fields)
)]
pub enum OpenFace {
    /// Positive speed into the domain in m/s. Velocity is normal to the face.
    VelocityInlet { speed_m_s: f64, inflow: Inflow },
    /// Imposed face pressure in Pa. `inflow` is used when flow reverses.
    Pressure { pressure_pa: f64, inflow: Inflow },
}

impl OpenFace {
    pub fn inflow(self) -> Inflow {
        match self {
            Self::VelocityInlet { inflow, .. } | Self::Pressure { inflow, .. } => inflow,
        }
    }

    pub(crate) fn pressure(self) -> Option<f64> {
        if let Self::Pressure { pressure_pa, .. } = self {
            Some(pressure_pa)
        } else {
            None
        }
    }

    pub(crate) fn prescribed_speed(self, side: usize) -> Option<f64> {
        if let Self::VelocityInlet { speed_m_s, .. } = self {
            Some(if side == 0 { speed_m_s } else { -speed_m_s })
        } else {
            None
        }
    }
}

/// Open-face assignments indexed by `[X/Y/Z][low/high]`. Unassigned faces
/// retain the wall or periodic behavior of their axis.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "desktop", derive(serde::Serialize, serde::Deserialize))]
pub struct OpenBoundaries(pub [[Option<OpenFace>; 2]; 3]);

impl OpenBoundaries {
    pub fn is_empty(self) -> bool {
        self.0.iter().flatten().all(Option::is_none)
    }

    pub fn has_pressure(self) -> bool {
        self.pressure_anchor().is_some()
    }
    pub fn has_velocity_inlet(self) -> bool {
        self.0
            .iter()
            .flatten()
            .any(|face| matches!(face, Some(OpenFace::VelocityInlet { .. })))
    }

    pub fn validate(self, periodic: [bool; 3]) -> Result<(), VoxelMaterialError> {
        for (d, pair) in self.0.into_iter().enumerate() {
            for (side, face) in pair.into_iter().enumerate() {
                let Some(face) = face else {
                    continue;
                };
                let inflow = face.inflow();
                let valid_face = match face {
                    OpenFace::VelocityInlet { speed_m_s, .. } => {
                        speed_m_s.is_normal() && speed_m_s > 0.0
                    }
                    OpenFace::Pressure { pressure_pa, .. } => pressure_pa.is_finite(),
                };
                if periodic[d]
                    || !valid_face
                    || !(0.0..=1.0).contains(&inflow.liquid_fraction)
                    || !inflow.temperature_kelvin.is_normal()
                    || inflow.temperature_kelvin <= 0.0
                {
                    return Err(VoxelMaterialError::InvalidOpenFace {
                        axis: Axis::ALL[d],
                        high: side == 1,
                    });
                }
            }
        }
        if !self.is_empty() && !self.has_pressure() {
            return Err(VoxelMaterialError::OpenPressureRequired);
        }
        Ok(())
    }

    pub fn validate_wall_settings(
        self,
        angles: super::WallContactAngles,
        thermal: Option<super::ThermalConfig>,
    ) -> Result<(), VoxelMaterialError> {
        for axis in Axis::ALL {
            let d = axis.index();
            for side in 0..2 {
                if self.0[d][side].is_some()
                    && (angles.0[d][side].is_some()
                        || thermal.is_some_and(|t| t.wall_temperature_kelvin[d][side].is_some()))
                {
                    return Err(VoxelMaterialError::InvalidOpenFace {
                        axis,
                        high: side == 1,
                    });
                }
            }
        }
        Ok(())
    }

    pub(crate) fn pressure_anchor(self) -> Option<(Axis, usize)> {
        self.0.into_iter().enumerate().find_map(|(d, faces)| {
            faces
                .into_iter()
                .position(|f| f.is_some_and(|f| f.pressure().is_some()))
                .map(|s| (Axis::ALL[d], s))
        })
    }
}

pub(crate) fn face_side(index: usize, count: usize) -> Option<usize> {
    if index == 0 {
        Some(0)
    } else if index == count {
        Some(1)
    } else {
        None
    }
}

pub(crate) fn adjacent_cell(grid: &GridGeometry, axis: Axis, mut face: [usize; 3]) -> [usize; 3] {
    let d = axis.index();
    face[d] = face[d].min(grid.counts()[d] - 1);
    face
}

pub(crate) enum Donor {
    Cell(usize),
    Reservoir(Inflow),
}

impl Donor {
    pub(crate) fn liquid_fraction(self, fraction: &[f64]) -> f64 {
        match self {
            Self::Cell(i) => fraction[i],
            Self::Reservoir(inflow) => inflow.liquid_fraction,
        }
    }
}

pub(crate) fn donor(
    state: &VoxelMaterialState,
    axis: Axis,
    mut p: [usize; 3],
    volume_rate: f64,
) -> Result<Donor, VoxelMaterialError> {
    let d = axis.index();
    let count = state.grid.counts()[d];
    if !state.periodic.0[d]
        && ((p[d] == 0 && volume_rate > 0.0) || (p[d] == count && volume_rate < 0.0))
    {
        let high = p[d] == count;
        if state.interface_phase[d].is_some() {
            // The parent and child have the same single constituent.
            return Ok(Donor::Cell(state.grid.cell_unchecked(adjacent_cell(
                &state.grid,
                axis,
                p,
            ))));
        }
        return state.open.0[d][usize::from(high)]
            .map(|f| {
                let mut inflow = f.inflow();
                if let Some(fraction) = state.fraction_outside(d, high, p) {
                    inflow.liquid_fraction = fraction;
                }
                Donor::Reservoir(inflow)
            })
            .ok_or(VoxelMaterialError::InvalidOpenFace { axis, high });
    }
    if volume_rate > 0.0 {
        p[d] = state.periodic.previous(d, p[d], count);
    } else {
        p[d] = state.periodic.canonical_face(d, p[d], count);
    }
    Ok(Donor::Cell(state.grid.cell_unchecked(p)))
}
