use rheon::{
    GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MAX_VOXEL_AXIS_CELLS, MaterialPair, MaterialProperties, MomentumTransport,
        NoSlipWalls, OpenBoundaries, OpenFace, OpenSstSimulation, PressureBackend, SstBoundaries,
        SstInflow, SstProduction, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation,
    },
};
use std::error::Error;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub const NZ: usize = 4;
pub struct Domain {
    pub nx: usize,
    pub ny: usize,
    pub height: f64,
    pub x0: f64,
    pub re: f64,
    pub reservoir: SstInflow,
    pub lid: bool,
    pub momentum: MomentumTransport,
    pub matched: bool,
}

// Hundreds of decimal steps can leave a few ulps before an output
// boundary. Distribute that remainder over the last two requests so
// the final pressure never divides a projection residual by that sliver.
pub fn output_step(remaining: f64, dt: f64) -> f64 {
    if remaining > dt && remaining - dt < dt * 1e-8 {
        0.5 * remaining
    } else {
        dt.min(remaining)
    }
}

impl Domain {
    /// The Reynolds number uses a one-metre reference at U∞ = 1 m/s,
    /// independent of the distance to the outlet.
    pub fn flow(&self, x_end: f64, initial: Option<&[SstInflow]>) -> Result<OpenSstSimulation> {
        if ![self.nx, self.ny]
            .into_iter()
            .all(|n| (4..=MAX_VOXEL_AXIS_CELLS).contains(&n))
        {
            return Err("plate dimensions outside the voxel solver's supported range".into());
        }
        if initial.is_some_and(|q| q.len() != self.ny) {
            return Err("expected one initial turbulent state per Y layer".into());
        }
        let grid = GridGeometry::new(
            [self.nx as u64, self.ny as u64, NZ as u64],
            [
                (x_end - self.x0) / self.nx as f64,
                self.height / self.ny as f64,
                0.01,
            ],
            [self.x0, 0., 0.],
        )?;
        let fluid = MaterialProperties::new(1., 1. / self.re)?;
        let inflow = Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 300.,
        };
        let inlet = OpenFace::VelocityInlet {
            speed_m_s: 1.,
            inflow,
        };
        let outlet = OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        };
        let mut open = OpenBoundaries::default();
        open.0[0] = [Some(inlet), Some(outlet)];
        open.0[1][1] = (!self.lid).then_some(outlet);
        let boundaries = SstBoundaries(
            open.0
                .map(|ends| ends.map(|end| end.map(|_| self.reservoir))),
        );
        let n = grid.cell_len();
        let sim = VoxelMaterialSimulation::new_with_pressure_backend(
            grid,
            MaterialPair::new(fluid, fluid),
            &vec![0.; n],
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-9,
                    absolute_residual: 1e-13,
                    divergence_limit: 1e-7,
                    max_iterations: 12000,
                },
                memory_limit: 512 << 20,
            },
            VoxelMaterialPhysics {
                periodic_axes: [false, false, true],
                no_slip_walls: NoSlipWalls([[false; 2], [true, false], [false; 2]]),
                open_boundaries: open,
                momentum_transport: self.momentum,
                ..Default::default()
            },
            PressureBackend::Cpu,
        )?;
        let mut k = vec![self.reservoir.k; n];
        let mut omega = vec![self.reservoir.omega; n];
        if let Some(layers) = initial {
            for (j, (ks, ws)) in k
                .chunks_mut(self.nx)
                .zip(omega.chunks_mut(self.nx))
                .enumerate()
            {
                let state = layers[j % self.ny];
                ks.fill(state.k);
                ws.fill(state.omega);
            }
        }
        let mut flow = OpenSstSimulation::new(
            sim,
            &k,
            &omega,
            boundaries,
            if self.matched {
                SstProduction::StrainWork
            } else {
                SstProduction::CellGradient
            },
        )?;
        flow.enable_pressure_modes()?;
        Ok(flow)
    }
}
