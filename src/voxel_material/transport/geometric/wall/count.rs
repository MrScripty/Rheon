//! Exact wall storage for a rectangular grid, with or without an
//! interior box. Setup can query this repeatedly before construction.
use super::{GridGeometry, OpenBoundaries, PeriodicAxes, SolidView, wall_cells};

pub(super) fn wall_cell_count(
    grid: &GridGeometry,
    periodic: PeriodicAxes,
    open: OpenBoundaries,
    solid: Option<SolidView<'_>>,
) -> usize {
    let obstacle = match solid {
        None => None,
        Some(SolidView::Box(b)) => Some(b),
        _ => return wall_cells(grid, periodic, open, solid).count(),
    };
    // Count the complement so edges and corners enter exactly once.
    // Each admitted axis has at least four cells. The box stays off
    // domain walls, even when it spans an entire periodic axis.
    let n = grid.counts();
    let wall = |d: usize, side: usize| !periodic.0[d] && open.0[d][side].is_none();
    let interior = (0..3)
        .map(|d| n[d] - usize::from(wall(d, 0)) - usize::from(wall(d, 1)))
        .product::<usize>();
    let mut count = grid.cell_len() - interior;
    let Some(b) = obstacle else {
        return count;
    };
    // Each box panel touches a disjoint rectangle of fluid cells.
    // Only the opposite domain wall along the panel normal can have
    // counted that rectangle already. A spanning axis has no end panels.
    let (lo, hi) = b.bounds();
    let width = |d: usize| hi[d] - lo[d];
    for d in 0..3 {
        if lo[d] == 0 {
            continue;
        }
        let lower = lo[d] > 1 || !wall(d, 0);
        let upper = hi[d] < n[d] - 1 || !wall(d, 1);
        let panel = width((d + 1) % 3) * width((d + 2) % 3);
        count += panel * (usize::from(lower) + usize::from(upper));
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SolidBox,
        voxel_material::{Inflow, OpenFace},
    };

    #[test]
    fn rectangular_count_matches_the_wall_iterator_for_all_boundary_patterns() {
        let grid = GridGeometry::new([5, 6, 7], [0.25, 0.5, 0.125], [0.; 3]).unwrap();
        let reservoir = Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 0.,
                temperature_kelvin: 293.15,
            },
        });
        // Each axis is closed, open low, open high, open at both
        // ends, or periodic. Only opening presence affects occupancy.
        for mut pattern in 0..125 {
            let mut periodic = PeriodicAxes::default();
            let mut open = OpenBoundaries::default();
            for d in 0..3 {
                let mode = pattern % 5;
                pattern /= 5;
                periodic.0[d] = mode == 4;
                if mode & 1 != 0 {
                    open.0[d][0] = reservoir;
                }
                if mode & 2 != 0 {
                    open.0[d][1] = reservoir;
                }
            }
            open.validate(periodic.0).unwrap();
            let check = |b: Option<SolidBox>| {
                let solid = b.map(SolidView::Box);
                assert_eq!(
                    wall_cell_count(&grid, periodic, open, solid),
                    wall_cells(&grid, periodic, open, solid).count(),
                    "{periodic:?} {open:?} {b:?}"
                );
            };
            check(None);
            for (lo, hi) in [
                ([2, 2, 2], [3, 4, 5]),
                ([1, 1, 1], [4, 5, 6]),
                ([1, 2, 1], [3, 5, 4]),
            ] {
                check(Some(SolidBox::new(&grid, lo, hi).unwrap()));
                for d in 0..3 {
                    if periodic.0[d] {
                        let (mut a, mut b) = (lo, hi);
                        a[d] = 0;
                        b[d] = grid.counts()[d];
                        check(Some(
                            SolidBox::new_with_periodic_axes(&grid, a, b, periodic.0).unwrap(),
                        ));
                    }
                }
            }
        }
    }
}
