//! Constrain the first moments of normal flow over the whole interface.
//! Each tile keeps its own zeroth moment (the parent volume rate).
use super::{
    super::Interface,
    Axis, Error, Offsets, State, SubfaceMethod, WallBlock, checked, divide, multiply,
    subfaces::{conductance, overlap, stripe_overlap, weight},
    sum,
};

pub(in crate::voxel_material::step::refinement) struct Constraint {
    h: [f64; 3],
    relaxation: Option<SubfaceMethod>,
    lambda: [f64; 3],
}

impl Constraint {
    // In units of half a fine cell volume the signed displacement
    // times area has magnitude h_t / h_d. Each stripe has four signs.
    // Use the pressure iteration's diagonal metric when removing the
    // constrained part of an update, and equal masses at startup.
    fn stripe(&self, d: usize, t: usize, m: f64) -> Result<(f64, f64), Error> {
        let c = divide(self.h[t], self.h[d])?;
        let w = if let Some(method) = self.relaxation {
            weight(
                conductance(method, self.h[d], self.h[t])?,
                stripe_overlap(method, m),
            )?
        } else {
            1.
        };
        Ok((c, multiply(c, w)?))
    }

    pub(in crate::voxel_material::step::refinement) fn change(
        &self,
        block: WallBlock,
        axis: Axis,
        p: [usize; 3],
        first: [usize; 3],
    ) -> Result<[f64; 4], Error> {
        let d = axis.index();
        let m = overlap(block, d, first);
        let amplitude = |t| {
            let (_, wc) = self.stripe(d, t, m)?;
            multiply(
                if p[d] == block.lower()[d] { -wc } else { wc },
                self.lambda[t],
            )
        };
        let x = amplitude((d + 1) % 3)?;
        let y = amplitude((d + 2) % 3)?;
        let plus = checked(x + y)?;
        let minus = checked(x - y)?;
        Ok([-plus, minus, -minus, plus])
    }
}

pub(in crate::voxel_material::step::refinement) fn moments(
    interface: Interface<'_>,
    state: &State,
    offsets: Option<Offsets<'_>>,
) -> Result<Constraint, Error> {
    fit(
        interface.block,
        state.grid.spacing(),
        offsets.map(|source| source.method),
        |axis, p, children| {
            let d = axis.index();
            let ids = children.map(|q| state.grid.face_unchecked(axis, q));
            let u = if let Some(source) = offsets {
                ids.map(|i| source.speeds[d][i])
            } else {
                let mut rates = interface.split(axis, p)?;
                for (q, i) in rates.iter_mut().zip(ids) {
                    *q = divide(*q, Interface::open_area(state, axis, i)?)?;
                }
                rates
            };
            Ok(u)
        },
    )
}

// A converged constrained solve can still exert a finite reaction.
// Remove only the component normal to the admissible velocities in
// the equal-half-mass norm. Use a second traversal to avoid subtracting
// nearly equal squared norms near convergence.
pub(super) fn free_rms(
    block: WallBlock,
    state: &State,
    raw: &[Vec<f64>; 3],
    area: f64,
) -> Result<f64, Error> {
    let h = state.grid.spacing();
    let reaction = fit(block, h, None, |axis, _, children| {
        Ok(children.map(|q| raw[axis.index()][state.grid.face_unchecked(axis, q)]))
    })?;
    let mut squares = 0.;
    block.visit(|axis, p, children| {
        let d = axis.index();
        let face = multiply(h[(d + 1) % 3], h[(d + 2) % 3])?;
        let normal = reaction.change(block, axis, p, children[0])?;
        for (q, component) in children.into_iter().zip(normal) {
            let free = checked(raw[d][state.grid.face_unchecked(axis, q)] - component)?;
            squares = checked(squares + multiply(face, multiply(free, free)?)?)?;
        }
        Ok(())
    })?;
    Ok(divide(squares, area)?.sqrt())
}

fn fit(
    block: WallBlock,
    h: [f64; 3],
    relaxation: Option<SubfaceMethod>,
    mut velocities: impl FnMut(Axis, [usize; 3], [[usize; 3]; 4]) -> Result<[f64; 4], Error>,
) -> Result<Constraint, Error> {
    let mut result = Constraint {
        h,
        relaxation,
        lambda: [0.; 3],
    };
    let mut total = [0.; 3];
    let mut error = [0.; 3];
    let mut diagonal = [0.; 3];
    block.visit(|axis, p, children| {
        let d = axis.index();
        let u = velocities(axis, p, children)?;
        // The two stripes are orthogonal to each other, the constant
        // and the checkerboard. Thus the global system is diagonal.
        let m = overlap(block, d, children[0]);
        for (t, j) in [((d + 1) % 3, 1), ((d + 2) % 3, 2)] {
            let (c, wc) = result.stripe(d, t, m)?;
            let stripe = sum([u[j] - u[0], u[3] - u[3 - j]].into_iter())?;
            let term = multiply(if p[d] == block.lower()[d] { -c } else { c }, stripe)?;
            let increment = checked(term - error[t])?;
            let next = checked(total[t] + increment)?;
            error[t] = checked((next - total[t]) - increment)?;
            total[t] = next;
            diagonal[t] = checked(diagonal[t] + multiply(4. * c, wc)?)?;
        }
        Ok(())
    })?;
    for t in 0..3 {
        // A coordinate normal to all artificial planes has no offsets.
        if diagonal[t] != 0. {
            result.lambda[t] = divide(total[t], diagonal[t])?;
        }
    }
    Ok(result)
}
