//! Preserve the established fine pressure gradients and extend the
//! history through the full-fluid shell without mixing pressure gauges.
use super::{Error, Stage, State, WallBlock, checked, divide, sum};

// The artificial boundary always has a full coarse cell of fluid on
// the inside. Fit one constant to the mismatch of parent and eight-cell
// averages along the sides being extended. Each interface tile votes once.
fn offset(
    parent: &State,
    old: &State,
    previous: WallBlock,
    block: WallBlock,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<f64, Error> {
    let coarse = parent.pressure().ok_or(Error::UnsupportedWallRefinement)?;
    let fine = old.pressure().ok_or(Error::UnsupportedWallRefinement)?;
    let mut mean = 0.;
    let mut n = 0;
    previous.visit(|axis, mut p, _| {
        let d = axis.index();
        if previous.low[d] == block.low[d] && previous.high[d] == block.high[d] {
            return Ok(());
        }
        if n % 4096 == 0 && cancelled(Stage::Transport) {
            return Err(Error::Cancelled);
        }
        if p[d] == previous.high[d] {
            p[d] -= 1;
        }
        let average = sum((0..8).map(|k| {
            let q = std::array::from_fn(|i| 2 * (p[i] - previous.low[i]) + ((k >> i) & 1));
            0.125 * fine[old.grid.cell_unchecked(q)]
        }))?;
        let sample = checked(average - coarse[parent.grid.cell_unchecked(p)])?;
        n += 1;
        mean = checked(mean + divide(checked(sample - mean)?, f64::from(n))?)?;
        Ok(())
    })?;
    if n == 0 {
        return Err(Error::UnsupportedWallRefinement);
    }
    Ok(mean)
}

pub(super) fn extend(
    parent: &State,
    old: &State,
    previous: WallBlock,
    dest: &mut State,
    block: WallBlock,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<(), Error> {
    // A pressure opening fixes the absolute gauge. Align a previously
    // closed overlap to the physical parent when the block first reaches
    // such a face. Two open grids already share the physical gauge.
    let gauge = if old.open.has_pressure() {
        0.
    } else {
        offset(parent, old, previous, block, cancelled)?
    };
    let (overlap_shift, shell_shift) = if dest.open.has_pressure() {
        (-gauge, 0.)
    } else {
        (0., gauge)
    };
    for z in block.low[2]..block.high[2] {
        if cancelled(Stage::Transport) {
            return Err(Error::Cancelled);
        }
        for y in block.low[1]..block.high[1] {
            for x in block.low[0]..block.high[0] {
                let p = [x, y, z];
                let inside = previous.contains(p);
                let slope = if inside {
                    [0.; 3]
                } else {
                    super::super::pressure::slopes(parent, &parent.pressure, p)?
                };
                for k in 0..8 {
                    let child = |low: [usize; 3]| {
                        std::array::from_fn(|i| 2 * (p[i] - low[i]) + ((k >> i) & 1))
                    };
                    let i = dest.grid.cell_unchecked(child(block.low));
                    dest.pressure[i] = if inside {
                        let i = old.grid.cell_unchecked(child(previous.low));
                        if old.solid_index(i) {
                            0.
                        } else {
                            checked(old.pressure[i] + overlap_shift)?
                        }
                    } else {
                        let mut v =
                            checked(parent.pressure[parent.grid.cell_unchecked(p)] + shell_shift)?;
                        for (d, s) in slope.iter().enumerate() {
                            v = checked(v + if k & (1 << d) == 0 { -*s } else { *s })?;
                        }
                        v
                    };
                }
            }
        }
    }
    dest.pressure_available = true;
    Ok(())
}
