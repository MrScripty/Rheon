//! Runs of voxels that need the general treatment next to walls and phase
//! boundaries. Everything else has full volume, open faces and the same
//! liquid fraction as its neighbors, so whole rows share their coefficients.
use super::{VoxelMaterialError as Error, VoxelMaterialState as State};
use crate::{Axis, CutCellGeometry};

/// Half-open range of positions along x.
pub(super) type Run = (usize, usize);

/// Whether all of these values equal `value`. Without early exits the loop can
/// use wide registers.
pub(super) fn same(values: &[f64], value: f64) -> bool {
    values.iter().fold(true, |same, &v| same & (v == value))
}

/// Mass in kg beside each of `count` faces along x from `p` on, if they all
/// lie open between entirely wet voxels of one size and one liquid fraction.
pub(super) fn even_mass(state: &State, axis: Axis, p: [usize; 3], count: usize) -> Option<f64> {
    let grid = state.geometry();
    let d = axis.index();
    let n = grid.counts();
    let last = p[0] + count - 1;
    let inside = (1..n[d]).contains(&p[d]) && last < n[0];
    if !inside || state.stretch.is_some() {
        return None;
    }
    let cut = state.cut_cell_geometry()?;
    let high = grid.cell_unchecked(p);
    let low = high - [1, n[0], n[0] * n[1]][d];
    let face = grid.face_unchecked(axis, p);
    let h = grid.spacing();
    let (full, area) = (grid.cell_volume(), h[(d + 1) % 3] * h[(d + 2) % 3]);
    let fraction = state.liquid_fraction()[high];
    let range = |first: usize| first..first + count;
    let even = same(&cut.open_areas(axis)[range(face)], area)
        && [low, high].into_iter().all(|first| {
            same(&cut.fluid_volumes()[range(first)], full)
                && same(&state.liquid_fraction()[range(first)], fraction)
        });
    let mass = full * state.materials.density(fraction);
    (even && mass.is_normal()).then_some(mass)
}

/// Irregular voxels of each row along x as sorted, separate runs.
pub(super) struct Irregular {
    counts: [usize; 3],
    /// End of the runs of each row in `runs`.
    ends: Vec<usize>,
    runs: Vec<Run>,
    /// Ends of each axis without flow through them.
    closed: [[bool; 2]; 3],
}

impl Irregular {
    /// A voxel is regular if it is entirely fluid, no wall closes one of its
    /// faces and all adjacent voxels have the same liquid fraction. The
    /// caller can exclude `others`, one flag per voxel.
    pub fn new(
        state: &State,
        cut: &CutCellGeometry,
        others: Option<&[bool]>,
    ) -> Result<Self, Error> {
        let counts = state.geometry().counts();
        let [nx, ny, nz] = counts;
        let rows = ny * nz;
        // One task per plane. Thin tanks have few of them, but long ones.
        let planes = crate::parallel::map_costly(nz, |k| {
            let mut ends = Vec::new();
            let mut runs = Vec::new();
            let mut flags = Vec::new();
            ends.try_reserve_exact(ny)
                .map_err(|_| Error::AllocationFailed)?;
            flags
                .try_reserve_exact(nx)
                .map_err(|_| Error::AllocationFailed)?;
            flags.resize(nx, false);
            for j in 0..ny {
                mark(state, cut, [j, k], &mut flags);
                if let Some(others) = others {
                    let row = &others[nx * (j + ny * k)..][..nx];
                    for (flag, &other) in flags.iter_mut().zip(row) {
                        *flag |= other;
                    }
                }
                let mut x = 0;
                while let Some(first) = flags[x..].iter().position(|&f| f) {
                    let start = x + first;
                    let len = flags[start..].iter().position(|&f| !f);
                    let end = len.map_or(nx, |n| start + n);
                    runs.try_reserve(1).map_err(|_| Error::AllocationFailed)?;
                    runs.push((start, end));
                    x = end;
                }
                ends.push(runs.len());
            }
            Ok::<_, Error>((ends, runs))
        });
        let mut out = Self {
            counts,
            ends: Vec::new(),
            runs: Vec::new(),
            closed: state
                .open_boundaries()
                .0
                .map(|ends| ends.map(|end| end.is_none())),
        };
        out.ends
            .try_reserve_exact(rows)
            .map_err(|_| Error::AllocationFailed)?;
        for plane in planes {
            let (ends, runs) = plane?;
            let first = out.runs.len();
            out.runs
                .try_reserve(runs.len())
                .map_err(|_| Error::AllocationFailed)?;
            out.runs.extend(runs);
            out.ends.extend(ends.into_iter().map(|end| first + end));
        }
        Ok(out)
    }

    /// Runs of the row at `j` and `k`. Empty outside of the grid.
    fn row(&self, j: usize, k: usize) -> &[Run] {
        let [_, ny, nz] = self.counts;
        if j >= ny || k >= nz {
            return &[];
        }
        let row = j + ny * k;
        let first = if row == 0 { 0 } else { self.ends[row - 1] };
        &self.runs[first..self.ends[row]]
    }

    /// Faces of a row whose friction or that of a neighbor sharing a strain
    /// with them involves an irregular voxel, an open end of the domain or an
    /// end along x. All other faces have regular voxels at -2, -1, 0 and 1
    /// along their normal and next to -1 and 0 on every side, as far as these
    /// are inside the domain. A face on a closed end across y or z counts like
    /// the next one inside.
    pub fn faces(&self, axis: Axis, j: usize, k: usize, out: &mut Vec<Run>) {
        let [nx, ny, nz] = self.counts;
        out.clear();
        let mut add = |row: &[Run], before: usize, after: usize, len: usize| {
            let grown = |&(a, b): &Run| (a.saturating_sub(before), (b + after).min(len));
            out.extend(row.iter().map(grown));
        };
        // Rows below the first one wrap around and count as outside.
        let below = |i: usize, n: usize| i.wrapping_sub(n);
        match axis {
            Axis::X => {
                let len = nx + 1;
                add(self.row(j, k), 1, 2, len);
                for (j, k) in [(below(j, 1), k), (j + 1, k), (j, below(k, 1)), (j, k + 1)] {
                    add(self.row(j, k), 0, 1, len);
                }
                out.extend([(0, 2.min(len)), (nx - 1, len)]);
            }
            Axis::Y | Axis::Z => {
                let (p, n) = if axis == Axis::Y { (j, ny) } else { (k, nz) };
                let [low, high] = self.closed[axis.index()];
                if n < 2 || (p < 2 && !low) || (p + 2 > n && !high) {
                    out.push((0, nx));
                    return;
                }
                let p = p.clamp(1, n - 1);
                // Rows at a distance along the normal and to the side.
                let at = |normal: usize, side: usize| match axis {
                    Axis::Y => self.row(below(p + normal, 2), below(k + side, 1)),
                    _ => self.row(below(j + side, 1), below(p + normal, 2)),
                };
                for normal in 0..4 {
                    let near = usize::from(normal == 1 || normal == 2);
                    add(at(normal, 1), near, near, nx);
                    if near == 1 {
                        add(at(normal, 0), 0, 0, nx);
                        add(at(normal, 2), 0, 0, nx);
                    }
                }
                out.extend([(0, 1), (nx - 1, nx)]);
            }
        }
        merge(out);
    }
}

/// Sort overlapping or adjacent runs into separate ones.
pub(super) fn merge(runs: &mut Vec<Run>) {
    runs.sort_unstable();
    let mut len = 0;
    for i in 0..runs.len() {
        let (a, b) = runs[i];
        if a >= b {
            continue;
        }
        if len > 0 && a <= runs[len - 1].1 {
            runs[len - 1].1 = runs[len - 1].1.max(b);
        } else {
            runs[len] = (a, b);
            len += 1;
        }
    }
    runs.truncate(len);
}

fn mark(state: &State, cut: &CutCellGeometry, [j, k]: [usize; 2], flags: &mut [bool]) {
    let grid = state.geometry();
    let [nx, ny, nz] = grid.counts();
    let full = grid.cell_volume();
    let first = nx * (j + ny * k);
    let volumes = &cut.fluid_volumes()[first..first + nx];
    let fractions = state.liquid_fraction();
    let own = &fractions[first..first + nx];
    for (flag, &v) in flags.iter_mut().zip(volumes) {
        *flag = v != full;
    }
    let open = &cut.open_areas(Axis::X)[(nx + 1) * (j + ny * k)..][..=nx];
    for x in 1..nx {
        let cut = open[x] == 0. || own[x - 1] != own[x];
        flags[x - 1] |= cut;
        flags[x] |= cut;
    }
    // Rows on both sides across y and z, with the faces between them.
    let mut side = |axis: Axis, face: usize, other: usize| {
        let open = &cut.open_areas(axis)[face..face + nx];
        let next = &fractions[other..other + nx];
        for (((flag, &a), &f), &g) in flags.iter_mut().zip(open).zip(own).zip(next) {
            *flag |= a == 0. || f != g;
        }
    };
    let across = nx * (j + (ny + 1) * k);
    let along = first;
    if j > 0 {
        side(Axis::Y, across, first - nx);
    }
    if j + 1 < ny {
        side(Axis::Y, across + nx, first + nx);
    }
    if k > 0 {
        side(Axis::Z, along, first - nx * ny);
    }
    if k + 1 < nz {
        side(Axis::Z, along + nx * ny, first + nx * ny);
    }
}
