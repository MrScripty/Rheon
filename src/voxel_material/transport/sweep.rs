//! Fluxes on the union of the old and new wet grids. Only transport
//! observes this union. Accepted states always use one physical pose.
mod branches;
mod momentum;
mod phase;
pub(in crate::voxel_material) use phase::fragment_plane;

use super::{
    FluxTree, TransportWorkspace, VoxelMaterialError as Error, VoxelMaterialState as State,
    checked, close_flux_edge, coordinate, divide, multiply, roundoff, sum,
};
use crate::{
    Axis, CutCellGeometry,
    voxel_material::{
        MovingTransportReport,
        moving::{Walls, fragments::Budget},
    },
};

pub(in crate::voxel_material) struct Sweep<'a> {
    pub rates: &'a mut [Vec<f64>; 3],
    pub velocity: &'a mut [Vec<f64>; 3],
    pub dt: f64,
    pub wall: Walls<'a>,
    /// Velocity of the walls without a numerical shift of their pose.
    pub momentum_wall: Walls<'a>,
    pub split: Option<(
        &'a mut crate::voxel_material::moving::fragments::Interval,
        &'a mut [crate::voxel_material::pressure::FragmentFlow],
    )>,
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
        let tree = FluxTree::swept(
            start,
            end,
            &graph.separated,
            state.open.pressure_anchor(),
            memory.remaining(),
        )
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
        for (i, residual) in self.residual.iter_mut().enumerate() {
            *residual = divide(change(i), dt)?;
            let p = coordinate(&self.grid, i);
            for a in Axis::ALL {
                let d = a.index();
                let mut high = p;
                high[d] += 1;
                *residual = checked(
                    *residual
                        + (self.q[d][self.grid.face_unchecked(a, high)]
                            - self.q[d][self.grid.face_unchecked(a, p)]),
                )?;
            }
        }
        let initial = sum(self.residual.iter().map(|x| x.abs()))?;
        let mut max_rate = 0f64;
        let roots = tree.outlet_span.map_or(1, |d| self.grid.counts()[d]);
        for (k, node) in tree.cells[roots..].iter().rev().enumerate() {
            if k % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            let p = coordinate(&self.grid, node.index as usize);
            max_rate = max_rate.max(close_flux_edge(
                &self.grid,
                &mut self.q,
                &mut self.residual,
                p,
                node.axis,
                node.parent_high,
            )?);
        }
        if let Some((axis, side)) = state.open.pressure_anchor() {
            let d = axis.index();
            for node in &tree.cells[..roots] {
                let cell = node.index as usize;
                let mut p = coordinate(&self.grid, cell);
                p[d] += side;
                let q = &mut self.q[d][self.grid.face_unchecked(axis, p)];
                let correction = self.residual[cell];
                max_rate = max_rate.max(correction.abs());
                *q = checked(*q + if side == 0 { correction } else { -correction })?;
            }
        }
        let mut scale = 0.;
        let mut absolute = 0.;
        for i in 0..self.grid.cell_len() {
            let (net, magnitude) = self.cell_flux(&self.q, coordinate(&self.grid, i))?;
            let error = checked(change(i) + multiply(dt, net)?)?;
            self.residual[i] = error;
            scale = checked(scale + dt * magnitude + change(i).abs())?;
            absolute = checked(absolute + error.abs())?;
            report.max_volume_error_m3 = report.max_volume_error_m3.max(error.abs());
            report.new_fluid_cells +=
                usize::from(start.fluid_volumes()[i] == 0. && end.fluid_volumes()[i] > 0.);
            report.new_dry_cells +=
                usize::from(start.fluid_volumes()[i] > 0. && end.fluid_volumes()[i] == 0.);
        }
        // The sealed root inherits the clipping error of the two poses.
        // Volume errors are checked again against each transported phase.
        let geometry = start.solid_volume_m3() + end.solid_volume_m3();
        let budget = roundoff(256, scale + geometry)?;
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
