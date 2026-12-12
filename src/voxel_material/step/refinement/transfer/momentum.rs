//! Balance composite momentum without changing the established fine grid.
use super::{
    Axis, Error, Interface, Mode, Stage, State, WallBlock, checked, divide, multiply, sum,
};
use crate::voxel_material::roundoff;

// Count each wet cell once. On the parent, include only the newly
// covered shell. The exterior cancels exactly at this common time.
fn momentum(
    state: &State,
    shell: Option<(WallBlock, WallBlock)>,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<[f64; 3], Error> {
    let grid = state.geometry();
    let volumes = state
        .cut_cell_geometry()
        .ok_or(Error::UnsupportedWallRefinement)?
        .fluid_volumes();
    let rho = state.materials.density(state.liquid_fraction()[0]);
    let mut result = [0.; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        let u = state.velocity(axis);
        result[d] =
            crate::voxel_material::sum_checked(volumes.iter().enumerate().map(|(i, &v)| {
                if i % 4096 == 0 && cancelled(Stage::Transport) {
                    return Err(Error::Cancelled);
                }
                let p = crate::voxel_material::coordinate(grid, i);
                if v == 0.
                    || shell.is_some_and(|(outer, inner)| !outer.contains(p) || inner.contains(p))
                {
                    return Ok(0.);
                }
                let mut hi = p;
                hi[d] += 1;
                let speed = checked(
                    0.5 * u[grid.face_unchecked(axis, p)] + 0.5 * u[grid.face_unchecked(axis, hi)],
                )?;
                multiply(multiply(v, rho)?, speed)
            }))?;
    }
    Ok(result)
}

// A tile can be changed only if its adjacent cells belong to the new
// shell. This also excludes the old portion of a pressure opening.
fn tiles(
    interface: Interface<'_>,
    previous: WallBlock,
    pressure: bool,
    cancelled: &mut impl FnMut(Stage) -> bool,
    mut visit: impl FnMut(Axis, [usize; 3], [[usize; 3]; 4], bool) -> Result<(), Error>,
) -> Result<(), Error> {
    let block = interface.block;
    let mut count = 0;
    let mut tile = |normal: Axis, p: [usize; 3], faces| {
        if count % 4096 == 0 && cancelled(Stage::Transport) {
            return Err(Error::Cancelled);
        }
        count += 1;
        let d = normal.index();
        let high = p[d] == block.high[d];
        let mut cell = p;
        cell[d] -= usize::from(high);
        if !previous.contains(cell) {
            visit(normal, p, faces, high)?;
        }
        Ok(())
    };
    if !pressure {
        return block.visit(tile);
    }
    // At complete coverage there are no artificial planes. On a physical
    // pressure face the normal speed is free, unlike a prescribed inlet.
    for axis in Axis::ALL {
        let d = axis.index();
        for (side, face) in interface.parent.open.0[d].into_iter().enumerate() {
            if face.and_then(|f| f.pressure()).is_none() {
                continue;
            }
            for mut p in crate::periodic::lower_plane(&interface.parent.grid, d) {
                p[d] = side * block.high[d];
                tile(axis, p, block.children(axis, p))?;
            }
        }
    }
    Ok(())
}

// Pair two subfaces of the same tile with the interior face connecting
// the adjacent cells. Each pair carries zero net boundary flux.
fn pairs(
    interface: Interface<'_>,
    previous: WallBlock,
    pressure: bool,
    cancelled: &mut impl FnMut(Stage) -> bool,
    mut visit: impl FnMut(Axis, Axis, [usize; 3], [usize; 3], bool) -> Result<(), Error>,
) -> Result<(), Error> {
    tiles(
        interface,
        previous,
        pressure,
        cancelled,
        |normal, _, faces, high| {
            let d = normal.index();
            // children() orders offsets along d+1 first, then d+2.
            for (step, edges) in [(1, [(0, 1), (2, 3)]), (2, [(0, 2), (1, 3)])] {
                let tangent = Axis::ALL[(d + step) % 3];
                for (lo, hi) in edges {
                    visit(normal, tangent, faces[lo], faces[hi], high)?;
                }
            }
            Ok(())
        },
    )
}

fn add_rate(state: &mut State, axis: Axis, q: [usize; 3], delta: f64) -> Result<(), Error> {
    let i = state.grid.face_unchecked(axis, q);
    let area = state
        .cut_cell_geometry()
        .ok_or(Error::UnsupportedWallRefinement)?
        .open_areas(axis)[i];
    let u = &mut state.velocity[axis.index()][i];
    *u = checked(*u + divide(delta, area)?)?;
    Ok(())
}

// With no transverse artificial boundary, a periodic direction can
// carry net momentum on complete lines lying entirely in the new shell.
// A constant speed on a closed line has zero discrete divergence.
fn periodic_lines(
    dest: &mut State,
    axis: Axis,
    block: WallBlock,
    previous: WallBlock,
    delta: f64,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<bool, Error> {
    let d = axis.index();
    if !dest.periodic.0[d] {
        return Ok(false);
    }
    let a = (d + 1) % 3;
    let b = (d + 2) % 3;
    let n = dest.grid.counts();
    let old = previous.fine_counts();
    let lines = n[a] * n[b] - old[a] * old[b];
    if lines == 0 {
        return Ok(false);
    }
    let rho = dest.materials.density(dest.liquid_fraction()[0]);
    let mass = multiply(rho, dest.grid.cell_volume() * (lines * n[d]) as f64)?;
    let change = divide(-delta, mass)?;
    let velocity = &mut dest.velocity[d];
    for (i, mut p) in crate::periodic::lower_plane(&dest.grid, d).enumerate() {
        if i % 256 == 0 && cancelled(Stage::Transport) {
            return Err(Error::Cancelled);
        }
        if [a, b]
            .into_iter()
            .all(|j| (previous.low[j]..previous.high[j]).contains(&(block.low[j] + p[j] / 2)))
        {
            continue;
        }
        for k in 0..n[d] {
            p[d] = k;
            let index = dest.grid.face_unchecked(axis, p);
            velocity[index] = checked(velocity[index] + change)?;
        }
    }
    dest.periodic.copy_seam(&dest.grid, axis, velocity);
    Ok(true)
}

pub(super) fn balance(
    interface: Interface<'_>,
    old: &State,
    previous: WallBlock,
    dest: &mut State,
    mode: Mode,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<[f64; 3], Error> {
    let block = interface.block;
    let before = momentum(old, None, cancelled)?;
    let shell = momentum(interface.parent, Some((block, previous)), cancelled)?;
    let change = |after: [f64; 3]| -> Result<[f64; 3], Error> {
        let mut delta = [0.; 3];
        for d in 0..3 {
            delta[d] = sum([after[d], -before[d], -shell[d]].into_iter())?;
        }
        Ok(delta)
    };
    let delta = change(momentum(dest, None, cancelled)?)?;
    if mode == Mode::OneWay {
        return Ok(delta);
    }
    let pressure = mode == Mode::Balanced && !dest.refinement_axes().contains(&true);
    let mut counts = [0usize; 3];
    pairs(
        interface,
        previous,
        pressure,
        cancelled,
        |_, tangent, _, _, _| {
            counts[tangent.index()] += 1;
            Ok(())
        },
    )?;
    let rho = dest.materials.density(dest.liquid_fraction()[0]);
    let mut rate = [0.; 3];
    let mut adjusted = [false; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        // Each interior face adds rho*h*Q to the tangential momentum.
        // Equal shares minimize the sum of squared rate changes.
        if counts[d] > 0 {
            let scale = multiply(rho, dest.grid.spacing()[d])?;
            rate[d] = divide(-delta[d], multiply(scale, counts[d] as f64)?)?;
            adjusted[d] = true;
        } else {
            adjusted[d] = periodic_lines(dest, axis, block, previous, delta[d], cancelled)?;
        }
    }
    pairs(
        interface,
        previous,
        pressure,
        cancelled,
        |normal, tangent, lo, hi, high| {
            let q = rate[tangent.index()];
            let outward = if high { q } else { -q };
            // The exterior pair has zero net rate. The connecting interior
            // face cancels the added divergence separately in each cell.
            add_rate(dest, normal, lo, -outward)?;
            add_rate(dest, normal, hi, outward)?;
            let mut mid = hi;
            if high {
                mid[normal.index()] -= 1;
            }
            add_rate(dest, tangent, mid, q)
        },
    )?;
    if pressure {
        tiles(interface, previous, true, cancelled, |axis, p, faces, _| {
            interface.tile_error(
                dest,
                axis,
                p,
                faces,
                "nested transfer pressure face volume flux",
            )?;
            Ok(())
        })?;
    }
    interface.check(dest, false)?;
    let residual = change(momentum(dest, None, cancelled)?)?;
    for d in 0..3 {
        if !adjusted[d] {
            continue;
        }
        let u_max = dest.velocity[d].iter().map(|u| u.abs()).fold(0., f64::max);
        let mass = multiply(rho, dest.grid.cell_volume() * dest.grid.cell_len() as f64)?;
        let budget = roundoff(128, multiply(mass, u_max)?)?;
        if residual[d].abs() > budget {
            return Err(Error::Balance {
                stage: "nested transfer momentum",
                actual: residual[d].abs(),
                budget,
            });
        }
    }
    Ok(residual)
}
