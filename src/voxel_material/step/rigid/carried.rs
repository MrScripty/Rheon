//! Momentum of a sweep whose body also shifts to a resolvable pose.
//!
//! The fluid must make room for the shift, so its volume rates include the
//! shift velocity. The body and the fluid do not keep that velocity. At a
//! short step it can far exceed the physical one. Solve the same sweep in a
//! frame that moves with the shift, where the wall only has its physical
//! velocity relative to the fluid. The transported momentum uses this field.
use super::{Error, ForceTorque, Interval, Simulation, Stage, aggregate, load, wall_load};
use crate::{
    Axis, CutCellGeometry,
    voxel_material::{
        checked,
        moving::{Walls, fragments::Budget},
        pressure::{FragmentFlow, FragmentInput, coupling::Motion},
    },
};

pub(super) struct Carried {
    pub velocity: [Vec<f64>; 3],
    pub patches: Vec<FragmentFlow>,
    /// Pressure load of this solve on each body about its pivot.
    pub loads: Vec<Motion>,
    /// The same on the outer walls.
    pub sides: wall_load::Sides<ForceTorque>,
    pub allocated_bytes: usize,
}

impl Carried {
    /// `wall` includes the `shift` velocity in m/s.
    pub fn new(
        sim: &mut Simulation,
        next: &CutCellGeometry,
        interval: &Interval,
        (wall, shift): (Walls<'_>, [f64; 3]),
        dt: f64,
        used: usize,
        cancelled: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<Self, Error> {
        let mut memory = Budget {
            used,
            limit: sim.config.memory_limit,
        };
        let mut velocity: [Vec<f64>; 3] = Default::default();
        for ((out, v), s) in velocity.iter_mut().zip(&sim.state.velocity).zip(shift) {
            *out = memory.filled(v.len(), 0.)?;
            for (o, v) in out.iter_mut().zip(v) {
                *o = checked(v + s)?;
            }
        }
        let source = interval.input(0);
        let axes = || {
            let faces = source.old.faces().iter().map(|f| f.axis.index());
            faces.chain(source.old.links().iter().map(|l| l.axis.index()))
        };
        let mut speeds = memory.filled(source.velocity_m_s.len(), 0.)?;
        for ((o, v), d) in speeds.iter_mut().zip(source.velocity_m_s).zip(axes()) {
            *o = checked(v + shift[d])?;
        }
        let input = FragmentInput {
            velocity_m_s: &speeds,
            moving_frame: true,
            scratch_limit: memory.remaining(),
            ..source
        };
        // The accepted state lends its velocity slot for one solve. Put the
        // original back before any error can leave this function.
        std::mem::swap(&mut sim.state.velocity, &mut velocity);
        let solved = sim
            .projection
            .project_fragment_sweep(
                &sim.state,
                next,
                input,
                wall,
                (dt, sim.config.pressure),
                || cancelled(Stage::Transport),
            )
            .map_err(|e| aggregate(e, memory.used, memory.limit))
            .and_then(|out| {
                let parts = Some((interval, out.pressure.as_slice()));
                let p = out.base.pressure;
                let loads = load::sweep(&sim.state, next, parts, p, wall, dt)?;
                let start = sim.state.cut_cell_geometry();
                let poses = [start.ok_or(Error::GeometryMismatch)?, next];
                let sides = wall_load::pressure_on_sides(&sim.state, poses, p, [0.; 3])?;
                Ok((out.patches, loads, sides))
            });
        std::mem::swap(&mut sim.state.velocity, &mut velocity);
        let (mut patches, loads, sides) = solved?;
        let start = sim
            .state
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?;
        let field = sim.projection.swept_velocity();
        for axis in Axis::ALL {
            let d = axis.index();
            let open = start.open_areas(axis).iter().zip(next.open_areas(axis));
            for ((out, &v), (&a, &b)) in velocity[d].iter_mut().zip(&field[d]).zip(open) {
                *out = if a > 0. || b > 0. {
                    checked(v - shift[d])?
                } else {
                    0.
                };
            }
        }
        for (flow, d) in patches.iter_mut().zip(axes()) {
            flow.velocity_m_s = checked(flow.velocity_m_s - shift[d])?;
        }
        memory.charge(patches.capacity() * size_of::<FragmentFlow>())?;
        Ok(Self {
            velocity,
            patches,
            loads,
            sides,
            allocated_bytes: memory.used - used,
        })
    }
}
