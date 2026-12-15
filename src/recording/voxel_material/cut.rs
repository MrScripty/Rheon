//! RVM17, RVM19 and RVM21 carry the original mesh in every publication. A reader can
//! reconstruct apertures offline without opening a scene file or running CUDA.
use super::*;
use crate::{
    CollisionMesh, CutCellError, MeshCollisionError, MeshPolicy,
    mesh_collision::{MAX_MESH_TRIANGLES, MAX_MESH_VERTICES},
    voxel_material::{cut_phase_volumes, multiply},
};

const MESH_VERSION: &[u8; 4] = b"RCM1";
const MESH_HEADER: usize = 4 + 1 + 4 + 4;
const MAX_MESH: usize = MESH_HEADER + 24 * MAX_MESH_VERTICES + 12 * MAX_MESH_TRIANGLES;
const MESH: &str = "cut_mesh";
const FORMAT: &str = "RCM1 little endian, XYZ f64 vertices and u32 triangle indices";
const TRANSPORT: &str = "cut_transport";
const FLAGS: &str = "method flags, phase updates, momentum updates";
const MASS: &str = "phase_mass";
const MASS_ORDER: &str = "fluid volume weighted, phases A then B";
pub(super) const FIELD_COUNT: usize = 3;

/// Raw byte count of the immutable RCM1 source geometry. Mesh construction
/// bounds both lengths to 100,000 and every index to a valid vertex.
pub fn voxel_cut_mesh_len(mesh: &CollisionMesh) -> usize {
    MESH_HEADER + 24 * mesh.vertices().len() + 12 * mesh.triangles().len()
}

fn emit(mesh: &CollisionMesh, mut write: impl FnMut(&[u8])) {
    write(MESH_VERSION);
    write(&[match mesh.policy() {
        MeshPolicy::ConvexSolid => 1,
        MeshPolicy::TwoSidedSurface => 2,
    }]);
    write(&(mesh.vertices().len() as u32).to_le_bytes());
    write(&(mesh.triangles().len() as u32).to_le_bytes());
    for v in mesh.vertices().iter().flatten() {
        write(&v.to_le_bytes());
    }
    for i in mesh.triangles().iter().flatten() {
        write(&(*i as u32).to_le_bytes());
    }
}

/// Identity of the source, including admission policy, exact coordinates,
/// triangle order and winding. The grid is bound by the containing run.
pub fn voxel_cut_mesh_sha256(mesh: &CollisionMesh) -> [u8; 32] {
    let mut digest = Sha256::new();
    emit(mesh, |bytes| digest.update(bytes));
    digest.finalize().into()
}

/// Encode a validated collision mesh for storage in a draft or cut-cell field.
pub fn voxel_cut_mesh_bytes(mesh: &CollisionMesh) -> Result<Vec<u8>, RecordingError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(voxel_cut_mesh_len(mesh))
        .map_err(|_| RecordingError::Limit("cut mesh encoding"))?;
    emit(mesh, |chunk| bytes.extend_from_slice(chunk));
    Ok(bytes)
}

/// Decode an RCM1 source. A two-sided mesh still needs independent solid
/// validation through `CutCellGeometry::from_closed_mesh` on the selected grid.
pub fn decode_voxel_cut_mesh(bytes: &[u8]) -> Result<CollisionMesh, RecordingError> {
    if bytes.len() < MESH_HEADER {
        return Err(RecordingError::Invalid("cut mesh header"));
    }
    if &bytes[..4] != MESH_VERSION {
        return Err(RecordingError::Unsupported("cut mesh version"));
    }
    let policy = match bytes[4] {
        1 => MeshPolicy::ConvexSolid,
        2 => MeshPolicy::TwoSidedSurface,
        _ => return Err(RecordingError::Invalid("cut mesh policy")),
    };
    let n = u32::from_le_bytes(bytes[5..9].try_into().unwrap()) as usize;
    let m = u32::from_le_bytes(bytes[9..13].try_into().unwrap()) as usize;
    if n > MAX_MESH_VERTICES || m > MAX_MESH_TRIANGLES {
        return Err(RecordingError::Limit("cut mesh counts"));
    }
    if n == 0 || m == 0 || bytes.len() != MESH_HEADER + 24 * n + 12 * m {
        return Err(RecordingError::Invalid("cut mesh length"));
    }
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    vertices
        .try_reserve_exact(n)
        .map_err(|_| RecordingError::Limit("cut mesh vertices"))?;
    triangles
        .try_reserve_exact(m)
        .map_err(|_| RecordingError::Limit("cut mesh triangles"))?;
    let (xyz, indices) = bytes[MESH_HEADER..].split_at(n * 24);
    for p in xyz.chunks_exact(24) {
        vertices.push(std::array::from_fn(|d| {
            f64::from_le_bytes(p[8 * d..8 * d + 8].try_into().unwrap())
        }));
    }
    for p in indices.chunks_exact(12) {
        triangles.push(std::array::from_fn(|d| {
            u32::from_le_bytes(p[4 * d..4 * d + 4].try_into().unwrap()) as usize
        }));
    }
    CollisionMesh::new(vertices, triangles, policy).map_err(|e| match e {
        MeshCollisionError::AllocationFailed | MeshCollisionError::ResourceLimit => {
            RecordingError::Limit("cut mesh construction")
        }
        _ => RecordingError::Invalid("cut mesh geometry"),
    })
}

/// Producer capacity, including source geometry, phase masses and method
/// evidence. Geometry reconstruction and decoded fields have separate owners.
pub fn voxel_material_publication_bytes_with_cut_cells(
    cut: &CutCellGeometry,
    accepted: bool,
    thermal: bool,
    open: bool,
) -> Result<usize, RecordingError> {
    if cut.spanning_axis().is_some() {
        return Err(RecordingError::Unsupported("periodic cut prism"));
    }
    raw_capacity(
        cut.geometry(),
        accepted,
        thermal,
        open,
        voxel_cut_mesh_len(cut.source_mesh()),
    )
}

pub(super) fn raw_capacity(
    grid: &GridGeometry,
    accepted: bool,
    thermal: bool,
    open: bool,
    mesh_len: usize,
) -> Result<usize, RecordingError> {
    if mesh_len > MAX_MESH {
        return Err(RecordingError::Limit("cut mesh field length"));
    }
    voxel_material_publication_bytes_with_motion(
        grid,
        accepted,
        thermal,
        true,
        open,
        SolidMotion::Fixed,
    )?
    .checked_add(mesh_len + 19 + FIELD_COUNT * 512)
    .ok_or(RecordingError::Limit("voxel cut publication bytes"))
}

pub(super) fn flags(local: bool, viscosity: bool, momentum: bool) -> u8 {
    u8::from(local) | (u8::from(viscosity) << 1) | (u8::from(momentum) << 2)
}

// Carry the run's backend and transport selections in the publication too.
// A pressure gauge alone cannot distinguish CPU and CUDA implementations.
fn step_flags(operators: u8, pressure: PressureBackend, transport: MomentumTransport) -> u8 {
    operators
        | (u8::from(pressure.is_cuda()) << 3)
        | (u8::from(pressure.is_multigrid()) << 4)
        | (transport_tag(transport) << 5)
}

fn phase_masses(
    cut: &CutCellGeometry,
    materials: MaterialPair,
    fractions: &[f64],
) -> Result<[f64; 2], RecordingError> {
    let invalid = |_| RecordingError::Invalid("voxel cut phase mass");
    let [liquid, gas] = cut_phase_volumes(cut, fractions).map_err(invalid)?;
    Ok([
        multiply(liquid, materials.liquid().density()).map_err(invalid)?,
        multiply(gas, materials.gas().density()).map_err(invalid)?,
    ])
}

fn byte_field(name: &str, association: &str, stage: &str, data: Vec<u8>) -> RecordedField {
    RecordedField {
        name: name.into(),
        units: "1".into(),
        association: association.into(),
        stage: stage.into(),
        evaluation_time: None,
        dimensions: [data.len() as u64, 1, 1],
        components: 1,
        scalar_type: "u8".into(),
        data,
    }
}

pub(super) fn publish(
    fields: &mut Vec<RecordedField>,
    sim: &VoxelMaterialSimulation,
    cut: &CutCellGeometry,
    stage: &str,
) -> Result<(), RecordingError> {
    let masses = phase_masses(cut, sim.state().materials(), sim.state().liquid_fraction())?;
    let (phase, momentum) = if let Some(report) = sim.last_report() {
        if masses != report.phase_masses {
            return Err(RecordingError::Invalid("voxel cut phase mass"));
        }
        (
            report.transport.phase_substeps,
            report.transport.momentum_substeps,
        )
    } else {
        (0, 0)
    };
    let mode = step_flags(
        flags(
            sim.uses_local_transport(),
            sim.uses_cuda_viscosity(),
            sim.uses_cuda_momentum(),
        ),
        sim.pressure_backend(),
        sim.momentum_transport(),
    );
    fields.push(byte_field(
        MESH,
        FORMAT,
        SOLID_STAGE,
        voxel_cut_mesh_bytes(cut.source_mesh())?,
    ));
    fields.push(byte_field(
        TRANSPORT,
        FLAGS,
        stage,
        vec![mode, phase as u8, momentum as u8],
    ));
    fields.push(field(
        MASS,
        "kg",
        MASS_ORDER,
        stage,
        None,
        [2, 1, 1],
        &masses,
    )?);
    Ok(())
}

fn byte_data<'a>(
    step: &'a RecordedStep,
    name: &str,
    association: &str,
    stage: &str,
) -> Result<&'a [u8], RecordingError> {
    let f = step
        .field(name)
        .ok_or(RecordingError::Invalid("voxel cut field inventory"))?;
    if f.scalar_type != "u8"
        || f.units != "1"
        || f.association != association
        || f.stage != stage
        || f.evaluation_time.is_some()
        || f.dimensions != [f.data.len() as u64, 1, 1]
        || f.components != 1
    {
        return Err(RecordingError::Invalid("voxel cut field schema"));
    }
    Ok(&f.data)
}

pub(super) fn mesh_field(step: &RecordedStep, digest: [u8; 32]) -> Result<&[u8], RecordingError> {
    let data = byte_data(step, MESH, FORMAT, SOLID_STAGE)?;
    if data.len() > MAX_MESH {
        return Err(RecordingError::Limit("cut mesh field length"));
    }
    if <[u8; 32]>::from(Sha256::digest(data)) != digest {
        return Err(RecordingError::Integrity("voxel cut mesh digest"));
    }
    Ok(data)
}

pub(super) fn substeps(
    step: &RecordedStep,
    m: VoxelMaterialMetadata,
) -> Result<Option<[u8; 2]>, RecordingError> {
    let initial = step.stage == SnapshotStage::Constructor;
    let data = byte_data(
        step,
        TRANSPORT,
        FLAGS,
        if initial { "constructor" } else { "accepted" },
    )?;
    let valid = if initial {
        0..=0
    } else if m.local_transport {
        1..=8
    } else {
        1..=1
    };
    let expected = step_flags(
        flags(m.local_transport, m.cuda_viscosity, m.cuda_momentum),
        m.pressure_backend,
        m.momentum_transport,
    );
    if data.len() != 3 || data[0] != expected || !data[1..].iter().all(|v| valid.contains(v)) {
        return Err(RecordingError::Invalid(
            "voxel cut transport mode or substeps",
        ));
    }
    Ok((!initial).then(|| [data[1], data[2]]))
}

// Bind the run and publication before a SQLite transaction and after reading.
// The typed decoder additionally checks the reconstructed physics and fields.
pub(in crate::recording) fn validate_binding(
    run: &RecordingRun,
    step: &RecordedStep,
) -> Result<(), RecordingError> {
    if matches!(
        run.solver.as_str(),
        VOXEL_MATERIAL_CUT_CELL_SOLVER
            | VOXEL_MATERIAL_CENTERED_CUT_SOLVER
            | VOXEL_MATERIAL_INCREMENTAL_CUT_SOLVER
    ) {
        let metadata = voxel_material_metadata(run)?;
        let digest = metadata
            .cut_mesh_sha256
            .ok_or(RecordingError::Invalid("voxel cut mesh digest"))?;
        mesh_field(step, digest)?;
        substeps(step, metadata)?;
    } else if is_voxel_material_solver(&run.solver) && step.field(MESH).is_some() {
        return Err(RecordingError::Integrity(
            "cut mesh in a whole-cell voxel run",
        ));
    }
    Ok(())
}

pub(super) fn rebuild(
    grid: &GridGeometry,
    data: &[u8],
    metadata: VoxelMaterialMetadata,
    limit: usize,
) -> Result<CutCellGeometry, RecordingError> {
    let mesh = decode_voxel_cut_mesh(data)?;
    let cut = CutCellGeometry::from_closed_mesh(grid, &mesh, limit).map_err(|e| match e {
        CutCellError::BufferLimit { .. }
        | CutCellError::CapacityOverflow
        | CutCellError::AllocationFailed
        | CutCellError::RasterizationLimit => RecordingError::Limit("voxel cut geometry capacity"),
        _ => RecordingError::Invalid("voxel cut geometry"),
    })?;
    let minimum = if metadata.local_transport {
        VoxelMaterialSimulation::minimum_payload_with_subcycled_cut_cells(
            &cut,
            metadata.pressure_backend,
        )
    } else {
        VoxelMaterialSimulation::minimum_payload_with_cut_cells(
            &cut,
            metadata.thermal.is_some(),
            metadata.pressure_backend,
        )
    }
    .and_then(|minimum| {
        minimum
            .checked_add(metadata.momentum_transport.additional_payload(grid)?)
            .ok_or(crate::voxel_material::VoxelMaterialError::CapacityOverflow)
    })
    .map_err(|_| RecordingError::Invalid("voxel cut numerical budget"))?;
    if minimum > metadata.config.memory_limit {
        return Err(RecordingError::Invalid("voxel cut numerical budget"));
    }
    Ok(cut)
}

pub(super) fn verify_mass(
    step: &RecordedStep,
    stage: &str,
    cut: &CutCellGeometry,
    materials: MaterialPair,
    fraction: &[f64],
) -> Result<[f64; 2], RecordingError> {
    let stored = values(step, MASS, "kg", MASS_ORDER, stage, None, [2, 1, 1])?;
    let computed = phase_masses(cut, materials, fraction)?;
    if computed != stored.as_slice() {
        return Err(RecordingError::Invalid("voxel cut phase mass"));
    }
    Ok(computed)
}
