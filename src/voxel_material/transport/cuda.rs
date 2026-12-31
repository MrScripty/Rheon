//! Device scalar fluxes cover all cells, including reservoirs and seams.
//! Sparse time integration, momentum near cuts and boundaries, and ordered
//! phase and momentum budgets remain on the host.
use super::scalar;
use super::{
    COURANT_LIMIT, MomentumFluxes, MomentumStage, OpenExchange, PhaseTotals, TransportWorkspace,
    VoxelMaterialError, VoxelMaterialState, checked, phase_volumes,
};
use crate::voxel_material::gamma;
use rheon_cuda::{CutWorkspace, MomentumInput, PhaseInput, PhaseOutput};

impl MomentumFluxes<'_> {
    pub(super) fn cuda_interior(
        &self,
        device: &mut CutWorkspace,
        state: &VoxelMaterialState,
        fraction: &[f64],
        dt: f64,
        (stage, full_pressure): (MomentumStage<'_>, Option<&[f64]>),
        out: &mut [Vec<f64>; 3],
    ) -> Result<(f64, f64), VoxelMaterialError> {
        let cut = state
            .cut_cell_geometry()
            .ok_or(VoxelMaterialError::IncompatibleSolidGeometry)?;
        let original = state.velocity.each_ref().map(Vec::as_slice);
        let input = match stage {
            MomentumStage::Donor => MomentumInput::Donor(
                self.local_donors
                    .map_or(original, |(mean, _)| mean.each_ref().map(Vec::as_slice)),
            ),
            MomentumStage::CenteredFirst => MomentumInput::CenteredFirst(original),
            MomentumStage::CenteredSecond(v) => MomentumInput::CenteredSecond {
                original,
                current: v.each_ref().map(Vec::as_slice),
            },
            MomentumStage::CenteredFinal(v) => MomentumInput::CenteredFinal {
                original,
                current: v.each_ref().map(Vec::as_slice),
            },
            _ => return Err(VoxelMaterialError::UnsupportedLocalTransport),
        };
        let params = [
            self.grid.cell_volume(),
            dt,
            state.materials.liquid().density(),
            state.materials.gas().density(),
            gamma(64)?,
        ];
        let [courant, defect, error, budget] = device
            .momentum_stage_with_pressure(
                params,
                [
                    full_pressure.unwrap_or_else(|| cut.fluid_volumes()),
                    state.liquid_fraction(),
                    fraction,
                    self.mass_defect,
                ],
                input,
                self.j.each_ref().map(Vec::as_slice),
                out.each_mut().map(Vec::as_mut_slice),
                full_pressure.map(|_| self.grid.spacing().map(|h| self.grid.cell_volume() / h)),
            )
            .map_err(|e| VoxelMaterialError::CudaMomentumFailure(e.to_string()))?;
        if checked(courant)? > COURANT_LIMIT {
            return Err(VoxelMaterialError::Courant {
                actual: courant,
                limit: COURANT_LIMIT,
            });
        }
        if checked(error)? > checked(budget)? {
            return Err(VoxelMaterialError::Balance {
                stage: "dual mass continuity",
                actual: error,
                budget,
            });
        }
        Ok((courant, checked(defect)?))
    }
}

type PhaseReport = ([[OpenExchange; 2]; 3], ([f64; 2], [f64; 2], f64, f64));

impl TransportWorkspace {
    pub(super) fn cuda_phase(
        &mut self,
        device: &mut CutWorkspace,
        state: &VoxelMaterialState,
        dt: f64,
        steps: usize,
        trace: &[f64],
        [fraction, scale]: [&mut [f64]; 2],
    ) -> Result<PhaseReport, VoxelMaterialError> {
        let cut = state
            .cut_cell_geometry()
            .ok_or(VoxelMaterialError::IncompatibleSolidGeometry)?;
        let centered = self.momentum_transport().is_centered();
        let supported = match self.momentum_transport() {
            super::MomentumTransport::DonorCell => self.local.is_some(),
            super::MomentumTransport::Centered | super::MomentumTransport::Incremental => {
                self.local.is_none() && steps == 1
            }
            _ => false,
        };
        if !supported || self.diffusion.is_some() {
            return Err(VoxelMaterialError::UnsupportedLocalTransport);
        }
        let parameters = [
            self.grid.cell_volume(),
            dt,
            state.materials.liquid().density(),
            state.materials.gas().density(),
            gamma(64)?,
            gamma(128)?,
        ];
        if state.outside.as_flattened().iter().any(Option::is_some) || state.stream.is_some() {
            return Err(VoxelMaterialError::UnsupportedLocalTransport);
        }
        let mut reservoir = state
            .open
            .0
            .map(|pair| pair.map(|side| side.map(|face| face.inflow().liquid_fraction)));
        for (d, boundary) in reservoir.iter_mut().enumerate() {
            if let Some(f) = state.interface_phase[d] {
                *boundary = [Some(f); 2];
            }
        }
        let input = PhaseInput {
            periodic: state.periodic_axes(),
            steps,
            parameters,
            reservoir,
            volumes: cut.fluid_volumes(),
            old: state.liquid_fraction(),
            trace,
            rates: self.q.each_ref().map(Vec::as_slice),
        };
        let output = PhaseOutput {
            fraction,
            defect: &mut self.mass_defect,
            scale,
            mass: self.j.each_mut().map(Vec::as_mut_slice),
            liquid: if !centered
                && state.open.is_empty()
                && !state.refinement_axes().contains(&true)
            {
                None
            } else {
                Some(self.h.each_mut().map(Vec::as_mut_slice))
            },
        };
        let [courant, defect, error, budget] = device
            .phase(input, output)
            .map_err(|e| VoxelMaterialError::CudaTransportFailure(e.to_string()))?;
        if checked(courant)? > COURANT_LIMIT {
            return Err(VoxelMaterialError::Courant {
                actual: courant,
                limit: COURANT_LIMIT,
            });
        }
        if scalar(error)? > scalar(budget)? {
            return Err(VoxelMaterialError::Balance {
                stage: "cell phase and mass flux",
                actual: error,
                budget,
            });
        }
        let mut totals = PhaseTotals::default();
        for (i, &v) in cut.fluid_volumes().iter().enumerate() {
            if v == 0.0 {
                continue;
            }
            let value = scalar(fraction[i])?;
            if !(0.0..=1.0).contains(&value) {
                return Err(VoxelMaterialError::InvalidFraction { cell: i });
            }
            totals.accumulate(
                [v, scalar(scale[i])?, value, trace[i]],
                dt,
                self.residual[i],
            )?;
        }
        let before = phase_volumes(state, state.liquid_fraction())?;
        let exchange = self.open_exchange(state, dt)?;
        let (after, bounds) = totals.finish(state, fraction, before, &exchange)?;
        Ok((exchange, (after, bounds, courant, checked(defect)?)))
    }
}
