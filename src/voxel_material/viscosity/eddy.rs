//! Frozen cell viscosity for one explicit diffusion trial, on a plane channel
//! or around rigid bodies.
use super::{
    Axis, MaterialViscosityWorkspace as Workspace, VoxelMaterialError as Error,
    VoxelMaterialState as State, capacity, check_limit, checked, divide, multiply, payload, wale,
};
use crate::voxel_material::{allocate, coordinate, ordered::in_rows};

mod row;

/// Volume statistics of the modeled kinematic viscosity at the accepted
/// interval's diffusion input. Neither value includes molecular viscosity.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct ChannelEddyViscosity {
    /// Cell mean in m²/s.
    pub mean_m2_s: f64,
    /// Maximum cell value in m²/s.
    pub max_m2_s: f64,
}

pub(super) struct Wale {
    cw: f64,
    /// Rigid bodies set the speed of their faces, and their friction follows
    /// the law of the wall. Otherwise a plane channel at rest.
    pub(super) bodies: bool,
    pub(super) effective: Vec<f64>,
    /// One over the same, around rigid bodies only.
    pub(super) inverse: Vec<f64>,
    report: Option<ChannelEddyViscosity>,
}

impl Workspace {
    pub(in crate::voxel_material) fn enable_channel_wale(
        &mut self,
        cw: f64,
        used: usize,
        limit: usize,
    ) -> Result<usize, Error> {
        self.enable_wale(cw, false, used, limit)
    }

    /// Unresolved eddies around rigid bodies, with turbulent friction there.
    pub(in crate::voxel_material) fn enable_body_wale(
        &mut self,
        cw: f64,
        used: usize,
        limit: usize,
    ) -> Result<usize, Error> {
        self.enable_wale(cw, true, used, limit)
    }

    fn enable_wale(
        &mut self,
        cw: f64,
        bodies: bool,
        used: usize,
        limit: usize,
    ) -> Result<usize, Error> {
        if !cw.is_normal() || cw <= 0. || self.eddy.is_some() || self.sst.is_some() {
            return Err(Error::InvalidSettings);
        }
        let check = |bytes: usize| {
            let total = used.checked_add(bytes).ok_or(Error::CapacityOverflow)?;
            check_limit(total, limit)?;
            Ok::<_, Error>(total)
        };
        check(payload(if bodies { 2 } else { 1 }, 0, &self.grid)?)?;
        let effective = allocate(self.grid.cell_len())?;
        let inverse = allocate(if bodies { self.grid.cell_len() } else { 0 })?;
        let bytes = capacity([&effective, &inverse].into_iter())?;
        let total = check(bytes)?;
        self.allocated_bytes = self
            .allocated_bytes
            .checked_add(bytes)
            .ok_or(Error::CapacityOverflow)?;
        self.eddy = Some(Wale {
            cw,
            bodies,
            effective,
            inverse,
            report: None,
        });
        Ok(total)
    }
    pub(in crate::voxel_material) fn channel_eddy_viscosity(&self) -> Option<ChannelEddyViscosity> {
        self.eddy
            .as_ref()
            .and_then(|w| w.report)
            .or_else(|| self.sst.as_ref()?.accepted_eddy())
    }
}

impl Wale {
    pub(super) fn prepare(
        &mut self,
        state: &State,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let width = checked(grid.cell_volume().cbrt())?;
        if self.bodies {
            return self.prepare_around_bodies(state, width, cancelled);
        }
        let phase = state.liquid_fraction[0];
        let mu = state.materials.viscosity(phase);
        let rho = state.materials.density(phase);
        let mut mean = 0.;
        let mut max = 0_f64;
        for (i, cell) in self.effective.iter_mut().enumerate() {
            if i % 4096 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let g = gradient(state, coordinate(grid, i))?;
            let nu = checked(wale::kinematic(g, width, self.cw))?;
            *cell = checked(mu + multiply(rho, nu)?)?;
            mean += nu;
            max = max.max(nu);
        }
        self.report = Some(ChannelEddyViscosity {
            mean_m2_s: checked(mean / self.effective.len() as f64)?,
            max_m2_s: max,
        });
        Ok(())
    }

    fn prepare_around_bodies(
        &mut self,
        state: &State,
        width: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let (grid, cw) = (state.geometry(), self.cw);
        let mut parts = [0., 0., 0_f64];
        let rows = row::Rows::new(state, cw)?;
        in_rows(
            grid.counts(),
            &mut self.effective,
            &mut self.inverse,
            cancelled,
            || [0., 0., 0_f64],
            |[sum, wet, max], [first, j, k], effective, inverse| {
                let pieces = effective
                    .chunks_mut(row::LANES)
                    .zip(inverse.chunks_mut(row::LANES));
                for (piece, (effective, inverse)) in pieces.enumerate() {
                    let first = [first + piece * row::LANES, j, k];
                    let start = grid.cell_unchecked(first);
                    if let Some(rows) = &rows {
                        rows.viscosity(first, effective)?;
                    } else {
                        for (i, nu) in effective.iter_mut().enumerate() {
                            let p = [first[0] + i, j, k];
                            let g = gradient(state, p)?;
                            *nu = checked(wale::kinematic(g, state.size(p).cbrt() * width, cw))?;
                        }
                    }
                    for (i, (effective, inverse)) in effective.iter_mut().zip(inverse).enumerate() {
                        let nu = *effective;
                        let volume = state.wet_volume(start + i);
                        let phase = state.liquid_fraction[start + i];
                        *effective = state.materials.viscosity(phase);
                        if volume > 0. {
                            let volume = state.size([first[0] + i, j, k]) * volume;
                            let rho = state.materials.density(phase);
                            *effective = checked(*effective + multiply(rho, nu)?)?;
                            *sum += nu * volume;
                            *wet += volume;
                            *max = max.max(nu);
                        }
                        // Zero without friction. Such rows take the general way.
                        *inverse = if *effective > 0. { 1. / *effective } else { 0. };
                    }
                }
                Ok(())
            },
            |[sum, wet, max]| {
                parts = [parts[0] + sum, parts[1] + wet, parts[2].max(max)];
                Ok(())
            },
        )?;
        let [sum, wet, max] = parts;
        self.report = Some(ChannelEddyViscosity {
            mean_m2_s: if wet > 0. { checked(sum / wet)? } else { 0. },
            max_m2_s: max,
        });
        Ok(())
    }
}

// Diagonal derivatives use the two faces of a pressure volume. Cross
// derivatives use centred differences of component averages in adjacent
// volumes. Use odd reflection at no-slip walls and zero normal slope
// for tangential velocity at slip walls and open ends. The faces of a cut
// solid hold the speed of its wall. Between layers of different width weigh
// the slopes on both sides so that a parabola keeps its exact slope.
pub(super) fn gradient(state: &State, p: [usize; 3]) -> Result<[[f64; 3]; 3], Error> {
    let grid = state.geometry();
    let n = grid.counts();
    let h = grid.spacing();
    let stretch = state.stretch.as_deref();
    let mut g = [[0.; 3]; 3];
    for axis in Axis::ALL {
        let a = axis.index();
        let speed = |q| state.velocity[a][grid.face_unchecked(axis, q)];
        // Build a new array instead of changing the argument. Rust 1.92 to
        // 1.95 can apply the change to the caller's copy at opt-level 1.
        let next = |q: [usize; 3]| std::array::from_fn(|d| q[d] + usize::from(d == a));
        let avg = |q| 0.5 * speed(q) + 0.5 * speed(next(q));
        let width = stretch.map_or(1., |s| s.width(a, p[a]));
        g[a][a] = divide(checked(speed(next(p)) - speed(p))?, width * h[a])?;
        for b in 0..3 {
            if b == a {
                continue;
            }
            let neighbour = |high: bool| {
                let mut q = p;
                if (high && p[b] + 1 == n[b]) || (!high && p[b] == 0) {
                    if !state.periodic.0[b] {
                        return if state.no_slip_walls.0[b][usize::from(high)] {
                            -avg(p)
                        } else {
                            avg(p)
                        };
                    }
                    q[b] = if high { 0 } else { n[b] - 1 };
                } else if high {
                    q[b] += 1;
                } else {
                    q[b] -= 1;
                }
                if state.solid_cell(q) && state.cut_cell_geometry().is_none() {
                    -avg(p)
                } else {
                    avg(q)
                }
            };
            if let Some(s) = stretch {
                let [below, above] = [0, 1].map(|side| s.gap(b, p[b] + side));
                if below != above {
                    let [low, high] = [
                        (avg(p) - neighbour(false)) / below,
                        (neighbour(true) - avg(p)) / above,
                    ];
                    let slope = (low * above + high * below) / (below + above);
                    g[a][b] = divide(checked(slope)?, h[b])?;
                    continue;
                }
            }
            let width = stretch.map_or(1., |s| s.gap(b, p[b]));
            g[a][b] = divide(
                checked(neighbour(true) - neighbour(false))?,
                multiply(2., width * h[b])?,
            )?;
        }
    }
    Ok(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GridGeometry;
    use crate::voxel_material::{MaterialPair, stretch};

    /// Whole rows give what the voxels give one by one, at every kind of end,
    /// in rows longer than one piece and in fluid at rest.
    #[test]
    fn rows_match_single_voxels() {
        let lattice = GridGeometry::new([70, 5, 6], [0.5, 0.25, 0.125], [0.; 3]).unwrap();
        let cells = vec![1.; lattice.cell_len()];
        for case in 0..4 {
            let mut state =
                State::new(lattice.clone(), MaterialPair::water_air(), &cells, 1 << 20).unwrap();
            let grid = state.geometry().clone();
            if case % 2 == 1 {
                state.stretch = Some(stretch::sample(&grid, [[2, 3], [1, 1], [1, 2]]));
            }
            state.periodic.0 = [case == 2, case == 3, case == 2];
            state.no_slip_walls.0 = [[case == 0, false], [case == 1, true], [false, case != 1]];
            for d in 0..3 {
                for (i, v) in state.velocity[d].iter_mut().enumerate() {
                    let x = i % 71;
                    *v = if (20..30).contains(&x) {
                        0.
                    } else {
                        ((i * (d + 3)) as f64 * 0.37).sin()
                    };
                }
            }
            let width = grid.cell_volume().cbrt();
            let rows = row::Rows::new(&state, 0.5).unwrap().unwrap();
            let [nx, ny, nz] = grid.counts();
            for (j, k) in (0..nz).flat_map(|k| (0..ny).map(move |j| (j, k))) {
                for first in (0..nx).step_by(row::LANES) {
                    let mut out = vec![0.; row::LANES.min(nx - first)];
                    rows.viscosity([first, j, k], &mut out).unwrap();
                    for (i, &actual) in out.iter().enumerate() {
                        let p = [first + i, j, k];
                        let g = gradient(&state, p).unwrap();
                        let expected = wale::kinematic(g, state.size(p).cbrt() * width, 0.5);
                        assert!(
                            (actual - expected).abs() <= 1e-12 * expected,
                            "{case} {p:?}: {actual} vs {expected}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn gradients_of_a_parabola_are_exact_between_uneven_layers() {
        let lattice = GridGeometry::new([9, 8, 10], [0.5, 0.25, 0.125], [0.; 3]).unwrap();
        let cells = vec![1.; lattice.cell_len()];
        let mut state = State::new(lattice, MaterialPair::water_air(), &cells, 1 << 20).unwrap();
        let grid = state.geometry().clone();
        let layers = stretch::sample(&grid, [[2, 3], [3, 1], [1, 4]]);
        let edge =
            |d: usize, i: usize| grid.spacing()[d] * layers.widths(d)[..i].iter().sum::<f64>();
        let center = |d: usize, i: usize| 0.5 * (edge(d, i) + edge(d, i + 1));
        // Linear along the speed itself and curved across it.
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, _] = grid.face_counts(axis);
            for i in 0..grid.face_len(axis) {
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                let [a, b] = [1, 2].map(|k| center((d + k) % 3, p[(d + k) % 3]));
                state.velocity[d][i] = 0.3 * edge(d, p[d]) + a * a - 2. * b * b + 0.5 * b;
            }
        }
        state.stretch = Some(layers.clone());
        let counts = grid.counts();
        for i in 0..grid.cell_len() {
            let p = coordinate(&grid, i);
            if (0..3).any(|d| p[d] == 0 || p[d] + 1 == counts[d]) {
                continue;
            }
            let g = gradient(&state, p).unwrap();
            for (d, slopes) in g.iter().enumerate() {
                let [a, b] = [(d + 1) % 3, (d + 2) % 3];
                let expected = [
                    (d, 0.3),
                    (a, 2. * center(a, p[a])),
                    (b, 0.5 - 4. * center(b, p[b])),
                ];
                for (k, slope) in expected {
                    let error = (slopes[k] - slope).abs();
                    assert!(error < 1e-11, "{p:?} {d} {k}: {} {slope}", slopes[k]);
                }
            }
        }
    }
}
