use super::{
    OpenBoundaries, OpenFace, SolidFrame, allocate, boundary::face_side, capacity, check_limit,
    faces, payload,
};
use crate::periodic::PeriodicAxes;
use crate::{Axis, FluidPreset, GridGeometry, OperatorError, PressureError, SolidBox};
use std::fmt;

/// Constant SI coefficients, without particle/EOS/thermal parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialProperties {
    density: f64,
    viscosity: f64,
}

impl MaterialProperties {
    /// Numerical coefficient construction is useful for independent fixtures;
    /// it does not qualify arbitrary material pairs for the native product.
    pub fn new(density: f64, viscosity: f64) -> Result<Self, VoxelMaterialError> {
        if !density.is_normal()
            || density <= 0.0
            || !viscosity.is_finite()
            || viscosity < 0.0
            || !(viscosity / density).is_finite()
        {
            return Err(VoxelMaterialError::InvalidMaterial);
        }
        Ok(Self { density, viscosity })
    }
    pub fn density(self) -> f64 {
        self.density
    }
    pub fn viscosity(self) -> f64 {
        self.viscosity
    }
}

/// Liquid and occupied gas remain distinct, even when coefficients coincide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialPair {
    liquid: MaterialProperties,
    gas: MaterialProperties,
}

impl MaterialPair {
    pub fn new(liquid: MaterialProperties, gas: MaterialProperties) -> Self {
        Self { liquid, gas }
    }
    /// Captures the current reference rho/mu values. No preset is looked up
    /// again during stepping, and other particle properties are not applied.
    pub fn water_air() -> Self {
        let water = FluidPreset::Water.material();
        let air = FluidPreset::Air.material();
        Self {
            liquid: MaterialProperties {
                density: water.density,
                viscosity: water.viscosity,
            },
            gas: MaterialProperties {
                density: air.density,
                viscosity: air.viscosity,
            },
        }
    }
    pub fn liquid(self) -> MaterialProperties {
        self.liquid
    }
    pub fn gas(self) -> MaterialProperties {
        self.gas
    }
    pub(crate) fn density(self, f: f64) -> f64 {
        f * self.liquid.density + (1.0 - f) * self.gas.density
    }
    pub(crate) fn viscosity(self, f: f64) -> f64 {
        f * self.liquid.viscosity + (1.0 - f) * self.gas.viscosity
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum VoxelMaterialError {
    InvalidMaterial,
    InvalidMiscibleDiffusion,
    CudaPressureUnavailable(String),
    CudaPressureFailure(String),
    CudaViscosityFailure(String),
    CudaMomentumFailure(String),
    CudaTransportFailure(String),
    InvalidSurfaceTension,
    InvalidSolidBounds,
    IncompatibleSolidGeometry,
    UnsupportedCutCellPhysics,
    UnsupportedPlanarTraction,
    UnsupportedLocalTransport,
    UnsupportedIncrementalPressure,
    DisconnectedFluid,
    InvalidSolidMotion,
    InvalidMotionResponse,
    InvalidOpenFace {
        axis: Axis,
        high: bool,
    },
    OpenPressureRequired,
    InvalidThermalProperties,
    InvalidTemperature {
        cell: usize,
    },
    InvalidThermalWall {
        axis: Axis,
        high: bool,
    },
    InvalidWallContactAngle {
        axis: Axis,
        high: bool,
    },
    InvalidNoSlipWall {
        axis: Axis,
        high: bool,
    },
    UnsupportedCounts,
    LengthMismatch,
    InvalidFraction {
        cell: usize,
    },
    GeometryMismatch,
    CapacityOverflow,
    BufferLimit {
        required: usize,
        limit: usize,
    },
    AllocationFailed,
    Operator(OperatorError),
    Pressure(PressureError),
    Divergence {
        actual: f64,
        limit: f64,
    },
    Cancelled,
    ArithmeticFailure,
    InvalidTimeStep,
    UnsupportedAdaptiveModel,
    UnsupportedWallRefinement,
    InvalidRefinementPadding,
    InvalidRefinementTolerance,
    RefinementGeometry(crate::CutCellError),
    UnresolvedWallSample {
        cell: usize,
    },
    InvalidTemporalTolerance,
    TemporalToleranceExceeded {
        ratio: f64,
        dt: f64,
    },
    Courant {
        actual: f64,
        limit: f64,
    },
    Balance {
        stage: &'static str,
        actual: f64,
        budget: f64,
    },
    ViscousStability {
        number: f64,
    },
    InvalidSettings,
    ClockOverflow,
}
impl fmt::Display for VoxelMaterialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMaterial => write!(
                f,
                "material density must be positive and normal; viscosity finite and nonnegative"
            ),
            Self::InvalidMiscibleDiffusion => write!(
                f,
                "miscible diffusion requires a positive representable coefficient in m²/s and zero interfacial tension"
            ),
            Self::CudaPressureUnavailable(detail) => {
                write!(f, "CUDA pressure unavailable: {detail}")
            }
            Self::CudaTransportFailure(detail) => {
                write!(f, "CUDA cut-cell transport failed: {detail}")
            }
            Self::CudaMomentumFailure(detail) => {
                write!(f, "CUDA cut-cell momentum failed: {detail}")
            }
            Self::CudaViscosityFailure(detail) => {
                write!(f, "CUDA cut-cell viscosity failed: {detail}")
            }
            Self::CudaPressureFailure(detail) => write!(f, "CUDA pressure failed: {detail}"),
            Self::InvalidNoSlipWall { axis, high } => write!(
                f,
                "no slip requires a solid wall on {:?}{}",
                axis,
                if *high { "+" } else { "−" }
            ),
            Self::InvalidSurfaceTension => write!(
                f,
                "the interfacial tension must be finite and nonnegative in N/m"
            ),
            Self::InvalidSolidBounds => write!(
                f,
                "a cell-aligned solid box requires at least one fluid cell between it and each domain face"
            ),
            Self::IncompatibleSolidGeometry => write!(
                f,
                "the embedded geometry must match the simulation grid and is exclusive with a solid box"
            ),
            Self::UnsupportedPlanarTraction => {
                f.write_str("planar wall traction requires a fresh stationary cut-cell simulation")
            }
            Self::UnsupportedCutCellPhysics => {
                write!(f, "cut cells require a fixed body and zero surface tension")
            }
            Self::UnsupportedIncrementalPressure => write!(
                f,
                "incremental pressure requires a fixed geometry with closed or periodic boundaries"
            ),
            Self::UnsupportedLocalTransport => write!(
                f,
                "local cut-cell substeps require donor momentum, no heat transfer and no relative diffusion"
            ),
            Self::DisconnectedFluid => {
                write!(f, "the solid must leave one connected fluid region")
            }
            Self::InvalidSolidMotion => write!(
                f,
                "solid translation requires an immersed solid and periodic translation axes in a wall or periodic domain. Free translation needs positive mass and vectors confined to the enabled axes"
            ),
            Self::InvalidMotionResponse => write!(
                f,
                "the coupled fluid and solid translation response is singular or unrepresentable"
            ),
            Self::InvalidOpenFace { axis, high } => write!(
                f,
                "invalid open face {:?}{} or conflict with a periodic pair, wall temperature or contact angle",
                axis,
                if *high { "+" } else { "−" }
            ),
            Self::OpenPressureRequired => write!(
                f,
                "open Water/Air domains require at least one prescribed pressure face"
            ),
            Self::InvalidThermalProperties => write!(
                f,
                "specific heat must be positive and normal, and thermal conductivity must be finite and nonnegative"
            ),
            Self::InvalidTemperature { cell } => write!(
                f,
                "temperature at cell {cell} must be positive and normal in kelvin"
            ),
            Self::InvalidThermalWall { axis, high } => write!(
                f,
                "the {:?}{} fixed temperature requires a solid face and a positive normal value in kelvin",
                axis,
                if *high { "+" } else { "−" }
            ),
            Self::InvalidWallContactAngle { axis, high } => write!(
                f,
                "the {:?}{} contact angle must be between 0° and 180° on a solid wall with positive interfacial tension",
                axis,
                if *high { "+" } else { "−" }
            ),
            Self::UnsupportedCounts => write!(
                f,
                "two-material counts must be 4–{} per axis",
                super::MAX_VOXEL_AXIS_CELLS
            ),
            Self::LengthMismatch => write!(f, "two-material field length differs from the grid"),
            Self::InvalidFraction { cell } => write!(
                f,
                "liquid fraction at cell {cell} must be finite and in [0,1]"
            ),
            Self::GeometryMismatch => write!(f, "projection workspace geometry differs from state"),
            Self::CapacityOverflow => write!(f, "two-material capacity arithmetic overflowed"),
            Self::BufferLimit { required, limit } => write!(
                f,
                "two-material managed payload requires {required} bytes, limit {limit}"
            ),
            Self::AllocationFailed => write!(f, "two-material allocation failed"),
            Self::Operator(e) => e.fmt(f),
            Self::Pressure(e) => e.fmt(f),
            Self::Divergence { actual, limit } => {
                write!(f, "stored divergence {actual} exceeds {limit}")
            }
            Self::Cancelled => write!(f, "two-material operation cancelled before publication"),
            Self::ArithmeticFailure => write!(f, "two-material arithmetic is not representable"),
            Self::UnresolvedWallSample { cell } => write!(
                f,
                "no visible full fluid sample for wall shear at cell {cell}, refine the mesh or grid"
            ),
            Self::UnsupportedWallRefinement => f.write_str("wall refinement needs a fresh fixed cut mesh with one pure fluid, matching incoming material, and no heat or diffusion"),
            Self::InvalidRefinementPadding => f.write_str("use 2 to 256 coarse cells of padding and a cap at least as large as the initial padding"),
            Self::InvalidRefinementTolerance => f.write_str("refinement needs a positive normal finite velocity tolerance"),
            Self::RefinementGeometry(e) => write!(f,"refined cut geometry failed ({e})"),
            Self::UnsupportedAdaptiveModel => write!(
                f,
                "adaptive cut steps require a stationary cut solid and an isothermal model"
            ),
            Self::InvalidTemporalTolerance => write!(
                f,
                "all four temporal tolerances must be positive normal values in SI units"
            ),
            Self::TemporalToleranceExceeded { ratio, dt } => write!(
                f,
                "temporal discrepancy is {ratio} times the tolerance at {dt} seconds"
            ),
            Self::InvalidTimeStep => {
                write!(f, "two-material time step must be finite and positive")
            }
            Self::Courant { actual, limit } => {
                write!(f, "two-material Courant number {actual} exceeds {limit}")
            }
            Self::Balance {
                stage,
                actual,
                budget,
            } => write!(
                f,
                "two-material {stage} defect {actual} exceeds arithmetic budget {budget}"
            ),
            Self::ViscousStability { number } => write!(
                f,
                "two-material dt times stress spectral bound {number} exceeds one"
            ),
            Self::InvalidSettings => write!(
                f,
                "two-material settings must be finite with valid bounded pressure controls"
            ),
            Self::ClockOverflow => write!(
                f,
                "two-material generation/time cannot advance representably"
            ),
        }
    }
}
impl std::error::Error for VoxelMaterialError {}
impl From<OperatorError> for VoxelMaterialError {
    fn from(e: OperatorError) -> Self {
        Self::Operator(e)
    }
}
impl From<PressureError> for VoxelMaterialError {
    fn from(e: PressureError) -> Self {
        Self::Pressure(e)
    }
}

/// Authoritative numerical lattice at rest. F=0 is occupied gas, not vacuum.
/// Partial initial fractions are a numerical-fixture interface; the native
/// authoring boundary will admit only exact Water/Air binary conversion.
pub struct VoxelMaterialState {
    pub(crate) grid: GridGeometry,
    pub(crate) periodic: PeriodicAxes,
    solid: Option<crate::solid_mask::OccupiedSolid>,
    pub(crate) frame: Option<SolidFrame>,
    pub(crate) open: OpenBoundaries,
    // Artificial coarse/fine interfaces are internal, prescribed-flux
    // boundaries. Each marked axis has two such planes and a pure phase.
    pub(super) interface_phase: [Option<f64>; 3],
    pub(super) planar_wall_traction: bool,
    pub(crate) no_slip_walls: super::NoSlipWalls,
    pub(crate) materials: MaterialPair,
    pub(crate) liquid_fraction: Vec<f64>,
    pub(crate) velocity: [Vec<f64>; 3],
    pub(crate) pressure: Vec<f64>,
    pub(crate) pressure_available: bool,
    pub(crate) generation: u64,
    pub(crate) time: f64,
    allocated_bytes: usize,
}
impl VoxelMaterialState {
    pub fn new(
        grid: GridGeometry,
        materials: MaterialPair,
        liquid_fraction: &[f64],
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_periodic_axes(grid, materials, liquid_fraction, [false; 3], limit)
    }

    /// Create a rest state with matched periodic pairs on the selected X/Y/Z axes.
    pub fn new_with_periodic_axes(
        grid: GridGeometry,
        materials: MaterialPair,
        liquid_fraction: &[f64],
        periodic_axes: [bool; 3],
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        Self::new_with_solid(grid, materials, liquid_fraction, periodic_axes, None, limit)
    }

    pub(crate) fn new_with_solid(
        grid: GridGeometry,
        materials: MaterialPair,
        liquid_fraction: &[f64],
        periodic_axes: [bool; 3],
        solid: Option<crate::solid_mask::OccupiedSolid>,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        if !super::supports_counts(&grid) {
            return Err(VoxelMaterialError::UnsupportedCounts);
        }
        if liquid_fraction.len() != grid.cell_len() {
            return Err(VoxelMaterialError::LengthMismatch);
        }
        match solid.as_ref() {
            Some(crate::solid_mask::OccupiedSolid::Box(solid))
                if !solid.fits(&grid, periodic_axes) =>
            {
                return Err(VoxelMaterialError::InvalidSolidBounds);
            }
            Some(crate::solid_mask::OccupiedSolid::Cut(solid)) if solid.geometry() != &grid => {
                return Err(VoxelMaterialError::IncompatibleSolidGeometry);
            }
            Some(crate::solid_mask::OccupiedSolid::Mask(solid)) if solid.geometry() != &grid => {
                return Err(VoxelMaterialError::IncompatibleSolidGeometry);
            }
            _ => {}
        }
        for (cell, &f) in liquid_fraction.iter().enumerate() {
            if !f.is_finite() || !(0.0..=1.0).contains(&f) {
                return Err(VoxelMaterialError::InvalidFraction { cell });
            }
            let rho = materials.density(f);
            if !rho.is_normal() || !(rho * grid.cell_volume()).is_normal() {
                return Err(VoxelMaterialError::ArithmeticFailure);
            }
        }
        check_limit(payload(2, 1, &grid)?, limit)?;
        let mut fractions = allocate(grid.cell_len())?;
        fractions.copy_from_slice(liquid_fraction);
        if let Some(solid) = &solid {
            solid
                .view()
                .for_each_cell(|p| fractions[grid.cell_unchecked(p)] = 0.0);
        }
        let pressure = allocate(grid.cell_len())?;
        let velocity = faces(&grid)?;
        let allocated_bytes = capacity([&fractions, &pressure].into_iter().chain(velocity.iter()))?;
        check_limit(allocated_bytes, limit)?;
        Ok(Self {
            grid,
            periodic: PeriodicAxes(periodic_axes),
            solid,
            frame: None,
            open: OpenBoundaries::default(),
            interface_phase: [None; 3],
            planar_wall_traction: false,
            no_slip_walls: super::NoSlipWalls::default(),
            materials,
            liquid_fraction: fractions,
            velocity,
            pressure,
            pressure_available: false,
            generation: 0,
            time: 0.0,
            allocated_bytes,
        })
    }
    pub fn geometry(&self) -> &GridGeometry {
        &self.grid
    }
    pub fn periodic_axes(&self) -> [bool; 3] {
        self.periodic.0
    }
    pub fn solid_box(&self) -> Option<SolidBox> {
        match self.solid() {
            Some(crate::solid_mask::SolidView::Box(solid)) => Some(solid),
            _ => None,
        }
    }
    /// Occupied geometry from the mask constructor, if any.
    pub fn solid_mask(&self) -> Option<&crate::SolidMask> {
        match self.solid() {
            Some(crate::solid_mask::SolidView::Mask(solid)) => Some(solid),
            _ => None,
        }
    }
    /// Immutable fluid volumes, apertures and wall quadrature for a cut-cell run.
    pub fn cut_cell_geometry(&self) -> Option<&crate::CutCellGeometry> {
        match self.solid() {
            Some(crate::solid_mask::SolidView::Cut(geometry)) => Some(geometry),
            _ => None,
        }
    }
    /// Whether the solver attempts planar reconstruction on supported cut patches.
    pub fn uses_planar_wall_traction(&self) -> bool {
        self.planar_wall_traction
    }
    /// Caller has already excluded dry cells.
    pub(crate) fn wet_volume(&self, cell: usize) -> f64 {
        self.cut_cell_geometry()
            .map_or(self.grid.cell_volume(), |g| g.fluid_volumes()[cell])
    }
    pub(crate) fn solid(&self) -> Option<crate::solid_mask::SolidView<'_>> {
        self.solid
            .as_ref()
            .map(crate::solid_mask::OccupiedSolid::view)
    }
    pub fn solid_frame(&self) -> Option<SolidFrame> {
        self.frame
    }
    /// Axes whose two end planes receive fluxes from a coarser grid.
    pub fn refinement_axes(&self) -> [bool; 3] {
        self.interface_phase.map(|value| value.is_some())
    }
    pub fn open_boundaries(&self) -> OpenBoundaries {
        self.open
    }
    pub fn no_slip_walls(&self) -> super::NoSlipWalls {
        self.no_slip_walls
    }
    pub(crate) fn open_face(&self, axis: Axis, p: [usize; 3]) -> Option<OpenFace> {
        let d = axis.index();
        face_side(p[d], self.grid.counts()[d]).and_then(|side| self.open.0[d][side])
    }
    pub(crate) fn solid_cell(&self, p: [usize; 3]) -> bool {
        self.solid().is_some_and(|solid| solid.contains_cell(p))
    }
    pub(crate) fn solid_index(&self, cell: usize) -> bool {
        self.solid()
            .is_some_and(|solid| solid.contains_index(&self.grid, cell))
    }
    pub(crate) fn face_active(&self, axis: Axis, p: [usize; 3]) -> bool {
        self.interior_face(axis, p)
            || self
                .open_face(axis, p)
                .is_some_and(|face| face.pressure().is_some())
    }
    pub(crate) fn interior_face(&self, axis: Axis, p: [usize; 3]) -> bool {
        let d = axis.index();
        self.periodic.active_face(d, p[d], self.grid.counts()[d])
            && !self.solid().is_some_and(|solid| solid.blocks_face(axis, p))
    }
    pub fn materials(&self) -> MaterialPair {
        self.materials
    }
    pub fn liquid_fraction(&self) -> &[f64] {
        &self.liquid_fraction
    }
    /// Face velocity relative to the numerical grid. In a translating run,
    /// add the corresponding `solid_frame` velocity for inertial values.
    pub fn velocity(&self, axis: Axis) -> &[f64] {
        &self.velocity[axis.index()]
    }
    /// Pressure in Pa from the most recent accepted interval. For sealed
    /// domains use pressure differences or account for the simulation's
    /// [reference cell](super::VoxelMaterialSimulation::pressure_reference_cell).
    pub fn pressure(&self) -> Option<&[f64]> {
        self.pressure_available.then_some(&self.pressure)
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn time(&self) -> f64 {
        self.time
    }
    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }
    pub fn density(&self, cell: usize) -> Option<f64> {
        self.liquid_fraction
            .get(cell)
            .filter(|_| !self.solid_index(cell))
            .map(|&f| self.materials.density(f))
    }
}
