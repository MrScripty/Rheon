//! Keep the current Rheon material timestep authoritative for every frame.
use super::{
    Result, paddle,
    scene::{Blade, Scene, block_bounds, coordinate},
};
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        GeometricTank, Inflow, MaterialPair, MovingCutTank, OpenFace, OscillatingInlet,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState as State,
        VoxelMaterialStepReport as Step,
    },
};

enum Flow {
    Dam(Box<GeometricTank>),
    Piston(Box<OscillatingInlet>),
    ForcedPaddle(Box<GeometricTank>, [Vec<f64>; 3]),
    Paddle(Box<MovingCutTank>),
}

pub(super) const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

pub(super) struct Run {
    pub scene: Scene,
    pub density: u32,
    pub swing: f64,
    pub discharged: f64,
    pub initial_water: f64,
    pub divergence: f64,
    flow: Flow,
}

impl Run {
    pub(super) fn new(scene: Scene, grid: GridGeometry, density: u32, swing: f64) -> Result<Self> {
        // The pressure backend remains fixed for the life of a run.
        if matches!(scene, Scene::Dam { .. })
            && grid.cell_len() >= 72 * 36 * 24
            && PressureBackend::CudaMultigrid.is_compiled()
        {
            match Self::with_backend(
                scene,
                grid.clone(),
                density,
                swing,
                PressureBackend::CudaMultigrid,
            ) {
                Err(e)
                    if matches!(
                        e.downcast_ref::<VoxelMaterialError>(),
                        Some(VoxelMaterialError::CudaPressureUnavailable(_))
                    ) => {}
                result => return result,
            }
        }
        Self::with_backend(scene, grid, density, swing, PressureBackend::Multigrid)
    }

    pub(super) fn with_backend(
        scene: Scene,
        grid: GridGeometry,
        density: u32,
        swing: f64,
        backend: PressureBackend,
    ) -> Result<Self> {
        let mut physics = VoxelMaterialPhysics::default();
        let mut config = VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-14,
                divergence_limit: 1e-7,
                max_iterations: 1600,
            },
            memory_limit: 512 << 20,
            gravity: [0., -9.81, 0.],
        };
        let pair = MaterialPair::water_air();
        let fraction = if scene == Scene::Paddle {
            Vec::new()
        } else {
            scene.fraction(&grid)
        };
        if let Some(stroke) = scene.stroke() {
            config.gravity = [0.; 3];
            let air = Inflow {
                liquid_fraction: 0.,
                temperature_kelvin: 293.15,
            };
            let buffer = Inflow {
                liquid_fraction: f64::from(scene != Scene::Air),
                ..air
            };
            physics.open_boundaries.0[0] = [
                Some(OpenFace::VelocityInlet {
                    speed_m_s: std::f64::consts::PI * stroke,
                    inflow: buffer,
                }),
                Some(OpenFace::Pressure {
                    pressure_pa: 0.,
                    inflow: air,
                }),
            ];
        }
        let flow = if scene == Scene::Paddle {
            config.pressure.relative_residual = 1e-12;
            config.pressure.absolute_residual = 1e-16;
            Flow::Paddle(Box::new(paddle::build(grid, config, backend)?))
        } else if scene == (Scene::Dam { block: true }) {
            let (lo, hi) = block_bounds(grid.counts());
            Flow::Dam(Box::new(GeometricTank::with_interface_substeps(
                Simulation::new_with_floor_block(grid, pair, &fraction, config, backend, lo, hi)?,
            )?))
        } else {
            let sim = Simulation::new_with_pressure_backend(
                grid, pair, &fraction, config, physics, backend,
            )?;
            match scene {
                Scene::ForcedPaddle => {
                    let a = AXES.map(|axis| vec![0.; sim.state().geometry().face_len(axis)]);
                    Flow::ForcedPaddle(Box::new(GeometricTank::with_interface_substeps(sim)?), a)
                }
                Scene::Dam { .. } => {
                    Flow::Dam(Box::new(GeometricTank::with_interface_substeps(sim)?))
                }
                _ => Flow::Piston(Box::new(OscillatingInlet::with_interface_substeps(
                    sim, 1.,
                )?)),
            }
        };
        let mut run = Self {
            scene,
            density,
            swing,
            flow,
            discharged: 0.,
            initial_water: 0.,
            divergence: 0.,
        };
        run.initial_water = run.water();
        Ok(run)
    }

    pub(super) fn pressure_label(&self) -> &'static str {
        if matches!(&self.flow,Flow::Dam(tank) if tank.pressure_backend().is_cuda()) {
            "CUDA · multigrid PCG"
        } else {
            "CPU · multigrid PCG"
        }
    }

    pub(super) fn state(&self) -> &State {
        match &self.flow {
            Flow::Dam(sim) => sim.state(),
            Flow::Piston(sim) => sim.state(),
            Flow::ForcedPaddle(sim, _) => sim.state(),
            Flow::Paddle(sim) => sim.state(),
        }
    }

    /// Integrate the actual accepted fraction in the chamber. A cut display
    /// voxel contributes its geometric overlap with the remaining chamber.
    pub(super) fn water(&self) -> f64 {
        let state = self.state();
        if let Some(cut) = state.cut_cell_geometry() {
            return state
                .liquid_fraction()
                .iter()
                .zip(cut.fluid_volumes())
                .map(|(f, v)| f * v)
                .sum();
        }
        let grid = state.geometry();
        let nx = grid.counts()[0];
        let left = self.scene.piston(state.time()).unwrap_or(0.) / grid.spacing()[0];
        state
            .liquid_fraction()
            .iter()
            .enumerate()
            .map(|(i, f)| f * (((i % nx + 1) as f64 - left).clamp(0., 1.)))
            .sum::<f64>()
            * grid.cell_volume()
    }

    pub(super) fn mixed_water(&self, mut total: f64) -> f64 {
        // A voxel-average of a pure gas pocket and a pure water pocket
        // on opposite sides of the blade would be falsely counted as mixed.
        if let Flow::Paddle(tank) = &self.flow {
            let mixed = |f: f64| if f > 0.01 && f < 0.99 { f } else { 0. };
            for part in tank.fragments() {
                let mean = tank.state().liquid_fraction()[part.cell];
                total += part.volume_m3 * (mixed(part.liquid_fraction) - mixed(mean));
            }
        }
        total.max(0.)
    }

    pub(super) fn advance(&mut self) -> Result<()> {
        if let Flow::Paddle(tank) = &mut self.flow {
            // The higher resolution worker publishes one accepted
            // interval to keep each command responsive. A retry always
            // resamples the angle at the shorter interval.
            let target = tank.state().time() + 1. / 60.;
            for _ in 0..128 {
                let dt = (target - tank.state().time()).min(1. / 240.);
                let (r, _) = paddle::advance(tank, self.swing, dt)?;
                self.divergence = r
                    .sweep_projection
                    .actual_divergence_max
                    .max(r.projection.actual_divergence_max);
                if self.density == 60 || target - r.time <= 32. * f64::EPSILON * target.max(1.) {
                    return Ok(());
                }
            }
            return Err("blade substep budget exhausted".into());
        }
        // Publish at most one frame per command. Large custom tanks use
        // one accepted step so the browser stays responsive.
        let dense = self.state().geometry().cell_len() >= 72 * 36 * 24;
        let target = self.state().time() + 1. / 60.;
        let cap = match self.scene {
            Scene::Paddle | Scene::ForcedPaddle => 1. / 240.,
            Scene::Dam { .. } => 1. / 180.,
            _ => 0.12 / f64::from(self.density),
        };
        for _ in 0..128 {
            let state = self.state();
            let speed = AXES
                .into_iter()
                .map(|a| {
                    state
                        .velocity(a)
                        .iter()
                        .fold(0_f64, |peak, u| peak.max(u.abs()))
                })
                .sum::<f64>();
            let mut dt = (target - state.time()).min(cap);
            if speed > 0. {
                dt = dt.min(0.38 * state.geometry().spacing()[0] / speed);
            }
            let report = self.substep(dt)?;
            self.divergence = report.projection.actual_divergence_max;
            self.discharged += report.transport.open_exchange[0][1].volume_out_m3[0];
            if dense || target - report.time <= 32. * f64::EPSILON * target.max(1.) {
                return Ok(());
            }
        }
        Err("frame substep budget exhausted".into())
    }

    // A fast front can exhaust the integrator's local CFL corrections.
    // Only retry stability rejections. Each attempt starts from the same
    // accepted fields and recomputes the forcing for the new interval.
    fn substep(&mut self, mut dt: f64) -> Result<Step> {
        for attempt in 0..8 {
            let result = match &mut self.flow {
                Flow::Dam(sim) => sim.step(dt, |_| false),
                Flow::Piston(sim) => sim.step(dt, |_| false),
                Flow::ForcedPaddle(sim, a) => paddle_step(sim, a, self.swing, dt),
                Flow::Paddle(_) => return Err("solid paddle requires rigid motion".into()),
            };
            match result {
                Ok(report) => return Ok(report),
                Err(
                    VoxelMaterialError::Courant { .. }
                    | VoxelMaterialError::ViscousStability { .. },
                ) if attempt < 7 => dt *= 0.5,
                Err(e) => return Err(e.into()),
            }
        }
        Err("stability limit".into())
    }
}

fn paddle_step(
    sim: &mut GeometricTank,
    acceleration: &mut [Vec<f64>; 3],
    swing: f64,
    dt: f64,
) -> std::result::Result<Step, VoxelMaterialError> {
    let state = sim.state();
    let grid = state.geometry();
    let blade = Blade::new(state.time() + dt * 0.5, swing);
    for (&axis, values) in AXES.iter().zip(acceleration.iter_mut()) {
        let counts = grid.face_counts(axis);
        for (i, (a, u)) in values.iter_mut().zip(state.velocity(axis)).enumerate() {
            let p = grid
                .face_position(axis, coordinate(i, counts))
                .ok_or(VoxelMaterialError::LengthMismatch)?;
            // Split implicit relaxation toward the blade velocity. The
            // projected velocity is free to differ from this target.
            *a = if blade.covers(p) {
                (blade.velocity(axis, p) - u) / (dt + 1. / 4000.)
            } else {
                0.
            };
        }
    }
    sim.step_forced(dt, acceleration.each_ref().map(Vec::as_slice), |_| false)
        .map(|r| r.step)
}
