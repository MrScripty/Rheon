//! Integrate the X momentum equation on a full-span region of the lower wall.
//! Sections pass through U samples. Weight their two dual faces equally.
//! Z fluxes cancel on each periodic row, including for a nonuniform flow.
use super::{Axis, Error, Fields, LayeredSstSimulation, Mesh, buffer, check_limit, finite};
use crate::voxel_material::{MAX_VOXEL_AXIS_CELLS as N, acceleration::Total};

/// From x = start × dx to end × dx, and from the floor to y_faces[top].
/// All three indices identify interior faces. On a step, start must
/// lie strictly downstream of the lip. The region spans all of Z.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XRegion {
    pub start: usize,
    pub end: usize,
    pub top: usize,
}

/// X momentum of the fluid and the impulses applied during one accepted
/// interval. Positive impulses accelerate the fluid toward +X. Arrays
/// hold the signed contributions from the start and end, respectively.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct XBalance {
    /// Initial and final momentum include half of each end dual volume.
    pub before_ns: f64,
    pub after_ns: f64,
    /// Actual axial transport, including both stages for limited momentum.
    pub advective_ns: [f64; 2],
    /// Modified pressure from predictor and correction together.
    pub pressure_ns: [f64; 2],
    /// Molecular and turbulent normal stresses combined.
    pub normal_ns: [f64; 2],
    pub top_advection_ns: f64,
    pub top_molecular_ns: f64,
    pub top_modeled_ns: f64,
    /// Impulse of the lower wall on the fluid before pressure correction.
    pub wall_ns: f64,
    /// Alternative to top_advection_ns using linear interpolation in Y.
    /// Excluded from the momentum balance.
    pub top_centered_ns: f64,
    /// Integrated volume flowing out through the top, positive toward +Y.
    pub top_volume_m3: f64,
}

impl XBalance {
    /// Momentum change minus the applied impulses, in N s.
    pub fn residual_ns(&self) -> f64 {
        let sum = |[a, b]: [f64; 2]| a + b;
        self.after_ns
            - self.before_ns
            - (sum(self.advective_ns)
                + sum(self.pressure_ns)
                + sum(self.normal_ns)
                + self.top_advection_ns
                + self.top_molecular_ns
                + self.top_modeled_ns
                + self.wall_ns)
    }
}

impl XRegion {
    fn weight(self, i: usize) -> f64 {
        if i == self.start || i == self.end {
            0.5
        } else {
            1.
        }
    }

    fn contains(self, i: usize) -> bool {
        (self.start..=self.end).contains(&i)
    }

    // Work with both fields independently. In particular, do not derive
    // storage from the fluxes or use a residual to estimate a stress.
    fn inventory(self, m: &Mesh, old: &Fields, next: &Fields, dt: f64) -> Result<[f64; 4], Error> {
        let mut before = Total::default();
        let mut after = Total::default();
        let mut pressure = [Total::default(); 2];
        for k in 0..m.nz {
            for j in 0..self.top {
                let area = m.h[j] * m.dz;
                let mass = m.rho * area * m.dx;
                let u = m.grid.face_unchecked(Axis::X, [0, j, k]);
                for i in self.start..=self.end {
                    let w = self.weight(i) * mass;
                    before.add(w * old.velocity[0][u + i]);
                    after.add(w * next.velocity[0][u + i]);
                }
                for (side, i) in [self.start, self.end].into_iter().enumerate() {
                    let c = m.grid.cell_unchecked([i, j, k]);
                    pressure[side].add(area * (0.5 * next.p[c - 1] + 0.5 * next.p[c]));
                }
            }
        }
        Ok([
            before.result()?,
            after.result()?,
            finite(dt * pressure[0].result()?)?,
            finite(-dt * pressure[1].result()?)?,
        ])
    }
}

#[derive(Clone, Default)]
struct Fluxes {
    axial: [Total; 2],
    normal: [Total; 2],
    advection: Total,
    molecular: Total,
    modeled: Total,
    wall: Total,
    centered: Total,
    volume: Total,
}

#[derive(Clone, Default)]
struct Slot {
    region: XRegion,
    accepted: XBalance,
    trial: XBalance,
    flux: Fluxes,
}

pub(super) struct Recorder {
    slots: Vec<Slot>,
    ends: [bool; N],
    highest: usize,
}

impl LayeredSstSimulation {
    /// Select distinct regions before the first accepted step. Repeating
    /// the same selection is harmless. Trial and accepted diagnostics
    /// count against the simulation memory limit.
    pub fn enable_x_balance(&mut self, regions: &[XRegion]) -> Result<(), Error> {
        let m = &self.mesh;
        if self.report.is_some()
            || regions.is_empty()
            || regions.iter().any(|r| {
                r.start == 0
                    || r.start >= r.end
                    || r.end >= m.nx
                    || r.top == 0
                    || r.top >= m.ny
                    || m.step.is_some_and(|s| r.start <= s.lip)
            })
        {
            return Err(Error::InvalidSettings);
        }
        if let Some(r) = &self.balance {
            return if r.slots.iter().map(|s| s.region).eq(regions.iter().copied()) {
                Ok(())
            } else {
                Err(Error::InvalidSettings)
            };
        }
        let bytes = |n: usize| {
            let extra = n
                .checked_mul(size_of::<Slot>())
                .ok_or(Error::CapacityOverflow)?;
            let total = self
                .bytes
                .checked_add(extra)
                .ok_or(Error::CapacityOverflow)?;
            check_limit(total, self.memory_limit)?;
            Ok::<_, Error>(total)
        };
        bytes(regions.len())?;
        let mut slots = buffer::<Slot>(regions.len())?;
        let total = bytes(slots.capacity())?;
        let mut ends = [false; N];
        let mut highest = 0;
        for (index, &region) in regions.iter().enumerate() {
            if regions[..index].contains(&region) {
                return Err(Error::InvalidSettings);
            }
            ends[region.start] = true;
            ends[region.end] = true;
            highest = highest.max(region.top);
            slots[index].region = region;
        }
        self.balance = Some(Recorder {
            slots,
            ends,
            highest,
        });
        self.bytes = total;
        Ok(())
    }

    /// The last accepted interval for a selected region. A failed or
    /// cancelled trial leaves all previously published impulses intact.
    pub fn x_balance(&self, region: XRegion) -> Option<XBalance> {
        self.report?;
        Some(
            self.balance
                .as_ref()?
                .slots
                .iter()
                .find(|s| s.region == region)?
                .accepted,
        )
    }
}

impl Recorder {
    pub(super) fn begin(&mut self) {
        for s in &mut self.slots {
            s.flux = Fluxes::default();
        }
    }

    // At a section, use both neighboring panel fluxes oriented toward
    // +X, including a panel adjacent to a constrained velocity.
    pub(super) fn axial(&mut self, [i, j, _]: [usize; 3], flux: f64) {
        if i >= N || !self.ends[i] || j >= self.highest {
            return;
        }
        for s in &mut self.slots {
            if j < s.region.top {
                if i == s.region.start {
                    s.flux.axial[0].add(0.5 * flux);
                } else if i == s.region.end {
                    s.flux.axial[1].add(-0.5 * flux);
                }
            }
        }
    }

    pub(super) fn normal(&mut self, i: usize, j: usize, force: f64) {
        if j >= self.highest || !(self.ends[i] || (i + 1 < N && self.ends[i + 1])) {
            return;
        }
        for s in &mut self.slots {
            if j < s.region.top {
                for (side, end) in [s.region.start, s.region.end].into_iter().enumerate() {
                    if end == i || end == i + 1 {
                        s.flux.normal[side].add(if side == 0 { -0.5 * force } else { 0.5 * force });
                    }
                }
            }
        }
    }

    fn panel(&mut self, i: usize, j: usize, mut add: impl FnMut(&mut Fluxes, f64)) {
        if j > self.highest {
            return;
        }
        for s in &mut self.slots {
            if (j == 0 || j == s.region.top) && s.region.contains(i) {
                add(&mut s.flux, s.region.weight(i));
            }
        }
    }

    pub(super) fn transport(
        &mut self,
        [i, j, _]: [usize; 3],
        rate: f64,
        carried: f64,
        centered: f64,
    ) {
        self.panel(i, j, |f, w| {
            f.advection.add(-w * carried);
            f.centered.add(-w * centered);
            f.volume.add(w * rate);
        });
    }

    pub(super) fn stress(&mut self, i: usize, j: usize, molecular: f64, total: f64) {
        self.panel(i, j, |f, w| {
            f.molecular.add(w * molecular);
            f.modeled.add(w * (total - molecular));
        });
    }

    pub(super) fn wall(&mut self, i: usize, force: f64) {
        self.panel(i, 0, |f, w| f.wall.add(-w * force));
    }

    pub(super) fn finish(
        &mut self,
        m: &Mesh,
        old: &Fields,
        next: &Fields,
        dt: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let impulse = |rate: Total| finite(dt * m.rho * rate.result()?);
        let pair = |[l, r]: [Total; 2]| Ok::<_, Error>([impulse(l)?, impulse(r)?]);
        for s in &mut self.slots {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let [before_ns, after_ns, left, right] = s.region.inventory(m, old, next, dt)?;
            let f = &s.flux;
            s.trial = XBalance {
                before_ns,
                after_ns,
                pressure_ns: [left, right],
                advective_ns: pair(f.axial)?,
                normal_ns: pair(f.normal)?,
                top_advection_ns: impulse(f.advection)?,
                top_centered_ns: impulse(f.centered)?,
                top_molecular_ns: impulse(f.molecular)?,
                top_modeled_ns: impulse(f.modeled)?,
                wall_ns: impulse(f.wall)?,
                top_volume_m3: finite(dt * f.volume.result()?)?,
            };
            finite(s.trial.residual_ns())?;
        }
        Ok(())
    }

    pub(super) fn accept(&mut self) {
        for s in &mut self.slots {
            s.accepted = s.trial;
        }
    }
}
