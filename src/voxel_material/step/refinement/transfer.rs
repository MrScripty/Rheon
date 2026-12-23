//! Prolong only the new full-fluid shell. The old interior and the four
//! fluxes on each old interface face remain fixed.
mod momentum;
mod pressure;
use super::{
    Axis, Error, Interface, Simulation, Stage, State, WallBlock, checked, divide, multiply, sum,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    OneWay,
    TwoWay,
    Balanced,
}

impl From<Option<super::FeedbackPasses>> for Mode {
    fn from(passes: Option<super::FeedbackPasses>) -> Self {
        match passes {
            None => Self::OneWay,
            Some(p) if p.pressure.balanced => Self::Balanced,
            Some(_) => Self::TwoWay,
        }
    }
}

fn hadamard(values: &mut [f64; 8]) {
    for stride in [1, 2, 4] {
        for i in 0..8 {
            if i & stride == 0 {
                let (a, b) = (values[i], values[i + stride]);
                values[i] = a + b;
                values[i + stride] = a - b;
            }
        }
    }
}

// Index the eight children by the three low/high bits. The internal
// faces are edges of a cube. In the sign basis an axis contributes 2
// to the graph Laplacian eigenvalue iff the sign flips on that axis.
// Use integrated fluxes. The constant mode belongs to the parent and
// cannot be changed by an internal correction.
fn interior_rates(exterior: [[[f64; 4]; 2]; 3]) -> [[f64; 4]; 3] {
    let mut residual = [0.; 8];
    let mut mid = [[0.; 4]; 3];
    for d in 0..3 {
        for k in 0..4 {
            let lo = lower_child(d, k);
            let hi = lo | (1 << d);
            let [left, right] = exterior[d];
            mid[d][k] = 0.5 * left[k] + 0.5 * right[k];
            residual[lo] += mid[d][k] - left[k];
            residual[hi] += right[k] - mid[d][k];
        }
    }
    hadamard(&mut residual);
    residual[0] = 0.;
    for (i, value) in residual.iter_mut().enumerate().skip(1) {
        *value /= 16. * f64::from(i.count_ones());
    }
    hadamard(&mut residual);
    for (d, faces) in mid.iter_mut().enumerate() {
        for (k, rate) in faces.iter_mut().enumerate() {
            let i = lower_child(d, k);
            *rate += residual[i | (1 << d)] - residual[i];
        }
    }
    mid
}

fn lower_child(d: usize, k: usize) -> usize {
    ((k & 1) << ((d + 1) % 3)) | ((k >> 1) << ((d + 2) % 3))
}

// A shell cell bordering the old block shares four previously solved
// subfaces. Their total still matches the parent, but their individual
// rates may have changed. Use exactly the fluxes that the overlap copy
// will restore, including any pressure or momentum corrections.
fn shell_rates(
    interface: Interface<'_>,
    previous: WallBlock,
    old: &State,
    axis: Axis,
    p: [usize; 3],
) -> Result<[f64; 4], Error> {
    let d = axis.index();
    if previous.low[d] == 0
        || (p[d] != previous.low[d] && p[d] != previous.high[d])
        || (0..3).any(|i| i != d && !(previous.low[i]..previous.high[i]).contains(&p[i]))
    {
        return interface.split(axis, p);
    }
    let cut = old
        .cut_cell_geometry()
        .ok_or(Error::UnsupportedWallRefinement)?;
    let mut rates = [0.; 4];
    for (q, rate) in previous.children(axis, p).into_iter().zip(&mut rates) {
        let i = old.grid.face_unchecked(axis, q);
        *rate = multiply(cut.open_areas(axis)[i], old.velocity(axis)[i])?;
    }
    Ok(rates)
}

fn fill_cell(
    interface: Interface<'_>,
    previous: WallBlock,
    old: &State,
    p: [usize; 3],
    dest: &mut State,
) -> Result<(), Error> {
    let mut exterior = [[[0.; 4]; 2]; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        let mut hi = p;
        hi[d] += 1;
        exterior[d] = [
            shell_rates(interface, previous, old, axis, p)?,
            shell_rates(interface, previous, old, axis, hi)?,
        ];
    }
    let mid = interior_rates(exterior);
    let cut = dest
        .cut_cell_geometry()
        .ok_or(Error::UnsupportedWallRefinement)?
        .clone();
    for axis in Axis::ALL {
        let d = axis.index();
        for k in 0..4 {
            let bits = lower_child(d, k);
            let mut q =
                std::array::from_fn(|i| 2 * (p[i] - interface.block.low[i]) + ((bits >> i) & 1));
            for rate in [exterior[d][0][k], mid[d][k], exterior[d][1][k]] {
                let i = dest.grid.face_unchecked(axis, q);
                // Preserve inlet values bit for bit. Converting the
                // split flux back to speed can introduce rounding.
                dest.velocity[d][i] = match dest
                    .open_face(axis, q)
                    .and_then(|face| face.prescribed_speed(usize::from(q[d] != 0)))
                {
                    Some(speed) => speed,
                    None => divide(rate, cut.open_areas(axis)[i])?,
                };
                q[d] += 1;
            }
        }
    }
    Ok(())
}

pub(super) fn max_divergence(
    state: &State,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<f64, Error> {
    let mut maximum = 0_f64;
    for i in 0..state.grid.cell_len() {
        let volume = state.wet_volume(i);
        if i % 4096 == 0 && cancelled(Stage::Transport) {
            return Err(Error::Cancelled);
        }
        if volume == 0. {
            continue;
        }
        let p = crate::voxel_material::coordinate(&state.grid, i);
        let mut flux = [0.; 3];
        for axis in Axis::ALL {
            let d = axis.index();
            let mut hi = p;
            hi[d] += 1;
            let rate = |q| {
                let index = state.grid.face_unchecked(axis, q);
                multiply(
                    Interface::open_area(state, axis, index)?,
                    state.velocity(axis)[index],
                )
            };
            flux[d] = checked(rate(hi)? - rate(p)?)?;
        }
        maximum = maximum.max(divide(sum(flux.into_iter())?.abs(), volume)?);
    }
    Ok(maximum)
}

#[derive(Clone, Copy)]
pub(super) struct Transfer {
    pub divergence: f64,
    pub momentum_change: [f64; 3],
}

pub(super) fn extend(
    parent: &mut Simulation,
    old: &Simulation,
    previous: WallBlock,
    new: &mut Simulation,
    block: WallBlock,
    mode: Mode,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<Transfer, Error> {
    let limit = parent.config.pressure.divergence_limit;
    parent
        .transport
        .close_flux(&parent.state, limit, || cancelled(Stage::Transport))?;
    let interface = Interface {
        block,
        parent: &parent.state,
        flux: &parent.transport,
    };
    for z in block.low[2]..block.high[2] {
        if cancelled(Stage::Transport) {
            return Err(Error::Cancelled);
        }
        for y in block.low[1]..block.high[1] {
            for x in block.low[0]..block.high[0] {
                let p = [x, y, z];
                if !previous.contains(p) {
                    fill_cell(interface, previous, &old.state, p, &mut new.state)?;
                }
            }
        }
    }
    // Copy the full overlap last, including the old prescribed interfaces.
    let offset: [usize; 3] = std::array::from_fn(|d| 2 * (previous.low[d] - block.low[d]));
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, nz] = old.state.grid.face_counts(axis);
        for k in 0..nz {
            if cancelled(Stage::Transport) {
                return Err(Error::Cancelled);
            }
            for j in 0..ny {
                let start = old.state.grid.face_unchecked(axis, [0, j, k]);
                let target = new
                    .state
                    .grid
                    .face_unchecked(axis, [offset[0], offset[1] + j, offset[2] + k]);
                new.state.velocity[d][target..target + nx]
                    .copy_from_slice(&old.state.velocity[d][start..start + nx]);
            }
        }
    }
    let momentum_change = momentum::balance(
        interface,
        &old.state,
        previous,
        &mut new.state,
        mode,
        cancelled,
    )?;
    let actual = max_divergence(&new.state, cancelled)?;
    if actual > limit {
        return Err(Error::Divergence { actual, limit });
    }
    if mode != Mode::OneWay {
        pressure::extend(
            &parent.state,
            &old.state,
            previous,
            &mut new.state,
            block,
            cancelled,
        )?;
    }
    new.state.time = old.state.time;
    new.state.generation = old.state.generation;
    Ok(Transfer {
        divergence: actual,
        momentum_change,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_faces_keep_only_the_parent_mean_divergence() {
        // Six arbitrary sets of incoming/outgoing rates. A closed
        // transfer must retain the prescribed exterior, including an
        // incompatible constant component if the parent has one.
        let faces = [
            [[2., -4., 7., 3.], [6., 5., -10., -5.]],
            [[1., 6., 0., 2.], [2., 0., 3., -1.]],
            [[2., 3., 4., 5.], [-1., 0., -4., 3.]],
        ];
        let inside = interior_rates(faces);
        let total = faces
            .iter()
            .map(|[low, high]| high.iter().sum::<f64>() - low.iter().sum::<f64>())
            .sum::<f64>();
        for k in 0..8 {
            let mut outward = 0.;
            for d in 0..3 {
                let u = (k >> ((d + 1) % 3)) & 1;
                let v = (k >> ((d + 2) % 3)) & 1;
                let j = u + v * 2;
                let mid = inside[d][j];
                outward += if k & (1 << d) == 0 {
                    mid - faces[d][0][j]
                } else {
                    faces[d][1][j] - mid
                };
            }
            assert!((outward - total / 8.).abs() < 1e-13);
        }
    }

    #[test]
    fn affine_solenoidal_field_is_unchanged_by_local_projection() {
        let rates = [
            [[1., 2., 3., 4.], [3., 4., 5., 6.]],
            [[8., 7., 6., 5.], [7., 6., 5., 4.]],
            [[3., 3., 3., 3.], [2., 2., 2., 2.]],
        ];
        let inside = interior_rates(rates);
        assert_eq!(inside, [[2., 3., 4., 5.], [7.5, 6.5, 5.5, 4.5], [2.5; 4]]);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod growth_tests;
