//! Prescribed rigid motion in world coordinates. Each trial owns its
//! endpoint mesh. No caller-visible pose or field changes before commit.
mod carried;
mod fill;
mod free;
mod load;
mod pace;
#[cfg(test)]
mod rows_tests;
mod tag;
mod wall_load;
use super::{
    MaterialPair, MomentumTransport, OccupiedSolid, PressureBackend, ProjectionReport, SolidMotion,
    ViscosityReport, VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
    VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    VoxelMaterialState as State, check_limit, checked, impose_inlets, net_open_volume, roundoff,
    upper,
};
use crate::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry,
    voxel_material::{
        ChannelEddyViscosity, FluidFragment, ForceTorque, FragmentAperture, FragmentConnection,
        GasTagReport, MovingTransportReport, RigidWallVelocity, StretchedGrid,
        flux_tree::FluxTree,
        moving::fragments::{Budget, Fragments, Interval, mean_fraction},
        moving::{Walls, next_pose},
        ordered::total,
        outside::Outside,
        pressure::{FragmentProjection, coupling},
        stream::{Inlet, Stream},
        stretch::Stretch,
        transport::{GasTag, History, Sweep},
    },
};
use carried::Carried;
pub use free::{FreeBody, FreeBodyStep};
pub use load::BodyLoad;
use pace::Pace;
use std::sync::Arc;
pub use wall_load::TankWallLoad;

/// An experimental world-fixed Cartesian tank with prescribed rigid
/// cut meshes. Supply motion to [Self::step] or [Self::step_bodies].
/// Openings and exterior walls stay fixed in world coordinates.
pub struct MovingCutTank {
    sim: Simulation,
    report: Option<MovingCutStep>,
    fragments: Option<Fragments>,
    loads: Vec<BodyLoad>,
    wall_loads: wall_load::Sides<TankWallLoad>,
    pace: Pace,
}

/// Diagnostics of one accepted interval for a moving solid.
#[derive(Debug, Clone, Copy)]
pub struct MovingCutStep {
    /// Accepted interval length, in seconds.
    pub dt: f64,
    /// Rejected attempts before this interval. Exact-step calls report zero.
    pub retries: usize,
    /// Time after the step in seconds.
    pub time: f64,
    pub generation: u64,
    /// Projection enforcing the finite change in available cell volume.
    pub sweep_projection: ProjectionReport,
    /// Projection enforcing the instantaneous wall velocity at the new pose.
    pub projection: ProjectionReport,
    /// Largest endpoint face speed times dt divided by its normal grid
    /// spacing. Where a wall divides the fluid, this is the mean speed through
    /// the face without regard to direction.
    pub endpoint_courant: f64,
    /// Old total wet volume minus new total wet volume, in m³.
    pub geometry_residual_m3: f64,
    /// Displacement work, summed as pressure correction times lost fluid
    /// volume. This excludes end pressure, advection and viscous stresses.
    pub sweep_pressure_work_j: f64,
    pub transport: MovingTransportReport,
    pub viscosity: ViscosityReport,
    /// Water and gas errors against the initial inventory plus all
    /// accepted net inflows, in m³.
    pub cumulative_phase_errors_m3: [f64; 2],
}

impl MovingCutStep {
    /// Duration to ask for next, at most `max_dt`. Keeps the flow of this
    /// step 10% below both Courant limits, so that few trials are rejected.
    /// The limit of the friction only depends on the geometry, so 2% are
    /// enough. The motion of the bodies has a limit of its own.
    pub fn next_dt(&self, max_dt: f64) -> f64 {
        let friction = self.viscosity.spectral_bound;
        let max_dt = if friction * max_dt > 0.98 {
            0.98 / friction
        } else {
            max_dt
        };
        let used = (self.transport.volume_courant / 0.5).max(self.endpoint_courant);
        // Also holds for a fluid at rest.
        if used * max_dt <= 0.9 * self.dt {
            max_dt
        } else {
            0.9 * self.dt / used
        }
    }
}

/// Trial durations, as fractions of an interval, for a cut that cannot be
/// resolved at some end poses.
const POSES: [f64; 6] = [1., 0.5, 0.8, 0.35, 0.65, 0.25];
/// The same once steps are refused often. Then their length matters and not a
/// single pose. A refused trial costs far less than a step.
const LENGTHS: [f64; POSES.len()] = [1., 0.8, 0.65, 0.5, 0.35, 0.25];
/// The next, shorter interval for those trials.
const SHORTER: f64 = 0.2;
const MAX_RETRIES: usize = 24;

/// Factor for a step that exceeded a limit by a known ratio. Most of them
/// exceed it by a few percent. Leave room because the flow changes with the
/// step. Far above the limit half a step is often enough.
fn shorter(ratio: f64) -> f64 {
    (0.9 * ratio).clamp(0.5, 0.9)
}

/// Solids of a tank and the outer walls that they may pass through.
#[derive(Debug, Clone, Copy)]
pub struct CrossingBodies<'a> {
    pub meshes: &'a [&'a CollisionMesh],
    /// Indexed by `[X/Y/Z][low/high]`.
    pub crossed: [[bool; 2]; 3],
}

impl MovingCutTank {
    /// Adopt a fresh isothermal cut-cell simulation configured with
    /// [SolidMotion::Fixed] on the world grid. Requires donor momentum
    /// and host transport. The pressure and viscosity backends are retained.
    /// Tanks built from meshes with [PressureBackend::CudaMultigrid] also move
    /// the momentum of open fluid on the GPU.
    /// No local subcycling, refinement, diffusion, thermal coupling,
    /// interfacial tension, ramped inlets or alternative traction rules.
    pub fn new(mut sim: Simulation) -> Result<Self, Error> {
        if sim.state.generation() != 0
            || sim.state.cut_cell_geometry().is_none()
            || sim.solid_motion != SolidMotion::Fixed
            || sim.momentum_transport() != MomentumTransport::DonorCell
            || sim.transport.diffusion.is_some()
            || sim.transport.local.is_some()
            || sim.inlet_ramp.is_some()
            || sim.thermal.is_some()
            || sim.capillarity.is_some()
            || sim.state.uses_planar_wall_traction()
            || sim.state.prism_traction.is_some()
            || sim.state.refinement_axes().contains(&true)
            || sim.state.developed_axis.is_some()
            || sim.strips.is_some()
            || sim.response.is_some()
            || sim.uses_cuda_momentum()
        {
            return Err(Error::InvalidSettings);
        }
        // The swept tree changes whenever a face opens or closes. Release
        // the original tree and charge the temporary one to each attempt.
        if let Some(tree) = sim.transport.flux_tree.take() {
            sim.allocated_bytes -= tree.allocated_bytes();
        }
        sim.transport.phase_scheme = crate::voxel_material::transport::PhaseScheme::Plic;
        Ok(Self {
            sim,
            report: None,
            pace: Pace::default(),
            fragments: None,
            loads: Vec::new(),
            wall_loads: Default::default(),
        })
    }

    /// Choose how momentum is carried through the fluid.
    /// [MomentumTransport::LimitedLinear] keeps jets, wakes and vortices much
    /// sharper than the default [MomentumTransport::DonorCell]. It falls back
    /// to the latter at extrema, next to walls and at a water surface. Other
    /// methods are not available for moving solids.
    ///
    /// The sharp method uses the change of the speeds over the last step, so
    /// that a steady vortex keeps its angular momentum. It needs memory for
    /// seven more numbers per voxel.
    pub fn set_momentum_transport(&mut self, method: MomentumTransport) -> Result<(), Error> {
        let sim = &mut self.sim;
        let limited = match method {
            MomentumTransport::DonorCell => false,
            MomentumTransport::LimitedLinear => true,
            _ => return Err(Error::InvalidSettings),
        };
        if limited == sim.transport.history.is_some() {
            return Ok(());
        }
        if let Some(old) = sim.transport.history.take() {
            sim.allocated_bytes -= old.allocated_bytes();
            return Ok(());
        }
        let room = |bytes: usize| {
            let used = sim.allocated_bytes.checked_add(bytes);
            let used = used.ok_or(Error::CapacityOverflow)?;
            check_limit(used, sim.config.memory_limit).map(|()| used)
        };
        room(History::bytes(&sim.state))?;
        let history = Box::new(History::new(&sim.state)?);
        sim.allocated_bytes = room(history.allocated_bytes())?;
        sim.transport.history = Some(history);
        Ok(())
    }

    /// Place water with a still surface at `level_m` outside of all openings,
    /// such as a river or the sea. The level is a position along the axis of
    /// gravity, and gravity must follow one of the axes. Water enters below
    /// the level and gas above it, in place of the liquid fraction of each
    /// [super::super::Inflow]. A pressure opening adds the weight of the fluid
    /// above each voxel to its own pressure, which then holds at the level.
    /// The level can change between steps, as in a lock or with the tide.
    /// `None` returns to equal conditions across each opening. Use
    /// [Self::set_outside_level_at] if the levels differ, as beside a dam.
    pub fn set_outside_level(&mut self, level_m: Option<f64>) -> Result<(), Error> {
        let open = self.sim.state.open.0;
        if level_m.is_some() && open.as_flattened().iter().all(Option::is_none) {
            return Err(Error::InvalidSettings);
        }
        let outside = self.outside(level_m)?;
        self.sim.state.outside =
            std::array::from_fn(|d| std::array::from_fn(|side| open[d][side].and(outside.clone())));
        self.sim.candidate.outside = self.sim.state.outside.clone();
        Ok(())
    }

    /// Place still water with its surface at `level_m` outside of the opening
    /// on one side only, or remove it. See [Self::set_outside_level].
    pub fn set_outside_level_at(
        &mut self,
        axis: Axis,
        high: bool,
        level_m: Option<f64>,
    ) -> Result<(), Error> {
        let [d, side] = [axis.index(), usize::from(high)];
        if self.sim.state.open.0[d][side].is_none() {
            return Err(Error::InvalidSettings);
        }
        let outside = self.outside(level_m)?;
        self.sim.state.outside[d][side].clone_from(&outside);
        self.sim.candidate.outside[d][side] = outside;
        Ok(())
    }

    fn outside(&self, level_m: Option<f64>) -> Result<Option<Arc<Outside>>, Error> {
        let sim = &self.sim;
        level_m
            .map(|level| Outside::new(&sim.state, sim.config.gravity, level).map(Arc::new))
            .transpose()
    }

    /// Position of the still surface outside of the opening on one side, if
    /// there is one.
    pub fn outside_level_m(&self, axis: Axis, high: bool) -> Option<f64> {
        let outside = &self.sim.state.outside[axis.index()][usize::from(high)];
        outside.as_ref().map(|o| o.level_m())
    }

    /// Let a flow that changes with time and place enter through the velocity
    /// inlet on one end of an axis, such as waves or a stream with a surface.
    /// It replaces the speed and the liquid fraction of that inlet, and fluid
    /// may also leave through it. Gravity must follow another axis. Every
    /// step samples the stream for the next one. Call this before the first step.
    /// It sets all other velocities to those of a flow from rest, so call
    /// [Self::initialize_velocity] afterwards.
    pub fn set_stream(
        &mut self,
        axis: Axis,
        high: bool,
        stream: Arc<dyn Stream>,
    ) -> Result<(), Error> {
        let sim = &mut self.sim;
        let state = &sim.state;
        if state.generation() != 0 || state.inlet.is_some() {
            return Err(Error::InvalidSettings);
        }
        let end = (axis, usize::from(high));
        let inlet = Inlet::new(state, sim.config.gravity, end, stream)?;
        let profile = Arc::new(inlet.at(state, state.time())?);
        // Every step holds the values at both of its ends.
        let used = sim.allocated_bytes + 2 * profile.bytes;
        check_limit(used, sim.config.memory_limit)?;
        let stream = Some(Arc::new(inlet));
        for state in [&mut sim.state, &mut sim.candidate] {
            state.stream.clone_from(&stream);
            state.inlet = Some(profile.clone());
        }
        sim.allocated_bytes = used;
        let count = sim
            .state
            .cut_cell_geometry()
            .map_or(0, |cut| cut.body_count());
        let fixed = [RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
        self.initialize_body_velocities(&fixed[..count], |_, _| 0.)?;
        Ok(())
    }

    /// Model turbulent flow around the bodies as a large-eddy simulation. The
    /// voxels resolve the large eddies. The [wall-adapting local
    /// viscosity](https://doi.org/10.1023/A:1009995426001) with the
    /// coefficient `cw`, usually 0.5, stands for the smaller ones. The law of
    /// the wall for smooth walls gives the friction on bodies and on no-slip
    /// ends of the tank. It assumes an attached turbulent layer, so the point
    /// where a laminar layer turns turbulent is not predicted. The bulk
    /// friction then runs on the CPU. In a [StretchedGrid] the size of each
    /// voxel limits the eddies that it resolves.
    pub fn enable_large_eddies(&mut self, cw: f64) -> Result<(), Error> {
        let sim = &mut self.sim;
        let (used, limit) = (sim.allocated_bytes, sim.config.memory_limit);
        sim.allocated_bytes = sim.viscosity.enable_body_wale(cw, used, limit)?;
        Ok(())
    }

    /// Mean and largest eddy viscosity in the last step, if
    /// [Self::enable_large_eddies] is on.
    pub fn eddy_viscosity(&self) -> Option<ChannelEddyViscosity> {
        self.sim.viscosity.channel_eddy_viscosity()
    }

    /// Assemble the bulk viscosity on the first visible GPU. The host adds
    /// the friction of every wall. The device limit covers the pressure and
    /// viscosity arrays together. Failure keeps the current backend.
    /// Not available with a [StretchedGrid].
    pub fn enable_cuda_viscosity(&mut self, device_limit: usize) -> Result<(), Error> {
        if self.sim.state.stretch.is_some() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        self.sim.enable_cuda_viscosity(device_limit)
    }

    pub fn uses_cuda_viscosity(&self) -> bool {
        self.sim.uses_cuda_viscosity()
    }

    /// Resolve two disjoint fluid pockets in the same voxel around an
    /// upright rectangular prism. The body may translate and turn about Y.
    /// The input fraction is uniform across any initially separated parts.
    /// Supports every pressure backend except [PressureBackend::Cuda]. A gas
    /// label can mark each pocket.
    pub fn new_with_fragmented_prism(
        grid: GridGeometry,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        mesh: &CollisionMesh,
    ) -> Result<Self, Error> {
        Self::with_fragments(
            grid,
            materials,
            initial,
            config,
            physics,
            backend,
            |g, limit| CutCellGeometry::from_fragmented_prism(g, mesh, limit),
        )
    }

    /// Move a watertight triangle shell in a fixed tank with optional
    /// pressure and velocity openings. Rotation may be about any axis.
    /// A voxel can use up to four rectangular controls. Each control
    /// must have at most one connected fluid region at both endpoints.
    /// Open portions of internal faces carry pressure and phase flux.
    /// Unresolved geometry fails transactionally with [Error::MovingGeometry].
    /// Refine the mesh for unresolved poses or shorten the step for a
    /// divider that cannot be shared between otherwise admissible poses.
    ///
    /// Supply a fraction per Cartesian cell. Initially separated parts
    /// inherit the same fraction. Requires one layer of exterior clearance,
    /// no periodic axes and zero surface tension. Supports every pressure
    /// backend except [PressureBackend::Cuda].
    pub fn new_with_fragmented_shell(
        grid: GridGeometry,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        mesh: &CollisionMesh,
    ) -> Result<Self, Error> {
        Self::new_with_fragmented_bodies(
            grid,
            materials,
            initial,
            config,
            physics,
            backend,
            &[mesh],
        )
    }

    /// Allow up to four fluid controls per cell for an assembly of up to
    /// 16 shells. The clearance and ordering rules of [Self::step_bodies]
    /// and the physics limits of [Self::new_with_fragmented_shell] apply.
    /// Use [Self::initialize_fragment_fractions] if a solid initially
    /// separates air and water within one cell.
    pub fn new_with_fragmented_bodies(
        grid: GridGeometry,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        meshes: &[&CollisionMesh],
    ) -> Result<Self, Error> {
        let bodies = CrossingBodies {
            meshes,
            crossed: Default::default(),
        };
        Self::new_with_crossing_bodies(grid, materials, initial, config, physics, backend, bodies)
    }

    /// As [Self::new_with_fragmented_bodies] for solids that pass through
    /// outer walls of the tank, such as a piston rod, the shaft of a mixer
    /// or a hull section between two end walls. A solid may reach up to
    /// 1024 cells beyond each wall in [CrossingBodies::crossed]. The part
    /// outside has no effect on the fluid. Other walls keep their clear
    /// cell, and a crossed wall cannot be an opening.
    ///
    /// The fluid keeps its volume. A solid that moves further into the tank
    /// needs an opening for the fluid that it displaces.
    ///
    /// Solids may also divide the fluid into separate regions, such as both
    /// sides of a piston that fills its duct. Each region then needs a
    /// pressure opening of its own.
    pub fn new_with_crossing_bodies(
        grid: GridGeometry,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        bodies: CrossingBodies<'_>,
    ) -> Result<Self, Error> {
        let CrossingBodies { meshes, crossed } = bodies;
        let open = physics.open_boundaries.0;
        if (0..3).any(|d| (0..2).any(|side| crossed[d][side] && open[d][side].is_some())) {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        let exterior = crate::cut_cell::Exterior {
            crossed,
            outlets: open.map(|pair| pair.map(|f| f.is_some_and(|f| f.pressure().is_some()))),
        };
        Self::with_fragments(
            grid,
            materials,
            initial,
            config,
            physics,
            backend,
            |g, limit| CutCellGeometry::from_fragmented_bodies(g, meshes, exterior, limit),
        )
    }

    /// As [Self::new_with_crossing_bodies] on a grid whose layers differ in
    /// width. Bodies at rest may lie anywhere. Moving and free bodies must stay
    /// in the core of the grid, three voxels away from wider ones. Along an
    /// axis with a crossed wall the core must then reach that wall.
    ///
    /// `initial` holds one fraction per voxel. [Self::state] describes the
    /// lattice, so take positions and volumes from [StretchedGrid]. This also
    /// holds for the volume and the surface of a body outside of the core. The
    /// positions in the callback of [Self::initialize_body_velocities] are
    /// indices and hold as they are. Gas labels and friction on the GPU are not
    /// available. All other features and limits are the same.
    pub fn new_stretched(
        grid: &StretchedGrid,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        bodies: CrossingBodies<'_>,
    ) -> Result<Self, Error> {
        let stretch = grid.stretch();
        let images = bodies
            .meshes
            .iter()
            .map(|mesh| stretch.image(grid.lattice(), mesh))
            .collect::<Result<Vec<_>, _>>()?;
        let images = images
            .iter()
            .zip(bodies.meshes)
            .map(|(image, mesh)| image.as_ref().unwrap_or(mesh))
            .collect::<Vec<_>>();
        let mut tank = Self::new_with_crossing_bodies(
            grid.lattice().clone(),
            materials,
            initial,
            config,
            physics,
            backend,
            CrossingBodies {
                meshes: &images,
                crossed: bodies.crossed,
            },
        )?;
        let sim = &mut tank.sim;
        let before = sim.projection.allocated_bytes();
        let limit = config.memory_limit - (sim.allocated_bytes - before);
        sim.projection
            .set_layer_widths([0, 1, 2].map(|d| stretch.widths(d)), limit)?;
        sim.allocated_bytes += sim.projection.allocated_bytes();
        sim.allocated_bytes -= before;
        sim.state.stretch = Some(stretch.clone());
        sim.candidate.stretch = Some(stretch);
        sim.reference_volumes = super::phase_volumes(&sim.state, sim.state.liquid_fraction())?;
        // Velocities that match an inlet around divided voxels came from the
        // lattice.
        if physics.open_boundaries.has_velocity_inlet() {
            let fixed = [RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
            let count = bodies.meshes.len();
            tank.initialize_body_velocities(&fixed[..count], |_, _| 0.)?;
        }
        Ok(tank)
    }

    fn with_fragments(
        grid: GridGeometry,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        build: impl FnOnce(&GridGeometry, usize) -> Result<CutCellGeometry, crate::CutCellError>,
    ) -> Result<Self, Error> {
        if physics.periodic_axes.contains(&true) {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        Self::with_fragments_in(grid, materials, initial, config, physics, backend, build)
    }

    // Tests of the momentum balance use a tank without outer walls.
    fn with_fragments_in(
        grid: GridGeometry,
        materials: MaterialPair,
        initial: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        backend: PressureBackend,
        build: impl FnOnce(&GridGeometry, usize) -> Result<CutCellGeometry, crate::CutCellError>,
    ) -> Result<Self, Error> {
        if backend == PressureBackend::Cuda || physics.surface_tension_n_m != 0. {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        let mut budget = Budget {
            used: 0,
            limit: config.memory_limit,
        };
        let cut = build(&grid, budget.remaining()).map_err(|e| budget.error(e))?;
        let seed_inlets = cut.has_split_cells() && physics.open_boundaries.has_velocity_inlet();
        let count = cut.body_count();
        let sim = Simulation::new_with_geometry(
            grid,
            materials,
            initial,
            config,
            physics,
            backend,
            Some(OccupiedSolid::Cut(cut)),
        )?;
        let mut tank = Self::new(sim)?;
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if backend == PressureBackend::CudaMultigrid {
            tank.sim.transport.sweep_device = Some(Default::default());
        }
        budget.used = tank.allocated_bytes();
        tank.fragments = Some(Fragments::initial(tank.state(), &mut budget)?);
        tank.sim.allocated_bytes = budget.used;
        tank.check_regions(budget.remaining())?;
        if seed_inlets {
            let fixed = [RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
            tank.initialize_body_velocities(&fixed[..count], |_, _| 0.)?;
        }
        Ok(tank)
    }

    /// A thin solid can separate two regions inside of one voxel, which the
    /// cut itself does not notice. Reject a region without an opening here,
    /// not at the first step. Only solids that pass through a wall can
    /// divide the fluid.
    fn check_regions(&self, limit: usize) -> Result<(), Error> {
        let state = self.state();
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let divides = cut.crossed() != <[[bool; 2]; 3]>::default() && cut.has_split_cells();
        if let Some(fragments) = self.fragments.as_ref().filter(|_| divides) {
            let mut split = fragments
                .geometry
                .cells()
                .iter()
                .map(|c| c.cell)
                .collect::<Vec<_>>();
            split.sort_unstable();
            FluxTree::swept(cut, cut, &split, state.open, limit)?;
        }
        Ok(())
    }

    /// Cell-scale fields. Split voxels report volume averages and their
    /// faces report area averages. Use [Self::fragments],
    /// [Self::fragment_connections] and [Self::fragment_apertures]
    /// to inspect individual fluid controls and their flow paths.
    pub fn state(&self) -> &State {
        self.sim.state()
    }

    /// Individual fluid controls in partitioned voxels. Empty parts are omitted.
    pub fn fragments(&self) -> impl Iterator<Item = FluidFragment> + '_ {
        self.fragments
            .iter()
            .flat_map(|p| p.fragments(self.state().pressure().is_some()))
    }

    /// Individual open Cartesian subfaces touching partitioned voxels.
    pub fn fragment_apertures(&self) -> impl Iterator<Item = FragmentAperture> + '_ {
        self.fragments.iter().flat_map(Fragments::apertures)
    }

    /// Open paths between fluid controls of the same voxel. Separate
    /// pockets have no path through these internal connections.
    pub fn fragment_connections(&self) -> impl Iterator<Item = FragmentConnection> + '_ {
        self.fragments.iter().flat_map(Fragments::connections)
    }

    /// Set independent initial water fractions in partitioned regions.
    /// Values must lie in [0, 1]. Ordinary cells keep the input field.
    /// Updates the volume-weighted display and initial inventory together.
    /// Call before tagging gas or stepping. A later velocity initialization retains
    /// the individual fractions when computing each pressure coefficient.
    pub fn initialize_fragment_fractions(
        &mut self,
        mut fraction: impl FnMut(FluidFragment) -> f64,
    ) -> Result<(), Error> {
        let data = self
            .fragments
            .as_mut()
            .ok_or(Error::UnsupportedCutCellPhysics)?;
        let sim = &mut self.sim;
        if sim.state.generation() != 0 || sim.transport.gas_tag.is_some() {
            return Err(Error::InvalidSettings);
        }
        let mut budget = Budget {
            used: sim.allocated_bytes,
            limit: sim.config.memory_limit,
        };
        let mut values = budget.filled(data.fraction.len(), [0.; crate::cut_cell::MAX_PARTS])?;
        let trial = &mut sim.candidate.liquid_fraction;
        trial.copy_from_slice(sim.state.liquid_fraction());
        let mut parts = data.fragments(false);
        for (row, c) in values.iter_mut().zip(data.geometry.cells()) {
            for (index, f) in row.iter_mut().enumerate() {
                if c.volume_m3[index] == 0. {
                    continue;
                }
                let p = parts.next().ok_or(Error::GeometryMismatch)?;
                *f = fraction(p);
                if !(0.0..=1.0).contains(f) {
                    return Err(Error::InvalidFraction { cell: c.cell });
                }
                let rho = sim.state.materials().density(*f);
                if !rho.is_normal() || !(rho * p.volume_m3).is_normal() {
                    return Err(Error::ArithmeticFailure);
                }
            }
            trial[c.cell] = mean_fraction(c, *row)?;
        }
        drop(parts);
        sim.reference_volumes = super::phase_volumes(&sim.state, trial)?;
        sim.state.liquid_fraction.copy_from_slice(trial);
        data.fraction.copy_from_slice(&values);
        Ok(())
    }

    pub fn pressure_backend(&self) -> PressureBackend {
        self.sim.pressure_backend()
    }

    /// Host arrays retained between steps. A trial also needs a second
    /// clipped pose and temporary storage for clipping and flux closure.
    pub fn allocated_bytes(&self) -> usize {
        self.sim.allocated_bytes()
    }

    pub fn last_report(&self) -> Option<MovingCutStep> {
        self.report
    }

    /// Sample a fresh predictor on active faces and project it to match
    /// the initial rigid velocity. Prescribed inlets and blocked faces
    /// retain their configured values. The initialization pressure is
    /// discarded. The time and accepted pose stay unchanged.
    pub fn initialize_velocity(
        &mut self,
        wall: RigidWallVelocity,
        velocity: impl FnMut(Axis, [usize; 3]) -> f64,
    ) -> Result<ProjectionReport, Error> {
        self.initialize_body_velocities(&[wall], velocity)
    }

    /// As in [Self::initialize_velocity], with one velocity per mesh in
    /// the order of [CutCellGeometry::from_closed_bodies]. Include
    /// [RigidWallVelocity::STATIONARY] for fixed parts.
    pub fn initialize_body_velocities(
        &mut self,
        walls: &[RigidWallVelocity],
        mut velocity: impl FnMut(Axis, [usize; 3]) -> f64,
    ) -> Result<ProjectionReport, Error> {
        let sim = &mut self.sim;
        if sim.state.generation() != 0 {
            return Err(Error::InvalidSettings);
        }
        let wall = Walls(walls);
        wall.validate(&sim.state)?;
        let trial = &mut sim.candidate;
        let grid = &trial.grid;
        for a in Axis::ALL {
            let d = a.index();
            let [nx, ny, _] = grid.face_counts(a);
            for i in 0..grid.face_len(a) {
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                trial.velocity[d][i] = if trial.face_active(a, p) {
                    checked(velocity(a, p))?
                } else {
                    0.
                };
            }
            trial
                .periodic
                .copy_seam(&trial.grid, a, &mut trial.velocity[d]);
        }
        impose_inlets(trial);
        if let Some(initial) = self.fragments.as_ref()
            && (!initial.geometry.cells().is_empty() || trial.stretch.is_some())
        {
            trial
                .liquid_fraction
                .copy_from_slice(sim.state.liquid_fraction());
            let mut budget = Budget {
                used: sim.allocated_bytes,
                limit: sim.config.memory_limit,
            };
            let mut data = Fragments::initial(trial, &mut budget)?;
            if data.fraction.len() != initial.fraction.len() {
                return Err(Error::GeometryMismatch);
            }
            data.fraction.copy_from_slice(&initial.fraction);
            let out = sim
                .projection
                .project_fragment_wall(
                    trial,
                    data.input(true, budget.remaining()),
                    wall,
                    1.,
                    sim.config.pressure,
                    || false,
                )
                .map_err(|e| aggregate(e, budget.used, budget.limit))?;
            for a in Axis::ALL {
                sim.state.velocity[a.index()].copy_from_slice(&out.base.velocity[a.index()]);
            }
            data.publish(&out.patches, &out.pressure);
            data.tag = self
                .fragments
                .as_mut()
                .and_then(|initial| initial.tag.take());
            self.fragments = Some(data);
            return Ok(out.base.report);
        }
        let projected = sim.projection.initialize_rigid_wall(
            &sim.state,
            trial.velocity.each_ref().map(Vec::as_slice),
            wall,
            sim.config.pressure,
            || false,
        )?;
        for a in Axis::ALL {
            sim.state.velocity[a.index()].copy_from_slice(projected.velocity(a));
        }
        Ok(projected.report())
    }

    /// Accept one interval of at most `max_dt` seconds for a single body.
    /// The motion callback receives each proposed duration in seconds.
    /// Return the velocity about the original pivot for that interval,
    /// recomputing the mean speed on retries for a prescribed path.
    /// Use the returned [MovingCutStep::dt] to advance that path.
    pub fn step_up_to(
        &mut self,
        max_dt: f64,
        mut motion: impl FnMut(f64) -> RigidWallVelocity,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<MovingCutStep, Error> {
        if self
            .state()
            .cut_cell_geometry()
            .is_none_or(|c| c.body_count() != 1)
        {
            return Err(Error::InvalidSolidMotion);
        }
        self.step_bodies_up_to(max_dt, |_, dt| motion(dt), cancelled)
    }

    /// As [Self::step_up_to] for all bodies in constructor order. The
    /// callback receives the body index and trial duration in seconds.
    /// Retry with 50 to 90% of the duration for a stability limit, and with
    /// half of it for excessive divergence. A moving cut can also be
    /// unresolved or degenerate at the end pose. Then try other durations
    /// down to a quarter of the interval, and a shorter interval after those. If
    /// that happens in consecutive steps, the next ones start with little more than
    /// the last accepted duration. All bodies and fields advance together. A failed attempt leaves the accepted state
    /// unchanged. There are at most 24 retries.
    ///
    /// Do not pass the accepted duration of a retried step as the next
    /// `max_dt`. The steps would become shorter with every pose that
    /// fails. Ask for [MovingCutStep::next_dt].
    pub fn step_bodies_up_to(
        &mut self,
        max_dt: f64,
        mut motion: impl FnMut(usize, f64) -> RigidWallVelocity,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<MovingCutStep, Error> {
        if !max_dt.is_normal() || max_dt < 0. {
            return Err(Error::InvalidTimeStep);
        }
        let count = self
            .state()
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?
            .body_count();
        let mut walls = [RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
        let walls = walls.get_mut(..count).ok_or(Error::InvalidSolidMotion)?;
        let (step, ()) = self.retry(max_dt, |tank, dt| {
            for (id, w) in walls.iter_mut().enumerate() {
                *w = motion(id, dt);
            }
            let step = tank.step_bodies(dt, walls, &mut cancelled)?;
            Ok((step, ()))
        })?;
        Ok(step)
    }

    fn retry<T>(
        &mut self,
        max_dt: f64,
        mut advance: impl FnMut(&mut Self, f64) -> Result<(MovingCutStep, T), Error>,
    ) -> Result<(MovingCutStep, T), Error> {
        if !max_dt.is_normal() || max_dt < 0. {
            return Err(Error::InvalidTimeStep);
        }
        let trials = if self.pace.limited() { LENGTHS } else { POSES };
        let mut top = self.pace.first(max_dt);
        let mut dt = top;
        let mut retries = 0;
        let mut poses = 0;
        let mut refused = false;
        loop {
            let err = match advance(self, dt) {
                Ok((mut step, extra)) => {
                    step.retries = retries;
                    self.pace.accept(max_dt, dt, refused);
                    self.report = Some(step);
                    return Ok((step, extra));
                }
                Err(err) => err,
            };
            match err {
                Error::Courant { actual, limit } => {
                    top = dt * shorter(limit / actual);
                    poses = 0;
                }
                Error::ViscousStability { number } => {
                    top = dt * shorter(1. / number);
                    poses = 0;
                }
                Error::Divergence { .. } => {
                    top = 0.5 * dt;
                    poses = 0;
                }
                // A cut can be unresolved or degenerate at one pose. Poses
                // close to it often fail as well, so spread the next trials
                // over the interval before trying a shorter one.
                Error::MovingGeometry(
                    crate::CutCellError::UnresolvedCell { .. }
                    | crate::CutCellError::BodyClearance
                    | crate::CutCellError::InsufficientPrecision,
                ) => {
                    refused = true;
                    poses += 1;
                    if poses == trials.len() {
                        top *= SHORTER;
                        poses = 0;
                    }
                }
                _ => return Err(err),
            }
            dt = top * trials[poses];
            let time = self.state().time();
            if retries == MAX_RETRIES || !dt.is_normal() || time + dt <= time {
                return Err(err);
            }
            retries += 1;
        }
    }

    /// Advance exactly `dt` seconds using a constant pivot velocity and
    /// world angular velocity. The pivot is given at the start of the
    /// interval. Update it by `dt * translation_m_s` before continuing
    /// that motion. To retry a shorter step, resample any prescribed motion.
    ///
    /// A step is rejected if the bound on vertex travel exceeds half the
    /// smallest cell width or an endpoint normal speed would carry fluid
    /// over one grid spacing in this interval. The pose must pass the same geometric
    /// checks as the original. Errors and cancellation preserve the last
    /// accepted geometry, fields, report, clock and memory charge.
    pub fn step(
        &mut self,
        dt: f64,
        wall: RigidWallVelocity,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<MovingCutStep, Error> {
        self.step_bodies(dt, &[wall], cancelled)
    }

    /// Advance the bodies together in a single conservative step.
    /// Supply one entry per mesh in the construction order. Use
    /// [RigidWallVelocity::STATIONARY] for a fixed object.
    ///
    /// Two bodies must keep at least one full cell between them that
    /// neither touches during the step. One may sit inside another, such
    /// as a rotor in a housing. Contact dynamics are excluded. The step and retry rules in [Self::step] apply to every
    /// body. A failed trial preserves all the accepted poses together.
    pub fn step_bodies(
        &mut self,
        dt: f64,
        walls: &[RigidWallVelocity],
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<MovingCutStep, Error> {
        self.step_with(dt, walls, &mut [], &mut cancelled)
    }

    /// The callback is dynamic so that the solver compiles once, and not
    /// again for each caller.
    fn step_with(
        &mut self,
        dt: f64,
        walls: &[RigidWallVelocity],
        free: &mut [free::FreeTrial],
        cancelled: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<MovingCutStep, Error> {
        let sim = &mut self.sim;
        if cancelled(Stage::BeforeTransport) {
            return Err(Error::Cancelled);
        }
        let wall = Walls(walls);
        let start = wall.validate(&sim.state)?.clone();
        let used = sim.allocated_bytes;
        let limit = sim.config.memory_limit;
        let next =
            next_pose(&start, wall, dt, limit - used).map_err(|err| aggregate(err, used, limit))?;
        let moves = |id: usize| !walls[id].is_still() || free.iter().any(|body| body.id == id);
        let held = |s: &Arc<Stretch>| s.holds(&start, moves) && s.holds(&next, moves);
        if !sim.state.stretch.as_ref().is_none_or(held) {
            return Err(Error::MovingGeometry(
                crate::CutCellError::ExteriorClearance,
            ));
        }
        let additional = if std::ptr::eq(start.fluid_volumes(), next.fluid_volumes()) {
            0
        } else {
            next.allocated_bytes()
        };
        let trial = used
            .checked_add(additional)
            .ok_or(Error::CapacityOverflow)?;
        check_limit(trial, limit)?;
        let mut persistent = (used - start.allocated_bytes())
            .checked_add(next.allocated_bytes())
            .ok_or(Error::CapacityOverflow)?;
        let mut memory = Budget { used: trial, limit };
        let mut interval = Interval::new(
            &sim.state,
            &next,
            self.fragments.as_ref(),
            sim.transport.gas_tag.as_ref().map(GasTag::fraction),
            wall,
            dt,
            &mut memory,
        )?;
        if let Some(data) = &interval {
            if sim.pressure_backend() == PressureBackend::Cuda {
                return Err(Error::UnsupportedCutCellPhysics);
            }
            if let Some(previous) = &self.fragments {
                persistent = (persistent - previous.allocated_bytes())
                    .checked_add(data.next.allocated_bytes())
                    .ok_or(Error::CapacityOverflow)?;
            }
        }
        sim.candidate.set_cut_pose(&next);
        let stretched = sim.state.stretch.is_some();
        let accepted = attempt(
            sim,
            &next,
            wall,
            dt,
            memory.used,
            interval
                .as_mut()
                .filter(|parts| parts.active() || !free.is_empty() || stretched),
            free,
            cancelled,
        );
        let (report, reference, budgets, (loads, wall_loads)) = match accepted {
            Ok(accepted) => accepted,
            Err(err) => {
                sim.candidate.set_cut_pose(&start);
                return Err(err);
            }
        };
        std::mem::swap(&mut sim.candidate, &mut sim.state);
        sim.candidate.set_cut_pose(&next);
        if let Some(history) = &mut sim.transport.history {
            history.accept();
        }
        sim.allocated_bytes = persistent;
        // Strict meshes own no per-part data between steps. Any
        // interval-only controls have already published their averages.
        if self.fragments.is_some() {
            self.fragments = interval.map(|p| p.next);
        }
        sim.reference_volumes = reference;
        sim.accumulated_budgets = budgets;
        if let Some(tag) = &mut sim.transport.gas_tag {
            tag.commit();
        }
        self.loads = loads;
        self.wall_loads = wall_loads;
        self.report = Some(report);
        Ok(report)
    }
}

fn aggregate(err: Error, used: usize, limit: usize) -> Error {
    match err {
        Error::BufferLimit { required, .. } => match used.checked_add(required) {
            Some(required) => Error::BufferLimit { required, limit },
            None => Error::CapacityOverflow,
        },
        other => other,
    }
}

// A small open area may carry little volume even though the projected
// normal speed is too large to resolve with the current step. Check the
// endpoint independently of the time-integrated transport. A retry then
// resamples the whole motion, preserving both pressure constraints.
// Where a wall divides the fluid, take the mean speed through a face without
// regard to direction. Both sides of a blade then count, but the flow through
// a pinhole beside a larger opening does not set the step of the whole tank.
fn endpoint_courant(state: &State, fragments: Option<&Fragments>, dt: f64) -> Result<f64, Error> {
    let mut speeds = Axis::ALL.map(|a| {
        let speeds = state.velocity(a);
        crate::parallel::maximum(0., speeds.len(), |i| speeds[i].abs())
    });
    if let Some(fragments) = fragments {
        let mut rate = 0.;
        let mut area = 0.;
        let mut patches = fragments.apertures().peekable();
        while let Some(patch) = patches.next() {
            rate += patch.area_m2 * patch.velocity_m_s.abs();
            area += patch.area_m2;
            let same = |next: &FragmentAperture| (next.axis, next.face) == (patch.axis, patch.face);
            if !patches.peek().is_some_and(same) {
                let d = patch.axis.index();
                speeds[d] = speeds[d].max(rate / area);
                [rate, area] = [0.; 2];
            }
        }
        let h = state.geometry().spacing();
        for link in fragments.connections() {
            let d = link.axis.index();
            let share = link.area_m2 / (h[(d + 1) % 3] * h[(d + 2) % 3]);
            speeds[d] = speeds[d].max(share.min(1.) * link.velocity_m_s.abs());
        }
    }
    let mut actual = 0_f64;
    for (speed, h) in speeds.into_iter().zip(state.geometry().spacing()) {
        actual = actual.max(checked(speed * dt / h)?);
    }
    if actual > 1. {
        return Err(Error::Courant { actual, limit: 1. });
    }
    Ok(actual)
}

/// Report, reference volumes, their budgets and the loads on the bodies and
/// on the sides of the tank.
type Accepted = (
    MovingCutStep,
    [f64; 2],
    [f64; 2],
    (Vec<BodyLoad>, wall_load::Sides<TankWallLoad>),
);

#[expect(clippy::too_many_arguments)]
fn attempt(
    sim: &mut Simulation,
    next: &CutCellGeometry,
    wall: Walls<'_>,
    dt: f64,
    used: usize,
    mut interval: Option<&mut Interval>,
    free: &mut [free::FreeTrial],
    cancelled: &mut dyn FnMut(Stage) -> bool,
) -> Result<Accepted, Error> {
    let time = checked(sim.state.time() + dt)?;
    if time <= sim.state.time() {
        return Err(Error::ClockOverflow);
    }
    let generation = sim
        .state
        .generation()
        .checked_add(1)
        .ok_or(Error::ClockOverflow)?;
    // A refused trial leaves the inlet of a later time behind.
    sim.candidate.inlet.clone_from(&sim.state.inlet);
    let limit = sim.config.memory_limit;
    // A free body without others may shift to a resolvable pose. Only its
    // physical velocity carries momentum and drags the fluid along.
    let shift = match &*free {
        [body] if wall.0.len() == 1 => body.shift_velocity(dt),
        _ => [0.; 3],
    };
    let mut slots = [RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
    let slots = &mut slots[..wall.0.len()];
    slots.copy_from_slice(wall.0);
    let mut carried = None;
    if shift != [0.; 3] {
        for (v, s) in slots[0].translation_m_s.iter_mut().zip(shift) {
            *v -= s;
        }
        let data = interval.as_deref().ok_or(Error::GeometryMismatch)?;
        let motion = (wall, shift);
        carried = Some(Carried::new(sim, next, data, motion, dt, used, cancelled)?);
    }
    let physical = Walls(slots);
    let used = used + carried.as_ref().map_or(0, |c| c.allocated_bytes);
    // The flow at the end of a step already fits bodies that do not move.
    let still = wall.stationary();
    if still && sim.state.pressure().is_some() {
        sim.projection.start_projected();
    }
    let projection = if let Some(data) = interval.as_ref() {
        sim.projection
            .project_fragment_sweep(
                &sim.state,
                next,
                data.input(limit - used),
                wall,
                (dt, sim.config.pressure),
                || cancelled(Stage::Transport),
            )
            .map_err(|e| aggregate(e, used, limit))?
    } else {
        let base = sim
            .projection
            .project_sweep(
                &sim.state,
                next,
                wall,
                dt,
                (sim.config.pressure, limit - used),
                || cancelled(Stage::Transport),
            )
            .map_err(|e| aggregate(e, used, limit))?;
        FragmentProjection {
            base,
            patches: Vec::new(),
            pressure: Vec::new(),
            allocated_bytes: 0,
        }
    };
    let FragmentProjection {
        base: sweep,
        mut patches,
        pressure,
        allocated_bytes,
    } = projection;
    let geometry_residual_m3 = sweep.geometry_residual_m3;
    let sweep_projection = sweep.report;
    let volumes = next.fluid_volumes();
    let mut sweep_pressure_work_j =
        total(volumes.len(), &mut || cancelled(Stage::Projection), |i| {
            Ok(sweep.pressure[i] * (sim.state.wet_volume(i) - volumes[i]))
        })?;
    if let Some(data) = interval.as_mut() {
        sweep_pressure_work_j =
            checked(sweep_pressure_work_j + data.work_correction(&pressure, sweep.pressure)?)?;
        let flows = carried.as_ref().map_or(&patches, |c| &c.patches);
        data.next.store_relative_velocity(&sim.state, flows, dt)?;
    }
    let mut sweep_loads = if let Some(carried) = &mut carried {
        std::mem::take(&mut carried.loads)
    } else {
        let parts = interval.as_deref().map(|data| (data, pressure.as_slice()));
        load::sweep(&sim.state, next, parts, sweep.pressure, wall, dt)?
    };
    let start = sim
        .state
        .cut_cell_geometry()
        .ok_or(Error::GeometryMismatch)?;
    let sweep_on_sides = match &carried {
        Some(carried) => carried.sides,
        None => wall_load::pressure_on_sides(&sim.state, [start, next], sweep.pressure, [0.; 3])?,
    };
    let transport_used = used
        .checked_add(allocated_bytes)
        .ok_or(Error::CapacityOverflow)?;
    check_limit(transport_used, limit)?;
    if let Some(carried) = &carried {
        for (v, c) in sweep.velocity.iter_mut().zip(&carried.velocity) {
            v.copy_from_slice(c);
        }
    }
    drop(carried);
    #[cfg(test)]
    load::tests::observe(&sim.state, sweep.velocity, wall.0);
    let transport = sim
        .transport
        .sweep(
            &sim.state,
            &mut sim.candidate,
            Sweep {
                rates: sweep.rates,
                velocity: sweep.velocity,
                dt,
                wall,
                momentum_wall: physical,
                loads: &mut sweep_loads,
                split: interval
                    .as_deref_mut()
                    .map(|data| (data, patches.as_mut_slice())),
            },
            limit - transport_used,
            || cancelled(Stage::Transport),
        )
        .map_err(|err| aggregate(err, transport_used, limit))?;
    drop((patches, pressure));
    #[cfg(test)]
    load::tests::observe(&sim.candidate, &sim.candidate.velocity, wall.0);
    let mut reference = sim.reference_volumes;
    let mut budgets = sim.accumulated_budgets;
    let mut cumulative_phase_errors_m3 = [0.; 2];
    let volume = sim.state.domain_volume();
    for d in 0..2 {
        let (net, moved) = net_open_volume(&transport.open_exchange, d)?;
        reference[d] = checked(reference[d] + net)?;
        budgets[d] =
            upper(budgets[d] + roundoff(8, volume + moved)? + transport.phase_budgets_m3[d])?;
        let actual = (reference[d] - transport.phase_volumes[d]).abs();
        cumulative_phase_errors_m3[d] = actual;
        if actual > budgets[d] {
            return Err(Error::Balance {
                stage: "cumulative moving phase volume",
                actual,
                budget: budgets[d],
            });
        }
    }
    let mut poses = [RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
    for ((pose, start), v) in poses.iter_mut().zip(wall.0).zip(physical.0) {
        *pose = RigidWallVelocity {
            translation_m_s: v.translation_m_s,
            ..start.at(dt)?
        };
    }
    let count = wall.0.len();
    let start_poses = poses;
    let endpoint = Walls(&start_poses[..count]);
    let viscosity = sim.viscosity.apply_rigid_wall(
        &mut sim.candidate,
        endpoint,
        interval.as_ref().map(|data| &data.next),
        dt,
        || cancelled(Stage::Viscosity),
    )?;
    if cancelled(Stage::Gravity) {
        return Err(Error::Cancelled);
    }
    sim.gravity(dt)?;
    sim.candidate.push_openings(&sim.state, dt)?;
    if let Some(stream) = sim.candidate.stream.clone() {
        // These speeds carry the fluid through the next step. Take them from
        // its middle, or the waves would come half a step late.
        let inlet = stream.at(&sim.candidate, time + 0.5 * dt)?;
        sim.candidate.inlet = Some(Arc::new(inlet));
        impose_inlets(&mut sim.candidate);
    }
    // A moving wall changes the pressure too much to save iterations.
    if still {
        sim.projection.start_from(&sim.state);
    }
    let trial = &mut sim.candidate;
    let projection = if let Some(data) = interval.as_mut() {
        data.next.add_predictor(trial)?;
        let input = data.next.input(false, limit - used);
        let settings = sim.config.pressure;
        let out = if free.is_empty() {
            sim.projection
                .project_fragment_wall(trial, input, endpoint, dt, settings, || {
                    cancelled(Stage::Projection)
                })
                .map_err(|e| aggregate(e, used, limit))?
        } else {
            let gravity = sim.config.gravity;
            let mut bodies = Vec::with_capacity(free.len());
            for body in free.iter_mut() {
                let id = body.id;
                let pivot = endpoint.0[id].pivot_m;
                let head = coupling::hydrostatic_defect(trial, Some(input), id, pivot, gravity)?;
                let wall = body.predict(
                    dt,
                    gravity,
                    sim.viscosity.body_reactions()[id],
                    next.solid_centroid_m(),
                    [sweep_loads[id], head],
                )?;
                poses[id] = wall.velocity;
                bodies.push(wall);
            }
            let out = sim
                .projection
                .project_free_bodies(
                    trial,
                    input,
                    Walls(&poses[..count]),
                    &mut bodies,
                    (dt, settings),
                    || cancelled(Stage::Projection),
                )
                .map_err(|e| aggregate(e, used, limit))?;
            for (body, wall) in free.iter_mut().zip(&bodies) {
                body.finish(wall);
                poses[wall.id] = wall.velocity;
            }
            out
        };
        data.next.publish(&out.patches, &out.pressure);
        for axis in Axis::ALL {
            trial.velocity[axis.index()].copy_from_slice(&out.base.velocity[axis.index()]);
        }
        trial.pressure.copy_from_slice(out.base.pressure);
        out.base.report
    } else {
        let projected = sim.projection.project_rigid_walls(
            trial,
            trial.velocity.each_ref().map(Vec::as_slice),
            endpoint.0,
            dt,
            sim.config.pressure,
            || cancelled(Stage::Projection),
        )?;
        for axis in Axis::ALL {
            trial.velocity[axis.index()].copy_from_slice(projected.velocity(axis));
        }
        trial.pressure.copy_from_slice(projected.pressure());
        projected.report()
    };
    let fragments = interval.map(|data| &data.next);
    let endpoint_courant = endpoint_courant(trial, fragments, dt)?;
    let loads = load::measure(
        trial,
        fragments,
        &poses[..count],
        (&sweep_loads, sim.viscosity.body_reactions()),
        sim.config.gravity,
    )?;
    let wall_loads = wall_load::combine(
        [
            sweep_on_sides,
            wall_load::pressure_on_sides(trial, [next, next], &trial.pressure, sim.config.gravity)?,
        ],
        sim.viscosity.domain_wall_loads(),
    );
    trial.pressure_available = true;
    trial.time = time;
    trial.generation = generation;
    if cancelled(Stage::BeforeCommit) {
        return Err(Error::Cancelled);
    }
    Ok((
        MovingCutStep {
            time,
            dt,
            retries: 0,
            generation,
            sweep_projection,
            projection,
            endpoint_courant,
            geometry_residual_m3,
            sweep_pressure_work_j,
            transport,
            viscosity,
            cumulative_phase_errors_m3,
        },
        reference,
        budgets,
        (loads, wall_loads),
    ))
}
