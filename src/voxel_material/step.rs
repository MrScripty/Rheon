mod adaptive;
mod refinement;
pub use refinement::{RefinedCutCells, RefinedStepReport, SubfacePressure, WallBlock};
#[cfg(test)]
mod validation;
use super::flux_tree::FluxTree;
use super::solid_load::solid_load;
use super::solid_motion::{FrameUpdate, MotionWorkspace, TranslationInputs, shift_predictor};
use super::thermal::ThermalWorkspace;
use super::transport::subcycle::{LocalTransport, MAX_STEPS, small};
use super::transport::{BinaryDiffusion, TransportWorkspace, net_open_volume, phase_volumes};
use super::viscosity::MaterialViscosityWorkspace;
use super::{
    MaterialPair, MaterialProjectionWorkspace, MomentumTransport, NoSlipWalls, OpenBoundaries,
    PressureBackend, ProjectionReport, SolidFrame, SolidMotion, ThermalConfig, ThermalInput,
    ThermalReport, TranslationReport, TransportReport, ViscosityReport, VoxelMaterialError,
    VoxelMaterialState, WallContactAngles, check_limit, checked, coordinate, divide, face_mass,
    multiply, payload, roundoff, upper,
};
use crate::periodic::lower_plane;
use crate::{Axis, GridGeometry, PressureSettings, SolidBox, SolidMask, solid_mask::OccupiedSolid};
pub use adaptive::{AdaptiveCutCells, AdaptiveStepReport, TemporalDifference, TemporalTolerance};

const MAX_STEP_ATTEMPTS: usize = 8;

// A provisional nested projection and the final projection must use
// the same interval pressure, including any change of reference cell.
fn restore_pressure(
    candidate: &mut VoxelMaterialState,
    start: &VoxelMaterialState,
    backend: PressureBackend,
) -> Result<(), VoxelMaterialError> {
    let Some(previous) = start.pressure() else {
        return Ok(());
    };
    // The solver returns a correction. Publish absolute interval
    // pressure in the *new* gauge, even if the lightest cell moved.
    let gauge = if backend.is_multigrid() {
        super::multigrid_reference(
            candidate.geometry(),
            candidate.materials(),
            candidate.liquid_fraction(),
            candidate.solid(),
        )
    } else {
        0
    };
    for (i, &old) in previous.iter().enumerate() {
        if !candidate.solid_index(i) {
            candidate.pressure[i] =
                checked(candidate.pressure[i] + checked(old - previous[gauge])?)?;
        }
    }

    Ok(())
}

fn retry_timestep(dt: f64, ratio: f64, attempt: usize) -> Result<f64, VoxelMaterialError> {
    // A retried predictor can change with dt. After the first correction,
    // leave room below the limit instead of repeating ulp-sized reductions.
    let scale = if attempt == 1 {
        ratio
    } else {
        ratio.min(1.0 - 1e-6)
    };
    let shorter = multiply(dt, scale)?.next_down();
    if !shorter.is_normal() || shorter <= 0.0 {
        return Err(VoxelMaterialError::InvalidTimeStep);
    }
    Ok(shorter)
}

// A cut can make the final cell encountered much more restrictive than
// the first over-limit cell. Find the global rate before choosing a retry.
fn cut_volume_rate(
    state: &VoxelMaterialState,
    cut: &crate::CutCellGeometry,
    local: bool,
) -> Result<f64, VoxelMaterialError> {
    let grid = state.geometry();
    let mut maximum = 0.0_f64;
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        if volume == 0.0 {
            continue;
        }
        let cell = coordinate(grid, i);
        let mut incoming = 0.0;
        let mut outgoing = 0.0;
        for axis in Axis::ALL {
            let mut high = cell;
            high[axis.index()] += 1;
            let flux = |q| {
                let index = grid.face_unchecked(axis, q);
                multiply(cut.open_areas(axis)[index], state.velocity(axis)[index])
            };
            let lo = flux(cell)?;
            let hi = flux(high)?;
            incoming = checked(incoming + lo.max(0.0) + (-hi).max(0.0))?;
            outgoing = checked(outgoing + hi.max(0.0) + (-lo).max(0.0))?;
        }
        // An endpoint is eligible as the next initial field only if
        // at most MAX_STEPS local updates could transport its flux.
        let steps = if local && small(volume, grid.cell_volume()) {
            MAX_STEPS
        } else {
            1
        };
        maximum = maximum.max(divide(incoming.max(outgoing), volume)? / steps as f64);
    }
    Ok(maximum)
}

// Avoid exhausting retries on a succession of ever faster cells. The
// centered scheme uses the global maximum both before and after stepping.
fn regular_courant(
    state: &VoxelMaterialState,
    dt: f64,
    global: bool,
) -> Result<f64, VoxelMaterialError> {
    let mut maximum = 0.0_f64;
    let grid = &state.grid;
    for cell in 0..grid.cell_len() {
        let p = coordinate(grid, cell);
        let mut incoming = 0.0;
        let mut outgoing = 0.0;
        for axis in Axis::ALL {
            let d = axis.index();
            let mut hi = p;
            hi[d] += 1;
            let lo = state.velocity[d][grid.face_unchecked(axis, p)];
            let hi = state.velocity[d][grid.face_unchecked(axis, hi)];
            incoming =
                checked(incoming + divide(lo.max(0.0) + (-hi).max(0.0), grid.spacing()[d])?)?;
            outgoing =
                checked(outgoing + divide(hi.max(0.0) + (-lo).max(0.0), grid.spacing()[d])?)?;
        }
        let actual = multiply(dt, incoming.max(outgoing))?;
        maximum = maximum.max(actual);
        if !global && actual > 0.5 {
            return Ok(actual);
        }
    }
    Ok(maximum)
}

/// Material interpretation and relative transport for a filled binary domain.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum VoxelConstituents {
    #[default]
    LiquidGas,
    ImmiscibleLiquids,
    /// Additive volumes with a constant binary volume diffusivity and zero tension.
    MiscibleLiquids {
        diffusivity_m2_s: f64,
    },
}

impl VoxelConstituents {
    pub fn miscible_diffusivity(self) -> Option<f64> {
        match self {
            Self::MiscibleLiquids { diffusivity_m2_s } => Some(diffusivity_m2_s),
            Self::LiquidGas | Self::ImmiscibleLiquids => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct VoxelMaterialConfig {
    pub pressure: PressureSettings,
    pub gravity: [f64; 3],
    /// Aggregate owned host array payload, excluding the input and native adapters.
    pub memory_limit: usize,
}

/// Optional physical models and topology for the filled two-phase solver.
#[derive(Debug, Clone, Copy, Default)]
pub struct VoxelMaterialPhysics<'a> {
    pub periodic_axes: [bool; 3],
    pub surface_tension_n_m: f64,
    pub constituents: VoxelConstituents,
    pub wall_contact_angles: WallContactAngles,
    pub no_slip_walls: NoSlipWalls,
    pub momentum_transport: MomentumTransport,
    pub thermal: Option<ThermalInput<'a>>,
    pub solid_box: Option<SolidBox>,
    pub open_boundaries: OpenBoundaries,
    pub solid_motion: SolidMotion,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelMaterialStage {
    BeforeTransport,
    Transport,
    Thermal,
    Viscosity,
    Gravity,
    SurfaceTension,
    Projection,
    BeforeCommit,
}

#[derive(Debug, Clone, Copy)]
pub struct VoxelMaterialStepReport {
    /// Original accepted-state clock, preserved before the interval update.
    pub interval_start: f64,
    pub generation: u64,
    pub time: f64,
    pub dt: f64,
    pub attempts: usize,
    pub transport: TransportReport,
    pub thermal: Option<ThermalReport>,
    pub solid_load: Option<super::SolidLoad>,
    pub translation: Option<TranslationReport>,
    pub viscosity: ViscosityReport,
    pub projection: ProjectionReport,
    pub phase_masses: [f64; 2],
    pub cumulative_phase_volume_budgets: [f64; 2],
}

// Trial state lives in the candidate arrays. Scalar bookkeeping stays
// separate until every acceptance gate has succeeded.
struct Trial {
    report: VoxelMaterialStepReport,
    expected: [f64; 2],
}

// Predictor fields live in candidate. Nested grids can exchange them
// before either pressure solve without a second copy of the face arrays.
struct DiffusionInput {
    dt: f64,
    transport: TransportReport,
    thermal: Option<ThermalReport>,
    pressure_predictor: bool,
}

struct Prediction {
    dt: f64,
    transport: TransportReport,
    thermal: Option<ThermalReport>,
    viscosity: ViscosityReport,
    phase_masses: [f64; 2],
    frame_update: Option<FrameUpdate>,
}

/// Serial, filled-box two-material numerical owner. Native exposure is gated
/// separately; this constructor is not a particle or carrier fallback.
pub struct VoxelMaterialSimulation {
    state: VoxelMaterialState,
    candidate: VoxelMaterialState,
    projection: MaterialProjectionWorkspace,
    transport: TransportWorkspace,
    viscosity: MaterialViscosityWorkspace,
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    cuda_momentum: bool,
    capillarity: Option<SurfaceTensionWorkspace>,
    thermal: Option<ThermalWorkspace>,
    constituents: VoxelConstituents,
    solid_motion: SolidMotion,
    motion_workspace: Option<MotionWorkspace>,
    config: VoxelMaterialConfig,
    pressure_backend: PressureBackend,
    reference_volumes: [f64; 2],
    accumulated_budgets: [f64; 2],
    report: Option<VoxelMaterialStepReport>,
    allocated_bytes: usize,
}
fn impose_inlets(state: &mut VoxelMaterialState) {
    let grid = &state.grid;
    for axis in Axis::ALL {
        let d = axis.index();
        for (side, boundary) in state.open.0[d].into_iter().enumerate() {
            let Some(speed) = boundary.and_then(|face| face.prescribed_speed(side)) else {
                continue;
            };
            for mut p in lower_plane(grid, d) {
                p[d] = side * grid.counts()[d];
                state.velocity[d][grid.face_unchecked(axis, p)] = speed;
            }
        }
    }
}

impl VoxelMaterialSimulation {
    /// Minimum managed array bytes for the configured physical model.
    /// Construction also checks actual allocated capacities.
    pub fn minimum_payload(
        grid: &GridGeometry,
        surface_tension: f64,
    ) -> Result<usize, VoxelMaterialError> {
        Self::minimum_payload_with_thermal(grid, surface_tension, false)
    }

    /// Minimum managed array bytes including optional temperature evolution.
    pub fn minimum_payload_with_thermal(
        grid: &GridGeometry,
        surface_tension: f64,
        thermal: bool,
    ) -> Result<usize, VoxelMaterialError> {
        Self::minimum_payload_with_motion(grid, surface_tension, thermal, SolidMotion::Fixed)
    }

    pub fn minimum_payload_with_motion(
        grid: &GridGeometry,
        surface_tension: f64,
        thermal: bool,
        motion: SolidMotion,
    ) -> Result<usize, VoxelMaterialError> {
        Self::minimum_payload_with_backend(
            grid,
            surface_tension,
            thermal,
            motion,
            PressureBackend::Cpu,
        )
    }

    /// Owned host arrays for the requested models and pressure backend.
    pub fn minimum_payload_with_backend(
        grid: &GridGeometry,
        surface_tension: f64,
        thermal: bool,
        motion: SolidMotion,
        pressure_backend: PressureBackend,
    ) -> Result<usize, VoxelMaterialError> {
        if !surface_tension.is_finite() || surface_tension < 0.0 {
            return Err(VoxelMaterialError::InvalidSurfaceTension);
        }
        let capillary_bytes = if surface_tension > 0.0 {
            SurfaceTensionWorkspace::minimum_payload(grid)?
        } else {
            0
        };
        payload(
            8 + pressure_backend.host_pressure_cell_arrays() + 3 * usize::from(thermal),
            9 + usize::from(motion.uses_coupled_response()),
            grid,
        )?
        .checked_add(pressure_backend.hierarchy_bytes(grid)?)
        .and_then(|bytes| bytes.checked_add(capillary_bytes))
        .ok_or(VoxelMaterialError::CapacityOverflow)
    }

    /// Owned host arrays for the mask, flux-closure tree and other workspaces.
    pub fn minimum_payload_with_solid_mask(
        mask: &SolidMask,
        surface_tension: f64,
        thermal: bool,
        motion: SolidMotion,
        pressure_backend: PressureBackend,
    ) -> Result<usize, VoxelMaterialError> {
        Self::minimum_payload_with_backend(
            mask.geometry(),
            surface_tension,
            thermal,
            motion,
            pressure_backend,
        )?
        .checked_add(
            mask.allocated_bytes()
                + FluxTree::minimum_payload(mask.geometry().cell_len() - mask.occupied_count()),
        )
        .ok_or(VoxelMaterialError::CapacityOverflow)
    }

    /// Includes the immutable geometry once and the flux-closure tree.
    /// Add any optional momentum predictor via MomentumTransport::additional_payload.
    pub fn minimum_payload_with_cut_cells(
        geometry: &crate::CutCellGeometry,
        thermal: bool,
        pressure_backend: PressureBackend,
    ) -> Result<usize, VoxelMaterialError> {
        let grid = geometry.geometry();
        Self::minimum_payload_with_backend(
            grid,
            0.0,
            thermal,
            SolidMotion::Fixed,
            pressure_backend,
        )?
        .checked_add(geometry.allocated_bytes())
        .and_then(|total| {
            total.checked_add(FluxTree::minimum_payload(
                grid.cell_len() - geometry.occupied_count(),
            ))
        })
        .ok_or(VoxelMaterialError::CapacityOverflow)
    }

    pub fn new(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_periodic_axes(grid, materials, fraction, config, [false; 3])
    }

    /// Select matched periodic face pairs by X/Y/Z axis. Other faces retain
    /// stationary free-slip walls.
    pub fn new_with_periodic_axes(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        periodic_axes: [bool; 3],
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_surface_tension(grid, materials, fraction, config, periodic_axes, 0.0)
    }

    /// Configure a constant interfacial tension in N/m for the material
    /// pair. Zero selects the original transport and projection model.
    pub fn new_with_surface_tension(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        periodic_axes: [bool; 3],
        surface_tension: f64,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_wetting(
            grid,
            materials,
            fraction,
            config,
            periodic_axes,
            surface_tension,
            WallContactAngles::default(),
        )
    }

    /// Configure static contact angles through the liquid on selected solid
    /// domain faces. Surface tension is specified in N/m.
    pub fn new_with_wetting(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        periodic_axes: [bool; 3],
        surface_tension: f64,
        wall_contact_angles: WallContactAngles,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_physics(
            grid,
            materials,
            fraction,
            config,
            VoxelMaterialPhysics {
                periodic_axes,
                surface_tension_n_m: surface_tension,
                constituents: VoxelConstituents::LiquidGas,
                wall_contact_angles,
                no_slip_walls: NoSlipWalls::default(),
                momentum_transport: MomentumTransport::default(),
                thermal: None,
                solid_box: None,
                open_boundaries: OpenBoundaries::default(),
                solid_motion: SolidMotion::Fixed,
            },
        )
    }

    pub fn new_with_physics(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_pressure_backend(
            grid,
            materials,
            fraction,
            config,
            physics,
            PressureBackend::Cpu,
        )
    }

    /// Construct the same physical models with a selected pressure backend.
    /// A CUDA request can fail during device initialization or seed projection.
    pub fn new_with_pressure_backend(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        pressure_backend: PressureBackend,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_geometry(
            grid,
            materials,
            fraction,
            config,
            physics,
            pressure_backend,
            None,
        )
    }

    /// Run the voxel model around a full-cell immersed solid. Grid geometry
    /// must match the mask, `physics.solid_box` must be absent, and the
    /// remaining fluid must be face connected.
    pub fn new_with_solid_mask(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        pressure_backend: PressureBackend,
        mask: &SolidMask,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_geometry(
            grid,
            materials,
            fraction,
            config,
            physics,
            pressure_backend,
            Some(OccupiedSolid::Mask(mask.clone())),
        )
    }

    /// Use fractional fluid volumes and open face areas from a fixed closed solid.
    /// Fractions are per fluid volume. Fully covered cells ignore their fraction.
    /// The body is insulated. Surface tension and body motion are unsupported.
    pub fn new_with_cut_cells(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        pressure_backend: PressureBackend,
        geometry: &crate::CutCellGeometry,
    ) -> Result<Self, VoxelMaterialError> {
        if physics.solid_motion != SolidMotion::Fixed || physics.surface_tension_n_m != 0.0 {
            return Err(VoxelMaterialError::UnsupportedCutCellPhysics);
        }
        Self::new_with_geometry(
            grid,
            materials,
            fraction,
            config,
            physics,
            pressure_backend,
            Some(OccupiedSolid::Cut(geometry.clone())),
        )
    }

    /// Host array budget for stationary cut cells with local substeps.
    pub fn minimum_payload_with_subcycled_cut_cells(
        geometry: &crate::CutCellGeometry,
        pressure_backend: PressureBackend,
    ) -> Result<usize, VoxelMaterialError> {
        Self::minimum_payload_with_cut_cells(geometry, false, pressure_backend)?
            .checked_add(LocalTransport::minimum_payload(geometry))
            .ok_or(VoxelMaterialError::CapacityOverflow)
    }

    /// Opt into up to eight transport substeps on cells with less than
    /// half a Cartesian cell of fluid and their incident momentum faces.
    /// Pressure and viscosity still advance once per attempted interval.
    /// Requires isothermal donor transport without relative diffusion.
    pub fn new_with_subcycled_cut_cells(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        pressure_backend: PressureBackend,
        geometry: &crate::CutCellGeometry,
    ) -> Result<Self, VoxelMaterialError> {
        if physics.thermal.is_some()
            || physics.constituents.miscible_diffusivity().is_some()
            || physics.momentum_transport != MomentumTransport::DonorCell
        {
            return Err(VoxelMaterialError::UnsupportedLocalTransport);
        }
        if geometry.geometry() != &grid {
            return Err(VoxelMaterialError::IncompatibleSolidGeometry);
        }
        let minimum = Self::minimum_payload_with_subcycled_cut_cells(geometry, pressure_backend)?;
        check_limit(minimum, config.memory_limit)?;
        let mut simulation = Self::new_with_cut_cells(
            grid,
            materials,
            fraction,
            config,
            physics,
            pressure_backend,
            geometry,
        )?;
        let local =
            LocalTransport::new(geometry, config.memory_limit - simulation.allocated_bytes)?;
        simulation.allocated_bytes += local.allocated_bytes();
        simulation.transport.local = Some(local);
        Ok(simulation)
    }

    fn new_with_geometry(
        grid: GridGeometry,
        materials: MaterialPair,
        fraction: &[f64],
        config: VoxelMaterialConfig,
        physics: VoxelMaterialPhysics<'_>,
        pressure_backend: PressureBackend,
        embedded: Option<OccupiedSolid>,
    ) -> Result<Self, VoxelMaterialError> {
        let VoxelMaterialPhysics {
            periodic_axes,
            surface_tension_n_m: surface_tension,
            constituents,
            wall_contact_angles,
            no_slip_walls,
            momentum_transport,
            thermal,
            solid_box,
            open_boundaries,
            solid_motion,
        } = physics;
        if !super::supports_counts(&grid) {
            return Err(VoxelMaterialError::UnsupportedCounts);
        }
        if momentum_transport == MomentumTransport::Incremental
            && (!open_boundaries.is_empty() || solid_motion != SolidMotion::Fixed)
        {
            return Err(VoxelMaterialError::UnsupportedIncrementalPressure);
        }
        let (occupancy_bytes, fluid_count) = if let Some(ref solid) = embedded {
            let (geometry, bytes, dry) = match solid {
                OccupiedSolid::Mask(m) => (m.geometry(), m.allocated_bytes(), m.occupied_count()),
                OccupiedSolid::Cut(g) => (g.geometry(), g.allocated_bytes(), g.occupied_count()),
                OccupiedSolid::Box(_) => return Err(VoxelMaterialError::IncompatibleSolidGeometry),
            };
            if solid_box.is_some() || geometry != &grid {
                return Err(VoxelMaterialError::IncompatibleSolidGeometry);
            }
            (bytes, grid.cell_len() - dry)
        } else {
            (0, 0)
        };
        if config.gravity.iter().any(|v| !v.is_finite())
            || [
                config.pressure.relative_residual,
                config.pressure.absolute_residual,
                config.pressure.divergence_limit,
            ]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.0)
        {
            return Err(VoxelMaterialError::InvalidSettings);
        }
        // Two state buffers, projection, transport, and stress.
        let minimum = Self::minimum_payload_with_backend(
            &grid,
            surface_tension,
            thermal.is_some(),
            solid_motion,
            pressure_backend,
        )?
        .checked_add(occupancy_bytes)
        .and_then(|n| n.checked_add(FluxTree::minimum_payload(fluid_count)))
        .ok_or(VoxelMaterialError::CapacityOverflow)?
        .checked_add(momentum_transport.additional_payload(&grid)?)
        .ok_or(VoxelMaterialError::CapacityOverflow)?;
        check_limit(minimum, config.memory_limit)?;
        wall_contact_angles.validate(periodic_axes, surface_tension)?;
        let mut diffusion = constituents
            .miscible_diffusivity()
            .map(|value| BinaryDiffusion::new(&grid, value, surface_tension))
            .transpose()?;
        open_boundaries.validate(periodic_axes)?;
        no_slip_walls.validate(periodic_axes, open_boundaries)?;
        solid_motion.validate(
            solid_box.is_some() || embedded.is_some(),
            periodic_axes,
            !open_boundaries.is_empty(),
        )?;
        open_boundaries
            .validate_wall_settings(wall_contact_angles, thermal.map(|input| input.config))?;
        if let Some(input) = thermal {
            input.config.validate(periodic_axes)?;
            input.validate_temperature(&grid)?;
        }
        let flux_tree = embedded
            .as_ref()
            .map(|m| {
                FluxTree::new(
                    &grid,
                    m.view(),
                    fluid_count,
                    open_boundaries.pressure_anchor(),
                    config.memory_limit - occupancy_bytes,
                )
            })
            .transpose()?;
        let geometry_bytes =
            occupancy_bytes + flux_tree.as_ref().map_or(0, FluxTree::allocated_bytes);
        check_limit(geometry_bytes, config.memory_limit)?;
        let solid = embedded.or_else(|| solid_box.map(OccupiedSolid::Box));
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            materials,
            fraction,
            periodic_axes,
            solid.clone(),
            config.memory_limit - geometry_bytes,
        )?;
        if let (Some(cut), Some(mix)) = (state.cut_cell_geometry(), &mut diffusion) {
            mix.limit_for_cut_cells(cut)?;
        }
        let mut used = geometry_bytes + state.allocated_bytes();
        let mut candidate = VoxelMaterialState::new_with_solid(
            grid.clone(),
            materials,
            fraction,
            periodic_axes,
            solid,
            config.memory_limit - used,
        )?;
        state.open = open_boundaries;
        candidate.open = open_boundaries;
        state.no_slip_walls = no_slip_walls;
        candidate.no_slip_walls = no_slip_walls;
        let mut projection = MaterialProjectionWorkspace::new_with_backend(
            &candidate,
            config.memory_limit - used,
            pressure_backend,
        )?;
        used = used
            .checked_add(candidate.allocated_bytes())
            .and_then(|n| n.checked_add(projection.allocated_bytes()))
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        let mut transport = TransportWorkspace::new(
            &grid,
            config.memory_limit - used,
            diffusion,
            momentum_transport,
        )?;
        used = used
            .checked_add(transport.allocated_bytes())
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        transport.flux_tree = flux_tree;
        let viscosity = MaterialViscosityWorkspace::new(&grid, config.memory_limit - used)?;
        used = used
            .checked_add(viscosity.allocated_bytes())
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        let capillarity = if surface_tension > 0.0 {
            let workspace = SurfaceTensionWorkspace::new(
                &grid,
                materials,
                surface_tension,
                wall_contact_angles,
                config.memory_limit - used,
            )?;
            used = used
                .checked_add(workspace.allocated_bytes())
                .ok_or(VoxelMaterialError::CapacityOverflow)?;
            Some(workspace)
        } else {
            None
        };
        let thermal = if let Some(input) = thermal {
            let workspace = ThermalWorkspace::new(&state, input, config.memory_limit - used)?;
            used = used
                .checked_add(workspace.allocated_bytes())
                .ok_or(VoxelMaterialError::CapacityOverflow)?;
            Some(workspace)
        } else {
            None
        };
        let motion_workspace = if solid_motion.uses_coupled_response() {
            let workspace = MotionWorkspace::new(&grid, config.memory_limit - used)?;
            used = used
                .checked_add(workspace.allocated_bytes())
                .ok_or(VoxelMaterialError::CapacityOverflow)?;
            Some(workspace)
        } else {
            None
        };
        check_limit(used, config.memory_limit)?;
        let initial_velocity = solid_motion.initial_velocity();
        if solid_motion != SolidMotion::Fixed {
            let frame = SolidFrame {
                translation_m: [0.0; 3],
                velocity_m_s: initial_velocity,
            };
            state.frame = Some(frame);
            candidate.frame = Some(frame);
            shift_predictor(&mut state, initial_velocity.map(|v| -v))?;
        }
        impose_inlets(&mut state);
        if state.open.has_velocity_inlet() || initial_velocity.iter().any(|&v| v != 0.0) {
            // Establish a compatible initial velocity without taking a
            // physical timestep, also for initially moving solid boxes.
            let seed = projection.project_with_face_pressure(
                &state,
                state.velocity.each_ref().map(Vec::as_slice),
                1.0,
                config.pressure,
                true,
                || false,
            )?;
            for axis in Axis::ALL {
                candidate.velocity[axis.index()].copy_from_slice(seed.velocity(axis));
            }
            std::mem::swap(&mut state.velocity, &mut candidate.velocity);
        }
        let reference_volumes = phase_volumes(&state, state.liquid_fraction())?;
        Ok(Self {
            state,
            candidate,
            projection,
            transport,
            viscosity,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            cuda_momentum: false,
            capillarity,
            thermal,
            constituents,
            solid_motion,
            motion_workspace,
            config,
            pressure_backend,
            reference_volumes,
            accumulated_budgets: [0.0; 2],
            report: None,
            allocated_bytes: used,
        })
    }
    /// Opt into experimental planar viscous traction before the first step.
    /// The operator also changes the explicit stability bound and wall units.
    /// Unsupported patches retain the full-cell stencil. Check the stencil
    /// used on each patch with [`VoxelMaterialState::cut_wall_units`].
    pub fn enable_planar_wall_traction(&mut self) -> Result<(), VoxelMaterialError> {
        if self.state.generation() != 0
            || self.state.cut_cell_geometry().is_none()
            || self.state.solid_frame().is_some()
        {
            return Err(VoxelMaterialError::UnsupportedPlanarTraction);
        }
        self.state.planar_wall_traction = true;
        self.candidate.planar_wall_traction = true;
        Ok(())
    }

    /// Additional device arrays for bulk cut-cell viscosity. Excludes
    /// driver and runtime allocations. Available even without CUDA.
    pub fn cuda_viscosity_device_bytes(grid: &GridGeometry) -> Result<usize, VoxelMaterialError> {
        if !super::supports_counts(grid) {
            return Err(VoxelMaterialError::UnsupportedCounts);
        }
        Ok(payload(1, 4, grid)? + grid.cell_len().div_ceil(128) * 4 * size_of::<f64>())
    }

    /// Offload bulk strain for a fixed cut solid on the first visible GPU.
    /// The device limit covers pressure and strain together. The existing
    /// host arrays are reused. Failure leaves the current backend intact.
    pub fn enable_cuda_viscosity(&mut self, device_limit: usize) -> Result<(), VoxelMaterialError> {
        if self.state.cut_cell_geometry().is_none() {
            return Err(VoxelMaterialError::IncompatibleSolidGeometry);
        }
        let grid = self.state.geometry();
        let bytes = Self::cuda_viscosity_device_bytes(grid)?;
        check_limit(
            self.pressure_backend.device_array_bytes(grid)? + bytes,
            device_limit,
        )?;
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            self.viscosity.enable_cuda(bytes)
        }
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        Err(VoxelMaterialError::CudaViscosityFailure(
            "requires the cuda feature on x86-64 Linux".into(),
        ))
    }

    /// Accelerate phase fluxes and updates, bulk viscosity and interior
    /// momentum for subcycled donor or ordinary centered cut cells.
    /// Relative diffusion retains host phase assembly. CUDA multigrid also assembles the
    /// pressure system and corrects face velocities on device. All passes
    /// share the viscosity allocation and the existing pressure workspace.
    pub fn enable_cuda_bulk(&mut self, device_limit: usize) -> Result<(), VoxelMaterialError> {
        if self.transport.local.is_none() && !self.momentum_transport().is_centered() {
            return Err(VoxelMaterialError::UnsupportedLocalTransport);
        }
        self.enable_cuda_viscosity(device_limit)?;
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            self.cuda_momentum = true;
        }
        Ok(())
    }

    pub fn state(&self) -> &VoxelMaterialState {
        &self.state
    }
    /// Whether the model uses sparse substeps for small cut cells.
    pub fn uses_local_transport(&self) -> bool {
        self.transport.local.is_some()
    }

    pub fn uses_cuda_viscosity(&self) -> bool {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            self.viscosity.gpu.is_some()
        }
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        {
            false
        }
    }

    pub fn uses_cuda_momentum(&self) -> bool {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            self.cuda_momentum
        }
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        {
            false
        }
    }

    pub fn pressure_backend(&self) -> PressureBackend {
        self.pressure_backend
    }
    /// Zero-pressure cell for the current fraction field. The lightest
    /// fluid cell may change between multigrid steps. Open boundaries
    /// prescribe the physical pressure directly and have no reference cell.
    pub fn pressure_reference_cell(&self) -> Option<usize> {
        if !self.state.open.is_empty() {
            return None;
        }
        Some(match self.pressure_backend {
            PressureBackend::Multigrid | PressureBackend::CudaMultigrid => {
                super::multigrid_reference(
                    self.state.geometry(),
                    self.state.materials(),
                    self.state.liquid_fraction(),
                    self.state.solid(),
                )
            }
            PressureBackend::Cpu | PressureBackend::Cuda => 0,
        })
    }

    pub fn momentum_transport(&self) -> MomentumTransport {
        self.transport.momentum_transport()
    }
    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }
    pub fn last_report(&self) -> Option<VoxelMaterialStepReport> {
        self.report
    }
    pub fn config(&self) -> VoxelMaterialConfig {
        self.config
    }
    pub fn solid_motion(&self) -> SolidMotion {
        self.solid_motion
    }
    /// Configured interfacial tension in N/m.
    pub fn surface_tension(&self) -> f64 {
        self.capillarity
            .as_ref()
            .map_or(0.0, SurfaceTensionWorkspace::coefficient)
    }

    pub fn wall_contact_angles(&self) -> WallContactAngles {
        self.capillarity.as_ref().map_or_else(
            WallContactAngles::default,
            SurfaceTensionWorkspace::wall_contact_angles,
        )
    }

    /// The explicit capillary timestep limit in seconds, when enabled.
    pub fn capillary_timestep_limit(&self) -> Option<f64> {
        self.capillarity
            .as_ref()
            .map(SurfaceTensionWorkspace::timestep_limit)
    }

    pub fn constituents(&self) -> VoxelConstituents {
        self.constituents
    }

    /// Explicit bound in seconds for the constituent diffusion update.
    pub fn diffusion_timestep_limit(&self) -> Option<f64> {
        self.transport
            .diffusion
            .map(|diffusion| diffusion.timestep_limit)
    }

    pub fn thermal_config(&self) -> Option<ThermalConfig> {
        self.thermal.as_ref().map(ThermalWorkspace::config)
    }

    /// Accepted endpoint temperature in kelvin, one value per cell.
    pub fn temperature_kelvin(&self) -> Option<&[f64]> {
        self.thermal
            .as_ref()
            .map(ThermalWorkspace::temperature_kelvin)
    }

    /// Explicit conduction timestep bound, in seconds, when conduction is enabled.
    pub fn thermal_timestep_limit(&self) -> Option<f64> {
        self.thermal
            .as_ref()
            .and_then(ThermalWorkspace::timestep_limit)
    }
    fn apply_forces(
        &mut self,
        dt: f64,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<(), VoxelMaterialError> {
        if cancelled(VoxelMaterialStage::Gravity) {
            return Err(VoxelMaterialError::Cancelled);
        }
        self.gravity(dt)?;
        if let Some(capillarity) = &mut self.capillarity {
            capillarity.apply(&mut self.candidate, dt, || {
                cancelled(VoxelMaterialStage::SurfaceTension)
            })?;
        }
        Ok(())
    }

    fn gravity(&mut self, dt: f64) -> Result<(), VoxelMaterialError> {
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = self.candidate.grid.face_counts(axis);
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        if !self.candidate.face_active(axis, p) {
                            continue;
                        }
                        let index = self.candidate.grid.face_unchecked(axis, p);
                        let mass =
                            face_mass(&self.candidate, &self.candidate.liquid_fraction, axis, p)?;
                        let impulse = multiply(dt, multiply(mass, self.config.gravity[d])?)?;
                        self.candidate.velocity[d][index] =
                            checked(self.candidate.velocity[d][index] + divide(impulse, mass)?)?;
                    }
                }
            }
            self.candidate.periodic.copy_seam(
                &self.candidate.grid,
                axis,
                &mut self.candidate.velocity[d],
            );
        }
        Ok(())
    }
    fn final_courant(&self, dt: f64) -> Result<(), VoxelMaterialError> {
        if let Some(cut) = self.candidate.cut_cell_geometry() {
            let actual = multiply(
                dt,
                cut_volume_rate(&self.candidate, cut, self.transport.local.is_some())?,
            )?;
            return if actual > 0.5 {
                Err(VoxelMaterialError::Courant { actual, limit: 0.5 })
            } else {
                Ok(())
            };
        }
        // RVM1–17 use the first violation for their replay timestep.
        let global = self.momentum_transport().is_centered();
        let actual = regular_courant(&self.candidate, dt, global)?;
        if actual > 0.5 {
            return Err(VoxelMaterialError::Courant { actual, limit: 0.5 });
        }
        Ok(())
    }
    fn trial(
        &mut self,
        dt: f64,
        attempts: usize,
        midpoint: Option<(&VoxelMaterialState, &Trial)>,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<Trial, VoxelMaterialError> {
        let prediction = self.predict(dt, midpoint.map(|(state, _)| state), cancelled)?;
        self.project_trial(prediction, attempts, midpoint, cancelled)
    }

    fn predict(
        &mut self,
        dt: f64,
        midpoint: Option<&VoxelMaterialState>,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<Prediction, VoxelMaterialError> {
        let transport = self
            .prepare_transport(dt, midpoint, cancelled)?
            .finish(|| cancelled(VoxelMaterialStage::Transport))?;
        self.finish_prediction(transport, dt, midpoint, cancelled)
    }

    fn prepare_transport<'a>(
        &'a mut self,
        dt: f64,
        midpoint: Option<&'a VoxelMaterialState>,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<super::transport::TransportStep<'a>, VoxelMaterialError> {
        let start = midpoint.unwrap_or(&self.state);
        if cancelled(VoxelMaterialStage::BeforeTransport) {
            return Err(VoxelMaterialError::Cancelled);
        }
        self.transport.prepare(
            start,
            dt,
            self.config.pressure.divergence_limit,
            super::transport::TransportTarget {
                fraction: &mut self.candidate.liquid_fraction,
                velocity: &mut self.candidate.velocity,
                #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                gpu: if self.cuda_momentum {
                    self.viscosity.gpu.as_mut()
                } else {
                    None
                },
            },
            || cancelled(VoxelMaterialStage::Transport),
        )
    }

    fn finish_prediction(
        &mut self,
        transport: TransportReport,
        dt: f64,
        midpoint: Option<&VoxelMaterialState>,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<Prediction, VoxelMaterialError> {
        let input = self.begin_diffusion(transport, dt, midpoint, cancelled)?;
        let viscosity = self.viscosity.apply(&mut self.candidate, dt, || {
            cancelled(VoxelMaterialStage::Viscosity)
        })?;
        self.complete_prediction(input, viscosity, cancelled)
    }

    fn begin_diffusion(
        &mut self,
        transport: TransportReport,
        dt: f64,
        midpoint: Option<&VoxelMaterialState>,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<DiffusionInput, VoxelMaterialError> {
        let start = midpoint.unwrap_or(&self.state);
        let thermal = self
            .thermal
            .as_mut()
            .map(|workspace| {
                workspace.advance(
                    start,
                    &self.candidate.liquid_fraction,
                    &self.transport,
                    dt,
                    || cancelled(VoxelMaterialStage::Thermal),
                )
            })
            .transpose()?;
        self.candidate.frame = start.frame;
        // Once pressure enters the predictor, balance it with the body
        // forces before evaluating strain. Otherwise even stationary
        // hydrostatics sees a fictitious velocity gradient at closed walls.
        let pressure_predictor = self.momentum_transport() == MomentumTransport::Incremental
            && start.pressure().is_some();
        if pressure_predictor {
            self.apply_forces(dt, cancelled)?;
        }
        Ok(DiffusionInput {
            dt,
            transport,
            thermal,
            pressure_predictor,
        })
    }

    fn complete_prediction(
        &mut self,
        input: DiffusionInput,
        viscosity: ViscosityReport,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<Prediction, VoxelMaterialError> {
        let DiffusionInput {
            dt,
            transport,
            thermal,
            pressure_predictor,
        } = input;
        if !pressure_predictor {
            self.apply_forces(dt, cancelled)?;
        }
        let rho = [
            self.state.materials.liquid().density(),
            self.state.materials.gas().density(),
        ];
        let phase_masses = [
            multiply(transport.phase_volumes[0], rho[0])?,
            multiply(transport.phase_volumes[1], rho[1])?,
        ];
        let frame_update = match self.solid_motion {
            SolidMotion::Fixed => None,
            SolidMotion::Prescribed {
                acceleration_m_s2, ..
            } => Some(FrameUpdate::prescribed(
                self.state
                    .solid_frame()
                    .ok_or(VoxelMaterialError::InvalidSolidMotion)?,
                acceleration_m_s2,
                dt,
            )?),
            motion @ SolidMotion::FreeTranslation { .. } => {
                let previous = self.report.map_or_else(
                    || {
                        Ok::<_, VoxelMaterialError>([
                            multiply(self.reference_volumes[0], rho[0])?,
                            multiply(self.reference_volumes[1], rho[1])?,
                        ])
                    },
                    |report| Ok(report.phase_masses),
                )?;
                Some(
                    self.motion_workspace
                        .as_mut()
                        .ok_or(VoxelMaterialError::InvalidSolidMotion)?
                        .solve(
                            TranslationInputs {
                                motion,
                                old: &self.state,
                                candidate: &self.candidate,
                                config: self.config,
                                before_mass: checked(previous[0] + previous[1])?,
                                after_mass: checked(phase_masses[0] + phase_masses[1])?,
                                domain_wall_force_n: viscosity.domain_wall_force_n,
                            },
                            &mut self.projection,
                            dt,
                            || cancelled(VoxelMaterialStage::Projection),
                        )?,
                )
            }
        };
        if let Some(update) = &frame_update {
            shift_predictor(&mut self.candidate, update.delta.map(|v| -v))?;
        }
        Ok(Prediction {
            dt,
            transport,
            thermal,
            viscosity,
            phase_masses,
            frame_update,
        })
    }

    fn project_trial(
        &mut self,
        prediction: Prediction,
        attempts: usize,
        midpoint: Option<(&VoxelMaterialState, &Trial)>,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<Trial, VoxelMaterialError> {
        let Prediction {
            dt,
            transport,
            thermal,
            viscosity,
            phase_masses,
            frame_update,
        } = prediction;
        let (start, reference, budgets) = match midpoint {
            Some((state, trial)) => (
                state,
                trial.expected,
                trial.report.cumulative_phase_volume_budgets,
            ),
            None => (
                &self.state,
                self.reference_volumes,
                self.accumulated_budgets,
            ),
        };
        let start_time = start.time;
        let start_generation = start.generation;
        let projected = self.projection.project_for_step(
            &self.candidate,
            self.candidate.velocity.each_ref().map(|v| v.as_slice()),
            dt,
            self.config.pressure,
            || cancelled(VoxelMaterialStage::Projection),
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            if self.cuda_momentum {
                self.viscosity.gpu.as_mut()
            } else {
                None
            },
        )?;
        let projection = projected.report();
        for axis in Axis::ALL {
            self.candidate.velocity[axis.index()].copy_from_slice(projected.velocity(axis));
        }
        self.candidate
            .pressure
            .copy_from_slice(projected.pressure());
        if self.momentum_transport() == MomentumTransport::Incremental {
            // The second half-step starts at the midpoint trial.
            restore_pressure(&mut self.candidate, start, self.pressure_backend)?;
        }
        let translation = frame_update
            .as_ref()
            .map(|update| update.finish(&self.candidate, self.config.pressure.divergence_limit))
            .transpose()?
            .flatten();
        self.candidate.frame = frame_update.map(|update| update.next);
        let solid_load = solid_load(&self.candidate, viscosity.wall_reaction)?;
        self.final_courant(dt)?;
        let mut accumulated = [0.0; 2];
        let mut expected = reference;
        for (phase, accumulated_phase) in accumulated.iter_mut().enumerate() {
            let (net, moved) = net_open_volume(&transport.open_exchange, phase)?;
            let reference_budget = if moved == 0.0 {
                0.0
            } else {
                roundoff(4, reference[phase].abs() + moved)?
            };
            expected[phase] = checked(expected[phase] + net)?;
            *accumulated_phase =
                upper(budgets[phase] + transport.phase_budgets[phase] + reference_budget)?;
            let actual = (transport.phase_volumes[phase] - expected[phase]).abs();
            if actual > *accumulated_phase {
                return Err(VoxelMaterialError::Balance {
                    stage: "cumulative phase volume",
                    actual,
                    budget: *accumulated_phase,
                });
            }
        }
        let generation = start_generation
            .checked_add(1)
            .ok_or(VoxelMaterialError::ClockOverflow)?;
        let time = checked(start_time + dt)?;
        if time <= start_time {
            return Err(VoxelMaterialError::ClockOverflow);
        }
        let report = VoxelMaterialStepReport {
            interval_start: start_time,
            generation,
            time,
            dt,
            attempts,
            transport,
            thermal,
            solid_load,
            translation,
            viscosity,
            projection,
            phase_masses,
            cumulative_phase_volume_budgets: accumulated,
        };
        self.candidate.generation = generation;
        self.candidate.time = time;
        self.candidate.pressure_available = true;
        Ok(Trial { report, expected })
    }
    fn commit_trial(
        &mut self,
        trial: Trial,
        cancelled: &mut impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<VoxelMaterialStepReport, VoxelMaterialError> {
        if cancelled(VoxelMaterialStage::BeforeCommit) {
            return Err(VoxelMaterialError::Cancelled);
        }
        Ok(self.publish(trial))
    }
    // No allocation, callback or other fallible operation follows commit.
    fn publish(&mut self, trial: Trial) -> VoxelMaterialStepReport {
        std::mem::swap(&mut self.state, &mut self.candidate);
        if let Some(workspace) = &mut self.thermal {
            workspace.commit();
        }
        self.accumulated_budgets = trial.report.cumulative_phase_volume_budgets;
        self.reference_volumes = trial.expected;
        self.report = Some(trial.report);
        trial.report
    }
    fn limited_dt(&self, requested_dt: f64) -> Result<f64, VoxelMaterialError> {
        if !requested_dt.is_finite() || requested_dt <= 0.0 {
            return Err(VoxelMaterialError::InvalidTimeStep);
        }
        let mut dt = [
            self.capillary_timestep_limit(),
            self.thermal_timestep_limit(),
            self.diffusion_timestep_limit(),
        ]
        .into_iter()
        .flatten()
        .fold(requested_dt, f64::min);
        // The accepted velocity is available even before the first
        // open-channel step. The closed transport flux and the projected
        // endpoint still pass their independent Courant checks below.
        if let Some(cut) = self.state.cut_cell_geometry() {
            let rate = cut_volume_rate(&self.state, cut, self.transport.local.is_some())?;
            if rate > 0.5 / dt {
                dt = divide(0.5, rate)?.next_down();
            }
        } else if self.momentum_transport().is_centered() {
            // A small margin accommodates changes under the projection. The
            // phase, dual mass and final velocity limits remain independent.
            let rate = regular_courant(&self.state, 1.0, true)?;
            if rate > 0.475 / dt {
                dt = divide(0.475, rate)?.next_down();
            }
        }
        Ok(dt)
    }
    /// The capillary and conduction limits cap the requested interval when
    /// enabled. At most eight disposable attempts may shorten dt further for
    /// the volume/mass Courant or stress bound. Retries start from the accepted
    /// fields, and only a successful attempt publishes state or advances time.
    pub fn step(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<VoxelMaterialStepReport, VoxelMaterialError> {
        let mut dt = self.limited_dt(requested_dt)?;
        for attempt in 1..=MAX_STEP_ATTEMPTS {
            match self.trial(dt, attempt, None, &mut cancelled) {
                Ok(trial) => return self.commit_trial(trial, &mut cancelled),
                Err(error) => {
                    let ratio = match error {
                        VoxelMaterialError::Courant { actual, limit } => Some(limit / actual),
                        VoxelMaterialError::ViscousStability { number } => Some(1.0 / number),
                        _ => None,
                    };
                    if attempt == MAX_STEP_ATTEMPTS || ratio.is_none() {
                        return Err(error);
                    }
                    dt = retry_timestep(
                        dt,
                        ratio.ok_or(VoxelMaterialError::ArithmeticFailure)?,
                        attempt,
                    )?;
                }
            }
        }
        Err(VoxelMaterialError::ArithmeticFailure)
    }
}
use super::capillarity::SurfaceTensionWorkspace;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_courant_rejection_reduces_timestep_beyond_roundoff() {
        let dt = 0.04_f64;
        let ratio = 0.5 / 0.5000000000000002;
        let first = retry_timestep(dt, ratio, 1).unwrap();
        assert_eq!(first, (dt * ratio).next_down());
        let next = retry_timestep(first, ratio, 2).unwrap();
        assert!(next <= first * (1.0 - 1e-6));
        assert!(next > first * (1.0 - 2e-6));
        assert_eq!(
            retry_timestep(next, 0.9, 3).unwrap(),
            (next * 0.9).next_down()
        );
    }
}
