//! Independent pressure, velocity and energy checks for a single
//! manufactured projection. No advection, diffusion or time history.
use rheon::{Axis, CutCellGeometry, voxel_material::ProjectedVelocity};

pub const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
pub const GRADIENT: [f64; 3] = [1.1, -0.43, 0.61];
pub const DT: f64 = 0.01;
pub const RHO: f64 = 2.;
pub const SOLID: f64 = 0.44 * 0.21 * (0.58 + 0.37);

// Enumerate each interior velocity exactly once. The volume is obtained
// from the two wet cells independently of the solver's face_mass helper.
pub fn links(cut: &CutCellGeometry, mut visit: impl FnMut(usize, usize, f64, f64)) {
    let n = cut.geometry().counts()[0];
    let wet = cut.fluid_volumes();
    for (d, axis) in AXES.into_iter().enumerate() {
        let stride = n.pow(d as u32);
        let areas = cut.open_areas(axis);
        for hi in stride..wet.len() {
            if (hi / stride).is_multiple_of(n) {
                continue;
            }
            let f = hi + (hi / (stride * n)) * stride;
            if areas[f] > 0. {
                let volume = 0.5 * (wet[hi] + wet[hi - stride]);
                visit(d, f, volume, areas[f]);
            }
        }
    }
}

pub fn predictor(cut: &CutCellGeometry, target: &[Vec<f64>; 3], matched: bool) -> [Vec<f64>; 3] {
    let h = cut.geometry().spacing()[0];
    let mut input = target.clone();
    links(cut, |d, f, v, area| {
        // The matched control constructs a different acceleration that
        // can be balanced by the aperture force on the very same mesh.
        let factor = if matched { area * h / v } else { 1. };
        input[d][f] += DT * GRADIENT[d] * factor / RHO;
    });
    input
}

#[derive(Default)]
struct Sum {
    total: f64,
    carry: f64,
}

impl Sum {
    fn add(&mut self, x: f64) {
        let y = x - self.carry;
        let next = self.total + y;
        self.carry = (next - self.total) - y;
        self.total = next;
    }
}

pub struct Comparison {
    pub pressure_rms: f64,
    pub speed_rms: f64,
    pub speed_max: f64,
    pub exterior: [f64; 3],
    pub kinetic: [f64; 3],
    pub correction: [f64; 3],
}

pub fn compare(
    cut: &CutCellGeometry,
    target: &[Vec<f64>; 3],
    input: &[Vec<f64>; 3],
    result: &ProjectedVelocity<'_>,
    gradient: [f64; 3],
) -> Comparison {
    let n = cut.geometry().counts()[0];
    let h = cut.geometry().spacing()[0];
    let p = result.pressure();
    let v = cut.fluid_volumes();
    // Remove the volume-weighted constant pressure offset. The two
    // backends may choose different reference cells in a closed box.
    let error = |i: usize| {
        let [x, y, z] = [i % n, i / n % n, i / (n * n)].map(|k| (k as f64 + 0.5) * h);
        p[i] - (gradient[0] * x + gradient[1] * y + gradient[2] * z)
    };
    let mut offset = Sum::default();
    for (i, &volume) in v.iter().enumerate() {
        offset.add(volume * error(i));
    }
    let mean = offset.total / (1. - SOLID);
    let mut variance = Sum::default();
    for (i, &volume) in v.iter().enumerate() {
        variance.add(volume * (error(i) - mean).powi(2));
    }
    // The outer wall reaction from the terminal cell samples. The same
    // plane pressure is paired with opposite normals on the two ends.
    let exterior = std::array::from_fn(|d| {
        let stride = n.pow(d as u32);
        let mut force = Sum::default();
        for k in 0..n * n {
            let lo = k % stride + (k / stride) * stride * n;
            let hi = lo + stride * (n - 1);
            force.add(h * h * (p[lo] - p[hi]));
        }
        force.total
    });
    let mut speed = Sum::default();
    let mut volume = Sum::default();
    let mut peak = 0_f64;
    let mut kinetic = [Sum::default(), Sum::default(), Sum::default()];
    let mut correction = [Sum::default(), Sum::default(), Sum::default()];
    let fields = AXES.map(|a| result.velocity(a));
    links(cut, |d, f, v, _| {
        let u = fields[d][f];
        let start = input[d][f];
        let delta = u - start;
        kinetic[d].add(0.5 * RHO * v * (u + start) * delta);
        correction[d].add(0.5 * RHO * v * delta.powi(2));
        let e = u - target[d][f];
        speed.add(v * e * e);
        peak = peak.max(e.abs());
        volume.add(v);
    });
    Comparison {
        pressure_rms: (variance.total / (1. - SOLID)).sqrt(),
        speed_rms: (speed.total / volume.total).sqrt(),
        speed_max: peak,
        exterior,
        kinetic: kinetic.map(|s| s.total),
        correction: correction.map(|s| s.total),
    }
}
