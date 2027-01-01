//! Round vessels, and volumes of a scene for pictures.
use rheon::{CollisionMesh, MeshPolicy, voxel_flow::VoxelFlow};
use std::{error::Error, f64::consts::TAU, fs, io::Write, path::Path};

/// Turn a line of points, each with its distance from the upright axis and its
/// height, around that axis. It starts and ends on the axis, or closes itself.
/// `origin` is the place in the vessel that becomes the origin of the mesh.
pub fn revolve(line: &[[f64; 2]], origin: [f64; 3]) -> Result<CollisionMesh, Box<dyn Error>> {
    const PARTS: usize = 96;
    let mut points = Vec::new();
    // First point and number of points of each ring.
    let mut rings = Vec::new();
    for &[r, z] in line {
        let count = if r > 0. { PARTS } else { 1 };
        rings.push((points.len(), count));
        for p in 0..count {
            let (sin, cos) = (TAU * p as f64 / PARTS as f64).sin_cos();
            points.push([r * cos - origin[0], r * sin - origin[1], z - origin[2]]);
        }
    }
    let mut faces = Vec::new();
    let closed = line.first().is_some_and(|p| p[0] > 0.);
    let next = rings.iter().cycle().skip(1);
    for (k, (&(a, m), &(b, n))) in rings.iter().zip(next).enumerate() {
        if k + 1 == rings.len() && !closed {
            break;
        }
        for p in 0..PARTS {
            let q = (p + 1) % PARTS;
            let [a0, a1, b0, b1] = [a + p % m, a + q % m, b + p % n, b + q % n];
            if m > 1 {
                faces.push([a0, a1, b0]);
            }
            if n > 1 {
                faces.push([a1, b1, b0]);
            }
        }
    }
    Ok(CollisionMesh::new(
        points,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Write the part of water and the open part of cells on an even grid, as two
/// volumes of bytes one after the other. X runs fastest. The name of the file
/// holds the counts.
#[allow(dead_code, reason = "not every scene makes pictures")]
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
