//! Match the mean normal impulse on an interface tile. The two
//! half-cell masses sum to 3 rho A H / 4 at a refinement ratio of two.
use super::{Axis, Error, Simulation, State, WallBlock, checked, divide, multiply, sum};

mod moment;
mod subfaces;
pub(super) use moment::moments;
pub use subfaces::SubfacePressure;
pub(super) use subfaces::deviations;

#[derive(Clone, Copy)]
pub(super) struct Iterations {
    pub count: u8,
    pub subfaces: bool,
    pub balanced: bool,
}

impl Iterations {
    pub fn mean(count: u8) -> Self {
        Self {
            count,
            subfaces: false,
            balanced: false,
        }
    }
}

// Fine centres sit at +/- h/4. A centred linear reconstruction preserves
// the parent mean. Use one-sided differences at physical end walls.
pub(super) fn slopes(parent: &State, pressure: &[f64], p: [usize; 3]) -> Result<[f64; 3], Error> {
    let mut result = [0.; 3];
    for d in 0..3 {
        let n = parent.grid.counts()[d];
        let mut lo = p;
        let mut hi = p;
        if p[d] > 0 || parent.periodic.0[d] {
            lo[d] = parent.periodic.previous(d, p[d], n);
        }
        if p[d] + 1 < n || parent.periodic.0[d] {
            hi[d] = parent.periodic.next(d, p[d], n);
        }
        let weight = if lo == p || hi == p { 0.25 } else { 0.125 };
        result[d] = multiply(
            weight,
            checked(
                pressure[parent.grid.cell_unchecked(hi)] - pressure[parent.grid.cell_unchecked(lo)],
            )?,
        )?;
    }
    Ok(result)
}

#[derive(Clone, Copy)]
pub(super) struct Residual {
    pub maximum: f64,
    pub rms: f64,
    pub impulse: [f64; 3],
    pub work: f64,
    pub subfaces: Option<SubfacePressure>,
}

struct Tile {
    axis: Axis,
    face: usize,
    exterior: [usize; 3],
    signed_area: f64,
    jump: f64,
    children: [[usize; 3]; 4],
    deviation: [f64; 4],
}

struct Pressures<'a> {
    parent: &'a State,
    coarse: &'a [f64],
    rho: f64,
    fine: &'a State,
    block: WallBlock,
    dt: f64,
}

impl<'a> Pressures<'a> {
    fn new(
        parent: &'a State,
        coarse: &'a [f64],
        fine: &'a State,
        block: WallBlock,
        dt: f64,
    ) -> Self {
        Self {
            parent,
            coarse,
            rho: parent.materials.density(parent.liquid_fraction()[0]),
            fine,
            block,
            dt,
        }
    }

    // The parent projection already supplies s dt (p_in - p_out)/(rho H).
    // Compare it with s dt (mean(p_f) - p_out)/(0.75 rho H) on the same
    // tile. Form differences first so uniform pressure cancels exactly.
    fn visit(&self, mut visit: impl FnMut(Tile) -> Result<(), Error>) -> Result<(), Error> {
        let h = self.parent.grid.spacing();
        self.block.visit(|axis, p, children| {
            let d = axis.index();
            let high = p[d] == self.block.high[d];
            let mut left = p;
            left[d] -= 1;
            let pressure = |cell| self.coarse[self.parent.grid.cell_unchecked(cell)];
            let (inside, outside) = if high {
                (pressure(left), pressure(p))
            } else {
                (pressure(p), pressure(left))
            };
            let values = children.map(|mut q| {
                if high {
                    q[d] -= 1;
                }
                self.fine.pressure[self.fine.grid.cell_unchecked(q)] - inside
            });
            let mean = sum(values.into_iter().map(|v| 0.25 * v))?;
            let jump = checked(mean + 0.25 * (inside - outside))?;
            let area = multiply(h[(d + 1) % 3], h[(d + 2) % 3])?;
            let i = self.parent.grid.face_unchecked(axis, p);
            visit(Tile {
                axis,
                face: i,
                exterior: if high { p } else { left },
                signed_area: if high { area } else { -area },
                jump,
                children,
                deviation: values.map(|v| v - mean),
            })
        })
    }

    fn corrections(
        &self,
        mut visit: impl FnMut(Tile, f64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let h = self.parent.grid.spacing();
        let rho = self.rho;
        // A child with no pressure opening has a free additive constant.
        // Align just that one mode by zeroing net correction flux, with
        // conductances proportional to area / normal spacing.
        let mut offset = 0.;
        if !self.fine.open.has_pressure() {
            let mut weight = 0.;
            self.visit(|tile| {
                let w = divide(tile.signed_area.abs(), h[tile.axis.index()])?;
                weight = checked(weight + w)?;
                offset =
                    checked(offset + multiply(divide(w, weight)?, checked(tile.jump - offset)?)?)?;
                Ok(())
            })?;
        }
        self.visit(|tile| {
            let scale = divide(self.dt, multiply(0.75 * rho, h[tile.axis.index()])?)?;
            let target = multiply(
                scale.copysign(tile.signed_area),
                checked(tile.jump - offset)?,
            )?;
            visit(tile, target)
        })
    }
}

// Only shared viscosity with independent offsets can change the
// subface variation before projection. Otherwise the old speeds retain
// the same offsets without rounding against a large normal increment.
pub(super) fn prepare(
    child: &mut Simulation,
    block: WallBlock,
    diffused: bool,
) -> Result<(), Error> {
    let source = if diffused {
        &child.candidate
    } else {
        &child.state
    };
    let (start, iterate) = child.transport.subface_scratch();
    block.visit(|axis, _, children| {
        let d = axis.index();
        for q in children {
            let i = source.grid.face_unchecked(axis, q);
            start[d][i] = source.velocity[d][i];
            iterate[d][i] = start[d][i];
        }
        Ok(())
    })
}

// Replace the last correction. The parent predictor itself is never
// projected in place until the final solve. Store the represented change
// to account for rounding against a large initial velocity.
pub(super) fn update(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    dt: f64,
    pass: u8,
    subfaces: bool,
) -> Result<f64, Error> {
    let applied = parent.transport.pressure_scratch();
    let mut offsets = subfaces.then(|| child.transport.subface_scratch());
    let mut maximum = 0_f64;
    let pressures = Pressures::new(
        &parent.state,
        &parent.candidate.pressure,
        &child.candidate,
        block,
        dt,
    );
    // The pressure field is independent of the destination velocity.
    let velocity = &mut parent.candidate.velocity;
    pressures.corrections(|tile, target| {
        let (d, i) = (tile.axis.index(), tile.face);
        let previous = if pass == 0 { 0. } else { applied[d][i] };
        let before = velocity[d][i];
        // Relax by the ratio of composite to coarse dual mass. A
        // correction thus uses the same conductance as the parent
        // projection and avoids overshooting a smooth pressure jump.
        let after = checked(before + 0.75 * checked(target - previous)?)?;
        let delta = checked(after - before)?;
        applied[d][i] = checked(previous + delta)?;
        velocity[d][i] = after;
        maximum = maximum.max(delta.abs());
        if let Some((start, dest)) = offsets.as_mut() {
            pressures.subfaces(&tile, start)?.update(dest)?;
        }
        Ok(())
    })?;
    Ok(maximum)
}

pub(super) fn residual(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    dt: f64,
    iterations: Iterations,
    adjustment: Option<f64>,
) -> Result<Residual, Error> {
    let applied = parent.transport.pressure_scratch();
    let pressures = Pressures::new(
        &parent.state,
        &parent.candidate.pressure,
        &child.candidate,
        block,
        dt,
    );
    let mut maximum = 0_f64;
    let mut area = 0.;
    let mut squares = 0.;
    let mut impulse = [0.; 3];
    let mut work = 0.;
    let mut subfaces = iterations.subfaces.then(subfaces::Audit::default);
    // The final projection consumed the last iterate. Reuse those faces
    // to measure the pressure residual along admissible variations.
    let (start, raw) = child.transport.subface_scratch();
    pressures.corrections(|tile, target| {
        let (d, i, a) = (tile.axis.index(), tile.face, tile.signed_area.abs());
        let r = checked(
            target
                - if iterations.count > 0 {
                    applied[d][i]
                } else {
                    0.
                },
        )?;
        let mass = multiply(
            0.75 * pressures.rho,
            multiply(a, pressures.parent.grid.spacing()[d])?,
        )?;
        let missing = multiply(mass, r)?;
        impulse[d] = checked(impulse[d] + missing)?;
        // Integrate p u using the actual subface speeds. Matching the
        // mean force leaves work from fluctuations within each tile.
        let fine = pressures.fine;
        let speed = tile
            .children
            .map(|q| fine.velocity(tile.axis)[fine.grid.face_unchecked(tile.axis, q)]);
        let mean = sum(speed.into_iter().map(|u| 0.25 * u))?;
        let covariance = sum(speed
            .into_iter()
            .zip(tile.deviation)
            .map(|(u, p)| 0.25 * (u - mean) * p))?;
        work = checked(
            work + multiply(missing, mean)? + multiply(dt * tile.signed_area, covariance)?,
        )?;
        if let Some(audit) = &mut subfaces {
            let sample = pressures.subfaces(&tile, start)?;
            audit.add(&sample, mass, a)?;
            if iterations.balanced {
                sample.store_residual(raw);
            }
        }
        maximum = maximum.max(r.abs());
        area = checked(area + a)?;
        squares = checked(squares + multiply(a, multiply(r, r)?)?)?;
        Ok(())
    })?;
    let free = iterations
        .balanced
        .then(|| moment::free_rms(block, pressures.fine, raw, area))
        .transpose()?;
    let subfaces = subfaces
        .map(|audit| audit.finish(area, adjustment, free))
        .transpose()?;
    if let Some(report) = subfaces {
        work = checked(work - report.applied_work_j)?;
    }
    Ok(Residual {
        maximum,
        rms: divide(squares, area)?.sqrt(),
        impulse,
        work,
        subfaces,
    })
}
