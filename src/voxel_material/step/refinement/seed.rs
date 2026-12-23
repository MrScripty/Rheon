//! Sample an initially solenoidal velocity on a Cartesian MAC grid.
use super::{Axis, Error, Simulation, State, checked, transfer};
use crate::voxel_material::MomentumTransport;

impl Simulation {
    pub(super) fn check_periodic_parent(&self) -> Result<f64, Error> {
        if self.state().generation() != 0 {
            return Err(Error::UnsupportedPeriodicFlow);
        }
        self.check_periodic_flow()
    }

    pub(in crate::voxel_material::step) fn check_periodic_flow(&self) -> Result<f64, Error> {
        let state = self.state();
        let phase = state.liquid_fraction()[0];
        if state.periodic_axes() != [true; 3]
            || state.solid().is_some()
            || self.config.gravity != [0.; 3]
            || self.momentum_transport() != MomentumTransport::Centered
            || self.thermal.is_some()
            || self.capillarity.is_some()
            || self.transport.diffusion.is_some()
            || (phase != 0. && phase != 1.)
            || state.liquid_fraction().iter().any(|&f| f != phase)
        {
            return Err(Error::UnsupportedPeriodicFlow);
        }
        Ok(phase)
    }

    /// Set initial face speeds in m/s from a function of axis and face
    /// centre in metres. Requires a fresh unforced periodic single fluid,
    /// centered transport, no solid, heat, capillarity or diffusion.
    ///
    /// The callback supplies normal velocity, preferably averaged over
    /// the face. Only the lower copy of each periodic seam is sampled.
    /// The field must already satisfy the discrete divergence limit.
    /// A rejected field leaves the previous state intact.
    pub fn initialize_periodic_velocity(
        &mut self,
        velocity: impl FnMut(Axis, [f64; 3]) -> f64,
    ) -> Result<(), Error> {
        self.check_periodic_parent()?;
        seed_periodic(
            &mut self.candidate,
            velocity,
            self.config.pressure.divergence_limit,
        )?;
        std::mem::swap(&mut self.state.velocity, &mut self.candidate.velocity);
        Ok(())
    }
}

pub(super) fn seed_periodic(
    state: &mut State,
    mut velocity: impl FnMut(Axis, [f64; 3]) -> f64,
    divergence_limit: f64,
) -> Result<(), Error> {
    let grid = state.grid.clone();
    sample_faces(
        state,
        |axis, p| {
            let x = grid.face_position(axis, p).ok_or(Error::GeometryMismatch)?;
            checked(velocity(axis, x))
        },
        divergence_limit,
    )
}

pub(in crate::voxel_material::step) fn sample_faces(
    state: &mut State,
    mut velocity: impl FnMut(Axis, [usize; 3]) -> Result<f64, Error>,
    divergence_limit: f64,
) -> Result<(), Error> {
    let grid = &state.grid;
    for axis in Axis::ALL {
        let d = axis.index();
        let mut count = grid.face_counts(axis);
        count[d] -= usize::from(state.periodic.0[d]);
        let field = &mut state.velocity[d];
        for k in 0..count[2] {
            for j in 0..count[1] {
                for i in 0..count[0] {
                    let p = [i, j, k];
                    field[grid.face_unchecked(axis, p)] = velocity(axis, p)?;
                }
            }
        }
        state.periodic.copy_seam(grid, axis, field);
    }
    let actual = transfer::max_divergence(state, &mut |_| false)?;
    if actual > divergence_limit {
        return Err(Error::Divergence {
            actual,
            limit: divergence_limit,
        });
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{
        GridGeometry, PressureSettings,
        voxel_material::{
            MaterialPair, MaterialProperties, VoxelMaterialConfig, VoxelMaterialPhysics,
            VoxelMaterialStage as Stage,
        },
    };

    fn uniform(phase: f64) -> Simulation {
        let fluid = MaterialProperties::new(1., 1.).unwrap();
        Simulation::new_with_physics(
            GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap(),
            MaterialPair::new(fluid, fluid),
            &[phase; 512],
            VoxelMaterialConfig {
                pressure: PressureSettings {
                    relative_residual: 1e-10,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 500,
                },
                gravity: [0.; 3],
                memory_limit: 8 << 20,
            },
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn periodic_stages_reject_mixed_fluid_before_sampling() {
        let result = uniform(0.5).step_with_periodic_stages(
            1. / 4096.,
            |_| false,
            |_, _| panic!("sampled an unsupported fluid"),
        );
        assert!(matches!(result, Err(Error::UnsupportedPeriodicFlow)));
    }

    #[test]
    fn periodic_stages_follow_shear_decay_across_retries_and_cancellation() {
        let mut run = uniform(0.);
        // Alternating shear is unchanged by advection and projection.
        // The discrete Laplacian multiplies it by -4/h² with h = 1/8.
        run.initialize_periodic_velocity(|axis, [_, y, _]| {
            if axis == Axis::X {
                if ((y * 8.) as usize).is_multiple_of(2) {
                    0.125
                } else {
                    -0.125
                }
            } else {
                0.
            }
        })
        .unwrap();
        let mut speed = 0.125;
        for generation in 1..=2 {
            let mut stages = Vec::new();
            let report = run
                .step_with_periodic_stages(
                    1. / 16.,
                    |_| false,
                    |stage, state| stages.push((stage, state.velocity(Axis::X)[0])),
                )
                .unwrap();
            assert!(report.attempts > 1);
            assert_eq!(report.generation, generation);
            let (last, diffused) = stages.pop().unwrap();
            assert_eq!(last, Stage::Viscosity);
            assert_eq!(stages.len(), report.attempts);
            for (stage, transported) in stages {
                assert_eq!(stage, Stage::Transport);
                assert!((transported - speed).abs() < 1e-14);
            }
            assert!((diffused - speed * (1. - 256. * report.dt)).abs() < 1e-14);
            speed = run.state().velocity(Axis::X)[0];
            assert!((speed - diffused).abs() < 1e-14);
            let cancelled = run.step_with_periodic_stages(
                report.dt,
                |stage| stage == Stage::BeforeCommit,
                |_, _| {},
            );
            assert!(matches!(cancelled, Err(Error::Cancelled)));
            assert_eq!(run.last_report().unwrap().generation, generation);
            assert_eq!(run.state().velocity(Axis::X)[0], speed);
        }
    }
}
