//! Versioned voxel drafts, immutable constructor-zero recipes and the
//! stepping method selected by each recipe.
#[path = "voxel_material/cut.rs"]
mod cut;
#[path = "voxel_material/interface.rs"]
mod interface;
#[path = "voxel_material/run_set.rs"]
pub mod run_set;
pub use cut::{CutModel, CutRecipe};
pub use interface::RunSimulation;
pub(crate) use interface::{validate_geometric_interface, with_interface_payload};

use super::{
    ArchiveBudget, RunSetError, configured::ExecutorDeclaration, digest, publish_new,
    read_one_of_versions,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rheon::{
    GridGeometry, PressureSettings, SceneObjectId, SolidBox, SolidMask,
    initial_contents::{ContentsEditor, InitialContents, MAX_CONTENTS_EDGE},
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls, OpenBoundaries, OpenFace,
        PhaseTransport, PressureBackend, SolidMotion, ThermalConfig, ThermalInput,
        VoxelConstituents, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
        VoxelMaterialSimulation, WallContactAngles,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
// A 128³ ID field and the largest base64 mesh occupy about 7.25 MiB.
pub(crate) const MAX_BYTES: u64 = 8 * 1024 * 1024;
const DRAFT_VERSION: u32 = 1;
const SCENE_DRAFT_VERSION: u32 = 2;
const LIQUID_PAIR_DRAFT_VERSION: u32 = 3;
const SOLID_MASK_DRAFT_VERSION: u32 = 4;
const NO_SLIP_DRAFT_VERSION: u32 = 5;
const LIMITED_MOMENTUM_DRAFT_VERSION: u32 = 6;
const CUT_DRAFT_VERSION: u32 = 7;
const CENTERED_DRAFT_VERSION: u32 = 8;
const INCREMENTAL_DRAFT_VERSION: u32 = 9;
const INCREMENTAL_CUT_DRAFT_VERSION: u32 = 10;
const PLIC_DRAFT_VERSION: u32 = 11;
const PLIC_CUT_DRAFT_VERSION: u32 = 12;
const INPUT_VERSION: u32 = 3;
const PERIODIC_INPUT_VERSION: u32 = 4;
const CAPILLARY_INPUT_VERSION: u32 = 5;
const WETTING_INPUT_VERSION: u32 = 6;
const THERMAL_INPUT_VERSION: u32 = 7;
const SOLID_INPUT_VERSION: u32 = 8;
const OPEN_INPUT_VERSION: u32 = 9;
const MOVING_INPUT_VERSION: u32 = 10;
const LIQUID_PAIR_INPUT_VERSION: u32 = 11;
const CUDA_PRESSURE_INPUT_VERSION: u32 = 12;
const SOLID_MASK_INPUT_VERSION: u32 = 13;
const NO_SLIP_INPUT_VERSION: u32 = 14;
const LIMITED_MOMENTUM_INPUT_VERSION: u32 = 15;
const SPANNING_BOX_INPUT_VERSION: u32 = 16;
const MULTIGRID_INPUT_VERSION: u32 = 17;
const CUDA_MULTIGRID_INPUT_VERSION: u32 = 18;
const CUT_INPUT_VERSION: u32 = 19;
const CENTERED_INPUT_VERSION: u32 = 20;
const INCREMENTAL_INPUT_VERSION: u32 = 21;
const CUDA_CENTERED_INPUT_VERSION: u32 = 22;
const INCREMENTAL_CUT_INPUT_VERSION: u32 = 23;
const PLIC_INPUT_VERSION: u32 = 24;
const PLIC_CUT_INPUT_VERSION: u32 = 25;

pub(crate) const WATER_AIR_METHOD_LABEL: &str = "Voxel Water/Air · matched donor / strain";

pub(crate) fn method_label(
    constituents: VoxelConstituents,
    momentum: MomentumTransport,
    geometric_interface: bool,
) -> &'static str {
    if geometric_interface {
        return match constituents {
            VoxelConstituents::LiquidGas => "Voxel Water/Air · PLIC with interface substeps",
            VoxelConstituents::ImmiscibleLiquids => {
                "Voxel immiscible liquids · PLIC with interface substeps"
            }
            VoxelConstituents::MiscibleLiquids { .. } => {
                "Voxel miscible liquids · PLIC unavailable"
            }
        };
    }
    if momentum == MomentumTransport::Incremental {
        return match constituents {
            VoxelConstituents::LiquidGas => "Voxel Water/Air · incremental pressure",
            VoxelConstituents::ImmiscibleLiquids => {
                "Voxel immiscible liquids · incremental pressure"
            }
            VoxelConstituents::MiscibleLiquids { .. } => {
                "Voxel miscible liquids · incremental pressure"
            }
        };
    }
    if momentum == MomentumTransport::Centered {
        return match constituents {
            VoxelConstituents::LiquidGas => "Voxel Water/Air · centered SSPRK3",
            VoxelConstituents::ImmiscibleLiquids => "Voxel immiscible liquids · centered SSPRK3",
            VoxelConstituents::MiscibleLiquids { .. } => "Voxel miscible liquids · centered SSPRK3",
        };
    }
    if momentum == MomentumTransport::LimitedLinear {
        return match constituents {
            VoxelConstituents::LiquidGas => "Voxel Water/Air · limited linear momentum",
            VoxelConstituents::ImmiscibleLiquids => {
                "Voxel immiscible liquids · limited linear momentum"
            }
            VoxelConstituents::MiscibleLiquids { .. } => {
                "Voxel miscible liquids · limited linear momentum"
            }
        };
    }
    match constituents {
        VoxelConstituents::LiquidGas => WATER_AIR_METHOD_LABEL,
        VoxelConstituents::ImmiscibleLiquids => "Voxel immiscible liquids · matched donor / strain",
        VoxelConstituents::MiscibleLiquids { .. } => {
            "Voxel miscible liquids · matched donor / diffusion / strain"
        }
    }
}

pub(crate) fn pressure_backend_label(backend: PressureBackend) -> &'static str {
    match backend {
        PressureBackend::Cpu => "CPU pressure",
        PressureBackend::Multigrid => "CPU multigrid PCG",
        PressureBackend::Cuda => "CUDA pressure",
        PressureBackend::CudaMultigrid => "CUDA multigrid PCG",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MaterialRole {
    Water,
    Air,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaletteEntry {
    id: u16,
    role: MaterialRole,
    color_srgb: [u8; 3],
    density_kg_m3: f64,
    dynamic_viscosity_pa_s: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialDocument {
    document_id: u64,
    revision: u64,
    counts_xyz: [u64; 3],
    spacing_m: [f64; 3],
    origin_m: [f64; 3],
    palette_version: u32,
    palette: [PaletteEntry; 2],
    /// Version one encodes one byte per ID (0/1/2), although the editor stores
    /// u16. This does not authorize unknown/truncated larger material IDs.
    cell_ids_base64: String,
}
impl InitialDocument {
    fn capture(editor: &ContentsEditor) -> Result<Self, RunSetError> {
        if editor.active() {
            return Err(RunSetError::Invalid("active contents stroke"));
        }
        let d = editor.document();
        let pair = d.materials();
        let ids = d
            .cells()
            .iter()
            .map(|&x| u8::try_from(x).map_err(|_| RunSetError::Invalid("initial material ID")))
            .collect::<Result<Vec<_>, _>>()?;
        let result = Self {
            document_id: d.id().0,
            revision: d.revision(),
            counts_xyz: d.geometry().counts().map(|n| n as u64),
            spacing_m: d.geometry().spacing(),
            origin_m: d.geometry().origin(),
            palette_version: 1,
            palette: [
                PaletteEntry {
                    id: 1,
                    role: MaterialRole::Water,
                    color_srgb: [45, 125, 215],
                    density_kg_m3: pair.liquid().density(),
                    dynamic_viscosity_pa_s: pair.liquid().viscosity(),
                },
                PaletteEntry {
                    id: 2,
                    role: MaterialRole::Air,
                    color_srgb: [135, 103, 49],
                    density_kg_m3: pair.gas().density(),
                    dynamic_viscosity_pa_s: pair.gas().viscosity(),
                },
            ],
            cell_ids_base64: STANDARD.encode(ids),
        };
        result.restore()?;
        Ok(result)
    }
    fn grid(&self) -> Result<GridGeometry, RunSetError> {
        if self
            .counts_xyz
            .iter()
            .any(|&n| !(4..=MAX_CONTENTS_EDGE as u64).contains(&n))
        {
            return Err(RunSetError::Unsupported("initial voxel counts"));
        }
        GridGeometry::new(self.counts_xyz, self.spacing_m, self.origin_m)
            .map_err(|_| RunSetError::Invalid("initial voxel geometry"))
    }
    fn materials(&self) -> Result<MaterialPair, RunSetError> {
        if self.palette_version != 1
            || self.palette[0].id != 1
            || self.palette[0].role != MaterialRole::Water
            || self.palette[0].color_srgb != [45, 125, 215]
            || self.palette[1].id != 2
            || self.palette[1].role != MaterialRole::Air
            || self.palette[1].color_srgb != [135, 103, 49]
        {
            return Err(RunSetError::Unsupported("initial voxel palette"));
        }
        let p = self.palette.each_ref().map(|p| {
            MaterialProperties::new(p.density_kg_m3, p.dynamic_viscosity_pa_s)
                .map_err(|_| RunSetError::Invalid("captured material coefficients"))
        });
        let [liquid, gas] = p;
        Ok(MaterialPair::new(liquid?, gas?))
    }
    fn restore(&self) -> Result<InitialContents, RunSetError> {
        let grid = self.grid()?;
        let n = grid.cell_len();
        // Protect decoded output before allocating. The bounded file owner also
        // limits the encoded JSON/string; no caller length grants more cells.
        if self.cell_ids_base64.len() != n.div_ceil(3) * 4 {
            return Err(RunSetError::Invalid("initial payload encoded length"));
        }
        let mut decoded = Vec::new();
        decoded
            .try_reserve_exact(n + 2)
            .map_err(|_| RunSetError::Invalid("initial payload allocation"))?;
        decoded.resize(n + 2, 0);
        let length = STANDARD
            .decode_slice(&self.cell_ids_base64, &mut decoded)
            .map_err(|_| RunSetError::Invalid("initial payload base64"))?;
        if length != n || decoded[..n].iter().any(|&x| x > 2) {
            return Err(RunSetError::Invalid("initial payload IDs/length"));
        }
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(n)
            .map_err(|_| RunSetError::Invalid("initial ID allocation"))?;
        cells.extend(decoded[..n].iter().map(|&x| u16::from(x)));
        InitialContents::restore(
            SceneObjectId(self.document_id),
            self.revision,
            grid,
            self.materials()?,
            &cells,
        )
        .map_err(|_| RunSetError::Invalid("initial document/palette"))
    }
}
/// Nonallocating method-specific representability admission, after strict
/// document restoration. This does not predict timestep arithmetic or guarantee
/// that numerical/recording allocations will succeed. Both endpoint phases are
/// supported, including their half-cell contributions and binary interface rho.
fn numerical_geometry(document: &InitialContents, pair: MaterialPair) -> Result<(), RunSetError> {
    let fail = || RunSetError::Invalid("voxel numerical geometry representability");
    let positive = |x: f64| x.is_normal() && x > 0.0;
    let grid = document.geometry();
    let v = grid.cell_volume();
    let densities = [pair.liquid().density(), pair.gas().density()];
    let domain_volume = v * grid.cell_len() as f64;
    if !positive(v) || !positive(0.5 * v) || !positive(domain_volume) {
        return Err(fail());
    }
    for rho in densities {
        if !positive(rho * v) || !positive((0.5 * rho) * v) || !positive(rho * domain_volume) {
            return Err(fail());
        }
    }
    for (count, rho) in document.counts()[1..].iter().zip(densities) {
        if *count > 0 {
            let volume = *count as f64 * v;
            if !positive(volume) || !positive(volume * rho) {
                return Err(fail());
            }
        }
    }
    let h = grid.spacing();
    let areas = [h[1] * h[2], h[0] * h[2], h[0] * h[1]];
    let face_densities = [
        densities[0],
        densities[1],
        0.5 * densities[0] + 0.5 * densities[1],
    ];
    let mut diagonal = 0.0;
    for d in 0..3 {
        let mut largest_weight = 0.0_f64;
        for rho in face_densities {
            // Constructor checks reciprocal/product; actual operator weights
            // use direct division. Check both distinct rounded expressions.
            let acceleration = 1.0 / (rho * h[d]);
            let constructor_weight = areas[d] * acceleration;
            let weight = areas[d] / (rho * h[d]);
            if !positive(areas[d])
                || !positive(acceleration)
                || !positive(constructor_weight)
                || !positive(weight)
                || !positive(rho * v)
            {
                return Err(fail());
            }
            largest_weight = largest_weight.max(weight);
        }
        // Interior cell has two faces per axis; every possible binary row is
        // bounded by this positive sum, in the operator's X/Y/Z order.
        diagonal += largest_weight;
        diagonal += largest_weight;
    }
    if !positive(diagonal) {
        return Err(fail());
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DraftKind {
    VoxelInitialContents,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftEnvelope {
    schema_version: u32,
    kind: DraftKind,
    document: InitialDocument,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    settings: Option<DraftSettings>,
    sha256: [u8; 32],
}

/// Editable solver settings, including intermediate combinations not yet ready to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftSettings {
    pub periodic_axes: [bool; 3],
    pub surface_tension_n_m: f64,
    pub wall_contact_angles_deg: [[Option<f64>; 2]; 3],
    pub thermal: Option<ThermalSetup>,
    pub solid_box_planes: Option<[[usize; 3]; 2]>,
    pub solid_motion: SolidMotion,
    pub open_boundaries: OpenBoundaries,
    pub gravity_m_s2: [f64; 3],
    pub requested_dt_s: f64,
    pub requested_steps: usize,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pub liquid_pair: Option<LiquidPairSetup>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pub solid_mask_base64: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pub no_slip_walls: Option<NoSlipWalls>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pub momentum_transport: Option<MomentumTransport>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pub geometric_interface: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pub cut: Option<CutRecipe>,
}

impl DraftSettings {
    pub fn solid_mask(&self, grid: &GridGeometry) -> Result<Option<SolidMask>, RunSetError> {
        decode_solid_mask(
            grid,
            self.solid_box_planes,
            self.solid_mask_base64.as_deref(),
        )
    }

    fn validate(&self) -> Result<(), RunSetError> {
        if self.cut.is_some()
            && (self.solid_box_planes.is_some()
                || self.solid_mask_base64.is_some()
                || self.solid_motion != SolidMotion::Fixed)
        {
            return Err(RunSetError::Invalid(
                "cut cells require a single fixed solid",
            ));
        }
        if self.no_slip_walls.is_some_and(NoSlipWalls::is_empty) {
            return Err(RunSetError::Invalid("voxel no-slip wall encoding"));
        }
        if self.momentum_transport == Some(MomentumTransport::DonorCell) {
            return Err(RunSetError::Invalid("voxel momentum transport encoding"));
        }
        if let Some(enabled) = self.geometric_interface {
            if !enabled {
                return Err(RunSetError::Invalid("voxel geometric interface encoding"));
            }
            validate_geometric_interface(
                self.momentum_transport.unwrap_or_default(),
                self.thermal.is_some(),
                self.liquid_pair
                    .is_some_and(|p| p.diffusivity_m2_s.is_some()),
                self.cut.as_ref().is_some_and(|c| c.local_transport),
            )
            .map_err(RunSetError::Unsupported)?;
        }
        if self.momentum_transport == Some(MomentumTransport::Incremental)
            && (!self.open_boundaries.is_empty() || self.solid_motion != SolidMotion::Fixed)
        {
            return Err(RunSetError::Invalid(
                "incremental pressure requires closed or periodic boundaries and fixed solids",
            ));
        }
        let driving = match self.solid_motion {
            SolidMotion::Fixed => [0.0; 4],
            SolidMotion::Prescribed {
                acceleration_m_s2: [x, y, z],
                ..
            } => [x, y, z, 0.0],
            SolidMotion::FreeTranslation {
                applied_force_n: [x, y, z],
                mass_kg,
                ..
            } => [x, y, z, mass_kg],
        };
        let scalars = [self.requested_dt_s, self.surface_tension_n_m]
            .into_iter()
            .chain(self.gravity_m_s2)
            .chain(self.solid_motion.initial_velocity())
            .chain(driving)
            .chain(self.wall_contact_angles_deg.into_iter().flatten().flatten());
        let open = self
            .open_boundaries
            .0
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|face| {
                let inflow = face.inflow();
                let boundary = match face {
                    OpenFace::Pressure { pressure_pa, .. } => pressure_pa,
                    OpenFace::VelocityInlet { speed_m_s, .. } => speed_m_s,
                };
                [boundary, inflow.liquid_fraction, inflow.temperature_kelvin]
            });
        let thermal = self.thermal.into_iter().flat_map(|values| {
            values
                .initial_kelvin
                .into_iter()
                .chain(values.specific_heat_j_kg_k)
                .chain(values.conductivity_w_m_k)
                .chain(
                    values
                        .wall_temperature_kelvin
                        .into_iter()
                        .flatten()
                        .flatten(),
                )
        });
        let liquid = self.liquid_pair.into_iter().flat_map(|values| {
            values
                .density_kg_m3
                .into_iter()
                .chain(values.viscosity_pa_s)
                .chain(values.diffusivity_m2_s)
        });
        if !scalars
            .chain(open)
            .chain(thermal)
            .chain(liquid)
            .all(f64::is_finite)
        {
            return Err(RunSetError::Invalid("nonfinite voxel draft setting"));
        }
        Ok(())
    }
}

/// An immutable saved draft revision; Vacuum is legal and session history is not saved.
#[derive(Debug, Clone, PartialEq)]
pub struct DraftRevision {
    document: InitialDocument,
    settings: Option<DraftSettings>,
    cut: Option<CutModel>,
    sha256: [u8; 32],
}
impl DraftRevision {
    #[cfg(test)]
    pub fn capture(editor: &ContentsEditor) -> Result<Self, RunSetError> {
        Self::capture_with_settings(editor, None, None)
    }
    pub fn capture_with_settings(
        editor: &ContentsEditor,
        mut settings: Option<DraftSettings>,
        cut: Option<CutModel>,
    ) -> Result<Self, RunSetError> {
        let document = InitialDocument::capture(editor)?;
        if let Some(cut) = &cut {
            let settings = settings
                .as_mut()
                .ok_or(RunSetError::Invalid("missing cut-cell settings"))?;
            settings.cut = Some(cut.recipe(editor.document().geometry())?);
        } else if settings.as_ref().is_some_and(|s| s.cut.is_some()) {
            return Err(RunSetError::Invalid("missing cut-cell geometry"));
        }
        if let Some(settings) = &settings {
            settings.solid_mask(editor.document().geometry())?;
        }
        let sha256 = draft_digest(&document, settings.as_ref())?;
        Ok(Self {
            cut,
            document,
            settings,
            sha256,
        })
    }
    pub fn restore(&self) -> Result<ContentsEditor, RunSetError> {
        self.validate()?;
        Ok(ContentsEditor::new(self.document.restore()?))
    }
    #[cfg(test)]
    pub fn digest(&self) -> [u8; 32] {
        self.sha256
    }
    pub fn cut(&self) -> Option<&CutModel> {
        self.cut.as_ref()
    }
    pub fn settings(&self) -> Option<&DraftSettings> {
        self.settings.as_ref()
    }
    pub fn validate(&self) -> Result<(), RunSetError> {
        if draft_digest(&self.document, self.settings.as_ref())? != self.sha256 {
            return Err(RunSetError::Integrity("initial draft digest"));
        }
        let document = self.document.restore()?;
        if let Some(settings) = &self.settings {
            settings.solid_mask(document.geometry())?;
        }
        Ok(())
    }
    pub fn publish(&self, path: &Path) -> Result<(), RunSetError> {
        self.validate()?;
        publish_new(
            path,
            &serde_json::to_vec(&DraftEnvelope {
                schema_version: self.version(),
                kind: DraftKind::VoxelInitialContents,
                document: self.document.clone(),
                settings: self.settings.clone(),
                sha256: self.sha256,
            })?,
            MAX_BYTES,
        )
    }
    pub fn open(path: &Path) -> Result<Self, RunSetError> {
        Self::decode(&super::read_document(path, MAX_BYTES)?)
    }
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, RunSetError> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(RunSetError::Invalid("manifest byte limit"));
        }
        let e: DraftEnvelope = super::decode_one_of_versions(
            bytes,
            &[
                DRAFT_VERSION,
                SCENE_DRAFT_VERSION,
                LIQUID_PAIR_DRAFT_VERSION,
                SOLID_MASK_DRAFT_VERSION,
                NO_SLIP_DRAFT_VERSION,
                LIMITED_MOMENTUM_DRAFT_VERSION,
                CUT_DRAFT_VERSION,
                CENTERED_DRAFT_VERSION,
                INCREMENTAL_DRAFT_VERSION,
                INCREMENTAL_CUT_DRAFT_VERSION,
                PLIC_DRAFT_VERSION,
                PLIC_CUT_DRAFT_VERSION,
            ],
        )?;
        if e.schema_version != CENTERED_DRAFT_VERSION
            && matches!(
                e.schema_version,
                CUT_DRAFT_VERSION | INCREMENTAL_CUT_DRAFT_VERSION | PLIC_CUT_DRAFT_VERSION
            ) != e.settings.as_ref().is_some_and(|s| s.cut.is_some())
        {
            return Err(RunSetError::Unsupported("voxel draft version and settings"));
        }
        if draft_digest(&e.document, e.settings.as_ref())? != e.sha256 {
            return Err(RunSetError::Integrity("initial draft digest"));
        }
        let cut = e
            .settings
            .as_ref()
            .and_then(|s| s.cut.as_ref())
            .map(|c| c.restore(&e.document.grid()?))
            .transpose()?;
        let result = Self {
            cut,
            document: e.document,
            settings: e.settings,
            sha256: e.sha256,
        };
        if e.schema_version != result.version() {
            return Err(RunSetError::Unsupported("voxel draft version and settings"));
        }
        result.validate()?;
        Ok(result)
    }
    fn version(&self) -> u32 {
        if self.settings.as_ref().and_then(|s| s.geometric_interface) == Some(true) {
            return if self.cut.is_some() {
                PLIC_CUT_DRAFT_VERSION
            } else {
                PLIC_DRAFT_VERSION
            };
        }
        if self.settings.as_ref().and_then(|s| s.momentum_transport)
            == Some(MomentumTransport::Incremental)
        {
            return if self.cut.is_some() {
                INCREMENTAL_CUT_DRAFT_VERSION
            } else {
                INCREMENTAL_DRAFT_VERSION
            };
        }
        if self.settings.as_ref().and_then(|s| s.momentum_transport)
            == Some(MomentumTransport::Centered)
        {
            return CENTERED_DRAFT_VERSION;
        }
        if self.settings.as_ref().is_some_and(|s| s.cut.is_some()) {
            return CUT_DRAFT_VERSION;
        }
        if self
            .settings
            .as_ref()
            .is_some_and(|s| s.momentum_transport.is_some())
        {
            return LIMITED_MOMENTUM_DRAFT_VERSION;
        }
        if self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.no_slip_walls.is_some())
        {
            return NO_SLIP_DRAFT_VERSION;
        }
        if self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.solid_mask_base64.is_some())
        {
            return SOLID_MASK_DRAFT_VERSION;
        }
        if self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.liquid_pair.is_some())
        {
            LIQUID_PAIR_DRAFT_VERSION
        } else if self.settings.is_some() {
            SCENE_DRAFT_VERSION
        } else {
            DRAFT_VERSION
        }
    }
}

fn draft_digest(
    document: &InitialDocument,
    settings: Option<&DraftSettings>,
) -> Result<[u8; 32], RunSetError> {
    if let Some(settings) = settings {
        settings.validate()?;
        digest(&(document, settings))
    } else {
        digest(document)
    }
}

pub(crate) fn encode_solid_mask(mask: &SolidMask) -> Result<String, RunSetError> {
    mask.packed_bytes()
        .map(|bytes| STANDARD.encode(bytes))
        .map_err(|_| RunSetError::Invalid("voxel solid mask capacity"))
}

fn decode_solid_mask(
    grid: &GridGeometry,
    planes: Option<[[usize; 3]; 2]>,
    encoded: Option<&str>,
) -> Result<Option<SolidMask>, RunSetError> {
    let Some(encoded) = encoded else {
        return Ok(None);
    };
    if planes.is_some() || encoded.len() != grid.cell_len().div_ceil(8).div_ceil(3) * 4 {
        return Err(RunSetError::Invalid("voxel solid mask geometry"));
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| RunSetError::Invalid("voxel solid mask encoding"))?;
    Ok(Some(SolidMask::from_packed_bytes(grid, &bytes).map_err(
        |_| RunSetError::Invalid("voxel solid mask geometry"),
    )?))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum InputKind {
    VoxelMaterialConstructorZero,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Method {
    MatchedDonorStrainJacobiV1,
    MatchedDonorStrainMultigridV1,
    LimitedLinearMomentumStrainV1,
    CenteredSsprk3V1,
    IncrementalPressureSsprk3V1,
    CudaCenteredSsprk3V1,
    PlicInterfaceSubstepsV1,
}
impl Method {
    // Older centered cut inputs used host transport even with CUDA pressure.
    fn for_capture(
        momentum: MomentumTransport,
        backend: PressureBackend,
        cut: bool,
        geometric_interface: bool,
    ) -> Self {
        if geometric_interface {
            Self::PlicInterfaceSubstepsV1
        } else if momentum == MomentumTransport::Centered && backend.is_cuda() && cut {
            Self::CudaCenteredSsprk3V1
        } else {
            Self::for_solver(momentum, backend)
        }
    }
    fn for_solver(momentum: MomentumTransport, backend: PressureBackend) -> Self {
        match (momentum, backend) {
            (MomentumTransport::Incremental, _) => Self::IncrementalPressureSsprk3V1,
            (MomentumTransport::Centered, _) => Self::CenteredSsprk3V1,
            (MomentumTransport::LimitedLinear, _) => Self::LimitedLinearMomentumStrainV1,
            (_, PressureBackend::Multigrid | PressureBackend::CudaMultigrid) => {
                Self::MatchedDonorStrainMultigridV1
            }
            (_, PressureBackend::Cpu | PressureBackend::Cuda) => Self::MatchedDonorStrainJacobiV1,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Walls {
    ClosedFreeSlip,
    PeriodicPairs([bool; 3]),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum InitialVelocity {
    Zero,
    ProjectedInlets,
    ProjectedBodyFrame,
}
impl InitialVelocity {
    fn for_physics(open: OpenBoundaries, motion: SolidMotion) -> Self {
        if open.has_velocity_inlet() {
            Self::ProjectedInlets
        } else if motion.initial_velocity().into_iter().any(|v| v != 0.0) {
            Self::ProjectedBodyFrame
        } else {
            Self::Zero
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PressurePolicy {
    pub relative_residual: f64,
    pub absolute_residual: f64,
    pub divergence_limit: f64,
    pub max_iterations: usize,
}
impl PressurePolicy {
    fn settings(&self) -> PressureSettings {
        PressureSettings {
            relative_residual: self.relative_residual,
            absolute_residual: self.absolute_residual,
            divergence_limit: self.divergence_limit,
            max_iterations: self.max_iterations,
        }
    }
}
/// Future declarations are copied into FrozenInput once; callers cannot mutate
/// the stored policy by changing their original value afterward.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionPolicy {
    pub requested_dt_s: f64,
    pub requested_steps: usize,
    pub gravity_m_s2: [f64; 3],
    pub pressure: PressurePolicy,
    pub numerical_memory_limit_bytes: usize,
    pub recording: ArchiveBudget,
    pub executor: ExecutorDeclaration,
}
impl ExecutionPolicy {
    fn validate(&self, minimum: usize) -> Result<(), RunSetError> {
        if !self.requested_dt_s.is_normal()
            || self.requested_dt_s <= 0.0
            || !(1..=10_000).contains(&self.requested_steps)
            || !(self.requested_dt_s * self.requested_steps as f64).is_normal()
            || !self.gravity_m_s2.iter().all(|x| x.is_finite())
            || !(1..=20_000).contains(&self.pressure.max_iterations)
            || ![
                self.pressure.relative_residual,
                self.pressure.absolute_residual,
                self.pressure.divergence_limit,
            ]
            .iter()
            .all(|x| x.is_normal() && *x > 0.0)
        {
            return Err(RunSetError::Invalid(
                "voxel interval/pressure/gravity policy",
            ));
        }
        self.recording.limits().validate()?;
        if self.recording.max_records < self.requested_steps + 1 {
            return Err(RunSetError::Invalid(
                "voxel constructor/step retention count",
            ));
        }
        self.executor.validate()?;
        if self.numerical_memory_limit_bytes < minimum
            || self.numerical_memory_limit_bytes
                > rheon::recording::VoxelMaterialMetadata::MAX_NUMERICAL_BYTES
        {
            return Err(RunSetError::Invalid("voxel numerical payload budget"));
        }
        Ok(())
    }
}

pub(crate) fn numerical_payload(
    grid: &GridGeometry,
    mask: Option<&SolidMask>,
    tension: f64,
    thermal: bool,
    motion: SolidMotion,
    momentum: MomentumTransport,
    backend: PressureBackend,
) -> Result<usize, RunSetError> {
    match mask {
        Some(mask) => VoxelMaterialSimulation::minimum_payload_with_solid_mask(
            mask, tension, thermal, motion, backend,
        ),
        None => VoxelMaterialSimulation::minimum_payload_with_backend(
            grid, tension, thermal, motion, backend,
        ),
    }
    .and_then(|minimum| {
        minimum
            .checked_add(momentum.additional_payload(grid)?)
            .ok_or(VoxelMaterialError::CapacityOverflow)
    })
    .map_err(|_| RunSetError::Invalid("voxel physical settings"))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalSetup {
    /// One initial temperature per authored material in Water/Air order.
    pub initial_kelvin: [f64; 2],
    pub specific_heat_j_kg_k: [f64; 2],
    pub conductivity_w_m_k: [f64; 2],
    pub wall_temperature_kelvin: [[Option<f64>; 2]; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiquidPairSetup {
    pub density_kg_m3: [f64; 2],
    pub viscosity_pa_s: [f64; 2],
    pub diffusivity_m2_s: Option<f64>,
}

impl Default for LiquidPairSetup {
    fn default() -> Self {
        Self {
            density_kg_m3: [1000.0, 1100.0],
            viscosity_pa_s: [0.001, 0.003],
            diffusivity_m2_s: None,
        }
    }
}

impl LiquidPairSetup {
    pub fn constituents(self) -> VoxelConstituents {
        self.diffusivity_m2_s
            .map_or(VoxelConstituents::ImmiscibleLiquids, |diffusivity_m2_s| {
                VoxelConstituents::MiscibleLiquids { diffusivity_m2_s }
            })
    }

    fn materials(self) -> Result<MaterialPair, RunSetError> {
        let endpoint = |d: usize| {
            MaterialProperties::new(self.density_kg_m3[d], self.viscosity_pa_s[d])
                .map_err(|_| RunSetError::Invalid("voxel liquid properties"))
        };
        Ok(MaterialPair::new(endpoint(0)?, endpoint(1)?))
    }

    pub fn validate(self, surface_tension: f64) -> Result<(), RunSetError> {
        self.materials()?;
        if self
            .diffusivity_m2_s
            .is_some_and(|v| !v.is_normal() || v <= 0.0 || surface_tension != 0.0)
        {
            return Err(RunSetError::Invalid(
                "miscible liquids require positive diffusivity and zero interfacial tension",
            ));
        }
        Ok(())
    }
}

impl Default for ThermalSetup {
    fn default() -> Self {
        Self {
            initial_kelvin: [293.15; 2],
            specific_heat_j_kg_k: [4180.0, 1005.0],
            conductivity_w_m_k: [0.60, 0.026],
            wall_temperature_kelvin: [[None; 2]; 3],
        }
    }
}

impl ThermalSetup {
    pub(crate) fn config(self) -> ThermalConfig {
        ThermalConfig {
            specific_heat_j_kg_k: self.specific_heat_j_kg_k,
            conductivity_w_m_k: self.conductivity_w_m_k,
            wall_temperature_kelvin: self.wall_temperature_kelvin,
        }
    }

    pub(crate) fn validate(self, periodic: [bool; 3]) -> Result<(), String> {
        self.config()
            .validate(periodic)
            .map_err(|e| e.to_string())?;
        if self
            .initial_kelvin
            .into_iter()
            .any(|v| !v.is_normal() || v <= 0.0)
        {
            return Err(
                "Initial Water/Air temperatures must be positive normal values in kelvin".into(),
            );
        }
        Ok(())
    }

    fn initial_temperature(self, water: bool) -> f64 {
        self.initial_kelvin[usize::from(!water)]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputPayload {
    kind: InputKind,
    method: Method,
    walls: Walls,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    surface_tension_n_m: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    wall_contact_angles_deg: Option<[[Option<f64>; 2]; 3]>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    thermal: Option<ThermalSetup>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    solid_box_planes: Option<[[usize; 3]; 2]>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    open_boundaries: Option<OpenBoundaries>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    solid_motion: Option<SolidMotion>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    liquid_pair: Option<LiquidPairSetup>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    pressure_backend: Option<PressureBackend>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    solid_mask_base64: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    no_slip_walls: Option<NoSlipWalls>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_present"
    )]
    cut: Option<CutRecipe>,
    initial_velocity: InitialVelocity,
    initial: InitialDocument,
    execution: ExecutionPolicy,
}
fn read_present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputEnvelope {
    schema_version: u32,
    input: InputPayload,
    sha256: [u8; 32],
}
/// Validated owned constructor-zero recipe, including the phase transport method.
#[derive(Debug, Clone, PartialEq)]
pub struct FrozenInput {
    input: InputPayload,
    cut: Option<CutModel>,
    sha256: [u8; 32],
}

#[derive(Default)]
pub struct CapturePhysics {
    pub periodic_axes: [bool; 3],
    pub surface_tension_n_m: f64,
    pub wall_contact_angles: WallContactAngles,
    pub no_slip_walls: NoSlipWalls,
    pub momentum_transport: MomentumTransport,
    pub geometric_interface: bool,
    pub thermal: Option<ThermalSetup>,
    pub solid_box: Option<SolidBox>,
    pub solid_mask: Option<SolidMask>,
    pub cut: Option<CutModel>,
    pub open_boundaries: OpenBoundaries,
    pub solid_motion: SolidMotion,
    pub liquid_pair: Option<LiquidPairSetup>,
    pub pressure_backend: PressureBackend,
}
impl FrozenInput {
    #[cfg(test)]
    pub fn capture(
        editor: &ContentsEditor,
        execution: ExecutionPolicy,
    ) -> Result<Self, RunSetError> {
        Self::capture_with_physics(editor, execution, CapturePhysics::default())
    }
    pub fn capture_with_physics(
        editor: &ContentsEditor,
        execution: ExecutionPolicy,
        physics: CapturePhysics,
    ) -> Result<Self, RunSetError> {
        let CapturePhysics {
            periodic_axes,
            surface_tension_n_m,
            wall_contact_angles,
            no_slip_walls,
            momentum_transport,
            geometric_interface,
            thermal,
            solid_box,
            solid_mask,
            cut,
            open_boundaries,
            solid_motion,
            liquid_pair,
            pressure_backend,
        } = physics;
        // Check momentum before encoding the method. The PLIC recipe
        // implies host donor momentum and cannot encode an override.
        if geometric_interface {
            validate_geometric_interface(
                momentum_transport,
                thermal.is_some(),
                liquid_pair.is_some_and(|p| p.diffusivity_m2_s.is_some()),
                cut.as_ref().is_some_and(|c| c.local_transport),
            )
            .map_err(RunSetError::Unsupported)?;
        }
        let initial = InitialDocument::capture(editor)?;
        if solid_mask
            .as_ref()
            .is_some_and(|mask| mask.geometry() != editor.document().geometry())
        {
            return Err(RunSetError::Invalid("voxel solid mask grid"));
        }
        let input = InputPayload {
            kind: InputKind::VoxelMaterialConstructorZero,
            method: Method::for_capture(
                momentum_transport,
                pressure_backend,
                cut.is_some(),
                geometric_interface,
            ),
            walls: if periodic_axes.contains(&true) {
                Walls::PeriodicPairs(periodic_axes)
            } else {
                Walls::ClosedFreeSlip
            },
            surface_tension_n_m: (surface_tension_n_m != 0.0).then_some(surface_tension_n_m),
            wall_contact_angles_deg: (!wall_contact_angles.is_empty())
                .then_some(wall_contact_angles.0),
            thermal,
            solid_box_planes: solid_box.map(|solid| {
                let (lo, hi) = solid.bounds();
                [lo, hi]
            }),
            open_boundaries: (!open_boundaries.is_empty()).then_some(open_boundaries),
            solid_motion: (solid_motion != SolidMotion::Fixed).then_some(solid_motion),
            liquid_pair,
            pressure_backend: (pressure_backend != PressureBackend::Cpu)
                .then_some(pressure_backend),
            solid_mask_base64: solid_mask.as_ref().map(encode_solid_mask).transpose()?,
            cut: cut
                .as_ref()
                .map(|c| c.recipe(editor.document().geometry()))
                .transpose()?,
            no_slip_walls: (!no_slip_walls.is_empty()).then_some(no_slip_walls),
            initial_velocity: InitialVelocity::for_physics(open_boundaries, solid_motion),
            initial,
            execution,
        };
        let sha256 = digest(&input)?;
        let result = Self { input, cut, sha256 };
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<(), RunSetError> {
        if digest(&self.input)? != self.sha256 {
            return Err(RunSetError::Integrity("voxel frozen input digest"));
        }
        let open = self.open_boundaries();
        let motion = self.solid_motion();
        if self.input.no_slip_walls.is_some_and(NoSlipWalls::is_empty) {
            return Err(RunSetError::Invalid("voxel no-slip wall encoding"));
        }
        self.no_slip_walls()
            .validate(self.periodic_axes(), open)
            .map_err(|_| RunSetError::Invalid("voxel no-slip wall faces"))?;
        if self.momentum_transport() == MomentumTransport::Incremental
            && (!open.is_empty() || motion != SolidMotion::Fixed)
        {
            return Err(RunSetError::Invalid(
                "incremental pressure requires closed or periodic boundaries and fixed solids",
            ));
        }
        if self.input.pressure_backend == Some(PressureBackend::Cpu)
            || (self.input.method
                != Method::for_solver(self.momentum_transport(), self.pressure_backend())
                && self.input.method
                    != Method::for_capture(
                        self.momentum_transport(),
                        self.pressure_backend(),
                        self.cut.is_some(),
                        self.geometric_interface(),
                    ))
        {
            return Err(RunSetError::Invalid("voxel pressure backend encoding"));
        }
        if (self.input.open_boundaries.is_some() && open.is_empty())
            || self.input.solid_motion == Some(SolidMotion::Fixed)
            || self.input.initial_velocity != InitialVelocity::for_physics(open, motion)
        {
            return Err(RunSetError::Invalid("voxel startup mode"));
        }
        open.validate(self.periodic_axes())
            .and_then(|()| {
                open.validate_wall_settings(
                    self.wall_contact_angles(),
                    self.thermal().map(ThermalSetup::config),
                )
            })
            .map_err(|_| RunSetError::Invalid("voxel open boundaries"))?;
        let translating_solid = self.solid_planes().is_some() || self.has_solid_mask();
        if self.geometric_interface() && self.cut().is_none() {
            // RVM22 can carry openings transverse to a translating body.
            // Openings cannot share a periodic motion axis.
            motion.validate_in_frame(translating_solid, self.periodic_axes())
        } else {
            motion.validate(translating_solid, self.periodic_axes(), !open.is_empty())
        }
        .map_err(|_| RunSetError::Invalid("voxel solid motion"))?;
        if self.input.walls == Walls::PeriodicPairs([false; 3]) {
            return Err(RunSetError::Invalid(
                "voxel periodic pairs require a periodic axis",
            ));
        }
        if self
            .input
            .surface_tension_n_m
            .is_some_and(|sigma| !sigma.is_finite() || sigma <= 0.0)
        {
            return Err(RunSetError::Invalid("voxel surface tension"));
        }
        if self.input.wall_contact_angles_deg.is_some() && self.wall_contact_angles().is_empty() {
            return Err(RunSetError::Invalid(
                "voxel wetting profile requires a contact angle",
            ));
        }
        self.wall_contact_angles()
            .validate(self.periodic_axes(), self.surface_tension())
            .map_err(|_| RunSetError::Invalid("voxel wall contact angles"))?;
        if let Some(thermal) = self.input.thermal {
            thermal
                .validate(self.periodic_axes())
                .map_err(|_| RunSetError::Invalid("voxel thermal input"))?;
        }
        let document = self.input.initial.restore()?;
        // Occupancy inspection does not allocate a frozen fraction/ID pair or
        // misclassify a resource error as a request to fill a Vacuum hole.
        document.validate().map_err(|_| {
            RunSetError::Unsupported("Vacuum initial cells; fill with Air or Water")
        })?;
        if let Some(setup) = self.input.liquid_pair {
            setup.validate(self.surface_tension())?;
        }
        numerical_geometry(&document, self.materials()?)?;
        let grid = document.geometry();
        let solid = self.solid_box(grid)?;
        let mask = self.solid_mask(grid)?;
        if self.geometric_interface() {
            validate_geometric_interface(
                self.momentum_transport(),
                self.thermal().is_some(),
                self.constituents().miscible_diffusivity().is_some(),
                self.cut().is_some_and(|c| c.local_transport),
            )
            .map_err(RunSetError::Unsupported)?;
        }
        let minimum = if let Some(cut) = self.cut() {
            if self.has_solid_mask()
                || self.solid_planes().is_some()
                || self.input.cut.as_ref() != Some(&cut.recipe(grid)?)
            {
                return Err(RunSetError::Invalid("cut mesh constructor identity"));
            }
            cut.validate_physics(
                motion,
                self.surface_tension(),
                self.input.thermal.is_some(),
                self.constituents().miscible_diffusivity().is_some(),
                self.momentum_transport(),
            )
            .map_err(RunSetError::Unsupported)?;
            cut.numerical_bytes(
                grid,
                self.input.thermal.is_some(),
                self.momentum_transport(),
                self.pressure_backend(),
            )?
        } else {
            if self.input.cut.is_some() {
                return Err(RunSetError::Integrity("missing cut mesh geometry"));
            }
            numerical_payload(
                grid,
                mask.as_ref(),
                self.surface_tension(),
                self.input.thermal.is_some(),
                motion,
                self.momentum_transport(),
                self.pressure_backend(),
            )?
        };
        let minimum = if self.geometric_interface() {
            with_interface_payload(
                minimum,
                grid,
                self.periodic_axes(),
                open,
                solid,
                mask.as_ref(),
                self.cut(),
            )?
        } else {
            minimum
        };
        self.input.execution.validate(minimum)
    }
    pub fn cut(&self) -> Option<&CutModel> {
        self.cut.as_ref()
    }
    pub fn cut_bytes(&self) -> usize {
        self.cut().map_or(0, |c| c.geometry().allocated_bytes())
    }

    /// Owned immutable recipe payload and shared cut geometry.
    pub fn owned_capacity(&self) -> Result<usize, RunSetError> {
        let e = &self.input.execution.executor;
        [
            self.input.initial.cell_ids_base64.capacity(),
            self.cut_bytes(),
            self.input.cut.as_ref().map_or(0, CutRecipe::capacity),
            self.input
                .solid_mask_base64
                .as_ref()
                .map_or(0, String::capacity),
            e.id.capacity(),
            e.source_revision.capacity(),
            e.build_provenance.as_ref().map_or(0, String::capacity),
        ]
        .into_iter()
        .try_fold(std::mem::size_of::<Self>(), |n, c| {
            n.checked_add(c)
                .ok_or(RunSetError::Invalid("voxel recipe capacity"))
        })
    }
    pub fn digest(&self) -> [u8; 32] {
        self.sha256
    }
    pub fn execution(&self) -> &ExecutionPolicy {
        &self.input.execution
    }
    pub fn periodic_axes(&self) -> [bool; 3] {
        match self.input.walls {
            Walls::ClosedFreeSlip => [false; 3],
            Walls::PeriodicPairs(axes) => axes,
        }
    }
    pub fn surface_tension(&self) -> f64 {
        self.input.surface_tension_n_m.unwrap_or(0.0)
    }
    pub fn wall_contact_angles(&self) -> WallContactAngles {
        WallContactAngles(self.input.wall_contact_angles_deg.unwrap_or_default())
    }
    pub fn no_slip_walls(&self) -> NoSlipWalls {
        self.input.no_slip_walls.unwrap_or_default()
    }
    pub fn geometric_interface(&self) -> bool {
        self.input.method == Method::PlicInterfaceSubstepsV1
    }
    fn phase_transport(&self) -> PhaseTransport {
        if self.geometric_interface() {
            PhaseTransport::PlicWithInterfaceSubsteps
        } else {
            PhaseTransport::DonorCell
        }
    }
    pub fn momentum_transport(&self) -> MomentumTransport {
        match self.input.method {
            Method::MatchedDonorStrainJacobiV1
            | Method::MatchedDonorStrainMultigridV1
            | Method::PlicInterfaceSubstepsV1 => MomentumTransport::DonorCell,
            Method::LimitedLinearMomentumStrainV1 => MomentumTransport::LimitedLinear,
            Method::CenteredSsprk3V1 | Method::CudaCenteredSsprk3V1 => MomentumTransport::Centered,
            Method::IncrementalPressureSsprk3V1 => MomentumTransport::Incremental,
        }
    }
    pub fn thermal(&self) -> Option<ThermalSetup> {
        self.input.thermal
    }
    pub fn solid_planes(&self) -> Option<[[usize; 3]; 2]> {
        self.input.solid_box_planes
    }
    pub fn has_solid_mask(&self) -> bool {
        self.input.solid_mask_base64.is_some()
    }
    pub fn restore_solid_mask(&self) -> Result<Option<SolidMask>, RunSetError> {
        if !self.has_solid_mask() {
            return Ok(None);
        }
        let initial = &self.input.initial;
        let grid = GridGeometry::new(initial.counts_xyz, initial.spacing_m, initial.origin_m)
            .map_err(|_| RunSetError::Invalid("voxel solid mask grid"))?;
        self.solid_mask(&grid)
    }
    fn solid_mask(&self, grid: &GridGeometry) -> Result<Option<SolidMask>, RunSetError> {
        decode_solid_mask(
            grid,
            self.solid_planes(),
            self.input.solid_mask_base64.as_deref(),
        )
    }
    fn solid_mask_sha256(&self) -> Result<Option<[u8; 32]>, RunSetError> {
        self.input
            .solid_mask_base64
            .as_ref()
            .map(|encoded| {
                let bytes = STANDARD
                    .decode(encoded)
                    .map_err(|_| RunSetError::Invalid("voxel solid mask encoding"))?;
                Ok(Sha256::digest(bytes).into())
            })
            .transpose()
    }
    pub fn open_boundaries(&self) -> OpenBoundaries {
        self.input.open_boundaries.unwrap_or_default()
    }
    pub fn solid_motion(&self) -> SolidMotion {
        self.input.solid_motion.unwrap_or_default()
    }

    pub fn cuda_bulk(&self) -> bool {
        self.input.method == Method::CudaCenteredSsprk3V1
            || (self.momentum_transport() == MomentumTransport::Incremental
                && self.cut.is_some()
                && self.pressure_backend().is_cuda())
            || self
                .cut()
                .is_some_and(|c| c.local_transport && self.pressure_backend().is_cuda())
    }

    pub fn pressure_backend(&self) -> PressureBackend {
        self.input.pressure_backend.unwrap_or_default()
    }

    pub fn with_pressure_backend(
        &self,
        backend: PressureBackend,
        executor: ExecutorDeclaration,
    ) -> Result<Self, RunSetError> {
        self.validate()?;
        let mut result = self.clone();
        result.input.pressure_backend = (backend != PressureBackend::Cpu).then_some(backend);
        if self.pressure_backend() != backend {
            result.input.method = Method::for_capture(
                self.momentum_transport(),
                backend,
                self.cut.is_some(),
                self.geometric_interface(),
            );
        }
        result.input.execution.executor = executor;
        result.sha256 = digest(&result.input)?;
        result.validate()?;
        Ok(result)
    }

    pub fn constituents(&self) -> VoxelConstituents {
        self.input
            .liquid_pair
            .map_or(VoxelConstituents::LiquidGas, LiquidPairSetup::constituents)
    }

    fn materials(&self) -> Result<MaterialPair, RunSetError> {
        self.input.liquid_pair.map_or_else(
            || self.input.initial.materials(),
            LiquidPairSetup::materials,
        )
    }
    pub fn starts_at_rest(&self) -> bool {
        self.input.initial_velocity == InitialVelocity::Zero
    }

    fn solid_box(&self, grid: &GridGeometry) -> Result<Option<SolidBox>, RunSetError> {
        self.solid_planes()
            .map(|[lo, hi]| {
                SolidBox::new_with_periodic_axes(grid, lo, hi, self.periodic_axes())
                    .map_err(|_| RunSetError::Invalid("voxel solid box planes"))
            })
            .transpose()
    }
    pub fn initial_editor(&self) -> Result<ContentsEditor, RunSetError> {
        self.validate()?;
        Ok(ContentsEditor::new(self.input.initial.restore()?))
    }
    pub fn construct(&self) -> Result<RunSimulation, RunSetError> {
        RunSimulation::new(self.build_simulation()?, self.geometric_interface())
    }
    fn build_simulation(&self) -> Result<VoxelMaterialSimulation, RunSetError> {
        self.validate()?;
        let editor = ContentsEditor::new(self.input.initial.restore()?);
        let initial = editor
            .freeze()
            .map_err(|_| RunSetError::Invalid("filled initial input"))?;
        let mut temperatures = Vec::new();
        let thermal = if let Some(setup) = self.thermal() {
            temperatures
                .try_reserve_exact(initial.geometry().cell_len())
                .map_err(|_| RunSetError::Invalid("voxel initial temperature capacity"))?;
            temperatures.extend(
                initial
                    .liquid_fraction()
                    .iter()
                    .map(|&f| setup.initial_temperature(f == 1.0)),
            );
            Some(ThermalInput {
                config: setup.config(),
                temperature_kelvin: &temperatures,
            })
        } else {
            None
        };
        let grid = initial.geometry().clone();
        let materials = self.materials()?;
        let config = VoxelMaterialConfig {
            pressure: self.input.execution.pressure.settings(),
            gravity: self.input.execution.gravity_m_s2,
            memory_limit: self.input.execution.numerical_memory_limit_bytes,
        };
        let physics = VoxelMaterialPhysics {
            periodic_axes: self.periodic_axes(),
            surface_tension_n_m: self.surface_tension(),
            constituents: self.constituents(),
            wall_contact_angles: self.wall_contact_angles(),
            no_slip_walls: self.no_slip_walls(),
            momentum_transport: self.momentum_transport(),
            thermal,
            solid_box: self.solid_box(initial.geometry())?,
            open_boundaries: self.open_boundaries(),
            solid_motion: self.solid_motion(),
        };
        let backend = self.pressure_backend();
        if let Some(cut) = self.cut() {
            let make = if cut.local_transport {
                VoxelMaterialSimulation::new_with_subcycled_cut_cells
            } else {
                VoxelMaterialSimulation::new_with_cut_cells
            };
            let mut simulation = make(
                grid,
                materials,
                initial.liquid_fraction(),
                config,
                physics,
                backend,
                cut.geometry(),
            )
            .map_err(RunSetError::VoxelPressure)?;
            if self.cuda_bulk() {
                simulation
                    .enable_cuda_bulk(cut.device_bytes(backend, true)?)
                    .map_err(RunSetError::VoxelPressure)?;
            }
            return Ok(simulation);
        }
        match self.solid_mask(&grid)? {
            Some(mask) => VoxelMaterialSimulation::new_with_solid_mask(
                grid,
                materials,
                initial.liquid_fraction(),
                config,
                physics,
                backend,
                &mask,
            ),
            None => VoxelMaterialSimulation::new_with_pressure_backend(
                grid,
                materials,
                initial.liquid_fraction(),
                config,
                physics,
                backend,
            ),
        }
        .map_err(|error| match error {
            VoxelMaterialError::CudaPressureUnavailable(_)
            | VoxelMaterialError::CudaPressureFailure(_) => RunSetError::VoxelPressure(error),
            VoxelMaterialError::DisconnectedFluid => {
                RunSetError::Invalid("the solid mask must leave one connected fluid region")
            }
            _ => RunSetError::Invalid("voxel numerical constructor admission"),
        })
    }
    pub fn publish(&self, path: &Path) -> Result<(), RunSetError> {
        self.validate()?;
        publish_new(path, &serde_json::to_vec(&self.envelope())?, MAX_BYTES)
    }
    pub fn open(path: &Path) -> Result<Self, RunSetError> {
        let e = read_one_of_versions(
            path,
            &[
                INPUT_VERSION,
                PERIODIC_INPUT_VERSION,
                CAPILLARY_INPUT_VERSION,
                WETTING_INPUT_VERSION,
                THERMAL_INPUT_VERSION,
                SOLID_INPUT_VERSION,
                OPEN_INPUT_VERSION,
                MOVING_INPUT_VERSION,
                LIQUID_PAIR_INPUT_VERSION,
                CUDA_PRESSURE_INPUT_VERSION,
                SOLID_MASK_INPUT_VERSION,
                NO_SLIP_INPUT_VERSION,
                LIMITED_MOMENTUM_INPUT_VERSION,
                SPANNING_BOX_INPUT_VERSION,
                MULTIGRID_INPUT_VERSION,
                CUDA_MULTIGRID_INPUT_VERSION,
                CUT_INPUT_VERSION,
                CENTERED_INPUT_VERSION,
                INCREMENTAL_INPUT_VERSION,
                CUDA_CENTERED_INPUT_VERSION,
                INCREMENTAL_CUT_INPUT_VERSION,
                PLIC_INPUT_VERSION,
                PLIC_CUT_INPUT_VERSION,
            ],
            MAX_BYTES,
        )?;
        Self::from_envelope(e)
    }
    fn version(&self) -> u32 {
        if self.geometric_interface() {
            return if self.input.cut.is_some() {
                PLIC_CUT_INPUT_VERSION
            } else {
                PLIC_INPUT_VERSION
            };
        }
        if self.input.method == Method::CudaCenteredSsprk3V1 {
            return CUDA_CENTERED_INPUT_VERSION;
        }
        if self.momentum_transport() == MomentumTransport::Incremental {
            return if self.input.cut.is_some() {
                INCREMENTAL_CUT_INPUT_VERSION
            } else {
                INCREMENTAL_INPUT_VERSION
            };
        }
        if self.momentum_transport() == MomentumTransport::Centered {
            return CENTERED_INPUT_VERSION;
        }
        if self.input.cut.is_some() {
            return CUT_INPUT_VERSION;
        }
        match self.pressure_backend() {
            PressureBackend::CudaMultigrid => return CUDA_MULTIGRID_INPUT_VERSION,
            PressureBackend::Multigrid => return MULTIGRID_INPUT_VERSION,
            PressureBackend::Cpu | PressureBackend::Cuda => {}
        }
        if self
            .input
            .solid_box_planes
            .is_some_and(|[lo, _]| lo.contains(&0))
        {
            return SPANNING_BOX_INPUT_VERSION;
        }
        if self.momentum_transport() == MomentumTransport::LimitedLinear {
            return LIMITED_MOMENTUM_INPUT_VERSION;
        }
        if self.input.no_slip_walls.is_some() {
            return NO_SLIP_INPUT_VERSION;
        }
        if self.has_solid_mask() {
            return SOLID_MASK_INPUT_VERSION;
        }
        if self.input.pressure_backend.is_some() {
            return CUDA_PRESSURE_INPUT_VERSION;
        }
        if self.input.liquid_pair.is_some() {
            return LIQUID_PAIR_INPUT_VERSION;
        }
        if self.input.solid_motion.is_some() {
            return MOVING_INPUT_VERSION;
        }
        if self.input.open_boundaries.is_some() {
            return OPEN_INPUT_VERSION;
        }
        if self.input.solid_box_planes.is_some() {
            return SOLID_INPUT_VERSION;
        }
        if self.input.thermal.is_some() {
            return THERMAL_INPUT_VERSION;
        }
        if self.input.wall_contact_angles_deg.is_some() {
            return WETTING_INPUT_VERSION;
        }
        if self.input.surface_tension_n_m.is_some() {
            return CAPILLARY_INPUT_VERSION;
        }
        match self.input.walls {
            Walls::ClosedFreeSlip => INPUT_VERSION,
            Walls::PeriodicPairs(_) => PERIODIC_INPUT_VERSION,
        }
    }
    fn envelope(&self) -> InputEnvelope {
        InputEnvelope {
            schema_version: self.version(),
            input: self.input.clone(),
            sha256: self.sha256,
        }
    }
    fn from_envelope(e: InputEnvelope) -> Result<Self, RunSetError> {
        if e.schema_version != CENTERED_INPUT_VERSION
            && matches!(
                e.schema_version,
                CUT_INPUT_VERSION
                    | CUDA_CENTERED_INPUT_VERSION
                    | INCREMENTAL_CUT_INPUT_VERSION
                    | PLIC_CUT_INPUT_VERSION
            ) != e.input.cut.is_some()
        {
            return Err(RunSetError::Unsupported("voxel input version and physics"));
        }
        if digest(&e.input)? != e.sha256 {
            return Err(RunSetError::Integrity("voxel frozen input digest"));
        }
        let cut = e
            .input
            .cut
            .as_ref()
            .map(|c| c.restore(&e.input.initial.grid()?))
            .transpose()?;
        let result = Self {
            cut,
            input: e.input,
            sha256: e.sha256,
        };
        if e.schema_version != result.version() {
            return Err(RunSetError::Unsupported("voxel input version and physics"));
        }
        result.validate()?;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "../voxel_material_plic_tests.rs"]
mod plic_tests;
#[cfg(test)]
#[path = "../voxel_material_persistence_tests.rs"]
mod tests;
