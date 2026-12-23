//! Conservative provenance of one part of the gas. The water transport
//! already determined how much gas moves. Only its origin remains unknown.
use super::{
    Donor, VoxelMaterialError as Error, VoxelMaterialState as State, allocate, capacity,
    check_limit, coordinate, donor, face_side, payload, phase, phase_sum, scalar, upper,
};
use crate::Axis;

pub(super) struct Transfers<'a> {
    pub dt: f64,
    pub rates: [&'a [Vec<f64>; 3]; 2],
    /// Divergence in m³/s on the fixed grid.
    pub residual: &'a [f64],
}

impl Transfers<'_> {
    // Use the same subtraction, sign and time interval as the phase
    // exchange ledger, including at pressure faces.
    fn gas(&self, d: usize, face: usize) -> (f64, f64) {
        let [q, h] = self.rates;
        let rate = q[d][face];
        (rate, self.dt * (rate - h[d][face]).abs())
    }
}

/// A gas label's inventory and boundary transfers for one accepted interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GasTagReport {
    /// Total tagged gas at the end of the interval in m³.
    pub volume_m3: f64,
    /// Tagged gas entering through each opening, indexed by `[axis][low/high]`.
    pub volume_in_m3: [[f64; 2]; 3],
    /// Tagged gas leaving through each opening, indexed by `[axis][low/high]`.
    pub volume_out_m3: [[f64; 2]; 3],
    /// Absolute difference between inventory change and net inflow in m³.
    pub balance_error_m3: f64,
    /// Allowance for floating-point operations and volume-flux residuals.
    pub budget_m3: f64,
}

struct Level {
    fraction: Vec<f64>,
    report: Option<GasTagReport>,
}

pub(in crate::voxel_material) struct GasTag {
    pub(super) inflow: [[f64; 2]; 3],
    accepted: Level,
    trial: Level,
}

fn volume(state: &State, values: &[f64]) -> Result<f64, Error> {
    let Some(cut) = state.cut_cell_geometry() else {
        // The dry entries are zero. Sum first so a trace can survive
        // even if its volume in any one voxel is below one f64 spacing.
        return scalar(state.geometry().cell_volume() * phase_sum(values.iter().copied())?);
    };
    let peak = values.iter().copied().fold(0., f64::max);
    if peak == 0. {
        return Ok(0.);
    }
    let terms = values.iter().zip(cut.fluid_volumes());
    scalar(peak * phase_sum(terms.map(|(&t, &v)| (t / peak) * v))?)
}

// Scale all concentrations by the largest so far. A uniform tag then
// gives equal numerator and denominator, even for a subnormal tag.
#[derive(Clone, Copy, Default)]
pub(in crate::voxel_material) struct Mixture {
    volume: f64,
    peak: f64,
    weighted: f64,
}

impl Mixture {
    pub(in crate::voxel_material) fn add(&mut self, volume: f64, concentration: f64) {
        if volume == 0. {
            return;
        }
        self.volume += volume;
        if concentration > self.peak {
            self.weighted *= self.peak / concentration;
            self.peak = concentration;
        }
        if concentration > 0. {
            self.weighted += volume * (concentration / self.peak);
        }
    }

    fn tagged(self) -> f64 {
        self.peak * self.weighted
    }

    pub(in crate::voxel_material) fn mean(self) -> f64 {
        if self.volume == 0. {
            0.
        } else {
            self.peak * (self.weighted / self.volume)
        }
    }
}

pub(in crate::voxel_material) fn concentration(tagged: f64, liquid: f64) -> f64 {
    if tagged == 0. {
        0.
    } else {
        tagged / (1. - liquid)
    }
}

// Each control uses the same bounded exchange rule. Swept throughflow
// mixes incoming gas before discharge. Ordinary donors discharge their
// initial concentration and retain what is left.
#[derive(Default)]
pub(super) struct Ledger {
    pub inlet: [[Mixture; 2]; 3],
    pub outlet: [[Mixture; 2]; 3],
    budget: f64,
}

pub(super) enum Residual {
    Fixed { dt: f64, rate: f64 },
    Swept { volume: f64, through: Option<f64> },
}

#[derive(Default)]
pub(super) struct Transfer {
    pub arriving: Mixture,
    pub leaving: f64,
}

impl Transfer {
    pub fn update(
        self,
        ledger: &mut Ledger,
        cell: usize,
        old: f64,
        [v, wet]: [f64; 2],
        [f, liquid]: [f64; 2],
        residual: Residual,
    ) -> Result<f64, Error> {
        let Self {
            mut arriving,
            leaving,
        } = self;
        if leaving == 0. && arriving.volume == 0. && f == liquid && v == wet {
            return Ok(old);
        }
        let through = match residual {
            Residual::Swept { through, .. } => through,
            Residual::Fixed { .. } => None,
        };
        let c = through.unwrap_or_else(|| concentration(old, f));
        if old == 0. && arriving.peak == 0. && c == 0. {
            return Ok(0.);
        }
        // PLIC bounds the gas export. Use a convex average with the
        // retained gas to preserve pure labels even when 1-F loses digits.
        let incoming = arriving.volume;
        let tagged_in = arriving.tagged();
        let gas = 1. - liquid;
        let next = if wet == 0. {
            0.
        } else if let Some(c) = through {
            gas * c
        } else {
            let retained = scalar(v * (1. - f) - leaving)?;
            // At complete discharge the complements 1−F and Q−H
            // can round in opposite directions. The independent
            // absolute transfer and inventory checks below still apply.
            let eps = super::roundoff(32, v + leaving)?;
            if retained < -eps {
                return Err(Error::ArithmeticFailure);
            }
            arriving.add(retained.max(0.), c);
            gas * arriving.mean()
        };
        if !(0.0..=gas).contains(&next) {
            return Err(Error::InvalidFraction { cell });
        }
        let change = if v == wet {
            v * (next - old)
        } else {
            wet * next - v * old
        };
        let actual = scalar(change + leaving * c - tagged_in)?.abs();
        // The gas inherits the absolute roundoff of the water update,
        // including both complements and the difference of face rates.
        let bound = match residual {
            Residual::Swept { volume, .. } => {
                upper(super::roundoff(192, v + wet + incoming + leaving)? + volume.abs())?
            }
            Residual::Fixed { dt, rate } => upper(
                phase::volume_roundoff(v, 8.)? + phase::residual_volume(dt, old, rate.abs())?,
            )?,
        };
        if actual > bound {
            return Err(Error::Balance {
                stage: "gas tag transfer",
                actual,
                budget: bound,
            });
        }
        ledger.budget = upper(ledger.budget + bound)?;
        Ok(next)
    }
}

impl GasTag {
    pub(in crate::voxel_material) fn payload(state: &State) -> Result<usize, Error> {
        payload(2, 0, state.geometry())
    }

    pub(in crate::voxel_material) fn new(
        state: &State,
        initial: &[f64],
        inflow: [[f64; 2]; 3],
        used: usize,
        limit: usize,
    ) -> Result<(Self, usize), Error> {
        if initial.len() != state.geometry().cell_len() {
            return Err(Error::LengthMismatch);
        }
        for (cell, &value) in initial.iter().enumerate() {
            let gas = if state.solid_index(cell) {
                0.
            } else {
                1. - state.liquid_fraction()[cell]
            };
            if !(0.0..=gas).contains(&value) {
                return Err(Error::InvalidFraction { cell });
            }
        }
        for (d, pair) in inflow.iter().enumerate() {
            for (side, &value) in pair.iter().enumerate() {
                if !(0.0..=1.0).contains(&value) || (value != 0. && state.open.0[d][side].is_none())
                {
                    return Err(Error::InvalidOpenFace {
                        axis: Axis::ALL[d],
                        high: side == 1,
                    });
                }
            }
        }
        let total = |extra: usize| {
            let bytes = used.checked_add(extra).ok_or(Error::CapacityOverflow)?;
            check_limit(bytes, limit)?;
            Ok::<_, Error>(bytes)
        };
        total(Self::payload(state)?)?;
        let mut fraction = allocate(initial.len())?;
        let work = allocate(initial.len())?;
        let bytes = total(capacity([&fraction, &work].into_iter())?)?;
        fraction.copy_from_slice(initial);
        Ok((
            Self {
                inflow,
                accepted: Level {
                    fraction,
                    report: None,
                },
                trial: Level {
                    fraction: work,
                    report: None,
                },
            },
            bytes,
        ))
    }

    pub(in crate::voxel_material) fn report(&self) -> Option<GasTagReport> {
        self.accepted.report
    }

    pub(in crate::voxel_material) fn fraction(&self) -> &[f64] {
        &self.accepted.fraction
    }

    pub(in crate::voxel_material) fn initial_mut(&mut self) -> &mut [f64] {
        &mut self.accepted.fraction
    }

    pub(in crate::voxel_material) fn commit(&mut self) {
        std::mem::swap(&mut self.accepted, &mut self.trial);
    }

    pub(super) fn levels(&mut self) -> (&[f64], &mut [f64]) {
        (&self.accepted.fraction, &mut self.trial.fraction)
    }

    pub(super) fn advance(
        &mut self,
        state: &State,
        liquid: &[f64],
        transfers: Transfers<'_>,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let dt = transfers.dt;
        let residual = transfers.residual;
        let grid = state.geometry();
        let old = &self.accepted.fraction;
        let mut ledger = Ledger::default();
        let f = state.liquid_fraction();
        let source = |i: usize| concentration(old[i], f[i]);
        for (cell, next) in self.trial.fraction.iter_mut().enumerate() {
            if cell % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            if state.solid_index(cell) {
                *next = 0.;
                continue;
            }
            let p = coordinate(grid, cell);
            let v = state.wet_volume(cell);
            let c = source(cell);
            let mut transfer = Transfer::default();
            for axis in Axis::ALL {
                let d = axis.index();
                for side in [0, 1] {
                    let mut face = p;
                    face[d] += side;
                    let index = grid.face_unchecked(axis, face);
                    let (rate, gas) = transfers.gas(d, index);
                    if gas == 0. {
                        continue;
                    }
                    if (rate > 0.) == (side == 1) {
                        transfer.leaving += gas;
                        if !state.periodic.0[d] && face_side(face[d], grid.counts()[d]).is_some() {
                            ledger.outlet[d][side].add(gas, c);
                        }
                    } else {
                        let incoming = match donor(state, axis, face, rate)? {
                            Donor::Cell(i) => source(i),
                            Donor::Reservoir(_) => {
                                let value = self.inflow[d][side];
                                ledger.inlet[d][side].add(gas, value);
                                value
                            }
                        };
                        transfer.arriving.add(gas, incoming);
                    }
                }
            }
            *next = transfer.update(
                &mut ledger,
                cell,
                old[cell],
                [v, v],
                [f[cell], liquid[cell]],
                Residual::Fixed {
                    dt,
                    rate: residual[cell],
                },
            )?;
        }
        self.finish(state, state, ledger)
    }

    pub(super) fn finish(
        &mut self,
        state: &State,
        end: &State,
        ledger: Ledger,
    ) -> Result<(), Error> {
        let Ledger {
            inlet,
            outlet,
            budget,
        } = ledger;
        let grid = state.geometry();
        let before = match self.accepted.report {
            Some(r) => r.volume_m3,
            None => volume(state, &self.accepted.fraction)?,
        };
        let volume_m3 = volume(end, &self.trial.fraction)?;
        let volume_in_m3 = inlet.map(|sides| sides.map(Mixture::tagged));
        let volume_out_m3 = outlet.map(|sides| sides.map(Mixture::tagged));
        let incoming = phase_sum(volume_in_m3.into_iter().flatten())?;
        let outgoing = phase_sum(volume_out_m3.into_iter().flatten())?;
        let balance_error_m3 = scalar((volume_m3 - before) - (incoming - outgoing))?.abs();
        let n = grid.cell_len();
        let budget_m3 = upper(
            budget
                + phase::transfer_roundoff(n + 4, before + volume_m3)?
                + phase::transfer_roundoff(16 * n, incoming + outgoing)?,
        )?;
        if balance_error_m3 > budget_m3 {
            return Err(Error::Balance {
                stage: "gas tag volume",
                actual: balance_error_m3,
                budget: budget_m3,
            });
        }
        self.trial.report = Some(GasTagReport {
            volume_m3,
            volume_in_m3,
            volume_out_m3,
            balance_error_m3,
            budget_m3,
        });
        Ok(())
    }
}
