//! Advance one or two momentum fields from their frozen mass fluxes.
//! Every stage consumes a complete source and writes a separate destination.
//! Corrections to that destination enter the next RK stage on both devices.
use super::InterfaceAdvection;
use super::{
    CompositeImpulse, MomentumFluxes, MomentumStage, MomentumWork, TransportReport,
    VoxelMaterialError as Error, VoxelMaterialState as State, reflux,
};
use crate::voxel_material::WallBlock;

pub(in crate::voxel_material) struct TransportStep<'a> {
    pub(super) state: &'a State,
    pub(super) fraction: &'a [f64],
    pub(super) dt: f64,
    pub(super) fluxes: MomentumFluxes<'a>,
    pub(super) velocity: &'a mut [Vec<f64>; 3],
    pub(super) work: &'a mut MomentumWork,
    pub(super) report: TransportReport,
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub(super) gpu: Option<&'a mut rheon_cuda::CutWorkspace>,
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub(super) full_pressure: Option<&'a [f64]>,
}

pub(super) struct Update<'a> {
    pub state: &'a State,
    pub fraction: &'a [f64],
    pub fluxes: MomentumFluxes<'a>,
    pub stage: MomentumStage<'a>,
    pub out: &'a mut [Vec<f64>; 3],
    pub report: &'a mut TransportReport,
}

impl TransportStep<'_> {
    fn stages(&self) -> usize {
        match self.work {
            MomentumWork::Donor => 1,
            MomentumWork::Limited(_) => 2,
            MomentumWork::Centered(..) => 3,
        }
    }

    fn advance(&mut self, index: usize) -> Result<Update<'_>, Error> {
        use MomentumStage::*;
        let (stage, out) = match (&mut *self.work, index) {
            (MomentumWork::Donor, 0) => (Donor, &mut *self.velocity),
            (MomentumWork::Limited(buffer), 0) => (LimitedFirst, buffer),
            (MomentumWork::Limited(buffer), 1) => (LimitedFinal(buffer), &mut *self.velocity),
            (MomentumWork::Centered(..), 0) => (CenteredFirst, &mut *self.velocity),
            (MomentumWork::Centered(buffer, _), 1) => (CenteredSecond(self.velocity), buffer),
            (MomentumWork::Centered(buffer, _), 2) => (CenteredFinal(buffer), &mut *self.velocity),
            _ => unreachable!("stage count determined by the momentum workspace"),
        };
        let fluxes = self.fluxes;
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        let fluxes = if matches!(stage, CenteredFirst | CenteredSecond(_) | CenteredFinal(_))
            && let Some(gpu) = self.gpu.as_deref_mut()
        {
            let (courant, defect) = fluxes.cuda_interior(
                gpu,
                self.state,
                self.fraction,
                self.dt,
                (stage, self.full_pressure),
                out,
            )?;
            self.report.mass_courant = self.report.mass_courant.max(courant);
            self.report.dual_continuity_max = self.report.dual_continuity_max.max(defect);
            MomentumFluxes {
                centered_interior: true,
                ..fluxes
            }
        } else {
            fluxes
        };
        let (courant, defect) =
            fluxes.advect_stage(self.state, self.fraction, self.dt, stage, out)?;
        self.report.mass_courant = self.report.mass_courant.max(courant);
        self.report.dual_continuity_max = self.report.dual_continuity_max.max(defect);
        Ok(Update {
            state: self.state,
            fraction: self.fraction,
            fluxes,
            stage,
            out,
            report: &mut self.report,
        })
    }

    pub(in crate::voxel_material) fn finish(
        mut self,
        mut cancel: impl FnMut() -> bool,
        mut impulse: Option<&mut super::DualImpulse>,
    ) -> Result<TransportReport, Error> {
        let dt = self.dt;
        for index in 0..self.stages() {
            let update = self.advance(index)?;
            if let Some(impulse) = impulse.as_deref_mut() {
                impulse.accumulate(&update, dt, &mut cancel)?;
            }
            if cancel() {
                return Err(Error::Cancelled);
            }
        }
        Ok(self.report)
    }

    pub(in crate::voxel_material) fn finish_region(
        mut self,
        block: WallBlock,
        fine: bool,
        mut cancel: impl FnMut() -> bool,
        audit: &mut CompositeImpulse,
    ) -> Result<TransportReport, Error> {
        let dt = self.dt;
        for index in 0..self.stages() {
            let update = self.advance(index)?;
            audit.region(&update, (!fine).then_some((block, false)), dt, &mut cancel)?;
            if cancel() {
                return Err(Error::Cancelled);
            }
        }
        Ok(self.report)
    }

    pub(in crate::voxel_material) fn paired(
        self,
        fine: TransportStep<'_>,
        block: WallBlock,
        trace: InterfaceAdvection,
        cancel: impl FnMut() -> bool,
    ) -> Result<(TransportReport, TransportReport), Error> {
        self.paired_audited(fine, block, trace, cancel, None)
    }

    pub(in crate::voxel_material) fn paired_audited(
        mut self,
        mut fine: TransportStep<'_>,
        block: WallBlock,
        trace: InterfaceAdvection,
        mut cancel: impl FnMut() -> bool,
        mut audit: Option<&mut CompositeImpulse>,
    ) -> Result<(TransportReport, TransportReport), Error> {
        debug_assert_eq!(self.stages(), fine.stages());
        debug_assert_eq!(self.dt, fine.dt);
        let dt = self.dt;
        for index in 0..self.stages() {
            let coarse_update = self.advance(index)?;
            if cancel() {
                return Err(Error::Cancelled);
            }
            let fine_update = fine.advance(index)?;
            if let Some(ledger) = audit.as_deref_mut() {
                ledger.region(&coarse_update, Some((block, true)), dt, &mut cancel)?;
                ledger.region(&fine_update, None, dt, &mut cancel)?;
            }
            reflux::couple(
                coarse_update,
                fine_update,
                block,
                trace,
                dt,
                &mut cancel,
                audit.as_deref_mut(),
            )?;
            if cancel() {
                return Err(Error::Cancelled);
            }
        }
        Ok((self.report, fine.report))
    }
}
