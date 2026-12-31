//! Backward Euler step for the strains next to walls. All other friction
//! enters as an explicit force.
use super::super::super::super::upper;
use super::super::Workspace;
use super::{Axis, Error, Near, Point, Source, Strain, TASK, dot};
use crate::voxel_material::ordered::{fill, fold, in_blocks, update};
use crate::voxel_material::{checked, finite, finite_product};

const MAX_ITERATIONS: usize = 2000;
/// Largest remaining imbalance relative to the initial one, in the norm of
/// the solver.
const TOLERANCE: f64 = 1e-13;
const NEVER: fn() -> bool = || false;

/// The part of a strain that changes with the speeds.
#[derive(Clone, Copy)]
struct Row {
    weight: f64,
    /// Strain at the start of the step.
    before: f64,
    terms: [(u32, f64); 4],
}

/// Rows and the places of each site in them.
struct System {
    rows: Vec<Row>,
    ends: Vec<usize>,
    places: Vec<(u32, u8)>,
}

fn allocate<T: Clone>(len: usize, value: T) -> Result<Vec<T>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| Error::AllocationFailed)?;
    out.resize(len, value);
    Ok(out)
}

fn inner(a: &[f64], b: &[f64]) -> Result<f64, Error> {
    let mut sum = 0.;
    fold(
        a.len(),
        &mut { NEVER },
        || 0.,
        |part, i| {
            *part += a[i] * b[i];
            Ok(())
        },
        |part: f64| {
            sum += part;
            Ok(())
        },
    )?;
    checked(sum)
}

impl System {
    /// Change of each strain for a change of the speeds.
    fn apply(&self, change: &[f64], strains: &mut [f64]) -> Result<(), Error> {
        fill(strains, &mut { NEVER }, |i| {
            Ok(self.rows[i]
                .terms
                .iter()
                .map(|&(site, c)| {
                    if c == 0. {
                        0.
                    } else {
                        c * change[site as usize]
                    }
                })
                .sum())
        })
    }

    /// Sum over the strains of a site.
    fn collect(&self, site: usize, value: impl Fn(usize, &Row, f64) -> f64) -> f64 {
        let first = if site == 0 { 0 } else { self.ends[site - 1] };
        self.places[first..self.ends[site]]
            .iter()
            .map(|&(row, k)| {
                let data = &self.rows[row as usize];
                value(row as usize, data, data.terms[usize::from(k)].1)
            })
            .sum()
    }
}

/// Loads and losses of one block of strains.
#[derive(Default)]
struct Part {
    loss: f64,
    scale: f64,
    /// Work of the wall on the fluid per time.
    power: f64,
    /// Forces on the bodies as the body, axis, force and position.
    loads: Vec<(usize, usize, f64, Point)>,
    /// Shear force and mean inverse distance of each patch.
    patches: Vec<(usize, Point, f64)>,
    /// Forces on the sides of the tank as the axis and side, the direction,
    /// the force and its position.
    ends: Vec<((usize, usize), usize, f64, Point)>,
    fixed: Point,
}

impl Near<'_> {
    pub(super) fn speed(&self, site: usize) -> f64 {
        let s = &self.sites[site];
        self.state.velocity[s.axis][s.index]
    }

    pub(super) fn wall_speed(
        &self,
        body: Option<usize>,
        d: usize,
        at: Point,
    ) -> Result<f64, Error> {
        self.walls.get(body)?.speed(d, at)
    }

    /// Strain rate with some change of the speeds, and the sum of the
    /// magnitudes of its parts.
    pub(super) fn rate(
        &self,
        strain: &Strain,
        change: impl Fn(usize) -> f64,
    ) -> Result<[f64; 2], Error> {
        let mut rate = 0.;
        let mut scale = 0.;
        for term in strain.terms() {
            let d = self.sites[term.site].axis;
            if term.coefficient != 0. {
                let mut speed = self.speed(term.site);
                let step = change(term.site);
                scale += term.coefficient.abs() * (speed.abs() + step.abs());
                if term.relative {
                    let wall = self.wall_speed(term.body, d, self.sites[term.site].position)?;
                    speed -= wall;
                    scale += term.coefficient.abs() * wall.abs();
                }
                rate += term.coefficient * (speed + step);
            }
            if term.shift != 0. {
                let wall = term.shift * self.wall_speed(term.body, d, term.position)?;
                rate += wall;
                scale += wall.abs();
            }
        }
        Ok([checked(rate)?, checked(scale)?])
    }

    fn system(&self) -> Result<System, Error> {
        let parts = crate::parallel::map_costly(self.cells.len().div_ceil(TASK), |k| {
            let mut rows = Vec::new();
            let mut strains = Vec::new();
            for i in k * TASK..self.cells.len().min((k + 1) * TASK) {
                strains.clear();
                self.strains(i, &mut strains);
                for strain in &strains {
                    let mut terms = [(0, 0.); 4];
                    for (out, term) in terms.iter_mut().zip(strain.terms()) {
                        if self.sites[term.site].mass > 0. {
                            // There are fewer than 2³² sites.
                            *out = (term.site as u32, term.coefficient);
                        }
                    }
                    rows.push(Row {
                        weight: checked(strain.weight)?,
                        before: self.rate(strain, |_| 0.)?[0],
                        terms,
                    });
                }
            }
            Ok::<_, Error>(rows)
        });
        let mut rows = Vec::new();
        for part in parts {
            let part = part?;
            rows.try_reserve(part.len())
                .map_err(|_| Error::AllocationFailed)?;
            rows.extend(part);
        }
        if rows.len() >= u32::MAX as usize {
            return Err(Error::CapacityOverflow);
        }
        let mut next = allocate(self.sites.len() + 1, 0)?;
        let used = |row: &Row| row.terms.into_iter().enumerate().filter(|(_, t)| t.1 != 0.);
        for row in &rows {
            for (_, (site, _)) in used(row) {
                next[site as usize + 1] += 1;
            }
        }
        for i in 1..next.len() {
            next[i] += next[i - 1];
        }
        let mut places = allocate(next[self.sites.len()], (0, 0))?;
        for (i, row) in rows.iter().enumerate() {
            for (k, (site, _)) in used(row) {
                let place = &mut next[site as usize];
                places[*place] = (i as u32, k as u8);
                *place += 1;
            }
        }
        next.pop();
        Ok(System {
            rows,
            ends: next,
            places,
        })
    }

    /// Advance the speeds next to the walls by `dt`. On return the forces in
    /// the workspace lead to their final values.
    pub fn solve(
        &self,
        ws: &mut Workspace,
        dt: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.add_layers(ws)?;
        let system = self.system()?;
        let count = self.sites.len();
        let mass = |i: usize| self.sites[i].mass;
        let explicit = |ws: &Workspace, i: usize| {
            let s = &self.sites[i];
            ws.ku[s.axis][s.index]
        };
        let never = &mut { NEVER };
        // Conjugate gradients for the change of the speeds.
        let mut change = allocate(count, 0.)?;
        let mut residual = allocate(count, 0.)?;
        fill(&mut residual, never, |i| {
            if mass(i) == 0. {
                return Ok(0.);
            }
            let force = system.collect(i, |_, row, c| row.weight * row.before * c);
            checked(-dt * (explicit(ws, i) + force))
        })?;
        let mut inverse = allocate(count, 0.)?;
        fill(&mut inverse, never, |i| {
            if mass(i) == 0. {
                return Ok(0.);
            }
            let stiffness = system.collect(i, |_, row, c| row.weight * c * c);
            checked(1. / (mass(i) + dt * stiffness))
        })?;
        let mut scaled = allocate(count, 0.)?;
        fill(&mut scaled, never, |i| Ok(inverse[i] * residual[i]))?;
        let mut direction = scaled.clone();
        let mut strains = allocate(system.rows.len(), 0.)?;
        let mut image = allocate(count, 0.)?;
        let mut size = inner(&residual, &scaled)?;
        let limit = TOLERANCE * TOLERANCE * size;
        let mut iterations = 0;
        while size > limit {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if iterations == MAX_ITERATIONS {
                return Err(Error::Balance {
                    stage: "wall friction",
                    actual: size.sqrt(),
                    budget: limit.sqrt(),
                });
            }
            iterations += 1;
            system.apply(&direction, &mut strains)?;
            fill(&mut image, never, |i| {
                let force = system.collect(i, |k, row, c| row.weight * strains[k] * c);
                Ok(mass(i) * direction[i] + dt * force)
            })?;
            let curvature = inner(&direction, &image)?;
            if curvature <= 0. {
                // The remaining change is below the range of the numbers.
                break;
            }
            let step = size / curvature;
            in_blocks(
                &mut change,
                &mut residual,
                never,
                || (),
                |(), i, change, residual| {
                    *change += step * direction[i];
                    *residual -= step * image[i];
                    Ok(())
                },
                Ok,
            )?;
            fill(&mut scaled, never, |i| Ok(inverse[i] * residual[i]))?;
            let next = inner(&residual, &scaled)?;
            let ratio = next / size;
            size = next;
            update(&mut direction, never, |i, direction| {
                *direction = scaled[i] + ratio * *direction;
                Ok(())
            })?;
        }
        self.report(ws, &system, &change, &mut strains, dt)
    }

    /// Add the loads and losses at the final speeds and set the forces that
    /// lead to them.
    fn report(
        &self,
        ws: &mut Workspace,
        system: &System,
        change: &[f64],
        strains: &mut [f64],
        dt: f64,
    ) -> Result<(), Error> {
        let center = self.cut.solid_centroid_m();
        let parts = crate::parallel::map_costly(self.cells.len().div_ceil(TASK), |k| {
            let mut part = Part::default();
            let mut list = Vec::new();
            for i in k * TASK..self.cells.len().min((k + 1) * TASK) {
                list.clear();
                self.strains(i, &mut list);
                let patches = self.cells[i].1.clone();
                part.patches.extend(patches.map(|i| (i, [0.; 3], 0.)));
                for strain in &list {
                    self.add_strain(strain, change, center, &mut part)?;
                }
            }
            Ok::<_, Error>(part)
        });
        for part in parts {
            let part = part?;
            ws.dissipation = checked(ws.dissipation + part.loss)?;
            ws.strain_work_scale = upper(ws.strain_work_scale + part.scale)?;
            ws.prescribed_power = checked(ws.prescribed_power + part.power)?;
            for (body, d, force, arm) in part.loads {
                for load in [&mut ws.wall_reaction, &mut ws.body_reactions[body]] {
                    load.apply_with(Axis::ALL[d], force, arm, finite, finite_product)?;
                }
            }
            for (i, force, inverse) in part.patches {
                let patch = &self.patches[i];
                let across = dot(force, patch.normal);
                let force = std::array::from_fn(|d| force[d] - across * patch.normal[d]);
                ws.cut_shear_totals.add(
                    self.state,
                    &patch.wall,
                    patch.fraction,
                    patch.area,
                    force,
                    (inverse > 0.).then(|| 1. / inverse),
                );
            }
            for d in 0..3 {
                ws.constrained_solid_shear_n[d] += part.fixed[d];
            }
            for ((d, side), a, force, at) in part.ends {
                ws.domain_wall_force_n[d][side][a] += force;
                ws.add_wall_torque((d, side), a, force, at);
            }
        }
        // Backward Euler damps more than the losses at the final speeds. The
        // solver leaves a tiny imbalance of its own.
        system.apply(change, strains)?;
        let mut damping = 0.;
        let mut slack = 0.;
        for (i, site) in self.sites.iter().enumerate().filter(|(_, s)| s.mass > 0.) {
            let near = system.collect(i, |k, row, c| row.weight * (row.before + strains[k]) * c);
            let force = &mut ws.ku[site.axis][site.index];
            let total = -site.mass * change[i] / dt;
            damping -= change[i] * near;
            slack += (self.speed(i) * (total - *force - near)).abs();
            *force = checked(total)?;
        }
        ws.implicit_power = checked(ws.implicit_power + damping)?;
        ws.implicit_slack = checked(ws.implicit_slack + slack)?;
        Ok(())
    }

    fn add_strain(
        &self,
        strain: &Strain,
        change: &[f64],
        center: Point,
        part: &mut Part,
    ) -> Result<(), Error> {
        let [rate, scale] = self.rate(strain, |i| change[i])?;
        let stress = strain.weight * rate;
        part.loss += stress * rate;
        part.scale += strain.weight * scale * scale;
        let mut shear = [0.; 3];
        for term in strain.terms() {
            let site = &self.sites[term.site];
            let d = site.axis;
            let force = stress * term.coefficient;
            if site.mass == 0. && term.coefficient != 0. {
                part.power += force * self.speed(term.site);
            }
            if let Source::End(axis, side) = strain.source {
                let n = self.state.geometry().counts()[axis];
                let mut at = site.position;
                at[axis] = self.state.plane_m(axis, side * n);
                part.ends.push(((axis, side), d, force, at));
            }
            let mut load = |force: f64, at: Point| {
                if force == 0. {
                    return Ok(());
                }
                let body = term.body.ok_or(Error::InvalidSolidMotion)?;
                part.power -= force * self.wall_speed(term.body, d, at)?;
                let arm = std::array::from_fn(|j| at[j] - center[j]);
                part.loads.push((body, d, force, arm));
                Ok::<_, Error>(())
            };
            if term.relative {
                load(force, site.position)?;
                shear[d] += force;
                if site.mass == 0. && matches!(strain.source, Source::Patch(..)) {
                    part.fixed[d] += force;
                }
            }
            load(-stress * term.shift, term.position)?;
        }
        if let Source::Patch(i, slope) = strain.source {
            // The patches of a voxel follow each other.
            let entry = part.patches.iter_mut().rev().find(|p| p.0 == i);
            let (_, force, inverse) = entry.ok_or(Error::GeometryMismatch)?;
            for d in 0..3 {
                force[d] += shear[d];
            }
            *inverse += slope;
        }
        Ok(())
    }
}
