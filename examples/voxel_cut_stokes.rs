//! Repeated viscous steps in a sealed domain. See docs/implementation/voxel-cut-stokes.md.
#[path = "voxel_cut_stokes/reference.rs"]
mod reference;
use rheon::{
    Axis, CutCellGeometry,
    voxel_material::{
        CutStokesSimulation, MaterialProperties, PressureBackend, VoxelMaterialConfig,
    },
};
use std::error::Error;
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const RHO: f64 = 2.;
const MU: f64 = 0.002;
const G: [f64; 3] = [1.1, -0.43, 0.61];
#[path = "support/pressure_geometry.rs"]
mod pressure_geometry;
use pressure_geometry::{LIMIT, SETTINGS};
#[path = "voxel_cut_stokes/bracket.rs"]
mod bracket;
#[path = "voxel_cut_stokes/exact.rs"]
mod exact;
#[path = "voxel_wet_projection/flow.rs"]
mod flow;
#[cfg(test)]
#[path = "support/pressure_fixture.rs"]
mod pressure_fixture;

const H: [[f64; 3]; 3] = [[0.7, 0.51, -0.28], [0.51, -0.5, 0.36], [-0.28, 0.36, 0.9]];
const SOLID: f64 = 0.08778;
type Fields = [Vec<f64>; 3];

#[cfg(test)]
fn fixture(n: usize, shift: f64) -> Result<rheon::voxel_material::VoxelMaterialSimulation> {
    pressure_fixture::fixture(n, shift / n as f64)
}
fn simulation(
    cut: &CutCellGeometry,
    backend: PressureBackend,
    links: Option<usize>,
) -> Result<CutStokesSimulation<'_>> {
    let config = VoxelMaterialConfig {
        pressure: SETTINGS,
        memory_limit: LIMIT,
        gravity: [0.; 3],
    };
    Ok(CutStokesSimulation::new(
        cut,
        MaterialProperties::new(RHO, MU)?,
        config,
        backend,
        links,
    )?)
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let backend = match args.first().map(String::as_str) {
        Some("cuda-mg") => PressureBackend::CudaMultigrid,
        Some("cpu-mg") => PressureBackend::Multigrid,
        _ => return Err("expected cpu-mg or cuda-mg".into()),
    };
    let out = match &args[1..] {
        [flag] if flag == "--box" => reference::run(backend)?,
        [flag, n, shift] if matches!(flag.as_str(),"--traction"|"--traction-average") => {
            bracket::traction::run(&args[0], backend, n.parse()?, shift.parse()?,flag=="--traction-average")?
        }
        [n, shift, steps, rest @ ..] if rest.len() <= 1 => bracket::run(
            &args[0],
            backend,
            n.parse()?,
            shift.parse()?,
            steps.parse()?,
            rest.first().map(String::as_str),
        )?,
        _ => return Err("expected --box, --traction[-average] N SHIFT_CELLS or N SHIFT_CELLS STEPS [mac|diagonal6|split6|material|outer|[regions-]donor|[regions-]centered|[regions-]planar|[regions-]average|average-outer|donor-peaks|outer-peaks]".into()),
    };
    print!("{out}");
    Ok(())
}
