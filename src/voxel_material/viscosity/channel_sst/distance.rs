//! Euclidean distance from cell centres to stationary full-cell walls.
use super::{Error, Result, State, checked, coordinate, multiply};
use crate::voxel_material::MAX_VOXEL_AXIS_CELLS;

pub(super) fn at(cache: &[f64], state: &State, i: usize, p: [usize; 3]) -> f64 {
    cache.get(i).copied().unwrap_or_else(|| exterior(state, p))
}

fn exterior(state: &State, p: [usize; 3]) -> f64 {
    let grid = state.geometry();
    let h = grid.spacing();
    let mut nearest = f64::INFINITY;
    for (d, [lo, hi]) in state.no_slip_walls().0.into_iter().enumerate() {
        if lo {
            nearest = nearest.min((p[d] as f64 + 0.5) * h[d]);
        }
        if hi {
            nearest = nearest.min(((grid.counts()[d] - 1 - p[d]) as f64 + 0.5) * h[d]);
        }
    }
    nearest
}

// Each source cell contributes an interval along this axis. Outside the
// interval, its nearest point is an endpoint shared by two cells. Keep
// only the smaller prior squared distance at each shared endpoint.
#[derive(Clone, Copy, Default)]
struct Endpoint {
    position: f64, // cell units, with centres at integer coordinates
    cost: f64,     // squared distance from the preceding axes in m²
    start: usize,  // first cell in which this endpoint wins
}

impl Endpoint {
    fn squared(self, index: usize, spacing: f64) -> f64 {
        let offset = (index as f64 - self.position) * spacing;
        self.cost + offset * offset
    }
}

fn transform(
    line: &mut [f64],
    stride: usize,
    n: usize,
    spacing: f64,
    periodic: bool,
    envelope: &mut [Endpoint],
) {
    // A half-period halo on each end includes the closest copy of
    // every source, even when n is odd.
    let halo = if periodic { n / 2 } else { 0 };
    let mut count = 0;
    let mut previous = line[(n - halo) % n * stride];
    for j in 1..n + 2 * halo {
        let current = line[(j + n - halo) % n * stride];
        let cost = previous.min(current);
        previous = current;
        if !cost.is_finite() {
            continue;
        }
        let position = j as f64 - halo as f64 - 0.5;
        // Equal-curvature parabolas cross only once. Discard endpoints
        // eclipsed before their first winning coordinate. Each endpoint
        // enters and leaves the lower envelope at most once.
        let mut candidate = Endpoint {
            cost,
            position,
            start: 0,
        };
        while count > 0 {
            let last = envelope[count - 1];
            let crossing = 0.5 * (position + last.position)
                + (cost - last.cost) / (spacing * spacing) / (2. * (position - last.position));
            // A small cost difference can round away in the coordinate
            // of an almost integral crossing. Decide at the sample itself.
            let sample = (crossing.round() as usize).min(n - 1);
            let start = sample
                + usize::from(candidate.squared(sample, spacing) > last.squared(sample, spacing));
            if start > last.start {
                candidate.start = start;
                break;
            }
            count -= 1;
        }
        if candidate.start < n {
            envelope[count] = candidate;
            count += 1;
        }
    }
    if count == 0 {
        return;
    }
    let mut active = 0;
    for i in 0..n {
        while active + 1 < count && envelope[active + 1].start <= i {
            active += 1;
        }
        // The source interval containing i has zero extra cost.
        line[i * stride] = line[i * stride].min(envelope[active].squared(i, spacing));
    }
}

/// In-place separable transform. The caller owns the single grid array.
/// Dry cells remain zero. The bound on line length comes from State.
pub(super) fn fill(state: &State, out: &mut [f64]) -> Result<()> {
    let grid = state.geometry();
    if out.len() != grid.cell_len() {
        return Err(Error::LengthMismatch);
    }
    if state.cut_cell_geometry().is_some() {
        return Err(Error::IncompatibleSolidGeometry);
    }
    for (i, value) in out.iter_mut().enumerate() {
        *value = if state.solid_index(i) {
            0.
        } else {
            f64::INFINITY
        };
    }
    let mut envelope = [Endpoint::default(); 2 * MAX_VOXEL_AXIS_CELLS];
    let mut stride = 1;
    for (d, n) in grid.counts().into_iter().enumerate() {
        let spacing = grid.spacing()[d];
        multiply(0.5 * spacing, 0.5 * spacing)?;
        let extent = n as f64 * spacing;
        multiply(extent, extent)?;
        for slab in out.chunks_exact_mut(n * stride) {
            for j in 0..stride {
                transform(
                    &mut slab[j..],
                    stride,
                    n,
                    spacing,
                    state.periodic_axes()[d],
                    &mut envelope,
                );
            }
        }
        stride *= n;
    }
    for (i, value) in out.iter_mut().enumerate() {
        *value = checked(value.sqrt().min(exterior(state, coordinate(grid, i))))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        GridGeometry, SolidBox, SolidMask,
        solid_mask::OccupiedSolid,
        voxel_material::{MaterialPair, MaterialProperties, NoSlipWalls},
    };

    // Clamp the physical query point to every occupied box, including
    // all adjacent periodic images. Test exterior wall planes separately.
    fn check(grid: &GridGeometry, solid: OccupiedSolid, cells: &[[usize; 3]], periodic: [bool; 3]) {
        let fluid = MaterialProperties::new(1., 0.01).unwrap();
        let mut state = State::new_with_solid(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![0.; grid.cell_len()],
            periodic,
            Some(solid),
            usize::MAX,
        )
        .unwrap();
        let walls = [[!periodic[0], false], [false, !periodic[1]], [false; 2]];
        state.no_slip_walls = NoSlipWalls(walls);
        let mut distances = vec![f64::NAN; grid.cell_len()];
        fill(&state, &mut distances).unwrap();
        let lo = grid.origin();
        let hi = grid.upper();
        let h = grid.spacing();
        for (i, &value) in distances.iter().enumerate() {
            let p = coordinate(grid, i);
            let centre = grid.cell_position(p).unwrap();
            let mut expected = f64::INFINITY;
            for d in 0..3 {
                if walls[d][0] {
                    expected = expected.min(centre[d] - lo[d]);
                }
                if walls[d][1] {
                    expected = expected.min(hi[d] - centre[d]);
                }
            }
            for &q in cells {
                for image in 0..27 {
                    let mut squared = 0.;
                    for d in 0..3 {
                        let shift = if periodic[d] {
                            ((image / [1, 3, 9][d] % 3) as f64 - 1.) * (hi[d] - lo[d])
                        } else {
                            0.
                        };
                        let low = lo[d] + h[d] * q[d] as f64 + shift;
                        let near = centre[d].clamp(low, low + h[d]);
                        squared += (centre[d] - near).powi(2);
                    }
                    expected = expected.min(squared.sqrt());
                }
            }
            assert!(
                (value - expected).abs() <= 1e-13 * expected,
                "{periodic:?} {p:?}: {value} vs {expected}"
            );
        }
    }

    #[test]
    fn anisotropic_mask_reaches_faces_edges_and_corners_across_periodic_seams() {
        let grid = GridGeometry::new([9, 7, 8], [0.125, 0.5, 0.0625], [2., -3., 0.]).unwrap();
        let cells = [
            [1, 1, 1],
            [2, 1, 1],
            [3, 2, 3],
            [6, 5, 6],
            [4, 4, 3],
            [1, 4, 5],
        ];
        let mask = SolidMask::from_cells(&grid, cells).unwrap();
        for bits in 0..8 {
            let periodic = std::array::from_fn(|d| bits & (1 << d) != 0);
            check(&grid, OccupiedSolid::Mask(mask.clone()), &cells, periodic);
        }
    }

    #[test]
    fn box_spanning_a_periodic_axis_has_no_end_walls() {
        let grid = GridGeometry::new([6, 8, 5], [0.5, 0.125, 0.25], [0.; 3]).unwrap();
        let periodic = [false, false, true];
        let solid =
            SolidBox::new_with_periodic_axes(&grid, [2, 3, 0], [4, 5, 5], periodic).unwrap();
        let cells = solid.cells().collect::<Vec<_>>();
        check(&grid, OccupiedSolid::Box(solid), &cells, periodic);
    }

    #[test]
    fn full_length_line_matches_direct_minimization_with_different_prior_costs() {
        let n = MAX_VOXEL_AXIS_CELLS;
        let mut envelope = [Endpoint::default(); 2 * MAX_VOXEL_AXIS_CELLS];
        let input: [f64; MAX_VOXEL_AXIS_CELLS] =
            std::array::from_fn(|i| ((i * i + 13 * i) % 313) as f64 * 0.025);
        for periodic in [false, true] {
            for h in [0.01, 0.125, 20.] {
                let mut line = input;
                transform(&mut line, 1, n, h, periodic, &mut envelope);
                for (i, value) in line.into_iter().enumerate() {
                    let mut expected = f64::INFINITY;
                    for (j, prior) in input.iter().enumerate() {
                        let delta = i.abs_diff(j);
                        let steps = if periodic {
                            delta.min(n - delta)
                        } else {
                            delta
                        };
                        let distance = ((steps as f64 - 0.5) * h).max(0.);
                        expected = expected.min(prior + distance * distance);
                    }
                    assert!(
                        (value - expected).abs() <= 1e-13 * expected,
                        "{i}: {value} vs {expected}"
                    );
                }
            }
        }
    }
}
