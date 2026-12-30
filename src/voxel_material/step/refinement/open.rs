//! Physical openings and coarse/fine interfaces have distinct reservoirs.
use super::{
    Error, Interface, OpenExchange, RefinedCutCells, Report, Simulation, Stage, State, WallBlock,
    checked,
};
use crate::{
    Axis,
    voxel_material::{OpenBoundaries, transport::net_open_volume},
};

impl RefinedCutCells {
    /// Recompute initial velocities together before taking any steps.
    /// Requires a velocity inlet and two-way shared advection. Uses the
    /// configured startup count for extra interior projection pairs,
    /// returning zero for a full-domain child or a zero count.
    ///
    /// Both levels start from rest with prescribed inlet speeds. Gravity
    /// and pressure at physical openings apply only during actual steps.
    /// This changes no pressure history, time, generation or load report.
    /// Failed or cancelled attempts leave both accepted fields intact.
    pub fn initialize_coupled_inlet(
        &mut self,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<u8, Error> {
        self.initialize_inlet(false, &mut cancelled)
    }

    /// As [`Self::initialize_coupled_inlet`], also constrain the first
    /// moments of artificial boundary fluxes during initialization and
    /// subsequent steps. Requires subface pressure and positive startup
    /// passes. Reinitializing normally or selecting a new two-way mode
    /// clears this option. Check the influence on forces before use.
    pub fn initialize_balanced_inlet(
        &mut self,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<u8, Error> {
        self.initialize_inlet(true, &mut cancelled)
    }

    fn initialize_inlet(
        &mut self,
        balanced: bool,
        cancelled: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<u8, Error> {
        let passes = self
            .two_way
            .filter(|p| {
                p.shared_advection
                    && (!balanced || (p.pressure.subfaces.is_some() && p.startup > 0))
            })
            .ok_or(Error::UnsupportedWallRefinement)?
            .startup;
        if self.parent.state.generation() != 0 || !self.parent.state.open.has_velocity_inlet() {
            return Err(Error::UnsupportedWallRefinement);
        }
        if passes == 0 || !self.child.state.refinement_axes().contains(&true) {
            return Ok(0);
        }
        let levels = [&mut self.parent, &mut self.child];
        for level in levels {
            // A cancelled interval may have left arbitrary trial data.
            let scratch = &mut level.candidate;
            scratch.open = level.state.open;
            scratch
                .liquid_fraction
                .copy_from_slice(&level.state.liquid_fraction);
            for u in &mut scratch.velocity {
                u.fill(0.);
            }
            super::super::impose_inlets(scratch);
        }
        super::feedback::initialize(
            &mut self.parent,
            &mut self.child,
            self.block,
            passes,
            balanced,
            cancelled,
        )?;
        if cancelled(Stage::BeforeCommit) {
            return Err(Error::Cancelled);
        }
        for level in [&mut self.parent, &mut self.child] {
            std::mem::swap(&mut level.state.velocity, &mut level.candidate.velocity);
        }
        if let Some(p) = &mut self.two_way {
            p.pressure.balanced = balanced;
        }
        Ok(passes)
    }
}

impl WallBlock {
    // Each axis either spans both physical planes or gets prescribed
    // normal speeds on two artificial planes. Never copy reservoirs to
    // those artificial boundaries.
    pub(super) fn open_boundaries(self, parent: &State) -> OpenBoundaries {
        self.physical_faces(parent.open)
    }

    pub(super) fn physical_faces(self, open: OpenBoundaries) -> OpenBoundaries {
        OpenBoundaries(std::array::from_fn(|d| {
            if self.low[d] == 0 {
                open.0[d]
            } else {
                [None; 2]
            }
        }))
    }

    pub(super) fn with_pressure_axis(
        mut self,
        parent: &State,
        previous: Option<Self>,
    ) -> Result<Self, Error> {
        // Preserve a pressure axis added on an earlier expansion, even
        // when the new padding reaches a second pressure boundary.
        if let Some(old) = previous {
            for d in 0..3 {
                if old.low[d] == 0 {
                    self.low[d] = 0;
                    self.high[d] = old.high[d];
                }
            }
        }
        let open = self.open_boundaries(parent);
        if open.has_velocity_inlet() && !open.has_pressure() {
            let (axis, _) = parent
                .open
                .pressure_anchor()
                .ok_or(Error::OpenPressureRequired)?;
            let d = axis.index();
            self.low[d] = 0;
            self.high[d] = parent.grid.counts()[d];
            self.grid(&parent.grid)?;
        }
        Ok(self)
    }
}

// The parent constructor has already projected inlet speeds. Supply
// matching interface rates to the initial fine velocity, with zero
// pressure data for the initial correction just as on the parent.
// Leave time, pressure history and all interval budgets untouched.
pub(super) fn seed(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
) -> Result<(), Error> {
    if !parent.state.open.has_velocity_inlet() || !child.state.refinement_axes().contains(&true) {
        return Ok(());
    }
    parent.transport.close_flux(
        &parent.state,
        parent.config.pressure.divergence_limit,
        || false,
    )?;
    let boundary = Interface {
        block,
        parent: &parent.state,
        flux: &parent.transport,
    };
    boundary.impose(&mut child.state)?;
    let initial = child.projection.project_with_face_pressure(
        &child.state,
        child.state.velocity.each_ref().map(Vec::as_slice),
        1.,
        child.config.pressure,
        true,
        || false,
    )?;
    for axis in Axis::ALL {
        child.state.velocity[axis.index()].copy_from_slice(initial.velocity(axis));
    }
    boundary.check(&child.state, false)?;
    Ok(())
}

// Covered pressure faces have no coarse viscous mass. They are also
// outside the interior restriction stencil. Supply the predictor from
// the four fine half cells before the global projection, leaving inlet
// speeds and all uncovered faces untouched. Open faces are fully wet.
pub(super) fn restrict_outlets(
    outer: &mut State,
    inner: &State,
    block: WallBlock,
) -> Result<(), Error> {
    for axis in Axis::ALL {
        let d = axis.index();
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        for (side, face) in inner.open.0[d].iter().enumerate() {
            if face.and_then(|value| value.pressure()).is_none() {
                continue;
            }
            for j in block.low[b]..block.high[b] {
                for i in block.low[a]..block.high[a] {
                    let mut p = [0; 3];
                    p[d] = side * outer.grid.counts()[d];
                    p[a] = i;
                    p[b] = j;
                    let samples = block
                        .children(axis, p)
                        .map(|q| 0.25 * inner.velocity[d][inner.grid.face_unchecked(axis, q)]);
                    outer.velocity[d][outer.grid.face_unchecked(axis, p)] =
                        super::sum(samples.into_iter())?;
                }
            }
        }
    }
    Ok(())
}

fn add<const N: usize>(outer: &mut [f64; N], inner: [f64; N]) -> Result<(), Error> {
    for (value, increment) in outer.iter_mut().zip(inner) {
        *value = checked(*value + increment)?;
    }
    Ok(())
}

pub(super) fn exchange(
    parent: &Simulation,
    child: &Simulation,
    coarse: &Report,
    fine: &Report,
) -> Result<[[OpenExchange; 2]; 3], Error> {
    if child.state.open.is_empty() {
        return Ok(coarse.transport.open_exchange);
    }
    if !child.state.refinement_axes().contains(&true) {
        return Ok(fine.transport.open_exchange);
    }
    let mut exterior = parent
        .transport
        .uncovered_exchange()
        .ok_or(Error::UnsupportedWallRefinement)?;
    for (d, pair) in exterior.iter_mut().enumerate() {
        for (side, face) in pair.iter_mut().enumerate() {
            if child.state.open.0[d][side].is_none() {
                continue;
            }
            let fine = fine.transport.open_exchange[d][side];
            add(&mut face.volume_in_m3, fine.volume_in_m3)?;
            add(&mut face.volume_out_m3, fine.volume_out_m3)?;
            add(&mut face.momentum_in_kg_m_s, fine.momentum_in_kg_m_s)?;
            add(&mut face.momentum_out_kg_m_s, fine.momentum_out_kg_m_s)?;
        }
    }
    // The fluid has fixed volume and composition, and each coarse/fine
    // interface cancels in the composite domain.
    for phase in 0..2 {
        let (net, _) = net_open_volume(&exterior, phase)?;
        let budget =
            checked(coarse.transport.phase_budgets[phase] + fine.transport.phase_budgets[phase])?;
        if net.abs() > budget {
            return Err(Error::Balance {
                stage: "nested open volume",
                actual: net.abs(),
                budget,
            });
        }
    }
    Ok(exterior)
}

// Project the coarse transport sample first. Its closed volume rates
// prescribe the mean of the four fine normal velocities on each tile.
// The final physical pressure exchange is still performed at the endpoint.
pub(super) fn sample_pair(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    two_way: Option<super::FeedbackPasses>,
    dt: f64,
    cancelled: &mut dyn FnMut(Stage) -> bool,
) -> Result<(), Error> {
    if !parent.sampling(&parent.state) {
        return Ok(());
    }
    parent.sample_inlet(dt, None, |_, _| Ok(()), cancelled)?;
    if !child.state.refinement_axes().contains(&true) {
        return child.sample_inlet(dt, None, |_, _| Ok(()), cancelled);
    }
    let coarse = parent
        .transport_sample
        .as_ref()
        .ok_or(Error::InvalidInletRamp)?;
    parent
        .transport
        .close_flux(coarse, parent.config.pressure.divergence_limit, || {
            cancelled(Stage::Transport)
        })?;
    let boundary = Interface {
        block,
        parent: coarse,
        flux: &parent.transport,
    };
    child.sample_inlet(
        dt,
        None,
        |sample, start| {
            // Use the accepted child deviations, including the pressure
            // correction, as the starting point for the provisional solve.
            if let Some(passes) = two_way {
                boundary.impose_offsets(
                    sample,
                    passes.pressure.offsets(&start.velocity),
                    passes.pressure.balanced,
                )?;
            } else {
                boundary.impose(sample)?;
            }
            Ok(())
        },
        cancelled,
    )?;
    boundary.check(
        child
            .transport_sample
            .as_ref()
            .ok_or(Error::InvalidInletRamp)?,
        two_way.is_some(),
    )?;
    Ok(())
}
