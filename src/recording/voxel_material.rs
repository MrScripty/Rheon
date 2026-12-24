//! Exact inspection publications for the filled two-material MAC method.
//! These fields are neither binary authoring IDs nor an integrator checkpoint.
pub(super) mod cut;
use super::*;
use crate::{
    Axis, CutCellGeometry, PressureSettings, SolidBox, SolidMask,
    periodic::lower_plane,
    solid_mask::SolidView,
    voxel_material::{
        BinaryDiffusion, ForceTorque, GeometricTank, Inflow, MaterialPair, MaterialProperties,
        MomentumTransport, NoSlipWalls, OpenBoundaries, OpenExchange, OpenFace, OpenHeat,
        PhaseTransport, PressureBackend, SolidFrame, SolidLoad, SolidMotion, ThermalConfig,
        TranslationReport, VoxelConstituents, VoxelMaterialConfig, VoxelMaterialError,
        VoxelMaterialSimulation, VoxelMaterialStepReport, WallContactAngles,
    },
};
pub use cut::{
    decode_voxel_cut_mesh, voxel_cut_mesh_bytes, voxel_cut_mesh_len, voxel_cut_mesh_sha256,
    voxel_material_publication_bytes_with_cut_cells,
};

pub const VOXEL_MATERIAL_SOLVER: &str =
    "rheon-voxel-two-material-mac-v1/matched-donor-strain-jacobi-v1";
pub const VOXEL_MATERIAL_PERIODIC_SOLVER: &str =
    "rheon-voxel-two-material-mac-v2/matched-donor-strain-jacobi-v1";
pub const VOXEL_MATERIAL_CAPILLARY_SOLVER: &str =
    "rheon-voxel-two-material-mac-v3/matched-donor-strain-jacobi-csf-v1";
pub const VOXEL_MATERIAL_WETTING_SOLVER: &str =
    "rheon-voxel-two-material-mac-v4/matched-donor-strain-jacobi-csf-wetting-v1";
pub const VOXEL_MATERIAL_THERMAL_SOLVER: &str =
    "rheon-voxel-two-material-mac-v5/matched-donor-strain-jacobi-thermal-v1";
pub const VOXEL_MATERIAL_SOLID_SOLVER: &str =
    "rheon-voxel-two-material-mac-v6/matched-donor-strain-jacobi-solid-box-v1";
pub const VOXEL_MATERIAL_OPEN_SOLVER: &str =
    "rheon-voxel-two-material-mac-v7/matched-donor-strain-jacobi-open-faces-v1";
pub const VOXEL_MATERIAL_MOVING_SOLVER: &str =
    "rheon-voxel-two-material-mac-v8/matched-donor-strain-jacobi-translation-v1";
pub const VOXEL_MATERIAL_TWO_LIQUID_SOLVER: &str =
    "rheon-voxel-two-material-mac-v9/matched-donor-strain-jacobi-binary-liquids-v1";
pub const VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER: &str =
    "rheon-voxel-two-material-mac-v10/matched-donor-strain-cuda-jacobi-pcg-v1";
pub const VOXEL_MATERIAL_SOLID_MASK_SOLVER: &str =
    "rheon-voxel-two-material-mac-v11/matched-donor-strain-solid-mask-v1";
pub const VOXEL_MATERIAL_NO_SLIP_SOLVER: &str =
    "rheon-voxel-two-material-mac-v12/matched-donor-strain-no-slip-walls-v1";
pub const VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER: &str =
    "rheon-voxel-two-material-mac-v13/limited-linear-momentum-strain-v1";
pub const VOXEL_MATERIAL_SPANNING_BOX_SOLVER: &str =
    "rheon-voxel-two-material-mac-v14/periodic-spanning-box-v1";
pub const VOXEL_MATERIAL_MULTIGRID_SOLVER: &str =
    "rheon-voxel-two-material-mac-v15/cpu-multigrid-pcg-v1";
pub const VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER: &str =
    "rheon-voxel-two-material-mac-v16/cuda-multigrid-pcg-v1";
pub const VOXEL_MATERIAL_CUT_CELL_SOLVER: &str =
    "rheon-voxel-two-material-mac-v17/conservative-cut-cells-v1";
pub const VOXEL_MATERIAL_INCREMENTAL_SOLVER: &str =
    "rheon-voxel-two-material-mac-v20/incremental-pressure-ssprk3-v1";
pub const VOXEL_MATERIAL_CENTERED_SOLVER: &str =
    "rheon-voxel-two-material-mac-v18/centered-ssprk3-v1";
pub const VOXEL_MATERIAL_CENTERED_CUT_SOLVER: &str =
    "rheon-voxel-two-material-mac-v19/centered-ssprk3-cut-cells-v1";
pub const VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER: &str =
    "rheon-voxel-two-material-mac-v21/incremental-pressure-ssprk3-cut-cells-v1";
/// Geometric phase flux with local interface momentum updates on a Cartesian grid.
pub const VOXEL_MATERIAL_PLIC_SOLVER: &str =
    "rheon-voxel-two-material-mac-v22/plic-interface-substeps-v1";
/// Geometric phase flux and a fixed embedded solid reconstructed from one shell.
pub const VOXEL_MATERIAL_PLIC_CUT_SOLVER: &str =
    "rheon-voxel-two-material-mac-v23/plic-interface-substeps-cut-cells-v1";
const PLIC_PREFIX: &str = "RVM22:";
const PLIC_CUT_PREFIX: &str = "RVM23:";
const INCREMENTAL_CUT_PREFIX: &str = "RVM21:";
const PREFIX: &str = "RVM1:";
const PERIODIC_PREFIX: &str = "RVM2:";
const CAPILLARY_PREFIX: &str = "RVM3:";
const WETTING_PREFIX: &str = "RVM4:";
const THERMAL_PREFIX: &str = "RVM5:";
const SOLID_PREFIX: &str = "RVM6:";
const OPEN_PREFIX: &str = "RVM7:";
const MOVING_PREFIX: &str = "RVM8:";
const TWO_LIQUID_PREFIX: &str = "RVM9:";
const CUDA_PRESSURE_PREFIX: &str = "RVM10:";
const SOLID_MASK_PREFIX: &str = "RVM11:";
const NO_SLIP_PREFIX: &str = "RVM12:";
const LIMITED_MOMENTUM_PREFIX: &str = "RVM13:";
const SPANNING_BOX_PREFIX: &str = "RVM14:";
const MULTIGRID_PREFIX: &str = "RVM15:";
const CUDA_MULTIGRID_PREFIX: &str = "RVM16:";
const CUT_PREFIX: &str = "RVM17:";
const INCREMENTAL_PREFIX: &str = "RVM20:";
const CENTERED_PREFIX: &str = "RVM18:";
const CENTERED_CUT_PREFIX: &str = "RVM19:";

// The three-bit transport code is shared by the configuration and the
// publication. Tags 0..=3 always imply donor-cell phase transport.
const PLIC_TAG: u8 = 4;
fn transport_tag(phase: PhaseTransport, momentum: MomentumTransport) -> u8 {
    if phase == PhaseTransport::PlicWithInterfaceSubsteps {
        return PLIC_TAG;
    }
    match momentum {
        MomentumTransport::DonorCell => 0,
        MomentumTransport::LimitedLinear => 1,
        MomentumTransport::Centered => 2,
        MomentumTransport::Incremental => 3,
    }
}
const SEALED_BYTES: usize = 128;
const PERIODIC_BYTES: usize = SEALED_BYTES + 1;
const CAPILLARY_BYTES: usize = PERIODIC_BYTES + 8;
const WETTING_BYTES: usize = CAPILLARY_BYTES + 6 * 8;
const THERMAL_BYTES: usize = WETTING_BYTES + 10 * 8;
const SOLID_BYTES: usize = THERMAL_BYTES + 6;
const OPEN_FACE_BYTES: usize = 1 + 3 * 8;
const OPEN_BYTES: usize = SOLID_BYTES + 6 * OPEN_FACE_BYTES;
const MOTION_BYTES: usize = 2 + 7 * 8;
const MOVING_BYTES: usize = SOLID_BYTES + MOTION_BYTES;
const TWO_LIQUID_MOTION_END: usize = OPEN_BYTES + MOTION_BYTES;
const TWO_LIQUID_BYTES: usize = TWO_LIQUID_MOTION_END + 9;
const SOLID_MASK_BYTES: usize = TWO_LIQUID_BYTES + 1 + 32;
const MASK_AND_WALL_BYTES: usize = SOLID_MASK_BYTES + 2;
const SPANNING_BOX_BYTES: usize = MASK_AND_WALL_BYTES + 1;
const MULTIGRID_BYTES: usize = SPANNING_BOX_BYTES + 1;
const CUT_BYTES: usize = MULTIGRID_BYTES + 32 + 1;
/// Any profile may end with the high bytes of its six solid box planes. The
/// suffix appears only when a plane exceeds 255, so earlier archives keep
/// their exact encoding and earlier readers reject the longer text.
const WIDE_BOX_BYTES: usize = 6;
const SOLID_OCCUPANCY: &str = "solid_occupancy";
const SOLID_BITS: &str = "cell_center occupancy bits; Cartesian XYZ; x-fast; low bit first";
const SOLID_STAGE: &str = "constructor_geometry";
const CELL: &str = "cell_center; offset [0.5,0.5,0.5]; Cartesian XYZ; x-fast";
const FACE: [&str; 3] = [
    "x_face; offset [0,0.5,0.5]; Cartesian XYZ; x-fast",
    "y_face; offset [0.5,0,0.5]; Cartesian XYZ; x-fast",
    "z_face; offset [0.5,0.5,0]; Cartesian XYZ; x-fast",
];
const PRESSURE: &str = "accepted_interval_projection; cell0 gauge=0; not endpoint pressure";
const OPEN_PRESSURE: &str = "accepted_interval_projection; prescribed outer face pressure";
const MULTIGRID_PRESSURE: &str =
    "accepted_interval_projection; first minimum-density fluid cell gauge=0";

fn pressure_stage(open: bool, backend: PressureBackend) -> &'static str {
    if open {
        OPEN_PRESSURE
    } else if backend.is_multigrid() {
        MULTIGRID_PRESSURE
    } else {
        PRESSURE
    }
}
const VELOCITY: [&str; 3] = ["velocity_x", "velocity_y", "velocity_z"];
const SOLID_LOAD: &str = "Cartesian XYZ; pressure then viscosity; moment about the solid center";
const LOAD_STAGE: &str = "accepted_interval_solid_load";
const OPEN_STAGE: &str = "accepted_interval_open_transport";
const OPEN_TRANSFER: &str = "in then out per face; X-low, X-high, Y-low, Y-high, Z-low, Z-high";
const WORLD_VECTOR: &str = "Cartesian XYZ; laboratory frame";
const TRANSLATION_STAGE: &str = "accepted_interval_solid_translation";

/// Captured coefficients and initial-input identity. Version one fixes filled
/// occupancy, shared incompressible velocity, closed free-slip walls, no surface
/// tension and matched-donor/strain/Jacobi evolution. Gas occupies `1-F`.
#[derive(Debug, Clone, Copy)]
pub struct VoxelMaterialMetadata {
    pub materials: MaterialPair,
    pub config: VoxelMaterialConfig,
    pub initial_input_sha256: [u8; 32],
    pub periodic_axes: [bool; 3],
    pub surface_tension_n_m: f64,
    pub constituents: VoxelConstituents,
    pub pressure_backend: PressureBackend,
    pub wall_contact_angles: WallContactAngles,
    pub no_slip_walls: NoSlipWalls,
    /// RVM22 and RVM23 retain geometric interface transport. RVM1–21 use donor cells.
    pub phase_transport: PhaseTransport,
    pub momentum_transport: MomentumTransport,
    pub thermal: Option<ThermalConfig>,
    pub solid_box: Option<SolidBox>,
    pub solid_mask_sha256: Option<[u8; 32]>,
    /// RVM17, RVM19, RVM21 and RVM23 bind the source mesh in every publication.
    pub cut_mesh_sha256: Option<[u8; 32]>,
    pub local_transport: bool,
    pub cuda_viscosity: bool,
    pub cuda_momentum: bool,
    pub open_boundaries: OpenBoundaries,
    pub solid_motion: SolidMotion,
}
impl VoxelMaterialMetadata {
    /// Maximum captured host solver budget, independent of the archive's
    /// database and per-publication limits.
    pub const MAX_NUMERICAL_BYTES: usize = 1280 * 1024 * 1024;

    /// Maximum reconstruction scratch and retained geometry charge, separate
    /// from published fields and the independently capped source mesh.
    pub const MAX_CUT_GEOMETRY_BYTES: usize = Self::MAX_NUMERICAL_BYTES;

    pub fn fraction_field(&self) -> &'static str {
        fraction_field(self.constituents)
    }

    // Mask and cut headers carry only a digest. Charge their wall storage
    // when the selected publication has supplied the verified geometry.
    fn with_transport_payload(
        &self,
        minimum: usize,
        grid: &GridGeometry,
        mask: Option<&SolidMask>,
        cut: Option<&CutCellGeometry>,
    ) -> Result<usize, VoxelMaterialError> {
        let extra = if self.phase_transport == PhaseTransport::PlicWithInterfaceSubsteps
            && self.cut_mesh_sha256.is_some() == cut.is_some()
            && self.solid_mask_sha256.is_some() == mask.is_some()
        {
            GeometricTank::interface_substeps_geometry_payload(
                grid,
                self.periodic_axes,
                self.open_boundaries,
                self.solid_box,
                mask,
                cut,
            )?
        } else {
            self.momentum_transport.additional_payload(grid)?
        };
        minimum
            .checked_add(extra)
            .ok_or(VoxelMaterialError::CapacityOverflow)
    }

    fn validate(&self, grid: &GridGeometry) -> Result<(), RecordingError> {
        if !crate::voxel_material::supports_counts(grid) {
            return Err(RecordingError::Unsupported("voxel recording profile"));
        }
        let cut = self.cut_mesh_sha256.is_some();
        if self.phase_transport == PhaseTransport::PlicWithInterfaceSubsteps
            && (self.momentum_transport != MomentumTransport::DonorCell
                || self.thermal.is_some()
                || self.constituents.miscible_diffusivity().is_some()
                || self.local_transport
                || self.cuda_viscosity
                || self.cuda_momentum)
        {
            return Err(RecordingError::Invalid("voxel PLIC model"));
        }
        if self.momentum_transport == MomentumTransport::Incremental
            && (self.solid_motion != SolidMotion::Fixed || !self.open_boundaries.is_empty())
        {
            return Err(RecordingError::Invalid("incremental pressure geometry"));
        }
        if (cut
            && (self.solid_box.is_some()
                || self.solid_mask_sha256.is_some()
                || self.solid_motion != SolidMotion::Fixed
                || self.surface_tension_n_m != 0.0))
            || (!cut && (self.cuda_viscosity || self.local_transport))
            || (self.cuda_momentum
                && (!self.cuda_viscosity
                    || (!self.local_transport
                        && !matches!(
                            self.momentum_transport,
                            MomentumTransport::Centered | MomentumTransport::Incremental
                        ))))
            || (self.local_transport
                && (self.thermal.is_some()
                    || self.constituents.miscible_diffusivity().is_some()
                    || self.momentum_transport != MomentumTransport::DonorCell))
        {
            return Err(RecordingError::Invalid("voxel cut geometry or model"));
        }
        let config = self.config;
        let minimum = VoxelMaterialSimulation::minimum_payload_with_backend(
            grid,
            self.surface_tension_n_m,
            self.thermal.is_some(),
            self.solid_motion,
            self.pressure_backend,
        )
        .map_err(|_| RecordingError::Invalid("voxel physical settings"))?;
        self.wall_contact_angles
            .validate(self.periodic_axes, self.surface_tension_n_m)
            .map_err(|_| RecordingError::Invalid("voxel wall contact angles"))?;
        self.no_slip_walls
            .validate(self.periodic_axes, self.open_boundaries)
            .map_err(|_| RecordingError::Invalid("voxel no-slip wall faces"))?;
        if let Some(value) = self.constituents.miscible_diffusivity() {
            BinaryDiffusion::new(grid, value, self.surface_tension_n_m)
                .map_err(|_| RecordingError::Invalid("voxel miscible diffusivity"))?;
        }
        if let Some(thermal) = self.thermal {
            thermal
                .validate(self.periodic_axes)
                .map_err(|_| RecordingError::Invalid("voxel thermal settings"))?;
        }
        self.open_boundaries
            .validate(self.periodic_axes)
            .and_then(|()| {
                self.open_boundaries
                    .validate_wall_settings(self.wall_contact_angles, self.thermal)
            })
            .map_err(|_| RecordingError::Invalid("voxel open boundaries"))?;
        let solid = self.solid_box.is_some() || self.solid_mask_sha256.is_some() || cut;
        if self.phase_transport == PhaseTransport::PlicWithInterfaceSubsteps {
            // RVM22 records both the body frame and the transverse openings.
            // The validated openings cannot lie on a periodic motion axis.
            self.solid_motion
                .validate_in_frame(solid, self.periodic_axes)
        } else {
            self.solid_motion
                .validate(solid, self.periodic_axes, !self.open_boundaries.is_empty())
        }
        .map_err(|_| RecordingError::Invalid("voxel solid motion"))?;
        if !config.gravity.iter().all(|v| v.is_finite())
            || ![
                config.pressure.relative_residual,
                config.pressure.absolute_residual,
                config.pressure.divergence_limit,
            ]
            .iter()
            .all(|v| v.is_normal() && *v > 0.0)
            || !(1..=20_000).contains(&config.pressure.max_iterations)
            || config.memory_limit < minimum
            || config.memory_limit > Self::MAX_NUMERICAL_BYTES
        {
            return Err(RecordingError::Unsupported("voxel recording profile"));
        }
        // Only scan wall cells after the base solver fits the declared budget.
        let total = self
            .with_transport_payload(minimum, grid, None, None)
            .map_err(|_| RecordingError::Invalid("voxel physical settings"))?;
        if config.memory_limit < total {
            return Err(RecordingError::Unsupported("voxel recording profile"));
        }
        Ok(())
    }
    fn encode(self) -> String {
        let p = self.materials;
        let c = self.config;
        let values = [
            p.liquid().density(),
            p.liquid().viscosity(),
            p.gas().density(),
            p.gas().viscosity(),
            c.gravity[0],
            c.gravity[1],
            c.gravity[2],
            c.pressure.relative_residual,
            c.pressure.absolute_residual,
            c.pressure.divergence_limit,
        ];
        let mut bytes = [0u8; CUT_BYTES];
        for (chunk, value) in bytes[..80].as_chunks_mut::<8>().0.iter_mut().zip(values) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        bytes[80..88].copy_from_slice(&(c.pressure.max_iterations as u64).to_le_bytes());
        bytes[88..96].copy_from_slice(&(c.memory_limit as u64).to_le_bytes());
        bytes[96..128].copy_from_slice(&self.initial_input_sha256);
        let mask = self
            .periodic_axes
            .into_iter()
            .enumerate()
            .fold(0, |mask, (d, wraps)| mask | (u8::from(wraps) << d));
        bytes[128] = mask;
        bytes[PERIODIC_BYTES..CAPILLARY_BYTES]
            .copy_from_slice(&self.surface_tension_n_m.to_le_bytes());
        for (chunk, angle) in bytes[CAPILLARY_BYTES..WETTING_BYTES]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(self.wall_contact_angles.0.into_iter().flatten())
        {
            chunk.copy_from_slice(&angle.unwrap_or(0.0).to_le_bytes());
        }
        if let Some(thermal) = self.thermal {
            let values = thermal
                .specific_heat_j_kg_k
                .into_iter()
                .chain(thermal.conductivity_w_m_k)
                .chain(
                    thermal
                        .wall_temperature_kelvin
                        .into_iter()
                        .flatten()
                        .map(|t| t.unwrap_or(0.0)),
                );
            for (chunk, value) in bytes[WETTING_BYTES..THERMAL_BYTES]
                .as_chunks_mut::<8>()
                .0
                .iter_mut()
                .zip(values)
            {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
        }
        let span = self.solid_box.and_then(SolidBox::spanning_axis);
        let mut high = [0u8; WIDE_BOX_BYTES];
        if let Some(solid) = self.solid_box {
            let (lo, mut hi) = solid.bounds();
            if let Some(axis) = span {
                // A pair of zeros encodes the two periodic planes.
                hi[axis.index()] = 0;
            }
            for ((byte, high), index) in bytes[THERMAL_BYTES..SOLID_BYTES]
                .iter_mut()
                .zip(&mut high)
                .zip(lo.into_iter().chain(hi))
            {
                let plane = u16::try_from(index).expect("box planes lie on a supported axis");
                [*byte, *high] = plane.to_le_bytes();
            }
        }
        if !self.open_boundaries.is_empty() {
            for (slot, face) in bytes[SOLID_BYTES..OPEN_BYTES]
                .as_chunks_mut::<OPEN_FACE_BYTES>()
                .0
                .iter_mut()
                .zip(self.open_boundaries.0.into_iter().flatten())
            {
                let Some(face) = face else {
                    continue;
                };
                let (kind, value, inflow) = match face {
                    OpenFace::VelocityInlet { speed_m_s, inflow } => (1, speed_m_s, inflow),
                    OpenFace::Pressure {
                        pressure_pa,
                        inflow,
                    } => (2, pressure_pa, inflow),
                };
                slot[0] = kind;
                for (chunk, value) in slot[1..].as_chunks_mut::<8>().0.iter_mut().zip([
                    value,
                    inflow.liquid_fraction,
                    inflow.temperature_kelvin,
                ]) {
                    chunk.copy_from_slice(&value.to_le_bytes());
                }
            }
        }
        let cuda = self.pressure_backend.is_cuda();
        let multigrid = self.pressure_backend.is_multigrid();
        let no_slip = !self.no_slip_walls.is_empty();
        let plic = self.phase_transport == PhaseTransport::PlicWithInterfaceSubsteps;
        let transport = transport_tag(self.phase_transport, self.momentum_transport);
        let limited = self.momentum_transport == MomentumTransport::LimitedLinear;
        let incremental = self.momentum_transport == MomentumTransport::Incremental;
        let centered = incremental || self.momentum_transport == MomentumTransport::Centered;
        let (prefix, length) = if self.cut_mesh_sha256.is_some()
            || plic
            || span.is_some()
            || limited
            || centered
            || no_slip
            || self.solid_mask_sha256.is_some()
            || cuda
            || multigrid
            || self.constituents != VoxelConstituents::LiquidGas
        {
            if self.solid_motion != SolidMotion::Fixed {
                encode_motion(
                    &mut bytes[OPEN_BYTES..TWO_LIQUID_MOTION_END],
                    self.solid_motion,
                );
            }
            if let Some(diffusivity) = self.constituents.miscible_diffusivity() {
                bytes[TWO_LIQUID_MOTION_END] = 2;
                bytes[TWO_LIQUID_MOTION_END + 1..TWO_LIQUID_BYTES]
                    .copy_from_slice(&diffusivity.to_le_bytes());
            } else if self.constituents == VoxelConstituents::ImmiscibleLiquids {
                bytes[TWO_LIQUID_MOTION_END] = 1;
            }
            bytes[TWO_LIQUID_BYTES] = match self.pressure_backend {
                PressureBackend::Cpu => 0,
                PressureBackend::Cuda => 1,
                PressureBackend::Multigrid => 2,
                PressureBackend::CudaMultigrid => 3,
            };
            if let Some(sha256) = self.solid_mask_sha256 {
                bytes[TWO_LIQUID_BYTES + 1..SOLID_MASK_BYTES].copy_from_slice(&sha256);
            }
            if self.cut_mesh_sha256.is_some()
                || plic
                || multigrid
                || span.is_some()
                || limited
                || centered
                || no_slip
            {
                bytes[SOLID_MASK_BYTES] = u8::from(self.solid_mask_sha256.is_some());
                bytes[SOLID_MASK_BYTES + 1] = self
                    .no_slip_walls
                    .0
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .fold(0, |bits, (i, enabled)| bits | (u8::from(enabled) << i));
                if let Some(digest) = self.cut_mesh_sha256 {
                    bytes[MASK_AND_WALL_BYTES] = transport;
                    bytes[MULTIGRID_BYTES..CUT_BYTES - 1].copy_from_slice(&digest);
                    bytes[CUT_BYTES - 1] = cut::flags(
                        self.local_transport,
                        self.cuda_viscosity,
                        self.cuda_momentum,
                    );
                    (
                        if plic {
                            PLIC_CUT_PREFIX
                        } else if incremental {
                            INCREMENTAL_CUT_PREFIX
                        } else if centered {
                            CENTERED_CUT_PREFIX
                        } else {
                            CUT_PREFIX
                        },
                        CUT_BYTES,
                    )
                } else if multigrid || centered || plic {
                    bytes[MASK_AND_WALL_BYTES] = transport;
                    bytes[SPANNING_BOX_BYTES] = u8::from(span.is_some());
                    let prefix = if plic {
                        PLIC_PREFIX
                    } else if incremental {
                        INCREMENTAL_PREFIX
                    } else if centered {
                        CENTERED_PREFIX
                    } else if cuda {
                        CUDA_MULTIGRID_PREFIX
                    } else {
                        MULTIGRID_PREFIX
                    };
                    (prefix, MULTIGRID_BYTES)
                } else if span.is_some() {
                    bytes[MASK_AND_WALL_BYTES] = transport;
                    (SPANNING_BOX_PREFIX, SPANNING_BOX_BYTES)
                } else if limited {
                    (LIMITED_MOMENTUM_PREFIX, MASK_AND_WALL_BYTES)
                } else {
                    (NO_SLIP_PREFIX, MASK_AND_WALL_BYTES)
                }
            } else if self.solid_mask_sha256.is_some() {
                (SOLID_MASK_PREFIX, SOLID_MASK_BYTES)
            } else if cuda {
                (CUDA_PRESSURE_PREFIX, TWO_LIQUID_BYTES)
            } else {
                (TWO_LIQUID_PREFIX, TWO_LIQUID_BYTES)
            }
        } else if self.solid_motion != SolidMotion::Fixed {
            encode_motion(&mut bytes[SOLID_BYTES..MOVING_BYTES], self.solid_motion);
            (MOVING_PREFIX, MOVING_BYTES)
        } else if !self.open_boundaries.is_empty() {
            (OPEN_PREFIX, OPEN_BYTES)
        } else if self.solid_box.is_some() {
            (SOLID_PREFIX, SOLID_BYTES)
        } else if self.thermal.is_some() {
            (THERMAL_PREFIX, THERMAL_BYTES)
        } else if !self.wall_contact_angles.is_empty() {
            (WETTING_PREFIX, WETTING_BYTES)
        } else if self.surface_tension_n_m > 0.0 {
            (CAPILLARY_PREFIX, CAPILLARY_BYTES)
        } else if mask == 0 {
            (PREFIX, SEALED_BYTES)
        } else {
            (PERIODIC_PREFIX, PERIODIC_BYTES)
        };
        let suffix: &[u8] = if high == [0; WIDE_BOX_BYTES] {
            &[]
        } else {
            &high
        };
        let mut out = String::with_capacity(prefix.len() + (length + suffix.len()) * 2);
        out.push_str(prefix);
        for byte in bytes[..length].iter().chain(suffix) {
            use std::fmt::Write;
            write!(&mut out, "{byte:02x}").unwrap();
        }
        out
    }
    fn decode(run: &RecordingRun, grid: &GridGeometry) -> Result<Self, RecordingError> {
        let (prefix, length) = match run.solver.as_str() {
            VOXEL_MATERIAL_SOLVER => (PREFIX, SEALED_BYTES),
            VOXEL_MATERIAL_PERIODIC_SOLVER => (PERIODIC_PREFIX, PERIODIC_BYTES),
            VOXEL_MATERIAL_CAPILLARY_SOLVER => (CAPILLARY_PREFIX, CAPILLARY_BYTES),
            VOXEL_MATERIAL_WETTING_SOLVER => (WETTING_PREFIX, WETTING_BYTES),
            VOXEL_MATERIAL_THERMAL_SOLVER => (THERMAL_PREFIX, THERMAL_BYTES),
            VOXEL_MATERIAL_SOLID_SOLVER => (SOLID_PREFIX, SOLID_BYTES),
            VOXEL_MATERIAL_OPEN_SOLVER => (OPEN_PREFIX, OPEN_BYTES),
            VOXEL_MATERIAL_MOVING_SOLVER => (MOVING_PREFIX, MOVING_BYTES),
            VOXEL_MATERIAL_TWO_LIQUID_SOLVER => (TWO_LIQUID_PREFIX, TWO_LIQUID_BYTES),
            VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER => (CUDA_PRESSURE_PREFIX, TWO_LIQUID_BYTES),
            VOXEL_MATERIAL_SOLID_MASK_SOLVER => (SOLID_MASK_PREFIX, SOLID_MASK_BYTES),
            VOXEL_MATERIAL_NO_SLIP_SOLVER => (NO_SLIP_PREFIX, MASK_AND_WALL_BYTES),
            VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER => {
                (LIMITED_MOMENTUM_PREFIX, MASK_AND_WALL_BYTES)
            }
            VOXEL_MATERIAL_SPANNING_BOX_SOLVER => (SPANNING_BOX_PREFIX, SPANNING_BOX_BYTES),
            VOXEL_MATERIAL_MULTIGRID_SOLVER => (MULTIGRID_PREFIX, MULTIGRID_BYTES),
            VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER => (CUDA_MULTIGRID_PREFIX, MULTIGRID_BYTES),
            VOXEL_MATERIAL_CUT_CELL_SOLVER => (CUT_PREFIX, CUT_BYTES),
            VOXEL_MATERIAL_INCREMENTAL_SOLVER => (INCREMENTAL_PREFIX, MULTIGRID_BYTES),
            VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER => (INCREMENTAL_CUT_PREFIX, CUT_BYTES),
            VOXEL_MATERIAL_PLIC_SOLVER => (PLIC_PREFIX, MULTIGRID_BYTES),
            VOXEL_MATERIAL_PLIC_CUT_SOLVER => (PLIC_CUT_PREFIX, CUT_BYTES),
            VOXEL_MATERIAL_CENTERED_SOLVER => (CENTERED_PREFIX, MULTIGRID_BYTES),
            VOXEL_MATERIAL_CENTERED_CUT_SOLVER => (CENTERED_CUT_PREFIX, CUT_BYTES),
            _ => return Err(RecordingError::Unsupported("voxel recording method")),
        };
        let text = run
            .configuration
            .strip_prefix(prefix)
            .ok_or(RecordingError::Unsupported("voxel configuration version"))?;
        let wide = length >= SOLID_BYTES && text.len() == (length + WIDE_BOX_BYTES) * 2;
        if text.len() != length * 2 && !wide {
            return Err(RecordingError::Invalid("voxel configuration length"));
        }
        let mut bytes = [0u8; CUT_BYTES];
        let mut high = [0u8; WIDE_BOX_BYTES];
        for (out, chunk) in bytes[..length]
            .iter_mut()
            .chain(&mut high)
            .zip(text.as_bytes().as_chunks::<2>().0.iter())
        {
            let digit = |c| match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                _ => None,
            };
            *out = digit(chunk[0])
                .zip(digit(chunk[1]))
                .map(|(a, b)| a * 16 + b)
                .ok_or(RecordingError::Invalid("voxel configuration encoding"))?;
        }
        if wide && high == [0; WIDE_BOX_BYTES] {
            return Err(RecordingError::Invalid("voxel solid box plane encoding"));
        }
        let planes: [usize; 6] = std::array::from_fn(|i| {
            usize::from(u16::from_le_bytes([bytes[THERMAL_BYTES + i], high[i]]))
        });
        let cut_mesh_sha256 = (length == CUT_BYTES)
            .then(|| bytes[MULTIGRID_BYTES..CUT_BYTES - 1].try_into().unwrap());
        let phase_transport = if matches!(prefix, PLIC_PREFIX | PLIC_CUT_PREFIX) {
            if bytes[MASK_AND_WALL_BYTES] != PLIC_TAG {
                return Err(RecordingError::Invalid("voxel PLIC transport encoding"));
            }
            PhaseTransport::PlicWithInterfaceSubsteps
        } else {
            PhaseTransport::DonorCell
        };
        let mode = bytes[CUT_BYTES - 1];
        if mode > 7 {
            return Err(RecordingError::Invalid("voxel cut transport encoding"));
        }
        let mask = bytes[128];
        let periodic_axes = std::array::from_fn(|d| mask & (1 << d) != 0);
        let mask_digest = &bytes[TWO_LIQUID_BYTES + 1..SOLID_MASK_BYTES];
        let solid_mask_sha256 = match (length, bytes[SOLID_MASK_BYTES]) {
            (SOLID_MASK_BYTES, _) | (MASK_AND_WALL_BYTES | MULTIGRID_BYTES, 1) => {
                Some(mask_digest.try_into().unwrap())
            }
            (MASK_AND_WALL_BYTES | MULTIGRID_BYTES, 0)
                if mask_digest.iter().all(|&byte| byte == 0) =>
            {
                None
            }
            (MASK_AND_WALL_BYTES | MULTIGRID_BYTES, _) => {
                return Err(RecordingError::Invalid("voxel solid mask encoding"));
            }
            (CUT_BYTES, 0) if mask_digest.iter().all(|&byte| byte == 0) => None,
            (CUT_BYTES, _) => return Err(RecordingError::Invalid("voxel cut solid mask encoding")),
            (SPANNING_BOX_BYTES, 0) if mask_digest.iter().all(|&byte| byte == 0) => None,
            (SPANNING_BOX_BYTES, _) => {
                return Err(RecordingError::Invalid("voxel spanning box mask encoding"));
            }
            _ => None,
        };
        let wall_bits = bytes[SOLID_MASK_BYTES + 1];
        if wall_bits > 63 || (run.solver == VOXEL_MATERIAL_NO_SLIP_SOLVER && wall_bits == 0) {
            return Err(RecordingError::Invalid("voxel no-slip wall encoding"));
        }
        let no_slip_walls = NoSlipWalls(std::array::from_fn(|d| {
            std::array::from_fn(|side| wall_bits & (1 << (2 * d + side)) != 0)
        }));
        let pressure_backend = match (run.solver.as_str(), bytes[TWO_LIQUID_BYTES]) {
            (
                VOXEL_MATERIAL_CUT_CELL_SOLVER
                | VOXEL_MATERIAL_INCREMENTAL_SOLVER
                | VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER
                | VOXEL_MATERIAL_PLIC_SOLVER
                | VOXEL_MATERIAL_PLIC_CUT_SOLVER
                | VOXEL_MATERIAL_CENTERED_SOLVER
                | VOXEL_MATERIAL_CENTERED_CUT_SOLVER,
                tag,
            ) => match tag {
                0 => PressureBackend::Cpu,
                1 => PressureBackend::Cuda,
                2 => PressureBackend::Multigrid,
                3 => PressureBackend::CudaMultigrid,
                _ => return Err(RecordingError::Invalid("voxel pressure backend encoding")),
            },
            (VOXEL_MATERIAL_MULTIGRID_SOLVER, 2) => PressureBackend::Multigrid,
            (VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER, 3) => PressureBackend::CudaMultigrid,
            (VOXEL_MATERIAL_MULTIGRID_SOLVER | VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER, _) => {
                return Err(RecordingError::Invalid("voxel pressure backend encoding"));
            }
            (VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER, _)
            | (
                VOXEL_MATERIAL_SOLID_MASK_SOLVER
                | VOXEL_MATERIAL_NO_SLIP_SOLVER
                | VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER
                | VOXEL_MATERIAL_SPANNING_BOX_SOLVER,
                1,
            ) => PressureBackend::Cuda,
            (_, 0) => PressureBackend::Cpu,
            _ => return Err(RecordingError::Invalid("voxel pressure backend encoding")),
        };
        if mask > 7 || (length == PERIODIC_BYTES && mask == 0) {
            return Err(RecordingError::Invalid("voxel periodic axes"));
        }
        let surface_tension =
            f64::from_le_bytes(bytes[PERIODIC_BYTES..CAPILLARY_BYTES].try_into().unwrap());
        if matches!(length, CAPILLARY_BYTES | WETTING_BYTES)
            && (!surface_tension.is_finite() || surface_tension <= 0.0)
        {
            return Err(RecordingError::Invalid("voxel capillary coefficient"));
        }
        let wall_contact_angles = WallContactAngles(std::array::from_fn(|d| {
            std::array::from_fn(|side| {
                let start = CAPILLARY_BYTES + (2 * d + side) * 8;
                let bits = u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
                (bits != 0).then(|| f64::from_bits(bits))
            })
        }));
        if length == WETTING_BYTES && wall_contact_angles.is_empty() {
            return Err(RecordingError::Invalid(
                "voxel wetting profile requires a contact angle",
            ));
        }
        let thermal = (length == THERMAL_BYTES
            || (length >= SOLID_BYTES
                && bytes[WETTING_BYTES..THERMAL_BYTES]
                    .iter()
                    .any(|&byte| byte != 0)))
        .then(|| {
            let get = |i: usize| {
                let start = WETTING_BYTES + i * 8;
                f64::from_le_bytes(bytes[start..start + 8].try_into().unwrap())
            };
            ThermalConfig {
                specific_heat_j_kg_k: [get(0), get(1)],
                conductivity_w_m_k: [get(2), get(3)],
                wall_temperature_kelvin: std::array::from_fn(|d| {
                    std::array::from_fn(|side| {
                        let value = get(4 + 2 * d + side);
                        (value.to_bits() != 0).then_some(value)
                    })
                }),
            }
        });
        if bytes[SPANNING_BOX_BYTES] > 1 {
            return Err(RecordingError::Invalid("voxel spanning box encoding"));
        }
        let solid_box = if length == SPANNING_BOX_BYTES || bytes[SPANNING_BOX_BYTES] == 1 {
            let lo = std::array::from_fn(|d| planes[d]);
            let hi = std::array::from_fn(|d| {
                let upper = planes[3 + d];
                if lo[d] == 0 && upper == 0 {
                    grid.counts()[d]
                } else {
                    upper
                }
            });
            let solid = SolidBox::new_with_periodic_axes(grid, lo, hi, periodic_axes)
                .map_err(|_| RecordingError::Invalid("voxel spanning box bounds"))?;
            let axis = solid
                .spanning_axis()
                .ok_or(RecordingError::Invalid("voxel spanning box bounds"))?;
            // PLIC always represents the periodic span by a zero pair, even
            // where the upper plane would fit in one byte.
            if phase_transport == PhaseTransport::PlicWithInterfaceSubsteps
                && planes[3 + axis.index()] != 0
            {
                return Err(RecordingError::Invalid("voxel spanning box bounds"));
            }
            Some(solid)
        } else if matches!(length, SOLID_BYTES | MOVING_BYTES)
            || ((length == OPEN_BYTES || length >= TWO_LIQUID_BYTES) && planes != [0; 6])
        {
            let lo = std::array::from_fn(|d| planes[d]);
            let hi = std::array::from_fn(|d| planes[3 + d]);
            Some(
                SolidBox::new(grid, lo, hi)
                    .map_err(|_| RecordingError::Invalid("voxel solid box bounds"))?,
            )
        } else {
            None
        };
        if solid_box.is_some() && solid_mask_sha256.is_some() {
            return Err(RecordingError::Invalid("voxel exclusive solid geometry"));
        }
        let solid_motion = if length == MOVING_BYTES {
            decode_motion(&bytes[SOLID_BYTES..MOVING_BYTES])?
        } else if length >= TWO_LIQUID_BYTES
            && bytes[OPEN_BYTES..TWO_LIQUID_MOTION_END]
                .iter()
                .any(|&byte| byte != 0)
        {
            decode_motion(&bytes[OPEN_BYTES..TWO_LIQUID_MOTION_END])?
        } else {
            SolidMotion::Fixed
        };
        let mut open_boundaries = OpenBoundaries::default();
        if length == OPEN_BYTES || length >= TWO_LIQUID_BYTES {
            for (slot, face) in bytes[SOLID_BYTES..OPEN_BYTES]
                .as_chunks::<OPEN_FACE_BYTES>()
                .0
                .iter()
                .zip(open_boundaries.0.iter_mut().flatten())
            {
                if slot[0] == 0 && slot.iter().all(|&byte| byte == 0) {
                    continue;
                }
                let get =
                    |i: usize| f64::from_le_bytes(slot[1 + 8 * i..9 + 8 * i].try_into().unwrap());
                let inflow = Inflow {
                    liquid_fraction: get(1),
                    temperature_kelvin: get(2),
                };
                *face = Some(match slot[0] {
                    1 => OpenFace::VelocityInlet {
                        speed_m_s: get(0),
                        inflow,
                    },
                    2 => OpenFace::Pressure {
                        pressure_pa: get(0),
                        inflow,
                    },
                    _ => return Err(RecordingError::Invalid("voxel open face encoding")),
                });
            }
            if length == OPEN_BYTES && open_boundaries.is_empty() {
                return Err(RecordingError::Invalid(
                    "voxel open profile requires an open face",
                ));
            }
        }
        let constituents = if length >= TWO_LIQUID_BYTES {
            let diffusivity_m2_s = f64::from_le_bytes(
                bytes[TWO_LIQUID_MOTION_END + 1..TWO_LIQUID_BYTES]
                    .try_into()
                    .unwrap(),
            );
            match bytes[TWO_LIQUID_MOTION_END] {
                0 if (pressure_backend.is_cuda() || length >= SOLID_MASK_BYTES)
                    && diffusivity_m2_s.to_bits() == 0 =>
                {
                    VoxelConstituents::LiquidGas
                }
                1 if diffusivity_m2_s.to_bits() == 0 => VoxelConstituents::ImmiscibleLiquids,
                2 => VoxelConstituents::MiscibleLiquids { diffusivity_m2_s },
                _ => return Err(RecordingError::Invalid("voxel binary liquid encoding")),
            }
        } else {
            VoxelConstituents::LiquidGas
        };
        let words = std::array::from_fn::<_, 12, _>(|i| {
            u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap())
        });
        let floats = std::array::from_fn::<_, 10, _>(|i| f64::from_bits(words[i]));
        let property = |rho, mu| {
            MaterialProperties::new(rho, mu)
                .map_err(|_| RecordingError::Invalid("voxel captured coefficients"))
        };
        Ok(Self {
            materials: MaterialPair::new(
                property(floats[0], floats[1])?,
                property(floats[2], floats[3])?,
            ),
            config: VoxelMaterialConfig {
                gravity: [floats[4], floats[5], floats[6]],
                pressure: PressureSettings {
                    relative_residual: floats[7],
                    absolute_residual: floats[8],
                    divergence_limit: floats[9],
                    max_iterations: usize::try_from(words[10])
                        .map_err(|_| RecordingError::Limit("voxel iterations"))?,
                },
                memory_limit: usize::try_from(words[11])
                    .map_err(|_| RecordingError::Limit("voxel memory"))?,
            },
            initial_input_sha256: bytes[96..128].try_into().unwrap(),
            periodic_axes,
            surface_tension_n_m: surface_tension,
            constituents,
            pressure_backend,
            wall_contact_angles,
            no_slip_walls,
            phase_transport,
            momentum_transport: match (run.solver.as_str(), bytes[MASK_AND_WALL_BYTES]) {
                (VOXEL_MATERIAL_PLIC_SOLVER | VOXEL_MATERIAL_PLIC_CUT_SOLVER, PLIC_TAG) => {
                    MomentumTransport::DonorCell
                }
                (VOXEL_MATERIAL_INCREMENTAL_SOLVER | VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER, 3) => {
                    MomentumTransport::Incremental
                }
                (VOXEL_MATERIAL_INCREMENTAL_SOLVER | VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER, _) => {
                    return Err(RecordingError::Invalid(
                        "voxel incremental momentum encoding",
                    ));
                }
                (VOXEL_MATERIAL_CENTERED_SOLVER | VOXEL_MATERIAL_CENTERED_CUT_SOLVER, 2) => {
                    MomentumTransport::Centered
                }
                (VOXEL_MATERIAL_CENTERED_SOLVER | VOXEL_MATERIAL_CENTERED_CUT_SOLVER, _) => {
                    return Err(RecordingError::Invalid("voxel centered momentum encoding"));
                }
                (VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER, _)
                | (
                    VOXEL_MATERIAL_SPANNING_BOX_SOLVER
                    | VOXEL_MATERIAL_MULTIGRID_SOLVER
                    | VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER
                    | VOXEL_MATERIAL_CUT_CELL_SOLVER,
                    1,
                ) => MomentumTransport::LimitedLinear,
                (_, 0) => MomentumTransport::DonorCell,
                _ => return Err(RecordingError::Invalid("voxel momentum transport encoding")),
            },
            thermal,
            solid_box,
            solid_mask_sha256,
            cut_mesh_sha256,
            local_transport: mode & 1 != 0,
            cuda_viscosity: mode & 2 != 0,
            cuda_momentum: mode & 4 != 0,
            open_boundaries,
            solid_motion,
        })
    }
}

fn encode_motion(bytes: &mut [u8], motion: SolidMotion) {
    let (tag, axes, change, mass) = match motion {
        SolidMotion::Prescribed {
            acceleration_m_s2, ..
        } => (1, [false; 3], acceleration_m_s2, 0.0),
        SolidMotion::FreeTranslation {
            axes,
            mass_kg,
            applied_force_n,
            ..
        } => (2, axes, applied_force_n, mass_kg),
        SolidMotion::Fixed => unreachable!("moving profile requires translation"),
    };
    bytes[0] = tag;
    bytes[1] = axes
        .into_iter()
        .enumerate()
        .fold(0, |bits, (d, active)| bits | (u8::from(active) << d));
    for (chunk, value) in bytes[2..].as_chunks_mut::<8>().0.iter_mut().zip(
        motion
            .initial_velocity()
            .into_iter()
            .chain(change)
            .chain([mass]),
    ) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
}

fn decode_motion(bytes: &[u8]) -> Result<SolidMotion, RecordingError> {
    let get = |i: usize| f64::from_le_bytes(bytes[2 + 8 * i..10 + 8 * i].try_into().unwrap());
    let initial_velocity_m_s = std::array::from_fn(get);
    let change = std::array::from_fn(|d| get(3 + d));
    let mass = get(6);
    match (bytes[0], bytes[1]) {
        (1, 0) if mass.to_bits() == 0 => Ok(SolidMotion::Prescribed {
            initial_velocity_m_s,
            acceleration_m_s2: change,
        }),
        (2, mask @ 1..=7) => Ok(SolidMotion::FreeTranslation {
            axes: std::array::from_fn(|d| mask & (1 << d) != 0),
            mass_kg: mass,
            initial_velocity_m_s,
            applied_force_n: change,
        }),
        _ => Err(RecordingError::Invalid("voxel solid motion encoding")),
    }
}

/// Identifies a supported voxel Water/Air inspection profile.
pub fn is_voxel_material_solver(solver: &str) -> bool {
    matches!(
        solver,
        VOXEL_MATERIAL_SOLVER
            | VOXEL_MATERIAL_PERIODIC_SOLVER
            | VOXEL_MATERIAL_CAPILLARY_SOLVER
            | VOXEL_MATERIAL_WETTING_SOLVER
            | VOXEL_MATERIAL_THERMAL_SOLVER
            | VOXEL_MATERIAL_SOLID_SOLVER
            | VOXEL_MATERIAL_OPEN_SOLVER
            | VOXEL_MATERIAL_MOVING_SOLVER
            | VOXEL_MATERIAL_TWO_LIQUID_SOLVER
            | VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER
            | VOXEL_MATERIAL_SOLID_MASK_SOLVER
            | VOXEL_MATERIAL_NO_SLIP_SOLVER
            | VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER
            | VOXEL_MATERIAL_SPANNING_BOX_SOLVER
            | VOXEL_MATERIAL_MULTIGRID_SOLVER
            | VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER
            | VOXEL_MATERIAL_CUT_CELL_SOLVER
            | VOXEL_MATERIAL_INCREMENTAL_SOLVER
            | VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER
            | VOXEL_MATERIAL_PLIC_SOLVER
            | VOXEL_MATERIAL_PLIC_CUT_SOLVER
            | VOXEL_MATERIAL_CENTERED_SOLVER
            | VOXEL_MATERIAL_CENTERED_CUT_SOLVER
    )
}
/// Check the typed header without allocating numerical or selected-field owners.
/// This exposes captured declarations, not proof of an external recipe or run.
pub fn voxel_material_metadata(
    run: &RecordingRun,
) -> Result<VoxelMaterialMetadata, RecordingError> {
    run.validate()?;
    let grid = GridGeometry::new(run.counts, run.spacing, run.origin)
        .map_err(|_| RecordingError::Invalid("voxel geometry"))?;
    let metadata = VoxelMaterialMetadata::decode(run, &grid)?;
    metadata.validate(&grid)?;
    Ok(metadata)
}

fn require_recordable_geometry(sim: &VoxelMaterialSimulation) -> Result<(), RecordingError> {
    if sim.tracks_gas() {
        return Err(RecordingError::Unsupported("voxel gas tag"));
    }
    match sim.phase_transport() {
        PhaseTransport::DonorCell => {}
        PhaseTransport::PlicWithInterfaceSubsteps => {
            if sim.has_external_forcing()
                || sim.momentum_transport() != MomentumTransport::DonorCell
                || sim.thermal_config().is_some()
                || sim.constituents().miscible_diffusivity().is_some()
                || sim.uses_local_transport()
                || sim.uses_cuda_viscosity()
                || sim.uses_cuda_momentum()
                || sim.state().profiled_inlet().is_some()
                || sim.state().backward_step_cells().is_some()
                || sim.state().refinement_axes().contains(&true)
                || (sim.state().cut_cell_geometry().is_some()
                    && sim.solid_motion() != SolidMotion::Fixed)
            {
                return Err(RecordingError::Unsupported("voxel PLIC adapter"));
            }
        }
        PhaseTransport::Plic | PhaseTransport::LimitedLinear(_) => {
            return Err(RecordingError::Unsupported("voxel phase transport"));
        }
    }
    if sim.state().floor_block_bounds().is_some() {
        return Err(RecordingError::Unsupported("floor block"));
    }
    if let Some(geometry) = sim.state().cut_cell_geometry() {
        cut::require_recordable_cut(geometry)?;
    }
    if sim.state().developed_pressure_axis().is_some() {
        return Err(RecordingError::Unsupported("developed pressure ends"));
    }
    // The stored boundary configuration describes constant speeds only.
    if sim.inlet_ramp_duration_s().is_some() {
        return Err(RecordingError::Unsupported("time-dependent velocity inlet"));
    }
    // Existing profiles replay the full-cell wall operator.
    if sim.state().uses_wall_strips() {
        return Err(RecordingError::Unsupported("wall strips"));
    }
    if sim.state().uses_planar_wall_traction() {
        return Err(RecordingError::Unsupported("planar wall traction"));
    }
    if sim
        .state()
        .cut_cell_geometry()
        .is_some_and(|cut| cut.construction_bytes() > VoxelMaterialMetadata::MAX_CUT_GEOMETRY_BYTES)
    {
        return Err(RecordingError::Limit("voxel cut geometry capacity"));
    }
    Ok(())
}

/// Actual numerical constructor/configuration; source/build provenance is declared
/// by the caller. The digest binds an external immutable recipe, not restart state.
pub fn voxel_material_run(
    identity: SessionIdentity,
    sim: &VoxelMaterialSimulation,
    initial_input_sha256: [u8; 32],
    provenance: &str,
) -> Result<RecordingRun, RecordingError> {
    require_recordable_geometry(sim)?;
    let grid = sim.state().geometry();
    let solid_mask_sha256 = sim
        .state()
        .solid_mask()
        .map(|m| Ok::<_, RecordingError>(Sha256::digest(pack_solid(m)?).into()))
        .transpose()?;
    let metadata = VoxelMaterialMetadata {
        materials: sim.state().materials(),
        config: sim.config(),
        initial_input_sha256,
        periodic_axes: sim.state().periodic_axes(),
        surface_tension_n_m: sim.surface_tension(),
        constituents: sim.constituents(),
        pressure_backend: sim.pressure_backend(),
        wall_contact_angles: sim.wall_contact_angles(),
        no_slip_walls: sim.state().no_slip_walls(),
        phase_transport: sim.phase_transport(),
        momentum_transport: sim.momentum_transport(),
        thermal: sim.thermal_config(),
        solid_box: sim.state().solid_box(),
        solid_mask_sha256,
        cut_mesh_sha256: sim
            .state()
            .cut_cell_geometry()
            .map(|g| voxel_cut_mesh_sha256(g.source_mesh())),
        local_transport: sim.uses_local_transport(),
        cuda_viscosity: sim.uses_cuda_viscosity(),
        cuda_momentum: sim.uses_cuda_momentum(),
        open_boundaries: sim.state().open_boundaries(),
        solid_motion: sim.solid_motion(),
    };
    metadata.validate(grid)?;
    let run = RecordingRun {
        identity,
        solver: if metadata.phase_transport == PhaseTransport::PlicWithInterfaceSubsteps {
            if metadata.cut_mesh_sha256.is_some() {
                VOXEL_MATERIAL_PLIC_CUT_SOLVER
            } else {
                VOXEL_MATERIAL_PLIC_SOLVER
            }
        } else if metadata.momentum_transport == MomentumTransport::Incremental {
            if metadata.cut_mesh_sha256.is_some() {
                VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER
            } else {
                VOXEL_MATERIAL_INCREMENTAL_SOLVER
            }
        } else if metadata.momentum_transport == MomentumTransport::Centered {
            if metadata.cut_mesh_sha256.is_some() {
                VOXEL_MATERIAL_CENTERED_CUT_SOLVER
            } else {
                VOXEL_MATERIAL_CENTERED_SOLVER
            }
        } else if metadata.cut_mesh_sha256.is_some() {
            VOXEL_MATERIAL_CUT_CELL_SOLVER
        } else if metadata.pressure_backend == PressureBackend::CudaMultigrid {
            VOXEL_MATERIAL_CUDA_MULTIGRID_SOLVER
        } else if metadata.pressure_backend == PressureBackend::Multigrid {
            VOXEL_MATERIAL_MULTIGRID_SOLVER
        } else if metadata
            .solid_box
            .and_then(SolidBox::spanning_axis)
            .is_some()
        {
            VOXEL_MATERIAL_SPANNING_BOX_SOLVER
        } else if metadata.momentum_transport == MomentumTransport::LimitedLinear {
            VOXEL_MATERIAL_LIMITED_MOMENTUM_SOLVER
        } else if !metadata.no_slip_walls.is_empty() {
            VOXEL_MATERIAL_NO_SLIP_SOLVER
        } else if solid_mask_sha256.is_some() {
            VOXEL_MATERIAL_SOLID_MASK_SOLVER
        } else if metadata.pressure_backend == PressureBackend::Cuda {
            VOXEL_MATERIAL_CUDA_PRESSURE_SOLVER
        } else if metadata.constituents != VoxelConstituents::LiquidGas {
            VOXEL_MATERIAL_TWO_LIQUID_SOLVER
        } else if metadata.solid_motion != SolidMotion::Fixed {
            VOXEL_MATERIAL_MOVING_SOLVER
        } else if !metadata.open_boundaries.is_empty() {
            VOXEL_MATERIAL_OPEN_SOLVER
        } else if metadata.solid_box.is_some() {
            VOXEL_MATERIAL_SOLID_SOLVER
        } else if metadata.thermal.is_some() {
            VOXEL_MATERIAL_THERMAL_SOLVER
        } else if !metadata.wall_contact_angles.is_empty() {
            VOXEL_MATERIAL_WETTING_SOLVER
        } else if metadata.surface_tension_n_m > 0.0 {
            VOXEL_MATERIAL_CAPILLARY_SOLVER
        } else if metadata.periodic_axes.contains(&true) {
            VOXEL_MATERIAL_PERIODIC_SOLVER
        } else {
            VOXEL_MATERIAL_SOLVER
        }
        .into(),
        configuration: metadata.encode(),
        counts: grid.counts().map(|n| n as u64),
        spacing: grid.spacing(),
        origin: grid.origin(),
        provenance: provenance.into(),
    };
    run.validate()?;
    Ok(run)
}
/// Conservative admission for one producer publication including metadata and
/// Vec/String overhead. Consumers must additionally budget decoded/preview owners.
pub fn voxel_material_publication_bytes(
    grid: &GridGeometry,
    accepted: bool,
) -> Result<usize, RecordingError> {
    voxel_material_publication_bytes_with_thermal(grid, accepted, false)
}

pub fn voxel_material_publication_bytes_with_thermal(
    grid: &GridGeometry,
    accepted: bool,
    thermal: bool,
) -> Result<usize, RecordingError> {
    voxel_material_publication_bytes_for(grid, accepted, thermal, false)
}

pub fn voxel_material_publication_bytes_for(
    grid: &GridGeometry,
    accepted: bool,
    thermal: bool,
    solid: bool,
) -> Result<usize, RecordingError> {
    voxel_material_publication_bytes_with_boundaries(grid, accepted, thermal, solid, false)
}

pub fn voxel_material_publication_bytes_with_boundaries(
    grid: &GridGeometry,
    accepted: bool,
    thermal: bool,
    solid: bool,
    open: bool,
) -> Result<usize, RecordingError> {
    voxel_material_publication_bytes_with_motion(
        grid,
        accepted,
        thermal,
        solid,
        open,
        SolidMotion::Fixed,
    )
}

pub fn voxel_material_publication_bytes_with_motion(
    grid: &GridGeometry,
    accepted: bool,
    thermal: bool,
    solid: bool,
    open: bool,
    motion: SolidMotion,
) -> Result<usize, RecordingError> {
    let cells = grid
        .cell_len()
        .checked_mul(1 + usize::from(accepted) + usize::from(thermal))
        .ok_or(RecordingError::Limit("voxel publication shape"))?;
    let loads = if accepted && solid { 12 * 8 } else { 0 };
    let boundary = if accepted && open {
        (60 + 12 * usize::from(thermal)) * 8
    } else {
        0
    };
    [Axis::X, Axis::Y, Axis::Z]
        .into_iter()
        .try_fold(cells, |n, a| n.checked_add(grid.face_len(a)))
        .and_then(|n| n.checked_mul(8))
        .and_then(|n| {
            n.checked_add(4096 + MAX_TEXT + loads + boundary + 24 * motion_fields(motion, accepted))
        })
        .ok_or(RecordingError::Limit("voxel publication shape"))
}

pub fn voxel_material_publication_bytes_with_mask(
    grid: &GridGeometry,
    accepted: bool,
    thermal: bool,
    open: bool,
    motion: SolidMotion,
) -> Result<usize, RecordingError> {
    voxel_material_publication_bytes_with_motion(grid, accepted, thermal, true, open, motion)?
        .checked_add(grid.cell_len().div_ceil(8) + 512)
        .ok_or(RecordingError::Limit("voxel solid occupancy payload"))
}

fn pack_solid(mask: &SolidMask) -> Result<Vec<u8>, RecordingError> {
    mask.packed_bytes()
        .map_err(|_| RecordingError::Limit("voxel solid occupancy capacity"))
}

fn motion_fields(motion: SolidMotion, accepted: bool) -> usize {
    2 * usize::from(motion != SolidMotion::Fixed)
        + 2 * usize::from(accepted && motion.uses_coupled_response())
}

fn fraction_field(constituents: VoxelConstituents) -> &'static str {
    if constituents == VoxelConstituents::LiquidGas {
        "liquid_fraction"
    } else {
        "component_a_volume_fraction"
    }
}
/// Exact accepted solver fields. Failed/cancelled evolution retains the last
/// accepted state/report; no rejected scratch or constructor pressure is recorded.
pub fn voxel_material_publication(
    sim: &VoxelMaterialSimulation,
    ordinal: usize,
    limit: usize,
) -> Result<RecordedStep, RecordingError> {
    require_recordable_geometry(sim)?;
    let state = sim.state();
    let mask = state.solid_mask();
    let grid = state.geometry();
    let initial = state.generation() == 0 && state.time() == 0.0;
    let report = sim.last_report();
    let cut = state.cut_cell_geometry();
    let interface =
        cut.is_none() && sim.phase_transport() == PhaseTransport::PlicWithInterfaceSubsteps;
    let has_solid = cut.is_some() || mask.is_some() || state.solid_box().is_some();
    let open = !state.open_boundaries().is_empty();
    let motion = sim.solid_motion();
    let constituents = sim.constituents();
    if !initial
        && report.is_none_or(|r| r.generation != state.generation() || r.time != state.time())
    {
        return Err(RecordingError::Invalid("voxel accepted report stamp"));
    }
    let controls = if initial {
        "constructor; no accepted interval".into()
    } else {
        let method = if sim.phase_transport() == PhaseTransport::PlicWithInterfaceSubsteps {
            if cut.is_some() {
                "plic-interface-substeps-cut-cells-v1"
            } else {
                "plic-interface-substeps-v1"
            }
        } else if sim.momentum_transport() == MomentumTransport::Incremental {
            if cut.is_some() {
                "incremental-pressure-ssprk3-cut-cells-v1"
            } else {
                "incremental-pressure-ssprk3-v1"
            }
        } else if sim.momentum_transport() == MomentumTransport::Centered {
            if cut.is_some() {
                "centered-ssprk3-cut-cells-v1"
            } else {
                "centered-ssprk3-v1"
            }
        } else if cut.is_some() {
            "conservative-cut-cells-v1"
        } else if sim.pressure_backend() == PressureBackend::CudaMultigrid {
            "cuda-multigrid-pcg-v1"
        } else if sim.pressure_backend() == PressureBackend::Multigrid {
            "cpu-multigrid-pcg-v1"
        } else if state
            .solid_box()
            .and_then(SolidBox::spanning_axis)
            .is_some()
        {
            "periodic-spanning-box-v1"
        } else if sim.momentum_transport() == MomentumTransport::LimitedLinear {
            "limited-linear-momentum-strain-v1"
        } else if !state.no_slip_walls().is_empty() {
            "matched-donor-strain-no-slip-walls-v1"
        } else if mask.is_some() {
            "matched-donor-strain-solid-mask-v1"
        } else if sim.pressure_backend() == PressureBackend::Cuda {
            "matched-donor-strain-cuda-jacobi-pcg-v1"
        } else if constituents != VoxelConstituents::LiquidGas {
            "matched-donor-strain-jacobi-binary-liquids-v1"
        } else if motion != SolidMotion::Fixed {
            "matched-donor-strain-jacobi-translation-v1"
        } else if open {
            "matched-donor-strain-jacobi-open-faces-v1"
        } else if has_solid {
            "matched-donor-strain-jacobi-solid-box-v1"
        } else if sim.thermal_config().is_some() {
            "matched-donor-strain-jacobi-thermal-v1"
        } else if sim.surface_tension() > 0.0 {
            "matched-donor-strain-jacobi-csf-v1"
        } else {
            "matched-donor-strain-jacobi-v1"
        };
        format!("{method}; report={:?}", report.unwrap())
    };
    valid_text(&controls)?;
    let temperature = sim.temperature_kelvin();
    let capacity = if let Some(geometry) = cut {
        voxel_material_publication_bytes_with_cut_cells(
            geometry,
            !initial,
            temperature.is_some(),
            open,
        )?
    } else if mask.is_some() {
        voxel_material_publication_bytes_with_mask(
            grid,
            !initial,
            temperature.is_some(),
            open,
            motion,
        )?
    } else {
        voxel_material_publication_bytes_with_motion(
            grid,
            !initial,
            temperature.is_some(),
            has_solid,
            open,
            motion,
        )?
    };
    if capacity > limit {
        return Err(RecordingError::Limit("voxel publication payload"));
    }
    let stage = if initial { "constructor" } else { "accepted" };
    let mut fields = Vec::new();
    fields
        .try_reserve_exact(
            4 + usize::from(!initial)
                + usize::from(temperature.is_some())
                + usize::from(mask.is_some())
                + usize::from(interface)
                + cut::FIELD_COUNT * usize::from(cut.is_some())
                + 2 * usize::from(!initial && has_solid)
                + motion_fields(motion, !initial)
                + if !initial && open {
                    2 + usize::from(temperature.is_some())
                } else {
                    0
                },
        )
        .map_err(|_| RecordingError::Limit("voxel publication allocation"))?;
    for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
        fields.push(field(
            VELOCITY[d],
            "m/s",
            FACE[d],
            stage,
            None,
            grid.face_counts(axis),
            state.velocity(axis),
        )?);
    }
    fields.push(field(
        fraction_field(constituents),
        "1",
        CELL,
        stage,
        None,
        grid.counts(),
        state.liquid_fraction(),
    )?);
    if let Some(geometry) = cut {
        cut::publish(&mut fields, sim, geometry, stage)?;
    } else if interface {
        fields.push(cut::transport_field(sim, stage)?);
    }
    if let Some(mask) = mask {
        let data = pack_solid(mask)?;
        fields.push(RecordedField {
            name: SOLID_OCCUPANCY.into(),
            units: "1".into(),
            association: SOLID_BITS.into(),
            stage: SOLID_STAGE.into(),
            evaluation_time: None,
            dimensions: [data.len() as u64, 1, 1],
            components: 1,
            scalar_type: "u8".into(),
            data,
        });
    }
    if let Some(temperature) = temperature {
        fields.push(field(
            "temperature",
            "K",
            CELL,
            stage,
            None,
            grid.counts(),
            temperature,
        )?);
    }
    if !initial {
        let report = report.unwrap();
        let start = report.interval_start;
        fields.push(field(
            "interval_pressure",
            "Pa",
            CELL,
            pressure_stage(open, sim.pressure_backend()),
            Some(start),
            grid.counts(),
            state
                .pressure()
                .ok_or(RecordingError::Invalid("voxel accepted pressure"))?,
        )?);
        if has_solid {
            let load = report
                .solid_load
                .ok_or(RecordingError::Invalid("voxel accepted solid load"))?;
            for (name, units, first, second) in [
                (
                    "solid_force",
                    "N",
                    load.pressure.force_n,
                    load.viscosity.force_n,
                ),
                (
                    "solid_torque",
                    "N*m",
                    load.pressure.torque_n_m,
                    load.viscosity.torque_n_m,
                ),
            ] {
                let [a, b, c] = first;
                let [d, e, f] = second;
                fields.push(field(
                    name,
                    units,
                    SOLID_LOAD,
                    LOAD_STAGE,
                    Some(start),
                    [3, 2, 1],
                    &[a, b, c, d, e, f],
                )?);
            }
        }
    }
    if let Some(report) = report.filter(|_| open && !initial) {
        publish_open_transfer(report, &mut fields)?;
    }
    if let Some(frame) = state.solid_frame() {
        for (name, units, vector) in pose_fields(frame) {
            fields.push(field(
                name,
                units,
                WORLD_VECTOR,
                stage,
                None,
                [3, 1, 1],
                &vector,
            )?);
        }
    }
    if let Some(report) = report
        && let Some(translation) = report.translation
    {
        for (name, units, vector) in impulse_fields(translation) {
            fields.push(field(
                name,
                units,
                WORLD_VECTOR,
                TRANSLATION_STAGE,
                Some(report.interval_start),
                [3, 1, 1],
                &vector,
            )?);
        }
    }
    let step = RecordedStep {
        ordinal,
        generation: state.generation(),
        time: state.time(),
        dt: report.map(|r| r.dt),
        stage: if initial {
            SnapshotStage::Constructor
        } else {
            SnapshotStage::Accepted
        },
        controls,
        fields,
    };
    if step.allocated_bytes()? > limit || step.payload_bytes()? > limit {
        return Err(RecordingError::Limit("voxel publication capacity"));
    }
    Ok(step)
}

fn pose_fields(frame: SolidFrame) -> [(&'static str, &'static str, [f64; 3]); 2] {
    [
        ("solid_translation", "m", frame.translation_m),
        ("solid_velocity", "m/s", frame.velocity_m_s),
    ]
}

fn impulse_fields(report: TranslationReport) -> [(&'static str, &'static str, [f64; 3]); 2] {
    [
        (
            "solid_fluid_impulse",
            "N*s",
            report.fluid_impulse_on_solid_n_s,
        ),
        (
            "translation_momentum_residual",
            "kg*m/s",
            report.combined_momentum_residual_kg_m_s,
        ),
    ]
}

fn publish_open_transfer(
    report: VoxelMaterialStepReport,
    fields: &mut Vec<RecordedField>,
) -> Result<(), RecordingError> {
    let t = Some(report.interval_start);
    let data = report.transport.open_exchange;
    let volume = std::array::from_fn::<_, 24, _>(|i| {
        let face = data[i / 8][i / 4 % 2];
        if i % 4 < 2 {
            face.volume_in_m3[i % 2]
        } else {
            face.volume_out_m3[i % 2]
        }
    });
    let momentum = std::array::from_fn::<_, 36, _>(|i| {
        let face = data[i / 12][i / 6 % 2];
        if i % 6 < 3 {
            face.momentum_in_kg_m_s[i % 3]
        } else {
            face.momentum_out_kg_m_s[i % 3]
        }
    });
    fields.push(field(
        "open_phase_volume",
        "m^3",
        OPEN_TRANSFER,
        OPEN_STAGE,
        t,
        [2, 2, 6],
        &volume,
    )?);
    fields.push(field(
        "open_momentum",
        "kg*m/s",
        OPEN_TRANSFER,
        OPEN_STAGE,
        t,
        [3, 2, 6],
        &momentum,
    )?);
    if let Some(thermal) = report.thermal {
        let heat = std::array::from_fn::<_, 12, _>(|i| {
            let face = thermal.open_heat[i / 4][i / 2 % 2];
            if i % 2 == 0 {
                face.incoming_j
            } else {
                face.outgoing_j
            }
        });
        fields.push(field(
            "open_sensible_energy",
            "J",
            OPEN_TRANSFER,
            OPEN_STAGE,
            t,
            [1, 2, 6],
            &heat,
        )?);
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn field(
    name: &str,
    units: &str,
    association: &str,
    stage: &str,
    evaluation_time: Option<f64>,
    dimensions: [usize; 3],
    values: &[f64],
) -> Result<RecordedField, RecordingError> {
    let mut data = Vec::new();
    data.try_reserve_exact(values.len() * 8)
        .map_err(|_| RecordingError::Limit("voxel publication allocation"))?;
    for value in values {
        data.extend_from_slice(&value.to_le_bytes());
    }
    Ok(RecordedField {
        name: name.into(),
        units: units.into(),
        association: association.into(),
        stage: stage.into(),
        evaluation_time,
        dimensions: dimensions.map(|n| n as u64),
        components: 1,
        scalar_type: "f64".into(),
        data,
    })
}
/// Owned selected publication, with exact cell fraction and staggered f64 fields.
/// Gas is occupied `1-F`; density is derived from captured endpoint coefficients.
pub struct RecordedVoxelMaterial {
    pub metadata: VoxelMaterialMetadata,
    pub grid: GridGeometry,
    pub generation: u64,
    pub time: f64,
    pub dt: Option<f64>,
    pub liquid_fraction: Vec<f64>,
    pub temperature_kelvin: Option<Vec<f64>>,
    /// Face-normal speeds in the grid frame. For a translating grid, add
    /// the endpoint frame speed to recover the corresponding inertial speed.
    pub velocity: [Vec<f64>; 3],
    pub interval_pressure: Option<(f64, Vec<f64>)>,
    pub interval_solid_load: Option<SolidLoad>,
    pub interval_open_transport: Option<RecordedOpenTransport>,
    pub solid_mask: Option<SolidMask>,
    pub cut_cell_geometry: Option<CutCellGeometry>,
    /// Independently checked against the reconstructed fluid volume in every cell.
    pub cut_phase_masses_kg: Option<[f64; 2]>,
    /// Accepted phase and momentum substeps on a fixed cut mesh.
    pub cut_transport_substeps: Option<[u8; 2]>,
    /// Accepted phase and momentum substeps on an RVM22 Cartesian grid.
    pub interface_transport_substeps: Option<[u8; 2]>,
    pub solid_frame: Option<SolidFrame>,
    pub interval_translation: Option<TranslationReport>,
}

pub struct RecordedOpenTransport {
    /// Interval volumes cross the grid faces. Convective momentum uses
    /// the inertial velocity at interval start, including frame motion.
    pub exchange: [[OpenExchange; 2]; 3],
    pub heat: Option<[[OpenHeat; 2]; 3]>,
}
impl RecordedVoxelMaterial {
    /// Phase and maximum momentum update counts for a recorded interval.
    /// Constructors and profiles without transport evidence return `None`.
    pub fn transport_substeps(&self) -> Option<[u8; 2]> {
        self.cut_transport_substeps
            .or(self.interface_transport_substeps)
    }

    pub fn is_solid_cell(&self, cell: [usize; 3]) -> bool {
        self.metadata
            .solid_box
            .is_some_and(|solid| solid.contains_cell(cell))
            || self
                .solid_mask
                .as_ref()
                .is_some_and(|solid| solid.contains_cell(cell))
            || self
                .cut_cell_geometry
                .as_ref()
                .is_some_and(|cut| SolidView::Cut(cut).contains_cell(cell))
    }

    pub fn decode(run: &RecordingRun, step: &RecordedStep) -> Result<Self, RecordingError> {
        Self::decode_with_cut_limit(run, step, VoxelMaterialMetadata::MAX_CUT_GEOMETRY_BYTES)
    }

    /// Reader-owned cap for managed geometry construction, including scratch.
    /// Source mesh decoding is independently bounded by the mesh import caps.
    pub fn decode_with_cut_limit(
        run: &RecordingRun,
        step: &RecordedStep,
        max_geometry_bytes: usize,
    ) -> Result<Self, RecordingError> {
        run.validate()?;
        step.payload_bytes()?;
        let grid = GridGeometry::new(run.counts, run.spacing, run.origin)
            .map_err(|_| RecordingError::Invalid("voxel geometry"))?;
        let metadata = VoxelMaterialMetadata::decode(run, &grid)?;
        metadata.validate(&grid)?;
        let initial = step.stage == SnapshotStage::Constructor;
        let thermal = metadata.thermal.is_some();
        let mask_digest = metadata.solid_mask_sha256;
        let cut_data = metadata
            .cut_mesh_sha256
            .map(|digest| cut::mesh_field(step, digest))
            .transpose()?;
        let cut_transport_substeps = if cut_data.is_some() {
            cut::substeps(step, metadata)?
        } else {
            None
        };
        let interface = cut_data.is_none()
            && metadata.phase_transport == PhaseTransport::PlicWithInterfaceSubsteps;
        let interface_transport_substeps = if interface {
            cut::substeps(step, metadata)?
        } else {
            None
        };
        let has_solid = metadata.solid_box.is_some() || mask_digest.is_some() || cut_data.is_some();
        let open = !metadata.open_boundaries.is_empty();
        let motion = metadata.solid_motion;
        let moving = motion != SolidMotion::Fixed;
        let initial_motion = motion.initial_velocity().into_iter().any(|v| v != 0.0);
        let inlet = metadata
            .open_boundaries
            .0
            .iter()
            .flatten()
            .any(|face| matches!(face, Some(OpenFace::VelocityInlet { .. })));
        if step.fields.len()
            != 4 + usize::from(!initial)
                + usize::from(thermal)
                + usize::from(mask_digest.is_some())
                + usize::from(interface)
                + cut::FIELD_COUNT * usize::from(cut_data.is_some())
                + 2 * usize::from(!initial && has_solid)
                + motion_fields(motion, !initial)
                + if !initial && open {
                    2 + usize::from(thermal)
                } else {
                    0
                }
        {
            return Err(RecordingError::Invalid("voxel field inventory"));
        }
        let capacity_limit = if let Some(data) = cut_data {
            cut::raw_capacity(&grid, !initial, thermal, open, data.len())?
        } else if mask_digest.is_some() {
            voxel_material_publication_bytes_with_mask(&grid, !initial, thermal, open, motion)?
        } else {
            voxel_material_publication_bytes_with_motion(
                &grid, !initial, thermal, has_solid, open, motion,
            )?
        };
        if step.allocated_bytes()? > capacity_limit {
            return Err(RecordingError::Limit("voxel raw selection capacity"));
        }
        let solid_mask = mask_digest
            .map(|digest| decode_solid_occupancy(&grid, step, digest))
            .transpose()?;
        if let Some(mask) = &solid_mask {
            let minimum = VoxelMaterialSimulation::minimum_payload_with_solid_mask(
                mask,
                metadata.surface_tension_n_m,
                thermal,
                motion,
                metadata.pressure_backend,
            )
            .and_then(|minimum| metadata.with_transport_payload(minimum, &grid, Some(mask), None))
            .map_err(|_| RecordingError::Invalid("voxel solid occupancy budget"))?;
            if metadata.config.memory_limit < minimum {
                return Err(RecordingError::Invalid("voxel solid occupancy budget"));
            }
        }
        let cut_cell_geometry = cut_data
            .map(|data| {
                cut::rebuild(
                    &grid,
                    data,
                    metadata,
                    max_geometry_bytes.min(VoxelMaterialMetadata::MAX_CUT_GEOMETRY_BYTES),
                )
            })
            .transpose()?;
        let decoded_limit = capacity_limit
            .checked_add(
                cut_cell_geometry
                    .as_ref()
                    .map_or(0, CutCellGeometry::allocated_bytes),
            )
            .ok_or(RecordingError::Limit("voxel decoded selection capacity"))?;
        let solid = metadata
            .solid_box
            .map(SolidView::Box)
            .or_else(|| solid_mask.as_ref().map(SolidView::Mask))
            .or_else(|| cut_cell_geometry.as_ref().map(SolidView::Cut));
        let stage = if initial { "constructor" } else { "accepted" };
        let mut velocity = [Vec::new(), Vec::new(), Vec::new()];
        for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
            velocity[d] = values(
                step,
                VELOCITY[d],
                "m/s",
                FACE[d],
                stage,
                None,
                grid.face_counts(axis),
            )?;
            if initial && !inlet && !initial_motion && velocity[d].iter().any(|&v| v != 0.0) {
                return Err(RecordingError::Invalid("voxel constructor velocity"));
            }
            if let Some(solid) = solid {
                let mut invalid = false;
                solid.for_each_blocked_face(axis, |p| {
                    invalid |= velocity[d][grid.face_unchecked(axis, p)].to_bits() != 0;
                });
                if invalid {
                    return Err(RecordingError::Invalid("voxel solid face speed"));
                }
            }
            for lo in lower_plane(&grid, d) {
                let mut hi = lo;
                hi[d] = grid.counts()[d];
                let a = velocity[d][grid.face_unchecked(axis, lo)];
                let b = velocity[d][grid.face_unchecked(axis, hi)];
                if metadata.periodic_axes[d] && a.to_bits() != b.to_bits() {
                    return Err(RecordingError::Invalid("voxel periodic seam velocity"));
                }
                if !metadata.periodic_axes[d] {
                    for (side, value) in [a, b].into_iter().enumerate() {
                        match metadata.open_boundaries.0[d][side] {
                            None if value != 0.0 => {
                                return Err(RecordingError::Invalid("voxel closed wall velocity"));
                            }
                            Some(face @ OpenFace::VelocityInlet { .. })
                                if face.prescribed_speed(side) != Some(value) =>
                            {
                                return Err(RecordingError::Invalid(
                                    "voxel prescribed inlet speed",
                                ));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if open || moving || cut_cell_geometry.is_some() {
            verify_divergence(
                &grid,
                &velocity,
                metadata.config.pressure.divergence_limit,
                cut_cell_geometry.as_ref(),
            )?;
        }
        let liquid_fraction = values(
            step,
            metadata.fraction_field(),
            "1",
            CELL,
            stage,
            None,
            grid.counts(),
        )?;
        if liquid_fraction.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(RecordingError::Invalid("voxel fraction range"));
        }
        if let Some(solid) = solid {
            let mut invalid = false;
            solid.for_each_cell(|p| {
                invalid |= liquid_fraction[grid.cell_unchecked(p)].to_bits() != 0
            });
            if invalid {
                return Err(RecordingError::Invalid("voxel solid cell fraction"));
            }
        }
        let cut_phase_masses_kg = cut_cell_geometry
            .as_ref()
            .map(|cut| cut::verify_mass(step, stage, cut, metadata.materials, &liquid_fraction))
            .transpose()?;
        let temperature_kelvin = if thermal {
            let temperature = values(step, "temperature", "K", CELL, stage, None, grid.counts())?;
            if temperature.iter().enumerate().any(|(i, &v)| {
                if solid.is_some_and(|s| s.contains_index(&grid, i)) {
                    v.to_bits() != 0
                } else {
                    !v.is_normal() || v <= 0.0
                }
            }) {
                return Err(RecordingError::Invalid("voxel temperature range"));
            }
            Some(temperature)
        } else {
            None
        };
        let interval_pressure = if initial {
            None
        } else {
            let p = step
                .field("interval_pressure")
                .ok_or(RecordingError::Invalid("voxel field inventory"))?;
            let start = p
                .evaluation_time
                .ok_or(RecordingError::Invalid("voxel pressure interval"))?;
            let dt = step
                .dt
                .ok_or(RecordingError::Invalid("voxel pressure interval"))?;
            if !start.is_finite()
                || start < 0.0
                || start >= step.time
                || (step.time - start - dt).abs() > 8.0 * f64::EPSILON * step.time.max(dt)
            {
                return Err(RecordingError::Invalid("voxel pressure interval"));
            }
            let p = values(
                step,
                "interval_pressure",
                "Pa",
                CELL,
                pressure_stage(open, metadata.pressure_backend),
                Some(start),
                grid.counts(),
            )?;
            if !open {
                let reference = if metadata.pressure_backend.is_multigrid() {
                    crate::voxel_material::multigrid_reference(
                        &grid,
                        metadata.materials,
                        &liquid_fraction,
                        solid,
                    )
                } else {
                    0
                };
                if p[reference] != 0.0 {
                    return Err(RecordingError::Invalid("voxel pressure gauge"));
                }
            }
            if let Some(solid) = solid {
                let mut invalid = false;
                solid.for_each_cell(|q| invalid |= p[grid.cell_unchecked(q)] != 0.0);
                if invalid {
                    return Err(RecordingError::Invalid("voxel solid cell pressure"));
                }
            }
            Some((start, p))
        };
        let solid_frame = if moving {
            Some(decode_frame(step, metadata, stage, initial)?)
        } else {
            None
        };
        let interval_translation = if motion.uses_coupled_response() {
            interval_pressure
                .as_ref()
                .map(|(start, _)| decode_impulse(step, motion, *start))
                .transpose()?
        } else {
            None
        };
        let interval_solid_load = solid
            .zip(interval_pressure.as_ref())
            .map(|(solid, (start, _))| {
                let load = |name, units| {
                    values(
                        step,
                        name,
                        units,
                        SOLID_LOAD,
                        LOAD_STAGE,
                        Some(*start),
                        [3, 2, 1],
                    )
                };
                let force = load("solid_force", "N")?;
                let torque = load("solid_torque", "N*m")?;
                let component = |offset| ForceTorque {
                    force_n: std::array::from_fn(|d| force[offset + d]),
                    torque_n_m: std::array::from_fn(|d| torque[offset + d]),
                };
                let mut center_m = solid.center(&grid);
                if let Some(frame) = solid_frame {
                    for (center, translation) in center_m.iter_mut().zip(frame.translation_m) {
                        *center += translation;
                    }
                }
                if center_m.iter().any(|v| !v.is_finite()) {
                    return Err(RecordingError::Invalid("voxel solid center"));
                }
                Ok::<_, RecordingError>(SolidLoad {
                    center_m,
                    pressure: component(0),
                    viscosity: component(3),
                })
            })
            .transpose()?;
        let interval_open_transport = if open {
            interval_pressure
                .as_ref()
                .map(|(start, _)| {
                    decode_open_transfer(step, metadata.open_boundaries, thermal, *start)
                })
                .transpose()?
        } else {
            None
        };
        let decoded = Self {
            metadata,
            grid,
            generation: step.generation,
            time: step.time,
            dt: step.dt,
            liquid_fraction,
            temperature_kelvin,
            velocity,
            interval_pressure,
            interval_solid_load,
            interval_open_transport,
            solid_mask,
            cut_cell_geometry,
            cut_phase_masses_kg,
            cut_transport_substeps,
            interface_transport_substeps,
            solid_frame,
            interval_translation,
        };
        if decoded.allocated_bytes()? > decoded_limit {
            return Err(RecordingError::Limit("voxel decoded selection capacity"));
        }
        Ok(decoded)
    }
    pub fn allocated_bytes(&self) -> Result<usize, RecordingError> {
        self.velocity
            .iter()
            .map(Vec::capacity)
            .chain(std::iter::once(self.liquid_fraction.capacity()))
            .chain(self.temperature_kelvin.iter().map(Vec::capacity))
            .chain(self.interval_pressure.iter().map(|(_, p)| p.capacity()))
            .try_fold(
                std::mem::size_of::<Self>()
                    + self
                        .cut_cell_geometry
                        .as_ref()
                        .map_or(0, CutCellGeometry::allocated_bytes)
                    + self
                        .solid_mask
                        .as_ref()
                        .map_or(0, SolidMask::allocated_bytes),
                |n, c| c.checked_mul(8).and_then(|c| n.checked_add(c)),
            )
            .ok_or(RecordingError::Limit("voxel decoded selection capacity"))
    }
}

fn decode_solid_occupancy(
    grid: &GridGeometry,
    step: &RecordedStep,
    digest: [u8; 32],
) -> Result<SolidMask, RecordingError> {
    let field = step
        .field(SOLID_OCCUPANCY)
        .ok_or(RecordingError::Invalid("voxel field inventory"))?;
    let n = grid.cell_len().div_ceil(8);
    if field.units != "1"
        || field.association != SOLID_BITS
        || field.stage != SOLID_STAGE
        || field.evaluation_time.is_some()
        || field.dimensions != [n as u64, 1, 1]
        || field.components != 1
        || field.scalar_type != "u8"
        || field.data.len() != n
    {
        return Err(RecordingError::Invalid("voxel solid occupancy field"));
    }
    if <[u8; 32]>::from(Sha256::digest(&field.data)) != digest {
        return Err(RecordingError::Invalid("voxel solid occupancy digest"));
    }
    SolidMask::from_packed_bytes(grid, &field.data)
        .map_err(|_| RecordingError::Invalid("voxel solid occupancy geometry"))
}

fn decode_frame(
    step: &RecordedStep,
    metadata: VoxelMaterialMetadata,
    stage: &str,
    initial: bool,
) -> Result<SolidFrame, RecordingError> {
    let decode = |name, units| world_vector(step, name, units, stage, None);
    let frame = SolidFrame {
        translation_m: decode("solid_translation", "m")?,
        velocity_m_s: decode("solid_velocity", "m/s")?,
    };
    let active = match metadata.solid_motion {
        SolidMotion::FreeTranslation { axes, .. } => axes,
        _ => metadata.periodic_axes,
    };
    for (d, active) in active.into_iter().enumerate() {
        if (!active && (frame.translation_m[d] != 0.0 || frame.velocity_m_s[d] != 0.0))
            || (initial
                && (frame.translation_m[d] != 0.0
                    || frame.velocity_m_s[d] != metadata.solid_motion.initial_velocity()[d]))
        {
            return Err(RecordingError::Invalid("voxel solid pose"));
        }
    }
    Ok(frame)
}

fn decode_impulse(
    step: &RecordedStep,
    motion: SolidMotion,
    start: f64,
) -> Result<TranslationReport, RecordingError> {
    let decode = |name, units| world_vector(step, name, units, TRANSLATION_STAGE, Some(start));
    let report = TranslationReport {
        fluid_impulse_on_solid_n_s: decode("solid_fluid_impulse", "N*s")?,
        combined_momentum_residual_kg_m_s: decode("translation_momentum_residual", "kg*m/s")?,
    };
    let SolidMotion::FreeTranslation { axes, .. } = motion else {
        return Err(RecordingError::Invalid("voxel translation impulse mode"));
    };
    if axes.into_iter().enumerate().any(|(d, active)| {
        !active
            && (report.fluid_impulse_on_solid_n_s[d] != 0.0
                || report.combined_momentum_residual_kg_m_s[d] != 0.0)
    }) {
        return Err(RecordingError::Invalid("voxel translation impulse axis"));
    }
    Ok(report)
}

fn world_vector(
    step: &RecordedStep,
    name: &str,
    units: &str,
    stage: &str,
    time: Option<f64>,
) -> Result<[f64; 3], RecordingError> {
    Ok(
        values(step, name, units, WORLD_VECTOR, stage, time, [3, 1, 1])?
            .try_into()
            .expect("validated XYZ field shape"),
    )
}

fn verify_divergence(
    grid: &GridGeometry,
    velocity: &[Vec<f64>; 3],
    limit: f64,
    cut: Option<&CutCellGeometry>,
) -> Result<(), RecordingError> {
    let [nx, ny, nz] = grid.counts();
    let h = grid.spacing();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let p = [x, y, z];
                let mut divergence = 0.0_f64;
                for axis in Axis::ALL {
                    let d = axis.index();
                    let mut hi = p;
                    hi[d] += 1;
                    let i = grid.face_unchecked(axis, p);
                    let j = grid.face_unchecked(axis, hi);
                    divergence += if let Some(cut) = cut {
                        let area = cut.open_areas(axis);
                        area[j] * velocity[d][j] - area[i] * velocity[d][i]
                    } else {
                        (velocity[d][j] - velocity[d][i]) / h[d]
                    };
                }
                if let Some(cut) = cut {
                    let volume = cut.fluid_volumes()[grid.cell_unchecked(p)];
                    if volume > 0.0 {
                        divergence /= volume;
                    }
                }
                if !divergence.is_finite() || divergence.abs() > limit {
                    return Err(RecordingError::Invalid("voxel field divergence"));
                }
            }
        }
    }
    Ok(())
}

fn decode_open_transfer(
    step: &RecordedStep,
    faces: OpenBoundaries,
    thermal: bool,
    start: f64,
) -> Result<RecordedOpenTransport, RecordingError> {
    let v = values(
        step,
        "open_phase_volume",
        "m^3",
        OPEN_TRANSFER,
        OPEN_STAGE,
        Some(start),
        [2, 2, 6],
    )?;
    let m = values(
        step,
        "open_momentum",
        "kg*m/s",
        OPEN_TRANSFER,
        OPEN_STAGE,
        Some(start),
        [3, 2, 6],
    )?;
    let e = thermal
        .then(|| {
            values(
                step,
                "open_sensible_energy",
                "J",
                OPEN_TRANSFER,
                OPEN_STAGE,
                Some(start),
                [1, 2, 6],
            )
        })
        .transpose()?;
    let mut exchange = [[OpenExchange::default(); 2]; 3];
    let mut heat = e.as_ref().map(|_| [[OpenHeat::default(); 2]; 3]);
    for f in 0..6 {
        let d = f / 2;
        let side = f % 2;
        let exchange = &mut exchange[d][side];
        let kind = faces.0[d][side];
        let i = 4 * f;
        let j = 6 * f;
        *exchange = OpenExchange {
            volume_in_m3: [v[i], v[i + 1]],
            volume_out_m3: [v[i + 2], v[i + 3]],
            momentum_in_kg_m_s: [m[j], m[j + 1], m[j + 2]],
            momentum_out_kg_m_s: [m[j + 3], m[j + 4], m[j + 5]],
        };
        if v[i..i + 4].iter().any(|&v| v < 0.0)
            || (kind.is_none() && *exchange != OpenExchange::default())
            || (matches!(kind, Some(OpenFace::VelocityInlet { .. }))
                && (exchange.volume_out_m3 != [0.0; 2] || exchange.momentum_out_kg_m_s != [0.0; 3]))
        {
            return Err(RecordingError::Invalid("voxel open transfer range"));
        }
        if let (Some(heat), Some(e)) = (&mut heat, &e) {
            let incoming_j = e[2 * f];
            let outgoing_j = e[2 * f + 1];
            if incoming_j < 0.0
                || outgoing_j < 0.0
                || (kind.is_none() && incoming_j != 0.0)
                || (!matches!(kind, Some(OpenFace::Pressure { .. })) && outgoing_j != 0.0)
            {
                return Err(RecordingError::Invalid("voxel open heat range"));
            }
            heat[d][side] = OpenHeat {
                incoming_j,
                outgoing_j,
            };
        }
    }
    Ok(RecordedOpenTransport { exchange, heat })
}
#[allow(clippy::too_many_arguments)]
fn values(
    step: &RecordedStep,
    name: &str,
    units: &str,
    association: &str,
    stage: &str,
    evaluation: Option<f64>,
    dims: [usize; 3],
) -> Result<Vec<f64>, RecordingError> {
    let f = step
        .field(name)
        .ok_or(RecordingError::Invalid("voxel field inventory"))?;
    if f.scalar_type != "f64"
        || f.units != units
        || f.association != association
        || f.stage != stage
        || f.evaluation_time != evaluation
        || f.dimensions != dims.map(|n| n as u64)
        || f.components != 1
    {
        return Err(RecordingError::Invalid("voxel field schema"));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(f.data.len() / 8)
        .map_err(|_| RecordingError::Limit("voxel decode allocation"))?;
    out.extend(
        f.data
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| f64::from_le_bytes(*b)),
    );
    Ok(out)
}
