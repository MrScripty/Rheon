//! Fluxes on the union of the old and new wet grids. Only transport
//! observes this union. Accepted states always use one physical pose.
mod branches;
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
mod cuda;
pub(in crate::voxel_material) use cuda::Device;
#[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
#[path = "sweep/no_cuda.rs"]
mod cuda;
mod history;
mod momentum;
mod phase;
mod rows;
pub(in crate::voxel_material) use history::History;
pub(in crate::voxel_material) use phase::fragment_plane;

use super::{
    FluxTree, TransportWorkspace, VoxelMaterialError as Error, VoxelMaterialState as State,
    checked, coordinate, divide, multiply, roundoff,
};
use crate::voxel_material::pressure::coupling::Motion;
use crate::{
    Axis, CutCellGeometry,
    cut_cell::SLIVER,
    voxel_material::{
        MovingTransportReport,
        moving::{Walls, fragments::Budget},
        ordered::{fill, in_blocks, total},
    },
};

pub(in crate::voxel_material) struct Sweep<'a> {
    pub rates: &'a mut [Vec<f64>; 3],
    pub velocity: &'a mut [Vec<f64>; 3],
    pub dt: f64,
    pub wall: Walls<'a>,
    /// Velocity of the walls without a numerical shift of their pose.
    pub momentum_wall: Walls<'a>,
    /// Load on each body about its pivot. Gains the momentum that fluid leaves
    /// at the wall.
    pub loads: &'a mut [Motion],
    pub split: Option<(
        &'a mut crate::voxel_material::moving::fragments::Interval,
        &'a mut [crate::voxel_material::pressure::FragmentFlow],
    )>,
}

/// Volume errors of a block of cells.
#[derive(Default)]
struct Closure {
    changed: usize,
    scale: f64,
    absolute: f64,
    largest: f64,
    new_fluid: usize,
    new_dry: usize,
}

impl TransportWorkspace {
    pub(in crate::voxel_material) fn sweep(
        &mut self,
        state: &State,
        next: &mut State,
        mut sweep: Sweep<'_>,
        scratch_limit: usize,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<MovingTransportReport, Error> {
        let start = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let end = next.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let mut memory = Budget {
            used: 0,
            limit: scratch_limit,
        };
        let mut graph = branches::Graph::new(
            state,
            sweep.split.take().map(|(a, b)| (a, &*b)),
            &mut memory,
        )?;
        let mut report = MovingTransportReport::default();
        graph.close(sweep.dt, self.grid.cell_volume(), &mut memory, &mut report)?;
        graph.merge_rates(sweep.rates)?;
        let tree = FluxTree::swept(start, end, &graph.separated, state.open, memory.remaining())
            .map_err(|e| match e {
                Error::BufferLimit { required, .. } => Error::BufferLimit {
                    required: required.saturating_add(memory.used),
                    limit: scratch_limit,
                },
                _ => e,
            })?;
        self.close_sweep(state, end, &sweep, &tree, &mut report, &mut cancel)?;
        drop(tree);
        let work = phase::Work::new(&graph, &mut memory)?;
        self.sweep_phases(
            state,
            next,
            (sweep.dt, sweep.wall),
            (graph, work),
            &mut report,
            &mut cancel,
        )?;
        self.sweep_momentum(state, next, &mut sweep, &mut report, &mut memory, cancel)?;
        self.sweep_exchange(state, next, &sweep, &mut report)?;
        Ok(report)
    }

    fn close_sweep(
        &mut self,
        state: &State,
        end: &CutCellGeometry,
        sweep: &Sweep<'_>,
        tree: &FluxTree,
        report: &mut MovingTransportReport,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let dt = sweep.dt;
        let start = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        for (q, rate) in self.q.iter_mut().zip(sweep.rates.iter()) {
            q.copy_from_slice(rate);
        }
        let change = |cell: usize| end.fluid_volumes()[cell] - start.fluid_volumes()[cell];
        let (grid, q) = (&self.grid, &self.q);
        fill(&mut self.residual, &mut cancel, |i| {
            let p = coordinate(grid, i);
            let mut residual = divide(change(i), dt)?;
            for a in Axis::ALL {
                let d = a.index();
                let mut high = p;
                high[d] += 1;
                let [high, low] = [high, p].map(|p| q[d][grid.face_unchecked(a, p)]);
                residual = checked(residual + (high - low))?;
            }
            Ok(residual)
        })?;
        let residual = &self.residual;
        let initial = total(residual.len(), &mut cancel, |i| Ok(residual[i].abs()))?;
        let mut max_rate = 0f64;
        let [nx, ny, _] = self.grid.counts();
        let sealed = !state.open.has_pressure();
        // Every cell comes after its parent, and each region ends at a root.
        for (k, node) in tree.cells.iter().rev().enumerate() {
            if k % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            let cell = node.index as usize;
            let d = node.axis.index();
            // The face towards the parent. Rows of faces across x and planes
            // of faces across y are longer than those of voxels.
            let low = cell + [cell / nx, nx * (cell / (nx * ny)), 0][d];
            let step = [1, nx, nx * ny][d];
            let face = low + if node.parent_high { step } else { 0 };
            if node.root {
                if !sealed {
                    let correction = self.residual[cell];
                    let q = &mut self.q[d][face];
                    max_rate = max_rate.max(correction.abs());
                    *q = checked(
                        *q + if node.parent_high {
                            -correction
                        } else {
                            correction
                        },
                    )?;
                }
                continue;
            }
            let sign = if node.parent_high { -1. } else { 1. };
            let parent = if node.parent_high {
                cell + step
            } else {
                cell - step
            };
            let q = &mut self.q[d][face];
            let old = *q;
            *q = checked(old + sign * self.residual[cell])?;
            let correction = checked(*q - old)?;
            let residual = &mut self.residual[parent];
            *residual = checked(*residual + sign * correction)?;
            max_rate = max_rate.max(correction.abs());
        }
        let mut scale = 0.;
        let mut absolute = 0.;
        let mut changed = 0;
        let mut residual = std::mem::take(&mut self.residual);
        let wet = [start, end].map(CutCellGeometry::fluid_volumes);
        let result = in_blocks(
            &mut residual,
            &mut vec![(); self.grid.cell_len()], // takes no memory
            &mut cancel,
            Closure::default,
            |part, i, residual, ()| {
                let (net, magnitude) = self.cell_flux(&self.q, coordinate(&self.grid, i))?;
                let error = checked(change(i) + multiply(dt, net)?)?;
                *residual = error;
                part.scale = checked(part.scale + dt * magnitude + change(i).abs())?;
                part.absolute = checked(part.absolute + error.abs())?;
                part.largest = part.largest.max(error.abs());
                let [before, after] = wet.map(|volumes| volumes[i] > 0.);
                part.new_fluid += usize::from(!before && after);
                part.new_dry += usize::from(before && !after);
                part.changed += usize::from(change(i) != 0.);
                Ok(())
            },
            |part| {
                scale = checked(scale + part.scale)?;
                absolute = checked(absolute + part.absolute)?;
                report.max_volume_error_m3 = report.max_volume_error_m3.max(part.largest);
                report.new_fluid_cells += part.new_fluid;
                report.new_dry_cells += part.new_dry;
                changed += part.changed;
                Ok(())
            },
        );
        self.residual = residual;
        result?;
        // The sealed root inherits the clipping error of the two poses.
        // A voxel in either of them can hold the smallest volume instead of
        // its own. The transport of each phase checks its volume again.
        let geometry = start.solid_volume_m3() + end.solid_volume_m3();
        let smallest = SLIVER * self.grid.cell_volume() * changed as f64;
        let budget = roundoff(256, scale + geometry)? + smallest;
        if absolute > budget {
            return Err(Error::Balance {
                stage: "swept volume closure",
                actual: absolute,
                budget,
            });
        }
        let bound = initial + roundoff(64, scale / dt)?;
        if max_rate > bound {
            return Err(Error::Balance {
                stage: "swept volume correction",
                actual: max_rate,
                budget: bound,
            });
        }
        report.max_flux_correction_m3_s = report.max_flux_correction_m3_s.max(max_rate);
        Ok(())
    }
}
