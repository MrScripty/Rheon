//! Fixed blocks for single-fluid periodic verification and cut-mesh slabs.
use super::{
    Axis, Error, Interface, RefinedCutCells, Simulation, State, VoxelMaterialPhysics, WallBlock,
    allocate, check_limit, multiply,
};
use crate::voxel_material::{SolidMotion, VoxelMaterialConfig};

impl RefinedCutCells {
    /// Enclose a fixed cut mesh in a periodic slab of finer single-fluid
    /// cells. The fine block spans both transverse axes. Along `normal`
    /// use the wall extent and the same parent-cell padding as [Self::new].
    /// Both ends must leave exterior cells. The outer grid and the fine
    /// boundary layers must contain only full cells outside the wall buffer.
    ///
    /// Requires a fully periodic parent with centered momentum and no local
    /// subcycling. A uniform acceleration can drive the flow. The block is
    /// fixed and supports [Self::step], including the experimental cycle,
    /// zero-mean pressure and cubic shear options. The unforced energy
    /// observer is unavailable with a solid.
    pub fn new_periodic_cut_slab(
        parent: Simulation,
        normal: Axis,
        padding: usize,
        device_limit: usize,
    ) -> Result<Self, Error> {
        if parent.state().periodic_axes() != [true; 3]
            || parent.momentum_transport() != crate::voxel_material::MomentumTransport::Centered
            || parent.uses_local_transport()
        {
            return Err(Error::UnsupportedWallRefinement);
        }
        Self::new_cut(parent, padding, device_limit, Some(normal))
    }

    /// Refine a fixed block in a periodic, unforced single fluid at time zero.
    /// The parent must meet [`Simulation::initialize_periodic_velocity`]'s
    /// conditions. Cell indices are half-open on each axis. A block must
    /// either span a periodic pair or have a parent cell outside each end.
    ///
    /// Sample the fine velocity in m/s at staggered face positions in metres.
    /// Both artificial end planes are sampled. A periodic upper seam copies
    /// its lower seam. The fine field must pass the parent's divergence limit,
    /// and each group of four artificial normal faces must carry its parent's
    /// flux to roundoff. Interior fine variation is retained.
    ///
    /// The parent's host limit includes both levels and construction scratch.
    /// The device limit covers both pressure backends. Growth is unavailable.
    pub fn new_periodic(
        parent: Simulation,
        low: [usize; 3],
        high: [usize; 3],
        device_limit: usize,
        fine_velocity: impl FnMut(Axis, [f64; 3]) -> f64,
    ) -> Result<Self, Error> {
        let phase = parent.check_periodic_parent()?;
        let outer = parent.state();
        let n = outer.geometry().counts();
        if (0..3).any(|d| low[d] >= high[d] || high[d] > n[d] || (low[d] == 0) != (high[d] == n[d]))
        {
            return Err(Error::GeometryMismatch);
        }
        let block = WallBlock { low, high };
        let grid = block.grid(outer.geometry())?;
        let backend = parent.pressure_backend();
        let device_bytes = backend
            .device_array_bytes(outer.geometry())?
            .checked_add(backend.device_array_bytes(&grid)?)
            .ok_or(Error::CapacityOverflow)?;
        check_limit(device_bytes, device_limit)?;

        let limit = parent.config.memory_limit - parent.allocated_bytes();
        let cells = grid.cell_len();
        let required = Simulation::minimum_payload_with_backend(
            &grid,
            0.,
            false,
            SolidMotion::Fixed,
            backend,
        )?
        .checked_add(parent.momentum_transport().additional_payload(&grid)?)
        .and_then(|n| n.checked_add(cells * size_of::<f64>()))
        .ok_or(Error::CapacityOverflow)?;
        check_limit(required, limit)?;
        let mut seed = allocate(cells)?;
        seed.fill(phase);
        let periodic_axes = low.map(|i| i == 0);
        let mut child = Simulation::new_with_pressure_backend(
            grid,
            outer.materials(),
            &seed,
            VoxelMaterialConfig {
                memory_limit: limit
                    .checked_sub(seed.capacity() * size_of::<f64>())
                    .ok_or(Error::CapacityOverflow)?,
                ..parent.config
            },
            VoxelMaterialPhysics {
                periodic_axes,
                constituents: parent.constituents(),
                momentum_transport: parent.momentum_transport(),
                ..Default::default()
            },
            backend,
        )?;
        drop(seed);
        let interfaces = periodic_axes.map(|paired| (!paired).then_some(phase));
        child.state.interface_phase = interfaces;
        child.candidate.interface_phase = interfaces;
        super::seed_periodic(
            &mut child.state,
            fine_velocity,
            parent.config.pressure.divergence_limit,
        )?;

        // Compare initial fields directly. Transport flux closure can move
        // rounding error between faces and has not yet run at time zero.
        block.visit(|axis, p, children| {
            let i = outer.grid.face_unchecked(axis, p);
            let flux = multiply(
                Interface::open_area(outer, axis, i)?,
                outer.velocity(axis)[i],
            )?;
            Interface::check_tile(
                &child.state,
                axis,
                children,
                flux,
                "initial nested face volume flux",
            )?;
            Ok(())
        })?;
        Ok(Self {
            parent,
            child,
            block,
            device_bytes,
            device_limit,
            padding: [0; 3],
            fixed_cut_slab: false,
            growth: None,
            two_way: None,
            last: None,
        })
    }
}

impl WallBlock {
    pub(super) fn span_transverse(&mut self, state: &State, normal: Axis) -> Result<(), Error> {
        let d = normal.index();
        if self.low[d] == 0 {
            return Err(Error::UnsupportedWallRefinement);
        }
        for (i, count) in state.geometry().counts().into_iter().enumerate() {
            if i != d {
                self.low[i] = 0;
                self.high[i] = count;
            }
        }
        Ok(())
    }

    // The stencil visits the entire coarse exterior. Its fine endpoint
    // and the shared shear row require a clear fine halo. Check the actual
    // independently voxelized fields before admitting any slab options.
    pub(super) fn check_slab_clearance(
        &self,
        coarse: &State,
        fine: &State,
        normal: Axis,
    ) -> Result<(), Error> {
        let d = normal.index();
        for (state, inner) in [(coarse, false), (fine, true)] {
            let cut = state
                .cut_cell_geometry()
                .ok_or(Error::UnsupportedWallRefinement)?;
            let grid = state.geometry();
            let n = grid.counts();
            let interior = if inner {
                2..n[d] - 2
            } else {
                self.low[d]..self.high[d]
            };
            let stride = n[..d].iter().product::<usize>();
            let clear = |i: usize| !interior.contains(&(i / stride % n[d]));
            if cut.walls().iter().any(|wall| clear(wall.cell))
                || cut
                    .fluid_volumes()
                    .iter()
                    .enumerate()
                    .any(|(i, &v)| v != grid.cell_volume() && clear(i))
            {
                return Err(Error::UnsupportedWallRefinement);
            }
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod cycle_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod span_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod trace_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend,
    };
    use crate::{GridGeometry, PressureSettings};

    const LOW: [usize; 3] = [2, 0, 0];
    const HIGH: [usize; 3] = [6, 8, 8];
    const LIMIT: usize = 8 << 20;

    fn parent(limit: usize) -> Simulation {
        let grid = GridGeometry::new([8; 3], [0.25, 0.125, 0.0625], [-1., -0.5, 1.]).unwrap();
        let fluid = MaterialProperties::new(2., 0.01).unwrap();
        Simulation::new_with_pressure_backend(
            grid,
            MaterialPair::new(fluid, fluid),
            &[1.; 512],
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-10,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 500,
                },
                memory_limit: limit,
            },
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            PressureBackend::Multigrid,
        )
        .unwrap()
    }

    #[test]
    fn tangential_options_require_shared_stages_and_reset_with_two_way() {
        let mut f = RefinedCutCells::new_periodic(parent(LIMIT), LOW, HIGH, 0, |_, _| 0.).unwrap();
        assert!(f.enable_affine_interface_advection().is_err());
        assert!(f.enable_full_span_subface_pressure().is_err());
        assert!(f.enable_cycle_interface_advection().is_err());
        f.enable_two_way_with_independent_advection(2, 2);
        assert!(f.enable_skew_interface_advection().is_err());
        assert!(f.enable_cycle_interface_advection().is_err());
        f.enable_two_way_with_pressure_passes(2, 2, 2);
        assert!(f.enable_cubic_interface_shear().is_err());
        f.enable_affine_interface_advection().unwrap();
        f.enable_skew_interface_advection().unwrap();
        f.enable_zero_mean_subface_pressure().unwrap();
        f.enable_viscous_coupling().unwrap();
        f.enable_cubic_interface_shear().unwrap();
        f.enable_subface_viscosity().unwrap();
        let options = f.two_way.unwrap();
        assert!(matches!(
            options.trace,
            super::super::InterfaceAdvection::Skew
        ));
        assert!(
            matches!(options.viscosity, super::super::ViscousCoupling::Shared(s)
            if s.cubic && s.free_offsets)
        );
        f.enable_cycle_interface_advection().unwrap();
        f.enable_full_span_subface_pressure().unwrap();
        assert!(f.two_way.unwrap().pressure.zero_mean());
        assert!(matches!(
            f.two_way.unwrap().trace,
            super::super::InterfaceAdvection::Cycle
        ));
        f.enable_two_way();
        let reset = f.two_way.unwrap();
        assert!(reset.pressure.subfaces.is_none());
        assert!(matches!(
            reset.trace,
            super::super::InterfaceAdvection::Standard
        ));
        assert!(matches!(
            reset.viscosity,
            super::super::ViscousCoupling::Local
        ));
    }
    #[test]
    fn samples_both_interface_planes_and_copies_periodic_seams() {
        // The normal subface velocities differ but average to the parent
        // on every tile. The tangential components vary inside the block.
        let velocity = |a, [x, y, _]: [f64; 3]| match a {
            Axis::X => 0.25 + y,
            Axis::Y => 0.125 * x,
            Axis::Z => 0.25 * x * y,
        };
        let mut outer = parent(LIMIT);
        outer.initialize_periodic_velocity(velocity).unwrap();
        let mut calls = 0;
        let mut flow = RefinedCutCells::new_periodic(outer, LOW, HIGH, 0, |axis, p| {
            calls += 1;
            velocity(axis, p)
        })
        .unwrap();
        assert_eq!(calls, (9 + 8 + 8) * 16 * 16);
        assert_eq!(flow.fine().periodic_axes(), [false, true, true]);
        assert_eq!(flow.fine().geometry().counts(), [8, 16, 16]);
        assert_eq!(flow.fine().geometry().origin(), [-0.5, -0.5, 1.]);
        assert!(flow.enable_adaptive_growth(4, 0.01).is_err());
        for state in [flow.coarse(), flow.fine()] {
            assert!(state.solid().is_none());
            let grid = state.geometry();
            for axis in Axis::ALL {
                let [nx, ny, nz] = grid.face_counts(axis);
                for k in 0..nz {
                    for j in 0..ny {
                        for i in 0..nx {
                            let q = [i, j, k];
                            let actual = state.velocity(axis)[grid.face_index(axis, q).unwrap()];
                            assert_eq!(
                                actual,
                                velocity(axis, grid.face_position(axis, q).unwrap())
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn translation_survives_shared_advection_viscosity_and_projection() {
        let velocity = |a: Axis, _: [f64; 3]| [0.125, -0.0625, 0.25][a.index()];
        let mut outer = parent(LIMIT);
        outer.initialize_periodic_velocity(velocity).unwrap();
        let mut flow = RefinedCutCells::new_periodic(outer, LOW, HIGH, 0, velocity).unwrap();
        flow.enable_two_way_with_pressure_passes(2, 2, 2);
        flow.enable_moment_subface_pressure().unwrap();
        flow.enable_viscous_coupling().unwrap();
        flow.enable_subface_viscosity().unwrap();
        let report = flow.step(1. / 1024., |_| false).unwrap();
        assert!(report.interface_viscosity.is_some());
        assert!(report.interface_flux_error_m3_s < 1e-15);
        for state in [flow.coarse(), flow.fine()] {
            assert_eq!(state.generation(), 1);
            for axis in Axis::ALL {
                let speed = velocity(axis, [0.; 3]);
                assert!(
                    state
                        .velocity(axis)
                        .iter()
                        .all(|&u| (u - speed).abs() < 1e-12)
                );
            }
        }
    }

    #[test]
    fn rejects_incompatible_fields_before_stepping() {
        // Zero net flow through the block is insufficient. Each tile must
        // independently match its initially stationary parent.
        let mismatch = |a, p: [f64; 3]| if a == Axis::X { p[1] } else { 0. };
        assert!(matches!(
            RefinedCutCells::new_periodic(parent(LIMIT), LOW, HIGH, 0, mismatch),
            Err(Error::Balance { .. })
        ));
        let divergent = |a, p: [f64; 3]| if a == Axis::X { p[0] } else { 0. };
        assert!(matches!(
            RefinedCutCells::new_periodic(parent(LIMIT), LOW, HIGH, 0, divergent),
            Err(Error::Divergence { .. })
        ));
        let invalid = |a, p: [f64; 3]| {
            if a == Axis::X && p[0] == 0.5 {
                f64::NAN
            } else {
                0.
            }
        };
        assert!(RefinedCutCells::new_periodic(parent(LIMIT), LOW, HIGH, 0, invalid).is_err());
    }

    #[test]
    fn rejects_bad_extents_late_initialization_and_exhausted_host_budget() {
        let construct =
            |s, low, high| RefinedCutCells::new_periodic(s, low, high, 0, |_, _| panic!());
        for (low, high) in [
            ([0; 3], HIGH),
            (LOW, [8; 3]),
            ([7, 0, 0], HIGH),
            (LOW, [usize::MAX; 3]),
        ] {
            assert!(matches!(
                construct(parent(LIMIT), low, high),
                Err(Error::GeometryMismatch)
            ));
        }
        assert!(matches!(
            construct(parent(LIMIT), LOW, [3, 8, 8]),
            Err(Error::UnsupportedCounts)
        ));
        let mut outer = parent(LIMIT);
        let used = outer.allocated_bytes();
        outer.step(1. / 1024., |_| false).unwrap();
        assert!(matches!(
            construct(outer, LOW, HIGH),
            Err(Error::UnsupportedPeriodicFlow)
        ));
        assert!(matches!(
            construct(parent(used), LOW, HIGH),
            Err(Error::BufferLimit { .. })
        ));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod seed_tests {
    use super::*;
    use crate::{
        GridGeometry, PressureSettings,
        voxel_material::{MaterialPair, MaterialProperties, MomentumTransport},
    };

    fn fresh(periodic_axes: [bool; 3], fraction: f64) -> Simulation {
        let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
        let fluid = MaterialProperties::new(1., 0.01).unwrap();
        Simulation::new_with_pressure_backend(
            grid,
            MaterialPair::new(fluid, fluid),
            &[fraction; 512],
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
                periodic_axes,
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            crate::voxel_material::PressureBackend::Multigrid,
        )
        .unwrap()
    }

    #[test]
    fn rejected_velocity_does_not_replace_previous_field_or_leak_into_next_step() {
        let mut a = fresh([true; 3], 0.);
        let mut b = fresh([true; 3], 0.);
        for s in [&mut a, &mut b] {
            let mut calls = 0;
            s.initialize_periodic_velocity(|axis, p| {
                calls += 1;
                if axis == Axis::Y { p[0] - 0.5 } else { 0. }
            })
            .unwrap();
            assert_eq!(calls, 3 * 512);
        }
        assert_eq!(
            a.initialize_periodic_velocity(|_, _| f64::NAN),
            Err(Error::ArithmeticFailure)
        );
        assert!(matches!(
            a.initialize_periodic_velocity(|axis, p| p[axis.index()]),
            Err(Error::Divergence { .. })
        ));
        for s in [&mut a, &mut b] {
            s.step(1. / 2048., |_| false).unwrap();
            assert_eq!(
                s.initialize_periodic_velocity(|_, _| panic!()),
                Err(Error::UnsupportedPeriodicFlow)
            );
        }
        for axis in Axis::ALL {
            assert_eq!(a.state().velocity(axis), b.state().velocity(axis));
        }
    }

    #[test]
    fn rejects_nonperiodic_and_mixed_states_before_sampling() {
        for mut s in [fresh([false, true, true], 1.), fresh([true; 3], 0.5)] {
            assert_eq!(
                s.initialize_periodic_velocity(|_, _| panic!()),
                Err(Error::UnsupportedPeriodicFlow)
            );
        }
    }

    #[test]
    fn zero_mean_correction_requires_closed_transverse_rows() {
        for (lo, hi) in [
            ([0; 3], [8; 3]),
            ([1, 2, 0], [7, 6, 8]),
            ([1, 1, 1], [7, 7, 7]),
        ] {
            let mut f =
                RefinedCutCells::new_periodic(fresh([true; 3], 1.), lo, hi, 0, |_, _| 0.).unwrap();
            f.enable_two_way_with_pressure_passes(2, 2, 2);
            assert_eq!(
                f.enable_affine_interface_advection(),
                Err(Error::UnsupportedPeriodicFlow)
            );
            assert_eq!(
                f.enable_skew_interface_advection(),
                Err(Error::UnsupportedPeriodicFlow)
            );
            assert_eq!(
                f.enable_cycle_interface_advection(),
                Err(Error::UnsupportedPeriodicFlow)
            );
            assert_eq!(
                f.enable_cubic_interface_shear(),
                Err(Error::UnsupportedPeriodicFlow)
            );
            assert_eq!(
                f.enable_zero_mean_subface_pressure(),
                Err(Error::UnsupportedPeriodicFlow)
            );
            assert_eq!(
                f.enable_full_span_subface_pressure(),
                Err(Error::UnsupportedPeriodicFlow)
            );
            f.enable_moment_subface_pressure().unwrap();
            f.enable_viscous_coupling().unwrap();
            if lo == [0; 3] {
                assert!(matches!(
                    f.step_with_periodic_energy(1. / 2048., |_| false),
                    Err(Error::UnsupportedPeriodicFlow)
                ));
            } else {
                let (_, energy) = f.step_with_periodic_energy(1. / 2048., |_| false).unwrap();
                assert_eq!(energy.after.kinetic_j, 0.);
            }
        }
    }
}
