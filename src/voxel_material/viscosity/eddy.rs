//! Frozen cell viscosity for one explicit diffusion trial, on a plane channel
//! or around rigid bodies.
use super::{
    Axis, MaterialViscosityWorkspace as Workspace, VoxelMaterialError as Error,
    VoxelMaterialState as State, capacity, check_limit, checked, divide, multiply, payload, wale,
};
use crate::voxel_material::{allocate, coordinate, ordered::in_blocks};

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
        check(payload(1, 0, &self.grid)?)?;
        let effective = allocate(self.grid.cell_len())?;
        let bytes = capacity(std::iter::once(&effective))?;
        let total = check(bytes)?;
        self.allocated_bytes = self
            .allocated_bytes
            .checked_add(bytes)
            .ok_or(Error::CapacityOverflow)?;
        self.eddy = Some(Wale {
            cw,
            bodies,
            effective,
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
        in_blocks(
            &mut self.effective,
            &mut vec![(); grid.cell_len()], // takes no memory
            cancelled,
            || [0., 0., 0_f64],
            |[sum, wet, max], i, effective, ()| {
                let volume = state.wet_volume(i);
                let phase = state.liquid_fraction[i];
                let mu = state.materials.viscosity(phase);
                *effective = mu;
                if volume > 0. {
                    let g = gradient(state, coordinate(grid, i))?;
                    let nu = checked(wale::kinematic(g, width, cw))?;
                    let rho = state.materials.density(phase);
                    *effective = checked(mu + multiply(rho, nu)?)?;
                    *sum += nu * volume;
                    *wet += volume;
                    *max = max.max(nu);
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
// solid hold the speed of its wall.
pub(super) fn gradient(state: &State, p: [usize; 3]) -> Result<[[f64; 3]; 3], Error> {
    let grid = state.geometry();
    let n = grid.counts();
    let h = grid.spacing();
    let mut g = [[0.; 3]; 3];
    for axis in Axis::ALL {
        let a = axis.index();
        let speed = |q| state.velocity[a][grid.face_unchecked(axis, q)];
        // Build a new array instead of changing the argument. Rust 1.92 to
        // 1.95 can apply the change to the caller's copy at opt-level 1.
        let next = |q: [usize; 3]| std::array::from_fn(|d| q[d] + usize::from(d == a));
        let avg = |q| 0.5 * speed(q) + 0.5 * speed(next(q));
        g[a][a] = divide(checked(speed(next(p)) - speed(p))?, h[a])?;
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
            g[a][b] = divide(
                checked(neighbour(true) - neighbour(false))?,
                multiply(2., h[b])?,
            )?;
        }
    }
    Ok(g)
}
