//! Sensible heat in local thermal equilibrium on the material lattice.
use super::boundary::adjacent_cell;
use super::transport::TransportWorkspace;
use super::{
    VoxelMaterialError, VoxelMaterialState, allocate, capacity, check_limit, checked, coordinate,
    divide, multiply, payload, roundoff, sum,
};
use crate::{Axis, GridGeometry, periodic::lower_plane};

/// Constant phase coefficients in liquid/gas order. Wall temperatures are
/// indexed by `[X/Y/Z][low/high]`. Unspecified solid walls are insulated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalConfig {
    pub specific_heat_j_kg_k: [f64; 2],
    pub conductivity_w_m_k: [f64; 2],
    pub wall_temperature_kelvin: [[Option<f64>; 2]; 3],
}

impl ThermalConfig {
    pub fn validate(self, periodic_axes: [bool; 3]) -> Result<(), VoxelMaterialError> {
        if self.specific_heat_j_kg_k.iter().any(|&c| !positive(c))
            || self
                .conductivity_w_m_k
                .iter()
                .any(|&k| !k.is_finite() || k < 0.0)
        {
            return Err(VoxelMaterialError::InvalidThermalProperties);
        }
        for axis in Axis::ALL {
            let d = axis.index();
            for (side, temperature) in self.wall_temperature_kelvin[d].into_iter().enumerate() {
                if temperature.is_some_and(|t| periodic_axes[d] || !positive(t)) {
                    return Err(VoxelMaterialError::InvalidThermalWall {
                        axis,
                        high: side == 1,
                    });
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThermalInput<'a> {
    pub config: ThermalConfig,
    /// Initial cell-centered temperature, in x-fast order and kelvin.
    pub temperature_kelvin: &'a [f64],
}

impl ThermalInput<'_> {
    pub(crate) fn validate_temperature(
        self,
        grid: &GridGeometry,
    ) -> Result<(), VoxelMaterialError> {
        if self.temperature_kelvin.len() != grid.cell_len() {
            return Err(VoxelMaterialError::LengthMismatch);
        }
        for (cell, &temperature) in self.temperature_kelvin.iter().enumerate() {
            if !positive(temperature) {
                return Err(VoxelMaterialError::InvalidTemperature { cell });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThermalReport {
    pub sensible_energy_j: f64,
    /// Heat added to the fluid this interval. Negative values are heat losses.
    pub wall_heat_j: [[f64; 2]; 3],
    /// Advected sensible energy indexed by `[axis][low/high]` for this interval.
    pub open_heat: [[OpenHeat; 2]; 3],
    pub energy_residual_j: f64,
    pub energy_roundoff_budget_j: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct OpenHeat {
    pub incoming_j: f64,
    pub outgoing_j: f64,
}

pub(crate) struct ThermalWorkspace {
    config: ThermalConfig,
    volumetric_heat_capacity: [f64; 2],
    timestep_limit: Option<f64>,
    temperature: Vec<f64>,
    candidate: Vec<f64>,
    advected: Vec<f64>,
    allocated_bytes: usize,
}

fn positive(value: f64) -> bool {
    value.is_normal() && value > 0.0
}

fn mix([liquid, gas]: [f64; 2], f: f64) -> f64 {
    f * liquid + (1.0 - f) * gas
}

fn harmonic(a: f64, b: f64) -> f64 {
    if a == 0.0 || b == 0.0 {
        0.0
    } else {
        let lo = a.min(b);
        lo * (2.0 / (1.0 + lo / a.max(b)))
    }
}

impl ThermalWorkspace {
    pub(crate) fn new(
        state: &VoxelMaterialState,
        input: ThermalInput<'_>,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        let grid = &state.grid;
        check_limit(payload(3, 0, grid)?, limit)?;
        let volumetric_heat_capacity = [
            multiply(
                state.materials.liquid().density(),
                input.config.specific_heat_j_kg_k[0],
            )?,
            multiply(
                state.materials.gas().density(),
                input.config.specific_heat_j_kg_k[1],
            )?,
        ];
        let [kl, kg] = input.config.conductivity_w_m_k;
        let max_diffusivity =
            divide(kl, volumetric_heat_capacity[0])?.max(divide(kg, volumetric_heat_capacity[1])?);
        let timestep_limit = if max_diffusivity == 0.0 {
            None
        } else if let Some(cut) = state.cut_cell_geometry() {
            let rate = multiply(max_diffusivity, super::cut_diffusion_rate(cut)?)?;
            // The harmonic face conductivity never exceeds twice the local value.
            Some(divide(0.95, multiply(2.0, rate)?)?)
        } else {
            // For an interior face, k_face <= 2*k_cell. A prescribed wall
            // has the same bound because its distance is half a cell width.
            let mut rate = 0.0;
            for h in grid.spacing() {
                let inverse = divide(1.0, h)?;
                let axis_rate = multiply(multiply(max_diffusivity, inverse)?, inverse)?;
                rate = checked(rate + axis_rate)?;
            }
            Some(divide(0.95, multiply(4.0, rate)?)?)
        };
        let mut temperature = allocate(grid.cell_len())?;
        temperature.copy_from_slice(input.temperature_kelvin);
        if let Some(solid) = state.solid() {
            solid.for_each_cell(|p| {
                temperature[grid.cell_unchecked(p)] = 0.0;
            });
        }
        let candidate = allocate(grid.cell_len())?;
        let advected = allocate(grid.cell_len())?;
        let allocated_bytes = capacity([&temperature, &candidate, &advected].into_iter())?;
        check_limit(allocated_bytes, limit)?;
        let mut workspace = Self {
            config: input.config,
            volumetric_heat_capacity,
            timestep_limit,
            temperature,
            candidate,
            advected,
            allocated_bytes,
        };
        for (cell, (&fraction, &temperature)) in state
            .liquid_fraction
            .iter()
            .zip(&workspace.temperature)
            .enumerate()
        {
            if state.solid_index(cell) {
                continue;
            }
            workspace.candidate[cell] = multiply(
                workspace.cell_capacity(state.wet_volume(cell), fraction)?,
                temperature,
            )?;
        }
        sum(workspace.candidate.iter().copied())?;
        Ok(workspace)
    }

    pub(crate) fn config(&self) -> ThermalConfig {
        self.config
    }

    pub(crate) fn temperature_kelvin(&self) -> &[f64] {
        &self.temperature
    }

    pub(crate) fn timestep_limit(&self) -> Option<f64> {
        self.timestep_limit
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    pub(crate) fn commit(&mut self) {
        std::mem::swap(&mut self.temperature, &mut self.candidate);
    }

    fn cell_capacity(&self, volume: f64, f: f64) -> Result<f64, VoxelMaterialError> {
        multiply(volume, mix(self.volumetric_heat_capacity, f))
    }

    pub(crate) fn advance(
        &mut self,
        state: &VoxelMaterialState,
        new_fraction: &[f64],
        transport: &TransportWorkspace,
        dt: f64,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<ThermalReport, VoxelMaterialError> {
        let grid = &state.grid;
        let row = grid.counts()[0];
        for (cell, &f) in state.liquid_fraction.iter().enumerate() {
            if cell.is_multiple_of(row) && cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            if state.solid_index(cell) {
                continue;
            }
            self.candidate[cell] = multiply(
                self.cell_capacity(state.wet_volume(cell), f)?,
                self.temperature[cell],
            )?;
        }
        let before = sum(self.candidate.iter().copied())?;
        let mut exchanged = self.advect(state, transport, dt, &mut cancel)?;
        let open_heat = self.advect_open(state, transport, dt, &mut cancel)?;
        let inbound = sum(open_heat.iter().flatten().map(|f| f.incoming_j))?;
        let outbound = sum(open_heat.iter().flatten().map(|f| f.outgoing_j))?;
        exchanged = checked(exchanged + inbound + outbound)?;
        for (cell, &f) in new_fraction.iter().enumerate() {
            if state.solid_index(cell) {
                continue;
            }
            let temperature = divide(
                self.candidate[cell],
                self.cell_capacity(state.wet_volume(cell), f)?,
            )?;
            if !positive(temperature) {
                return Err(VoxelMaterialError::InvalidTemperature { cell });
            }
            self.advected[cell] = temperature;
        }
        let wall_heat_j = if self.timestep_limit.is_some() {
            self.conduct(state, new_fraction, dt, &mut exchanged, &mut cancel)?
        } else {
            [[0.0; 2]; 3]
        };
        for (cell, &f) in new_fraction.iter().enumerate() {
            if cell.is_multiple_of(row) && cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            if state.solid_index(cell) {
                continue;
            }
            let heat_capacity = self.cell_capacity(state.wet_volume(cell), f)?;
            let temperature = divide(self.candidate[cell], heat_capacity)?;
            if !positive(temperature) {
                return Err(VoxelMaterialError::InvalidTemperature { cell });
            }
            self.candidate[cell] = temperature;
            self.advected[cell] = multiply(heat_capacity, temperature)?;
        }
        let sensible_energy_j = sum(self.advected.iter().copied())?;
        let wall_heat = sum(wall_heat_j.into_iter().flatten())?;
        let open_net = checked(inbound - outbound)?;
        let energy_residual_j =
            checked(checked(checked(sensible_energy_j - before)? - wall_heat)? - open_net)?;
        // Each cell sees up to six transport and six conduction updates; a
        // wall ledger also reduces all contributions to that wall separately.
        let energy_roundoff_budget_j = checked(
            roundoff(128, before + sensible_energy_j + exchanged)?
                + roundoff(8 * grid.cell_len(), exchanged)?,
        )?;
        if energy_residual_j.abs() > energy_roundoff_budget_j {
            return Err(VoxelMaterialError::Balance {
                stage: "sensible energy",
                actual: energy_residual_j.abs(),
                budget: energy_roundoff_budget_j,
            });
        }
        Ok(ThermalReport {
            sensible_energy_j,
            wall_heat_j,
            open_heat,
            energy_residual_j,
            energy_roundoff_budget_j,
        })
    }

    fn advect(
        &mut self,
        state: &VoxelMaterialState,
        transport: &TransportWorkspace,
        dt: f64,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<f64, VoxelMaterialError> {
        let grid = &state.grid;
        let counts = grid.counts();
        let mut exchanged = 0.0;
        for right in 0..grid.cell_len() {
            if right.is_multiple_of(counts[0]) && cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let p = coordinate(grid, right);
            for axis in Axis::ALL {
                let d = axis.index();
                if !state.interior_face(axis, p) {
                    continue;
                }
                let (volume, liquid) = transport.volume_rates(axis, grid.face_unchecked(axis, p));
                if volume == 0.0 && liquid == 0.0 {
                    continue;
                }
                let mut lo = p;
                lo[d] = state.periodic.previous(d, p[d], counts[d]);
                let left = grid.cell_unchecked(lo);
                let (energy, absolute) = if transport.diffusion.is_some() {
                    self.miscible_energy_flux(
                        [liquid, checked(volume - liquid)?],
                        [left, right],
                        dt,
                    )?
                } else {
                    let donor = if volume > 0.0 { left } else { right };
                    let energy = self.energy_flux(volume, liquid, self.temperature[donor], dt)?;
                    (energy, energy.abs())
                };
                self.candidate[left] = checked(self.candidate[left] - energy)?;
                self.candidate[right] = checked(self.candidate[right] + energy)?;
                exchanged = checked(exchanged + absolute)?;
            }
        }
        Ok(exchanged)
    }

    fn miscible_energy_flux(
        &self,
        rates: [f64; 2],
        adjacent: [usize; 2],
        dt: f64,
    ) -> Result<(f64, f64), VoxelMaterialError> {
        let mut energy = 0.0;
        let mut exchanged = 0.0;
        for (rate, capacity) in rates.into_iter().zip(self.volumetric_heat_capacity) {
            let donor = adjacent[usize::from(rate < 0.0)];
            let amount = multiply(
                multiply(dt, rate)?,
                multiply(capacity, self.temperature[donor])?,
            )?;
            energy = checked(energy + amount)?;
            exchanged = checked(exchanged + amount.abs())?;
        }
        Ok((energy, exchanged))
    }

    fn energy_flux(
        &self,
        volume: f64,
        liquid: f64,
        temperature: f64,
        dt: f64,
    ) -> Result<f64, VoxelMaterialError> {
        let [liquid_capacity, gas_capacity] = self.volumetric_heat_capacity;
        let capacity_rate =
            checked(multiply(liquid_capacity, liquid)? + multiply(gas_capacity, volume - liquid)?)?;
        multiply(multiply(dt, capacity_rate)?, temperature)
    }

    fn advect_open(
        &mut self,
        state: &VoxelMaterialState,
        transport: &TransportWorkspace,
        dt: f64,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<[[OpenHeat; 2]; 3], VoxelMaterialError> {
        let grid = &state.grid;
        let mut heat = [[OpenHeat::default(); 2]; 3];
        for axis in Axis::ALL {
            let d = axis.index();
            for (side, boundary) in state.open.0[d].into_iter().enumerate() {
                let Some(boundary) = boundary else {
                    continue;
                };
                for mut face in lower_plane(grid, d) {
                    if cancel() {
                        return Err(VoxelMaterialError::Cancelled);
                    }
                    face[d] = side * grid.counts()[d];
                    let (volume, liquid) =
                        transport.volume_rates(axis, grid.face_unchecked(axis, face));
                    if volume == 0.0 {
                        continue;
                    }
                    let incoming = if side == 0 {
                        volume > 0.0
                    } else {
                        volume < 0.0
                    };
                    let cell = grid.cell_unchecked(adjacent_cell(grid, axis, face));
                    let t = if incoming {
                        boundary.inflow().temperature_kelvin
                    } else {
                        self.temperature[cell]
                    };
                    let energy = self.energy_flux(volume, liquid, t, dt)?.abs();
                    if incoming {
                        heat[d][side].incoming_j = checked(heat[d][side].incoming_j + energy)?;
                        self.candidate[cell] = checked(self.candidate[cell] + energy)?;
                    } else {
                        heat[d][side].outgoing_j = checked(heat[d][side].outgoing_j + energy)?;
                        self.candidate[cell] = checked(self.candidate[cell] - energy)?;
                    }
                }
            }
        }
        Ok(heat)
    }

    fn conduct(
        &mut self,
        state: &VoxelMaterialState,
        fraction: &[f64],
        dt: f64,
        exchanged: &mut f64,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<[[f64; 2]; 3], VoxelMaterialError> {
        let grid = &state.grid;
        let counts = grid.counts();
        let mut factors = grid.spacing();
        for h in &mut factors {
            *h = divide(multiply(dt, divide(grid.cell_volume(), *h)?)?, *h)?;
        }
        let mut wall_heat = [[0.0; 2]; 3];
        for (right, &f) in fraction.iter().enumerate() {
            if right.is_multiple_of(counts[0]) && cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let p = coordinate(grid, right);
            if state.solid_cell(p) {
                continue;
            }
            let k = mix(self.config.conductivity_w_m_k, f);
            for d in 0..3 {
                if state.interior_face(Axis::ALL[d], p) {
                    let mut lo = p;
                    lo[d] = state.periodic.previous(d, p[d], counts[d]);
                    let left = grid.cell_unchecked(lo);
                    let k_face = harmonic(k, mix(self.config.conductivity_w_m_k, fraction[left]));
                    let factor = if let Some(cut) = state.cut_cell_geometry() {
                        let axis = Axis::ALL[d];
                        let area = cut.open_areas(axis)[grid.face_unchecked(axis, p)];
                        divide(multiply(dt, area)?, grid.spacing()[d])?
                    } else {
                        factors[d]
                    };
                    let energy = multiply(
                        multiply(factor, k_face)?,
                        self.advected[left] - self.advected[right],
                    )?;
                    self.candidate[left] = checked(self.candidate[left] - energy)?;
                    self.candidate[right] = checked(self.candidate[right] + energy)?;
                    *exchanged = checked(*exchanged + energy.abs())?;
                }
                for (side, on_wall) in [p[d] == 0, p[d] + 1 == counts[d]].into_iter().enumerate() {
                    if on_wall && let Some(bath) = self.config.wall_temperature_kelvin[d][side] {
                        let energy =
                            multiply(multiply(factors[d] * 2.0, k)?, bath - self.advected[right])?;
                        self.candidate[right] = checked(self.candidate[right] + energy)?;
                        wall_heat[d][side] = checked(wall_heat[d][side] + energy)?;
                        *exchanged = checked(*exchanged + energy.abs())?;
                    }
                }
            }
        }
        Ok(wall_heat)
    }
}
