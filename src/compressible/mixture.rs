//! Conservative transport and local thermodynamics for nonreacting ideal gases.

use super::{
    CellBuffer, Compensated, CompressibleCause, CompressibleCheckpoint, CompressibleDiagnostics,
    CompressibleError, CompressibleFailure, CompressiblePrimitive, CompressibleStage,
    CompressibleStepReport, ConservativeState, EulerSimulation, ExteriorFace, FluxScale, GasModel,
    IdealGas, SpeciesTransport, TransportFace, capacity_bytes, check_cfl, check_payload,
    euler_payload, failure, mechanical_state, prepare_exterior, reserve,
};
use crate::GridGeometry;
use std::{mem::size_of, sync::Arc};

/// Species properties in the fixed order used by each partial-density vector.
#[derive(Debug, Clone, PartialEq)]
pub struct GasMixtureProperties {
    species: Arc<Vec<IdealGas>>,
    mass_diffusivity_m2_s: f64,
    hllc: bool,
}

impl GasMixtureProperties {
    pub fn new(species: Vec<IdealGas>) -> Result<Self, CompressibleError> {
        if species.is_empty() {
            return Err(CompressibleError::InvalidParameter { name: "species" });
        }
        // Species component indices follow the five fluid components.
        species
            .len()
            .checked_add(5)
            .ok_or(CompressibleError::CapacityOverflow)?;
        Ok(Self {
            species: Arc::new(species),
            mass_diffusivity_m2_s: 0.0,
            hllc: false,
        })
    }

    /// Resolve advective contacts with HLLC and fall back to local
    /// Lax–Friedrichs on faces with an inadmissible intermediate state.
    /// The default remains local Lax–Friedrichs on every face.
    pub fn with_hllc(mut self) -> Self {
        self.hllc = true;
        self
    }

    pub fn species(&self) -> &[IdealGas] {
        &self.species
    }

    /// Use one constant Fickian mass diffusivity for all species. The default
    /// is zero. Diffusing species carry their sensible enthalpy.
    pub fn with_mass_diffusivity(
        mut self,
        diffusivity_m2_s: f64,
    ) -> Result<Self, CompressibleError> {
        if !diffusivity_m2_s.is_finite() || diffusivity_m2_s < 0.0 {
            return Err(CompressibleError::InvalidParameter {
                name: "mass_diffusivity_m2_s",
            });
        }
        self.mass_diffusivity_m2_s = diffusivity_m2_s;
        Ok(self)
    }

    pub fn mass_diffusivity_m2_s(&self) -> f64 {
        self.mass_diffusivity_m2_s
    }

    /// Derive pressure, temperature and frozen-composition sound speed from
    /// partial densities, mixture momentum and total energy density in SI.
    pub fn primitive(
        &self,
        partial_densities: &[f64],
        momentum: [f64; 3],
        total_energy_density: f64,
    ) -> Result<CompressiblePrimitive, CompressibleError> {
        if partial_densities.len() != self.species().len() {
            return Err(CompressibleError::StateLength {
                expected: self.species().len(),
                actual: partial_densities.len(),
            });
        }
        let stage = CompressibleStage::Initialization;
        let composition = self
            .composition(partial_densities, stage, None)
            .map_err(CompressibleError::InvalidState)?;
        let density = composition.density;
        composition
            .primitive(
                [
                    density,
                    momentum[0],
                    momentum[1],
                    momentum[2],
                    total_energy_density,
                ],
                stage,
                None,
            )
            .map_err(CompressibleError::InvalidState)
    }

    fn composition(
        &self,
        partial_densities: &[f64],
        stage: CompressibleStage,
        cell: Option<usize>,
    ) -> Result<Composition, CompressibleFailure> {
        let mut heat_capacity = Compensated::default();
        let mut gas_constant = Compensated::default();
        let mut density = Compensated::default();
        for (k, (&partial, species)) in partial_densities.iter().zip(self.species()).enumerate() {
            check_partial_density(partial, stage, cell, k)?;
            density.add(partial);
            heat_capacity.add(partial * species.cv());
            gas_constant.add(partial * species.gas_constant());
        }
        let density = density.total();
        if !density.is_finite() || density <= 0.0 {
            return Err(failure(
                stage,
                cell,
                Some(0),
                if density.is_finite() {
                    CompressibleCause::NonpositiveDensity
                } else {
                    CompressibleCause::Arithmetic
                },
            ));
        }
        let cv_density = heat_capacity.total();
        let r_density = gas_constant.total();
        let gamma = 1.0 + r_density / cv_density;
        if !cv_density.is_finite()
            || cv_density <= 0.0
            || !r_density.is_finite()
            || r_density <= 0.0
            || !gamma.is_finite()
            || gamma <= 1.0
        {
            return Err(failure(
                stage,
                cell,
                Some(4),
                CompressibleCause::InvalidThermodynamics,
            ));
        }
        Ok(Composition {
            density,
            cv_density,
            r_density,
            gamma,
        })
    }

    fn initial_state(
        &self,
        partial_densities: &[f64],
        velocity: [f64; 3],
        temperature: f64,
        cell: Option<usize>,
    ) -> Result<(ConservativeState, CompressiblePrimitive), CompressibleFailure> {
        let stage = CompressibleStage::Initialization;
        if !temperature.is_finite() || temperature <= 0.0 {
            return Err(failure(
                stage,
                cell,
                Some(4),
                CompressibleCause::InvalidThermodynamics,
            ));
        }
        let composition = self.composition(partial_densities, stage, cell)?;
        let [mx, my, mz] = velocity.map(|v| composition.density * v);
        let [vx, vy, vz] = velocity;
        let energy = composition.cv_density * temperature + 0.5 * (mx * vx + my * vy + mz * vz);
        let state = [composition.density, mx, my, mz, energy];
        let primitive = composition.primitive(state, stage, cell)?;
        Ok((state, primitive))
    }
}

struct Composition {
    density: f64,
    cv_density: f64,
    r_density: f64,
    gamma: f64,
}

impl Composition {
    fn primitive(
        self,
        state: ConservativeState,
        stage: CompressibleStage,
        cell: Option<usize>,
    ) -> Result<CompressiblePrimitive, CompressibleFailure> {
        let (velocity, internal_energy_density) = mechanical_state(state, stage, cell)?;
        let temperature = internal_energy_density / self.cv_density;
        let pressure = temperature * self.r_density;
        let sound_speed = (self.gamma * pressure / self.density).sqrt();
        if [temperature, pressure, sound_speed]
            .into_iter()
            .any(|v| !v.is_finite() || v <= 0.0)
        {
            return Err(failure(
                stage,
                cell,
                Some(4),
                CompressibleCause::InvalidThermodynamics,
            ));
        }
        Ok(CompressiblePrimitive {
            density: self.density,
            velocity,
            internal_energy_density,
            temperature,
            pressure,
            sound_speed,
        })
    }
}

fn check_partial_density(
    partial: f64,
    stage: CompressibleStage,
    cell: Option<usize>,
    species: usize,
) -> Result<(), CompressibleFailure> {
    let cause = if !partial.is_finite() {
        CompressibleCause::Nonfinite
    } else if partial < 0.0 {
        CompressibleCause::NegativeSpeciesDensity
    } else {
        return Ok(());
    };
    Err(failure(stage, cell, Some(5 + species), cause))
}

/// Whole-face boundary condition for a species-resolved gas mixture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GasMixtureFace<'a> {
    Periodic,
    SlipWall,
    Extrapolated,
    Reservoir {
        partial_densities: &'a [f64],
        velocity: [f64; 3],
        temperature: f64,
    },
}

/// A species budget in kg for the last accepted step.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GasSpeciesBalance {
    pub mass: f64,
    /// Signed outward transfer in X/Y/Z, then lower/upper order.
    pub boundary_transfer: [[f64; 2]; 3],
    /// Change since the preceding state plus outward transfer.
    pub ledger_residual: f64,
    pub initial_mass_change: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct GasMixtureView<'a> {
    pub geometry: &'a GridGeometry,
    pub eos: &'a GasMixtureProperties,
    pub conservative: &'a [ConservativeState],
    /// Cell-major densities in kg/m³, with species in property order.
    pub partial_densities: &'a [f64],
    pub species_balances: &'a [GasSpeciesBalance],
    pub time: f64,
    pub generation: u64,
    pub diagnostics: CompressibleDiagnostics,
    pub last_report: Option<&'a CompressibleStepReport<GasMixtureProperties>>,
}

/// A single-velocity, single-temperature nonreacting ideal-gas mixture.
pub struct GasMixtureSimulation {
    core: EulerSimulation<MixtureModel>,
}

impl GasMixtureSimulation {
    /// The initializer fills every species density in kg/m³ for each cell
    /// and returns its velocity in m/s and absolute temperature in K.
    /// Faces are ordered X/Y/Z, then lower/upper.
    pub fn from_fn(
        grid: GridGeometry,
        eos: GasMixtureProperties,
        cfl: f64,
        payload_limit: usize,
        faces: [[GasMixtureFace<'_>; 2]; 3],
        mut initial: impl FnMut([usize; 3], [f64; 3], &mut [f64]) -> ([f64; 3], f64),
    ) -> Result<Self, CompressibleError> {
        check_cfl(cfl)?;
        let mut gas = MixtureModel::new(eos, grid.cell_len(), payload_limit)?;
        let count = gas.eos.species().len();
        let exterior = prepare_exterior(faces, |face, axis, side| {
            Ok(match face {
                GasMixtureFace::Periodic => None,
                GasMixtureFace::SlipWall => Some(ExteriorFace::SlipWall),
                GasMixtureFace::Extrapolated => Some(ExteriorFace::Extrapolated),
                GasMixtureFace::Reservoir {
                    partial_densities,
                    velocity,
                    temperature,
                } => {
                    if partial_densities.len() != count {
                        return Err(CompressibleError::InvalidReservoirComposition {
                            axis,
                            upper: side == 1,
                            expected: count,
                            actual: partial_densities.len(),
                        });
                    }
                    let (state, primitive) = gas
                        .eos
                        .initial_state(partial_densities, velocity, temperature, None)
                        .map_err(|failure| CompressibleError::InvalidReservoir {
                            axis,
                            upper: side == 1,
                            failure,
                        })?;
                    let offset = (2 * axis.index() + side) * count;
                    gas.reservoirs[offset..offset + count].copy_from_slice(partial_densities);
                    Some(ExteriorFace::Reservoir(state, primitive.into()))
                }
            })
        })?;
        let volume = grid.cell_volume();
        let mut core = EulerSimulation::new(
            grid,
            gas,
            exterior,
            cfl,
            payload_limit,
            |gas, cell, p, x| {
                let partial = &mut gas.accepted[cell * count..(cell + 1) * count];
                // Unwritten species are initialization errors. Zero is explicit.
                partial.fill(f64::NAN);
                let (velocity, temperature) = initial(p, x, partial);
                let (state, _) = gas
                    .eos
                    .initial_state(partial, velocity, temperature, Some(cell))
                    .map_err(CompressibleError::InvalidState)?;
                for (species, (&density, budget)) in partial.iter().zip(&mut gas.sums).enumerate() {
                    budget.mass.add(density * volume);
                    if !budget.mass.total().is_finite() {
                        return Err(species_arithmetic(
                            CompressibleStage::Initialization,
                            cell,
                            species,
                        ));
                    }
                }
                Ok(state)
            },
        )?;
        for (k, sum) in core.gas.sums.iter().enumerate() {
            let mass = sum.mass.total();
            core.gas.initial_masses[k] = mass;
            core.gas.balances[k].mass = mass;
        }
        Ok(Self { core })
    }

    pub fn view(&self) -> GasMixtureView<'_> {
        let core = &self.core;
        GasMixtureView {
            geometry: &core.grid,
            eos: &core.gas.eos,
            conservative: &core.accepted,
            partial_densities: &core.gas.accepted,
            species_balances: &core.gas.balances,
            time: core.time,
            generation: core.generation,
            diagnostics: core.diagnostics,
            last_report: core.last_report.as_ref(),
        }
    }

    pub fn allocated_bytes(&self) -> usize {
        self.core.bytes
    }

    /// Advance the mixture and publish every accepted field and budget together.
    pub fn step(
        &mut self,
        requested_dt: f64,
        cancel: impl FnMut(CompressibleCheckpoint) -> bool,
    ) -> Result<CompressibleStepReport<GasMixtureProperties>, CompressibleError> {
        self.core.step(requested_dt, cancel)
    }
}

#[derive(Clone, Copy, Default)]
struct SpeciesSums {
    mass: Compensated,
    outward: [[Compensated; 2]; 3],
}

struct MixtureModel {
    eos: GasMixtureProperties,
    // Flat cell-major partial densities. During an attempt the candidate
    // buffer first accumulates derivatives, then stores updated densities.
    accepted: Vec<f64>,
    candidate: Vec<f64>,
    reservoirs: Vec<f64>,
    sums: Vec<SpeciesSums>,
    initial_masses: Vec<f64>,
    balances: Vec<GasSpeciesBalance>,
    candidate_balances: Vec<GasSpeciesBalance>,
    bytes: usize,
}

impl MixtureModel {
    fn new(
        eos: GasMixtureProperties,
        cells: usize,
        limit: usize,
    ) -> Result<Self, CompressibleError> {
        let species = eos.species().len();
        let field_len = cells
            .checked_mul(species)
            .ok_or(CompressibleError::CapacityOverflow)?;
        let reservoirs_len = species
            .checked_mul(6)
            .ok_or(CompressibleError::CapacityOverflow)?;
        let required = capacity_bytes(&[
            (field_len, 2 * size_of::<f64>()),
            (reservoirs_len, size_of::<f64>()),
            (
                species,
                size_of::<SpeciesSums>() + size_of::<f64>() + 2 * size_of::<GasSpeciesBalance>(),
            ),
            (eos.species.capacity(), size_of::<IdealGas>()),
        ])?;
        let all_bytes = required
            .checked_add(euler_payload(cells)?)
            .ok_or(CompressibleError::CapacityOverflow)?;
        check_payload(all_bytes, limit)?;

        let accepted = reserve(field_len, 0.0)?;
        let candidate = reserve(field_len, 0.0)?;
        let reservoirs = reserve(reservoirs_len, 0.0)?;
        let sums = reserve(species, SpeciesSums::default())?;
        let initial_masses = reserve(species, 0.0)?;
        let balances = reserve(species, GasSpeciesBalance::default())?;
        let candidate_balances = reserve(species, GasSpeciesBalance::default())?;
        let bytes = capacity_bytes(&[
            (accepted.capacity(), size_of::<f64>()),
            (candidate.capacity(), size_of::<f64>()),
            (reservoirs.capacity(), size_of::<f64>()),
            (sums.capacity(), size_of::<SpeciesSums>()),
            (initial_masses.capacity(), size_of::<f64>()),
            (balances.capacity(), size_of::<GasSpeciesBalance>()),
            (
                candidate_balances.capacity(),
                size_of::<GasSpeciesBalance>(),
            ),
            (eos.species.capacity(), size_of::<IdealGas>()),
        ])?;
        Ok(Self {
            eos,
            accepted,
            candidate,
            reservoirs,
            sums,
            initial_masses,
            balances,
            candidate_balances,
            bytes,
        })
    }

    fn diffuse(
        &mut self,
        [left, right]: [usize; 2],
        [rho_l, rho_r]: [f64; 2],
        [pressure_l, pressure_r]: [f64; 2],
        spacing: f64,
    ) -> Result<f64, CompressibleError> {
        let species = self.eos.species();
        let count = species.len();
        let offset_l = left * count;
        let offset_r = right * count;
        let partial_l = &self.accepted[offset_l..offset_l + count];
        let partial_r = &self.accepted[offset_r..offset_r + count];
        let mut r_l = Compensated::default();
        let mut r_r = Compensated::default();
        let mut reference = 0;
        let mut largest_fraction = 0.0;
        for (k, ((l, r), gas)) in partial_l.iter().zip(partial_r).zip(species).enumerate() {
            r_l.add(l * gas.gas_constant());
            r_r.add(r * gas.gas_constant());
            let fraction_sum = l / rho_l + r / rho_r;
            if fraction_sum > largest_fraction {
                largest_fraction = fraction_sum;
                reference = k;
            }
        }
        let face_temperature = 0.5 * (pressure_l / r_l.total()) + 0.5 * (pressure_r / r_r.total());
        let cp = |gas: IdealGas| gas.cv() + gas.gas_constant();
        let reference_cp = cp(species[reference]);
        // These weights are harmonic face density divided by each cell's
        // density. Neither weight exceeds two, even at large density ratios.
        let density_scale = rho_l.max(rho_r);
        let normalized_l = rho_l / density_scale;
        let normalized_r = rho_r / density_scale;
        let denominator = normalized_l + normalized_r;
        let weight_l = 2.0 * normalized_r / denominator;
        let weight_r = 2.0 * normalized_l / denominator;
        let coefficient = self.eos.mass_diffusivity_m2_s / spacing;
        let mut flux_sum = Compensated::default();
        let mut enthalpy_flux = Compensated::default();
        let mut deposit = |species: usize, flux: f64| {
            let l = offset_l + species;
            let r = offset_r + species;
            let rate = flux / spacing;
            self.candidate[l] -= rate;
            self.candidate[r] += rate;
            if !self.candidate[l].is_finite() || !self.candidate[r].is_finite() {
                return Err(species_arithmetic(
                    CompressibleStage::Candidate,
                    left,
                    species,
                ));
            }
            Ok(())
        };
        for (k, &gas) in species.iter().enumerate() {
            if k == reference {
                continue;
            }
            let flux = coefficient * (weight_l * partial_l[k] - weight_r * partial_r[k]);
            deposit(k, flux)?;
            flux_sum.add(flux);
            enthalpy_flux.add((cp(gas) - reference_cp) * flux);
        }
        // Recover the dominant component's flux from the others so that
        // roundoff corrections do not create flux in a trace species.
        deposit(reference, -flux_sum.total())?;
        Ok(face_temperature * enthalpy_flux.total())
    }
}

fn species_arithmetic(stage: CompressibleStage, cell: usize, species: usize) -> CompressibleError {
    CompressibleError::Arithmetic(failure(
        stage,
        Some(cell),
        Some(5 + species),
        CompressibleCause::Arithmetic,
    ))
}

impl GasModel for MixtureModel {
    type Properties = GasMixtureProperties;

    fn properties(&self) -> GasMixtureProperties {
        self.eos.clone()
    }

    fn uses_hllc_flux(&self) -> bool {
        self.eos.hllc
    }

    fn method(&self, _: bool) -> &'static str {
        match (self.uses_hllc_flux(), self.eos.mass_diffusivity_m2_s > 0.0) {
            (true, true) => "hllc-ideal-gas-mixture-common-diffusivity-v1",
            (true, false) => "hllc-euler-ideal-gas-mixture-v1",
            (false, true) => "llf-ideal-gas-mixture-common-diffusivity-v1",
            (false, false) => "llf-euler-ideal-gas-mixture-v1",
        }
    }

    fn allocated_bytes(&self) -> usize {
        self.bytes
    }

    fn diffusion_rate(&self, grid: &GridGeometry) -> f64 {
        let diffusivity = self.eos.mass_diffusivity_m2_s;
        grid.spacing()
            .into_iter()
            .zip(grid.counts())
            .filter(|&(_, count)| count > 1)
            .map(|(dx, _)| 4.0 * ((diffusivity / dx) / dx))
            .sum()
    }

    fn primitive(
        &self,
        state: ConservativeState,
        buffer: CellBuffer,
        stage: CompressibleStage,
        cell: usize,
    ) -> Result<CompressiblePrimitive, CompressibleFailure> {
        let field = match buffer {
            CellBuffer::Accepted => &self.accepted,
            CellBuffer::Candidate => &self.candidate,
        };
        let count = self.eos.species().len();
        let partial = &field[cell * count..(cell + 1) * count];
        self.eos
            .composition(partial, stage, Some(cell))?
            .primitive(state, stage, Some(cell))
    }

    fn reset_candidate(&mut self) {
        self.candidate.fill(0.0);
        self.sums.fill(SpeciesSums::default());
    }

    fn transport(
        &mut self,
        face: TransportFace,
        flux: SpeciesTransport,
        scale: FluxScale,
    ) -> Result<Option<f64>, CompressibleError> {
        let count = self.eos.species().len();
        match face {
            TransportFace::Interior {
                left,
                right,
                densities,
                pressures,
            } => {
                for k in 0..count {
                    let l = left * count + k;
                    let r = right * count + k;
                    let rate = flux.advected(self.accepted[l], self.accepted[r]) / scale.spacing;
                    self.candidate[l] -= rate;
                    self.candidate[r] += rate;
                    if !self.candidate[l].is_finite() || !self.candidate[r].is_finite() {
                        return Err(species_arithmetic(CompressibleStage::Candidate, left, k));
                    }
                }
                if self.eos.mass_diffusivity_m2_s > 0.0 {
                    return self
                        .diffuse([left, right], densities, pressures, scale.spacing)
                        .map(Some);
                }
            }
            TransportFace::Open {
                cell,
                axis,
                side,
                reservoir,
            } => {
                for k in 0..count {
                    let i = cell * count + k;
                    let inside = self.accepted[i];
                    let outside = if reservoir {
                        self.reservoirs[(2 * axis + side) * count + k]
                    } else {
                        inside
                    };
                    let outward = if side == 0 {
                        -flux.advected(outside, inside)
                    } else {
                        flux.advected(inside, outside)
                    };
                    let rate = outward / scale.spacing;
                    self.candidate[i] -= rate;
                    if !self.candidate[i].is_finite() {
                        return Err(species_arithmetic(CompressibleStage::Candidate, cell, k));
                    }
                    let sum = &mut self.sums[k].outward[axis][side];
                    sum.add((rate * scale.dt) * scale.volume);
                    if !sum.total().is_finite() {
                        return Err(species_arithmetic(CompressibleStage::Diagnostics, cell, k));
                    }
                }
            }
        }
        Ok(None)
    }

    fn advance_cell(
        &mut self,
        cell: usize,
        dt: f64,
        volume: f64,
        state: &mut ConservativeState,
    ) -> Result<(), CompressibleError> {
        let count = self.eos.species().len();
        let mut density = Compensated::default();
        for (k, sum) in self.sums.iter_mut().enumerate() {
            let i = cell * count + k;
            let partial = self.accepted[i] + dt * self.candidate[i];
            check_partial_density(partial, CompressibleStage::Candidate, Some(cell), k)
                .map_err(CompressibleError::InvalidState)?;
            self.candidate[i] = partial;
            density.add(partial);
            sum.mass.add(partial * volume);
            if !sum.mass.total().is_finite() {
                return Err(species_arithmetic(CompressibleStage::Diagnostics, cell, k));
            }
        }
        // Use the sum of the transported species as the authoritative density.
        // Their shared species fluxes sum to the total mass flux in exact arithmetic.
        state[0] = density.total();
        Ok(())
    }

    fn finalize_candidate(&mut self) -> Result<(), CompressibleError> {
        for (k, sum) in self.sums.iter().enumerate() {
            let mass = sum.mass.total();
            let change = mass - self.balances[k].mass;
            let initial_mass_change = mass - self.initial_masses[k];
            let boundary_transfer = sum.outward.map(|pair| pair.map(Compensated::total));
            let mut residual = Compensated::default();
            residual.add(change);
            for &transfer in boundary_transfer.iter().flatten() {
                residual.add(transfer);
            }
            let ledger_residual = residual.total();
            if !ledger_residual.is_finite() || !initial_mass_change.is_finite() {
                return Err(CompressibleError::Arithmetic(failure(
                    CompressibleStage::Diagnostics,
                    None,
                    Some(5 + k),
                    CompressibleCause::Arithmetic,
                )));
            }
            self.candidate_balances[k] = GasSpeciesBalance {
                mass,
                boundary_transfer,
                ledger_residual,
                initial_mass_change,
            };
        }
        Ok(())
    }

    fn publish(&mut self) {
        std::mem::swap(&mut self.accepted, &mut self.candidate);
        std::mem::swap(&mut self.balances, &mut self.candidate_balances);
    }
}
