//! Reconcile the free momentum change against wall rows and pressure
//! tractions. Independently sum pressure work from integrated cell flux.
use super::{
    CutCellGeometry, CutPressureWeights, CutStokesReport, Error, Fields, State, ViscosityReport,
};
use crate::{
    Axis,
    voxel_material::{ProjectedVelocity, checked, coordinate, divide, multiply, roundoff, sum},
};

pub(super) struct Metric<'a> {
    pub cut: &'a CutCellGeometry,
    pub mass: &'a Fields,
    pub weights: Option<&'a CutPressureWeights<'a>>,
    pub dt: f64,
}

use crate::voxel_material::acceleration::{Body, Total};

fn gate(stage: &'static str, defect: f64, scale: f64, n: usize) -> Result<f64, Error> {
    let actual = checked(defect)?.abs();
    let budget = roundoff(128 * n, checked(scale)?)?;
    if actual > budget {
        return Err(Error::Balance {
            stage,
            actual,
            budget,
        });
    }
    Ok(actual)
}

impl Metric<'_> {
    pub(super) fn audit(
        &self,
        state: &State,
        trial: &mut State,
        viscosity: ViscosityReport,
        body: Body,
        projected: &ProjectedVelocity<'_>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<CutStokesReport, Error> {
        let p = projected.pressure();
        let surface = state.cut_pressure_balance_for(p)?.total;
        let part = if let Some(w) = self.weights {
            w.pressure_force_n(p)?
        } else {
            surface.applied_n
        };
        let grid = self.cut.geometry();
        let n = grid.cell_len();
        let mut before = [0.; 3];
        let mut after = [0.; 3];
        let mut applied = [0.; 3];
        let mut errors = [0.; 3];
        let mut energy = Total::default();
        let mut loss = Total::default();
        let mut work = Total::default();
        let boundary = self.boundary(state, projected, cancelled)?;
        for axis in Axis::ALL {
            let d = axis.index();
            let u = projected.velocity(axis);
            let factors = self.weights.map(|w| w.scale(axis));
            let mut old = Total::default();
            let mut new = Total::default();
            for (i, v) in trial.velocity[d].iter_mut().enumerate() {
                if i % 16384 == 0 && cancelled() {
                    return Err(Error::Cancelled);
                }
                let mass = self.mass[d][i];
                if mass == 0. {
                    continue;
                }
                let t = factors.map_or(1., |s| s[i]);
                let delta = divide(checked(u[i] - *v)?, t)?;
                *v = divide(u[i], t)?;
                let impulse = multiply(mass, delta)?;
                let momentum = multiply(mass, *v)?;
                old.add(multiply(mass, state.velocity[d][i])?);
                new.add(momentum);
                energy.add(0.5 * multiply(momentum, *v)?);
                loss.add(0.5 * multiply(impulse, delta)?);
                work.add(multiply(impulse, *v)?);
            }
            before[d] = old.result()?;
            after[d] = new.result()?;
            applied[d] = body.impulse[d].result()?;
            let walls = viscosity.domain_wall_force_n.iter().flatten().map(|f| f[d]);
            // Tangential column forces landing on a fixed sample carry no
            // free impulse. Each bulk shear row has two opposite free
            // entries per component. Only normal rows can hit fixed faces.
            let forces = [
                boundary.pressure[d].result()?,
                -part[d],
                -boundary.outer[d].result()?,
                -boundary.solid[d].result()?,
                -viscosity.wall_reaction.force_n[d],
                viscosity.constrained_solid_shear_n[d],
            ];
            let net = sum(forces.into_iter().chain(walls.clone().map(|f| -f)))?;
            let scale = old.absolute
                + new.absolute
                + body.impulse[d].absolute
                + self.dt
                    * (boundary.scale[d]
                        + forces.into_iter().chain(walls).map(f64::abs).sum::<f64>());
            errors[d] = gate(
                "Stokes impulse",
                after[d] - before[d] - applied[d] - self.dt * net,
                scale,
                n,
            )?;
        }
        let kinetic = energy.result()?;
        let pressure_work = work.result()?;
        let projection_loss = loss.result()?;
        let flux_work = multiply(self.dt, boundary.power.result()?)?;
        let body_work = body.work.result()?;
        let viscous_loss = multiply(self.dt, viscosity.dissipation)?;
        let change = kinetic - viscosity.kinetic_before + viscous_loss
            - viscosity.explicit_correction_j
            - body_work
            - pressure_work
            + projection_loss;
        let scale = kinetic
            + viscosity.kinetic_before
            + viscous_loss
            + viscosity.explicit_correction_j
            + body.work.absolute
            + work.absolute
            + projection_loss;
        let energy_error = gate("Stokes energy", change, scale, n)?;
        if self.weights.is_some() {
            gate(
                "Stokes pressure work",
                pressure_work - flux_work,
                scale + self.dt * boundary.power.absolute,
                n,
            )?;
        }
        Ok(CutStokesReport {
            viscosity,
            projection: projected.report(),
            pressure_force_n: part,
            quadratic_force_n: surface.quadratic_n,
            box_pressure_n: boundary.pressure.map(|v| v.value),
            solid_normal_n: boundary.solid.map(|v| v.value),
            box_normal_n: boundary.outer.map(|v| v.value),
            momentum_before_ns: before,
            momentum_after_ns: after,
            body_impulse_ns: applied,
            impulse_error_ns: errors,
            kinetic_after_j: kinetic,
            body_work_j: body_work,
            pressure_work_j: pressure_work,
            flux_work_j: flux_work,
            projection_loss_j: projection_loss,
            energy_error_j: energy_error,
        })
    }

    fn boundary(
        &self,
        state: &State,
        projected: &ProjectedVelocity<'_>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Boundary, Error> {
        let mut out = Boundary::default();
        let g = self.cut.geometry();
        let counts = g.counts();
        let h = g.spacing();
        let p = projected.pressure();
        let mu = state.materials().gas().viscosity();
        for (i, &volume) in self.cut.fluid_volumes().iter().enumerate() {
            if i % 16384 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            if volume == 0. {
                continue;
            }
            let q = coordinate(g, i);
            let mut net = 0.;
            for axis in Axis::ALL {
                let d = axis.index();
                let mut right = q;
                right[d] += 1;
                let lo = g.face_unchecked(axis, q);
                let hi = g.face_unchecked(axis, right);
                let area = self.cut.open_areas(axis);
                let speed = projected.velocity(axis);
                let incoming = multiply(area[lo], speed[lo])?;
                let outgoing = multiply(area[hi], speed[hi])?;
                net = checked(net + checked(outgoing - incoming)?)?;
                if self.mass[d][lo] > 0. && self.mass[d][hi] > 0. {
                    continue;
                }
                // Transpose of the normal strain, evaluated on the initial
                // velocity. Low and high row coefficients have opposite signs.
                let delta = checked(state.velocity[d][hi] - state.velocity[d][lo])?;
                let force = divide(
                    multiply(multiply(2. * mu, volume)?, delta)?,
                    multiply(h[d], h[d])?,
                )?;
                for (f, sign, exterior) in [(lo, 1., q[d] == 0), (hi, -1., right[d] == counts[d])] {
                    if self.mass[d][f] != 0. {
                        continue;
                    }
                    out.scale[d] += force.abs();
                    if exterior {
                        out.outer[d].add(sign * force);
                        let end = multiply(p[i], area[f])?;
                        out.pressure[d].add(sign * end);
                        out.scale[d] += end.abs();
                    } else {
                        out.solid[d].add(sign * force);
                    }
                }
            }
            out.power.add(multiply(net, p[i])?);
        }
        Ok(out)
    }
}

#[derive(Default)]
struct Boundary {
    pressure: [Total; 3],
    outer: [Total; 3],
    solid: [Total; 3],
    scale: [f64; 3],
    power: Total,
}
