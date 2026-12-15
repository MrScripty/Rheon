//! Independent pressure-gradient and gravity impulses on the composite
//! staggered masses. Each physical plane is reduced on its owning grid.
use super::{
    Axis, Control, Error, Levels, OpenMomentum, RefinedOpenMomentum, Stage, State, WallBlock,
    checked, coordinate, multiply, sum, sum_checked,
};
use crate::{
    periodic::lower_plane,
    voxel_material::{OpenFace, divide},
};

impl Levels<'_> {
    pub(super) fn forces(
        self,
        start: &State,
        control: &Control<'_>,
        result: &mut RefinedOpenMomentum,
        cancel: &mut impl FnMut(Stage) -> bool,
    ) -> Result<[f64; 3], Error> {
        let b = &mut result.balance;
        let dt = control.step.dt;
        let offset = super::super::pressure::fine_offset(self.coarse, self.fine, self.block)?;
        let mut pressure = [0.; 3];
        let mut volume = [0.; 3];
        for axis in Axis::ALL {
            let d = axis.index();
            for (s, covered) in self.regions() {
                let g = s.geometry();
                let n = g.counts()[d];
                let h = g.spacing()[d];
                // Each interior gradient occurs once. Skip both sides of
                // the level boundary here and treat their shared mass below.
                let interior = sum_checked((0..g.cell_len()).map(|i| {
                    if i.is_multiple_of(4096) && cancel(Stage::Projection) {
                        return Err(Error::Cancelled);
                    }
                    let mut p = coordinate(g, i);
                    if covered.is_some_and(|block| block.contains(p)) || !s.interior_face(axis, p) {
                        return Ok(0.);
                    }
                    p[d] = s.periodic.previous(d, p[d], n);
                    if covered.is_some_and(|block| block.contains(p)) {
                        return Ok(0.);
                    }
                    let j = g.cell_unchecked(p);
                    let v = 0.5 * (s.wet_volume(i) + s.wet_volume(j));
                    volume[d] = checked(volume[d] + v)?;
                    multiply(divide(v, h)?, checked(s.pressure[j] - s.pressure[i])?)
                }))?;
                pressure[d] = checked(pressure[d] + multiply(dt, interior)?)?;
                if s.periodic.0[d] || s.interface_phase[d].is_some() {
                    continue;
                }
                let gauge = if covered.is_none() { offset } else { 0. };
                for side in 0..2 {
                    let plane = Plane {
                        axis,
                        side,
                        covered,
                        gauge,
                    };
                    let (kick, active) = plane.integrate(s, start, self.rho, dt, b)?;
                    pressure[d] = checked(pressure[d] + kick)?;
                    volume[d] = checked(volume[d] + active)?;
                }
            }
        }
        // Parent projection uses H. The four fine half cells and one
        // parent half cell together weigh 3 rho A H / 4. A matched
        // gradient would act over the centre separation 3 H / 4.
        let g = self.coarse.geometry();
        let v = 0.75 * g.cell_volume();
        self.block.visit(|axis, p, children| {
            let d = axis.index();
            let high = p[d] == self.block.high[d];
            let mut lo = p;
            lo[d] -= 1;
            let left = self.coarse.pressure[g.cell_unchecked(lo)];
            let right = self.coarse.pressure[g.cell_unchecked(p)];
            let outside = if high { right } else { left };
            let jump = sum(children.into_iter().map(|mut q| {
                q[d] -= usize::from(high);
                0.25 * (self.fine.pressure[self.fine.grid.cell_unchecked(q)] - outside)
            }))?;
            let scale = multiply(dt, divide(g.cell_volume(), g.spacing()[d])?)?;
            let matched = multiply(if high { scale } else { -scale }, checked(jump - offset)?)?;
            let feedback = control
                .applied
                .map_or(0., |u| u[d][g.face_unchecked(axis, p)]);
            let extra = multiply(multiply(v, self.rho)?, feedback)?;
            let applied = checked(multiply(0.75 * scale, checked(left - right)?)? + extra)?;
            volume[d] = checked(volume[d] + v)?;
            pressure[d] = checked(pressure[d] + applied)?;
            result.pressure_feedback_ns[d] = checked(result.pressure_feedback_ns[d] + extra)?;
            result.matched_pressure_ns[d] = checked(result.matched_pressure_ns[d] + matched)?;
            result.interface_pressure_ns[d] =
                checked(result.interface_pressure_ns[d] + checked(applied - matched)?)?;
            Ok(())
        })?;
        if let Some(transfer) = control.moment {
            result.moment_transfer_ns = transfer.impulse_ns;
            for (p, j) in pressure.iter_mut().zip(transfer.impulse_ns) {
                *p = checked(*p + j)?;
            }
        }
        for (d, active) in volume.into_iter().enumerate() {
            b.gravity_ns[d] = multiply(
                multiply(active, self.rho)?,
                multiply(dt, control.gravity[d])?,
            )?;
        }
        Ok(pressure)
    }
}

struct Plane {
    axis: Axis,
    side: usize,
    covered: Option<WallBlock>,
    gauge: f64,
}

impl Plane {
    // Return the actual pressure kick at the open half masses and the
    // active volume. Physical surface integrals use all boundary cells.
    fn integrate(
        self,
        s: &State,
        start: &State,
        rho: f64,
        dt: f64,
        b: &mut OpenMomentum,
    ) -> Result<(f64, f64), Error> {
        let Self {
            axis,
            side,
            covered,
            gauge,
        } = self;
        let g = s.geometry();
        let d = axis.index();
        let sign = if side == 0 { 1. } else { -1. };
        let n = g.counts()[d];
        let boundary = s.open.0[d][side];
        let prescribed = boundary.and_then(|v| v.pressure());
        let plane = || {
            lower_plane(g, d).filter_map(|mut p| {
                p[d] = side * (n - 1);
                (!covered.is_some_and(|c| c.contains(p))).then_some(p)
            })
        };
        let count = plane().count() as f64;
        if count == 0. {
            return Ok((0., 0.));
        }
        let near = |p| s.pressure[g.cell_unchecked(p)] - gauge;
        let center = sum(plane().map(near))?;
        let (value, estimate) = if let Some(imposed) = prescribed {
            let total = multiply(count, imposed)?;
            (total, total)
        } else {
            let estimate = sum(plane().map(|p| {
                let mut face = p;
                face[d] += 1 - side;
                if !s.interior_face(axis, face) {
                    return near(p);
                }
                let mut q = p;
                q[d] = if side == 0 { 1 } else { n - 2 };
                near(p) + 0.5 * (near(p) - near(q))
            }))?;
            (center, estimate)
        };
        let area = divide(g.cell_volume(), g.spacing()[d])?;
        let global = start.geometry();
        let full = divide(global.cell_volume(), global.spacing()[d])?
            * (global.cell_len() / global.counts()[d]) as f64;
        let weight = divide(area, full)?;
        let scale = multiply(sign * area, dt)?;
        b.pressure_pa[d][side] = checked(b.pressure_pa[d][side] + multiply(weight, value)?)?;
        b.pressure_face_pa[d][side] =
            checked(b.pressure_face_pa[d][side] + multiply(weight, estimate)?)?;
        b.pressure_ns[d][side] = checked(b.pressure_ns[d][side] + multiply(scale, value)?)?;
        let half = multiply(0.5 * g.cell_volume(), count)?;
        if let Some(OpenFace::VelocityInlet { speed_m_s: new, .. }) = boundary {
            let Some(OpenFace::VelocityInlet { speed_m_s: old, .. }) = start.open.0[d][side] else {
                return Err(Error::UnsupportedOpenMomentum);
            };
            let delta = multiply(multiply(rho, half)?, sign * (new - old))?;
            b.prescribed_change_ns[d] = checked(b.prescribed_change_ns[d] + delta)?;
        }
        if prescribed.is_some() {
            Ok((multiply(scale, checked(value - center)?)?, half))
        } else {
            Ok((0., 0.))
        }
    }
}
