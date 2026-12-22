//! Follow the gas through each directed opening, including through cells
//! born or drained during the interval. The caller merges the display
//! fields only after both phase and tag transfers have been audited.
use super::{Donor, Error, Face, MovingTransportReport, Rows, State, Work};
use crate::{
    cut_cell::MAX_PARTS,
    voxel_material::transport::{
        face_side,
        gas_tag::{GasTag, Ledger, Mixture, Residual, Transfer, concentration},
    },
};

type Result<T> = std::result::Result<T, Error>;

pub(super) struct Tracking<'a> {
    inflow: [[f64; 2]; 3],
    accepted: &'a [f64],
    trial: &'a mut [f64],
    parts: Option<&'a mut [[f64; MAX_PARTS]]>,
    flags: &'a mut [f64],
    residual: &'a [f64],
    fragment_error: f64,
    implicit: bool,
}

impl Face {
    // Use the same subtraction as the exchange ledger, including at a
    // pressure opening that has switched to inflow.
    fn gas(self, dt: f64, trace: f64) -> f64 {
        dt * (self.rate - self.rate * trace).abs()
    }
    fn exterior(self, state: &State) -> bool {
        let d = self.axis.index();
        self.patch.is_none()
            && !state.periodic.0[d]
            && face_side(self.p[d], state.geometry().counts()[d]).is_some()
    }
}

impl<'a> Tracking<'a> {
    pub(super) fn new(
        tag: &'a mut GasTag,
        parts: Option<&'a mut [[f64; MAX_PARTS]]>,
        flags: &'a mut [f64],
        residual: &'a [f64],
        report: &MovingTransportReport,
    ) -> Self {
        let inflow = tag.inflow;
        let (accepted, trial) = tag.levels();
        Self {
            inflow,
            accepted,
            trial,
            parts,
            flags,
            residual,
            fragment_error: report.max_fragment_error_m3,
            implicit: report.implicit_cells > 0,
        }
    }

    fn initial(&self, rows: &Rows<'_, '_>, i: usize) -> Result<f64> {
        if i < rows.graph.n {
            return Ok(self.accepted[i]);
        }
        let k = i - rows.graph.n;
        let values = rows
            .graph
            .parts
            .as_ref()
            .and_then(|p| p.old.tag.as_ref())
            .ok_or(Error::GeometryMismatch)?;
        Ok(values[k / MAX_PARTS][k % MAX_PARTS])
    }

    fn source(&self, rows: &Rows<'_, '_>, work: &Work, i: usize) -> Result<f64> {
        let c = work.marker(self.flags, i);
        if c >= 0. {
            return Ok(c);
        }
        Ok(concentration(
            self.initial(rows, i)?,
            rows.graph.initial(rows.state, i),
        ))
    }

    fn incoming(
        &self,
        rows: &Rows<'_, '_>,
        next: &State,
        work: &Work,
        a: Face,
    ) -> Result<(f64, f64)> {
        Ok(match a.incoming(rows.state)? {
            Donor::Cell(j) => (
                a.gas(rows.dt, work.trace(next, a)),
                self.source(rows, work, j)?,
            ),
            Donor::Reservoir(b) => (
                a.gas(rows.dt, b.liquid_fraction),
                self.inflow[a.axis.index()][usize::from(a.high)],
            ),
        })
    }

    // Reuse the phase flags. An explicit donor keeps its old concentration
    // (marker -1). An implicit donor supplies the concentration after
    // mixing its initial gas and all gas arriving in this interval.
    fn mix(
        &mut self,
        rows: &Rows<'_, '_>,
        next: &State,
        work: &mut Work,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<()> {
        for i in 0..rows.graph.len() {
            let c = if work.implicit(self.flags, i) {
                concentration(self.initial(rows, i)?, rows.graph.initial(rows.state, i))
            } else {
                -1.
            };
            work.set_marker(self.flags, i, c);
        }
        if !self.implicit {
            return Ok(());
        }
        const TOL: f64 = 32. * f64::EPSILON;
        let mut change = 0_f64;
        for _ in 0..256 {
            change = 0.;
            for i in 0..rows.graph.len() {
                if i % 4096 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let prior = work.marker(self.flags, i);
                if prior < 0. {
                    continue;
                }
                let mut mix = Mixture::default();
                let (v, _) = rows.graph.volumes(rows.state, next, i);
                let f = rows.graph.initial(rows.state, i);
                mix.add(v * (1. - f), concentration(self.initial(rows, i)?, f));
                for a in rows.edges(i).filter(|a| !a.leaves()) {
                    let (gas, c) = self.incoming(rows, next, work, a)?;
                    mix.add(gas, c);
                }
                let c = mix.mean();
                if !(0.0..=1.).contains(&c) {
                    return Err(Error::InvalidFraction { cell: rows.cell(i) });
                }
                change = change.max(super::relative_change(prior, c));
                work.set_marker(self.flags, i, c);
            }
            if change <= TOL {
                return Ok(());
            }
        }
        Err(Error::Balance {
            stage: "swept gas tag iteration",
            actual: change,
            budget: TOL,
        })
    }

    pub(super) fn advance(
        &mut self,
        rows: &Rows<'_, '_>,
        next: &State,
        work: &mut Work,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<Ledger> {
        self.mix(rows, next, work, &mut cancel)?;
        let mut ledger = Ledger::default();
        self.trial.fill(0.);
        for i in 0..rows.graph.len() {
            if i % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            let (v, wet) = rows.graph.volumes(rows.state, next, i);
            if v == 0. && wet == 0. {
                continue;
            }
            let mut transfer = Transfer::default();
            let c = self.source(rows, work, i)?;
            for a in rows.edges(i) {
                let d = a.axis.index();
                let side = usize::from(a.high);
                if a.leaves() {
                    let gas = a.gas(rows.dt, work.trace(next, a));
                    transfer.leaving += gas;
                    if a.exterior(rows.state) {
                        ledger.outlet[d][side].add(gas, c);
                    }
                } else {
                    let (gas, label) = self.incoming(rows, next, work, a)?;
                    transfer.arriving.add(gas, label);
                    if a.exterior(rows.state) {
                        ledger.inlet[d][side].add(gas, label);
                    }
                }
            }
            let marker = work.marker(self.flags, i);
            let value = transfer.update(
                &mut ledger,
                rows.cell(i),
                self.initial(rows, i)?,
                [v, wet],
                [rows.graph.initial(rows.state, i), work.get(next, i)],
                Residual::Swept {
                    volume: self.residual.get(i).copied().unwrap_or(self.fragment_error),
                    through: (marker >= 0.).then_some(marker),
                },
            )?;
            if i < rows.graph.n {
                self.trial[i] = value;
            } else {
                let k = i - rows.graph.n;
                let out = self.parts.as_mut().ok_or(Error::GeometryMismatch)?;
                out[k / MAX_PARTS][k % MAX_PARTS] = value;
            }
        }
        Ok(ledger)
    }
}

impl Rows<'_, '_> {
    fn cell(&self, i: usize) -> usize {
        if i < self.graph.n {
            i
        } else {
            self.graph.separated[(i - self.graph.n) / MAX_PARTS]
        }
    }
}
