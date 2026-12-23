//! Fixed, aligned expansion in a single-fluid channel.
use super::{
    MomentumTransport, OpenSstSimulation, PressureBackend, VoxelMaterialConfig,
    VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
};
use crate::{
    GridGeometry,
    solid_mask::OccupiedSolid,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, NoSlipWalls, OpenBoundaries, OpenFace,
        SstBoundaries, SstInflow, SstProduction, VoxelMaterialError as Error, allocate,
        check_limit, supports_counts,
    },
};

/// Step attached to the upstream floor of an open channel. The upstream
/// floor is at Y index `height` and ends at X index `lip`. The upper wall
/// and both floors are stationary and no slip. The full Z span is periodic.
#[derive(Debug, Clone, Copy)]
pub struct BackwardStep {
    pub lip: usize,
    pub height: usize,
    pub fluid: MaterialProperties,
    /// Positive velocity on the unobstructed part of the X− plane.
    pub inlet_speed_m_s: f64,
    /// Modified gauge pressure (includes isotropic turbulence) at X+.
    pub outlet_pressure_pa: f64,
    pub inlet: SstInflow,
    /// Reservoir used for any reverse flow through X+.
    pub outlet: SstInflow,
    pub momentum: MomentumTransport,
    pub pressure_backend: PressureBackend,
}

impl OpenSstSimulation {
    /// Create an aligned backward-facing step with strain-work production.
    /// Supply full-grid fields in X-fastest order. Values inside the step
    /// are ignored. Replace the projected uniform inflow with a compatible
    /// spatial profile via [Self::initialize_profiled_inlet] before stepping.
    /// The step load integrates only wetted faces, so the pressure datum
    /// matters. A laminar control can use k = 0 throughout and at both ends.
    pub fn new_with_backward_step(
        grid: GridGeometry,
        config: VoxelMaterialConfig,
        step: BackwardStep,
        k: &[f64],
        omega: &[f64],
    ) -> Result<Self, Error> {
        if !supports_counts(&grid) {
            return Err(Error::UnsupportedCounts);
        }
        if k.len() != grid.cell_len() || omega.len() != grid.cell_len() {
            return Err(Error::LengthMismatch);
        }
        let inflow = Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 300.,
        };
        let mut open = OpenBoundaries::default();
        open.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: step.inlet_speed_m_s,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: step.outlet_pressure_pa,
                inflow,
            }),
        ];
        let physics = VoxelMaterialPhysics {
            open_boundaries: open,
            periodic_axes: [false, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: step.momentum,
            ..Default::default()
        };
        let geometry = OccupiedSolid::Step([step.lip, step.height, grid.counts()[2]]);
        // The single-phase adapter owns its temporary input until the
        // simulation has copied it. Release it before allocating SST.
        check_limit(grid.cell_len() * size_of::<f64>(), config.memory_limit)?;
        let fraction = allocate(grid.cell_len())?;
        let bytes = fraction.capacity() * size_of::<f64>();
        check_limit(bytes, config.memory_limit)?;
        let mut sim = Simulation::new_with_geometry(
            grid,
            MaterialPair::new(step.fluid, step.fluid),
            &fraction,
            VoxelMaterialConfig {
                memory_limit: config.memory_limit - bytes,
                ..config
            },
            physics,
            step.pressure_backend,
            Some(geometry),
        )?;
        drop(fraction);
        sim.config = config;
        let mut reservoirs = SstBoundaries::default();
        reservoirs.0[0] = [Some(step.inlet), Some(step.outlet)];
        Self::new(sim, k, omega, reservoirs, SstProduction::StrainWork)
    }
}
