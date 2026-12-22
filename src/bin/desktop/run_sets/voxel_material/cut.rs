//! Desktop cut recipes contain only the placed mesh and integration choice.
//! A validated geometry shares its immutable arrays with the solver.
use super::{
    GridGeometry, MomentumTransport, PressureBackend, RunSetError, SolidMotion,
    VoxelMaterialSimulation,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rheon::{
    CollisionMesh, CutCellGeometry, MeshPolicy,
    recording::{VoxelMaterialMetadata, decode_voxel_cut_mesh, voxel_cut_mesh_bytes},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutRecipe {
    placed_mesh_base64: String,
    pub(super) local_transport: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CutModel {
    geometry: CutCellGeometry,
    // The scan of fractional cells is linear in the grid size. Keep it out
    // of the setup panel's per-frame memory estimate.
    extra_local_bytes: usize,
    pub local_transport: bool,
}

impl CutModel {
    pub fn new(grid: &GridGeometry, mesh: &CollisionMesh) -> Result<Self, String> {
        if mesh.policy() != MeshPolicy::TwoSidedSurface {
            return Err("Expected an indexed surface for cut cells".into());
        }
        let geometry = CutCellGeometry::from_closed_mesh(
            grid,
            mesh,
            VoxelMaterialMetadata::MAX_CUT_GEOMETRY_BYTES,
        )
        .map_err(|e| e.to_string())?;
        let base = VoxelMaterialSimulation::minimum_payload_with_cut_cells(
            &geometry,
            false,
            PressureBackend::Cpu,
        )
        .map_err(|e| e.to_string())?;
        let local = VoxelMaterialSimulation::minimum_payload_with_subcycled_cut_cells(
            &geometry,
            PressureBackend::Cpu,
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            geometry,
            extra_local_bytes: local.checked_sub(base).ok_or("Cut-cell payload mismatch")?,
            local_transport: false,
        })
    }
    pub fn geometry(&self) -> &CutCellGeometry {
        &self.geometry
    }
    pub fn recipe(&self, grid: &GridGeometry) -> Result<CutRecipe, RunSetError> {
        if self.geometry.geometry() != grid {
            return Err(RunSetError::Invalid(
                "import the cut mesh again for this grid",
            ));
        }
        Ok(CutRecipe {
            placed_mesh_base64: STANDARD.encode(voxel_cut_mesh_bytes(self.geometry.source_mesh())?),
            local_transport: self.local_transport,
        })
    }
    pub fn cuda_bulk(&self, backend: PressureBackend, momentum: MomentumTransport) -> bool {
        (self.local_transport
            || matches!(
                momentum,
                MomentumTransport::Centered | MomentumTransport::Incremental
            ))
            && backend.is_cuda()
    }
    pub fn validate_physics(
        &self,
        motion: SolidMotion,
        tension: f64,
        thermal: bool,
        diffusive: bool,
        momentum: MomentumTransport,
    ) -> Result<(), &'static str> {
        if motion != SolidMotion::Fixed || tension != 0. {
            return Err("Cut cells require a fixed mesh and zero surface tension.");
        }
        if self.local_transport
            && (thermal || diffusive || momentum != MomentumTransport::DonorCell)
        {
            return Err(
                "Disable local transport substeps to use heat transfer, miscible diffusion or higher order momentum.",
            );
        }
        Ok(())
    }
    pub fn numerical_bytes(
        &self,
        grid: &GridGeometry,
        thermal: bool,
        momentum: MomentumTransport,
        backend: PressureBackend,
    ) -> Result<usize, RunSetError> {
        if self.geometry.geometry() != grid {
            return Err(RunSetError::Invalid(
                "import the cut mesh again for this grid",
            ));
        }
        let extra = if self.local_transport {
            self.extra_local_bytes
        } else {
            0
        };
        VoxelMaterialSimulation::minimum_payload_with_cut_cells(&self.geometry, thermal, backend)
            .ok()
            .and_then(|n| n.checked_add(extra))
            .and_then(|n| n.checked_add(momentum.additional_payload(grid).ok()?))
            .ok_or(RunSetError::Invalid("cut-cell memory budget"))
    }
    pub fn device_bytes(
        &self,
        backend: PressureBackend,
        cuda_bulk: bool,
    ) -> Result<usize, RunSetError> {
        let grid = self.geometry.geometry();
        let bulk = if cuda_bulk {
            VoxelMaterialSimulation::cuda_viscosity_device_bytes(grid)
                .map_err(|_| RunSetError::Invalid("cut-cell device budget"))?
        } else {
            0
        };
        backend
            .device_array_bytes(grid)
            .ok()
            .and_then(|n| n.checked_add(bulk))
            .ok_or(RunSetError::Invalid("cut-cell device budget"))
    }
}

impl CutRecipe {
    pub(super) fn capacity(&self) -> usize {
        self.placed_mesh_base64.capacity()
    }
    pub(super) fn restore(&self, grid: &GridGeometry) -> Result<CutModel, RunSetError> {
        let bytes = STANDARD
            .decode(&self.placed_mesh_base64)
            .map_err(|_| RunSetError::Invalid("cut mesh encoding"))?;
        let mesh = decode_voxel_cut_mesh(&bytes)?;
        let mut model = CutModel::new(grid, &mesh)
            .map_err(|_| RunSetError::Invalid("closed mesh cut geometry"))?;
        model.local_transport = self.local_transport;
        Ok(model)
    }
}
