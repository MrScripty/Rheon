//! Optional gas origin in the Cartesian display and divided controls.
use super::{
    Budget, CutCellGeometry, Error, FluidFragment, GasTag, GasTagReport, MovingCutTank, State,
};
use crate::{
    cut_cell::MAX_PARTS,
    voxel_material::moving::fragments::{distribute, mean_tag},
};

impl MovingCutTank {
    /// Additional persistent host payload when enabling one gas label at
    /// the initial pose. A step also needs labels in the trial partitions.
    pub fn gas_tag_payload(state: &State) -> Result<usize, Error> {
        let count = state
            .cut_cell_geometry()
            .map_or(0, CutCellGeometry::split_count);
        let parts = count
            .checked_mul(size_of::<[f64; MAX_PARTS]>())
            .ok_or(Error::CapacityOverflow)?;
        GasTag::payload(state)?
            .checked_add(parts)
            .ok_or(Error::CapacityOverflow)
    }

    /// Follow gas through moving cut cells, including births, deaths and
    /// throughflow. Initial entries are tagged volumes per fluid volume.
    /// Inflow entries are the fraction of the gas carrying the label.
    /// See [super::super::GeometricTank::enable_gas_tag] for the input layout.
    /// Each part initially has the same concentration in its gas. Use
    /// [Self::initialize_fragment_gas_tags] to label pockets independently.
    /// Not available with a [super::StretchedGrid].
    pub fn enable_gas_tag(&mut self, initial: &[f64], inflow: [[f64; 2]; 3]) -> Result<(), Error> {
        if self.sim.state.stretch.is_some() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        let Some(data) = self.fragments.as_mut() else {
            return self.sim.configure_gas_tag(initial, inflow);
        };
        let sim = &mut self.sim;
        if sim.state.generation() != 0 || sim.transport.gas_tag.is_some() {
            return Err(Error::InvalidSettings);
        }
        let mut budget = Budget {
            used: sim.allocated_bytes,
            limit: sim.config.memory_limit,
        };
        let mut values = budget.filled(data.fraction.len(), [0.; MAX_PARTS])?;
        let (tag, total) = GasTag::new(&sim.state, initial, inflow, budget.used, budget.limit)?;
        for ((c, water), row) in data
            .geometry
            .cells()
            .iter()
            .zip(&data.fraction)
            .zip(&mut values)
        {
            *row = distribute(
                sim.state.liquid_fraction()[c.cell],
                initial[c.cell],
                c.volume_m3,
                *water,
            );
        }
        data.tag = Some(values);
        sim.allocated_bytes = total;
        sim.transport.gas_tag = Some(tag);
        Ok(())
    }

    /// Set tagged gas volume per open volume in each initial fragment.
    /// Each value must be between zero and one minus the liquid fraction.
    /// Call after enabling the tag and before the first accepted step.
    pub fn initialize_fragment_gas_tags(
        &mut self,
        mut fraction: impl FnMut(FluidFragment) -> f64,
    ) -> Result<(), Error> {
        let sim = &mut self.sim;
        let data = self
            .fragments
            .as_mut()
            .ok_or(Error::UnsupportedCutCellPhysics)?;
        if sim.state.generation() != 0 {
            return Err(Error::InvalidSettings);
        }
        let tag = sim
            .transport
            .gas_tag
            .as_mut()
            .ok_or(Error::InvalidSettings)?;
        let mut budget = Budget {
            used: sim.allocated_bytes,
            limit: sim.config.memory_limit,
        };
        let mut values = budget.filled(data.fraction.len(), [0.; MAX_PARTS])?;
        let mut parts = data.fragments(false);
        for (row, c) in values.iter_mut().zip(data.geometry.cells()) {
            for (v, t) in c.volume_m3.into_iter().zip(row) {
                if v > 0. {
                    let part = parts.next().ok_or(Error::GeometryMismatch)?;
                    *t = fraction(part);
                    if !(0.0..=1. - part.liquid_fraction).contains(t) {
                        return Err(Error::InvalidFraction { cell: c.cell });
                    }
                }
            }
        }
        drop(parts);
        data.tag
            .as_mut()
            .ok_or(Error::InvalidSettings)?
            .copy_from_slice(&values);
        for ((c, water), row) in data.geometry.cells().iter().zip(&data.fraction).zip(values) {
            tag.initial_mut()[c.cell] =
                mean_tag(c, *water, row, sim.state.liquid_fraction()[c.cell]);
        }
        Ok(())
    }

    /// Tagged volume per unit of open fluid volume at the accepted pose.
    /// A divided cell reports the aggregate over all its wet controls.
    pub fn tagged_gas_fraction(&self) -> Option<&[f64]> {
        self.sim.transport.gas_tag.as_ref().map(GasTag::fraction)
    }

    /// Label inventory and transfers in the last accepted interval.
    pub fn gas_tag_report(&self) -> Option<GasTagReport> {
        self.sim.transport.gas_tag.as_ref().and_then(GasTag::report)
    }
}
