//! Shared geometry and pressure tolerances for the sealed bracket.
use super::{Result, SOLID};
use rheon::{
    CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::import_mesh,
};
use std::path::Path;

pub const LIMIT: usize = 2_usize.saturating_pow(33);
pub const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-11,
    absolute_residual: 1e-13,
    divergence_limit: 1e-7,
    max_iterations: 2000,
};
pub fn geometry(n: usize, shift_m: f64) -> Result<CutCellGeometry> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let mut obj = import_mesh(&path, Default::default())?;
    for point in &mut obj.vertices {
        point[0] += shift_m;
    }
    let mesh = CollisionMesh::new(obj.vertices, obj.triangles, MeshPolicy::TwoSidedSurface)?;
    let grid = GridGeometry::new([n as u64; 3], [1. / n as f64; 3], [0.; 3])?;
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT)?;
    if (cut.solid_volume_m3() - SOLID).abs() > 1e-11 {
        return Err("wrong solid volume for the reference bracket".into());
    }
    Ok(cut)
}
