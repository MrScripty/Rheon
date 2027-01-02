//! Volumes of a scene for pictures.
use rheon::voxel_flow::VoxelFlow;
use std::{error::Error, fs, io::Write, path::Path};

/// Write the part of water and the open part of cells on an even grid, as two
/// volumes of bytes one after the other. X runs fastest. The name of the file
/// holds the counts. Call [VoxelFlow::fetch] first if the flow is on the GPU.
pub fn write_volume(
    flow: &VoxelFlow,
    folder: &Path,
    number: usize,
    [low, high]: [[f64; 3]; 2],
    h: f64,
) -> Result<(), Box<dyn Error>> {
    let n: [usize; 3] = std::array::from_fn(|d| ((high[d] - low[d]) / h).round() as usize);
    let mut water = Vec::with_capacity(2 * n.iter().product::<usize>());
    let mut open = Vec::new();
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let c = [i, j, k];
                let at = std::array::from_fn(|d| low[d] + (c[d] as f64 + 0.5) * h);
                let byte = |v: Option<f64>| (255. * v.unwrap_or(0.)).round() as u8;
                water.push(byte(flow.water_at(at)));
                open.push(byte(flow.open_at(at)));
            }
        }
    }
    fs::create_dir_all(folder)?;
    let name = format!("{number:04}-{}-{}-{}.raw", n[0], n[1], n[2]);
    let mut file = fs::File::create(folder.join(name))?;
    file.write_all(&water)?;
    file.write_all(&open)?;
    Ok(())
}
