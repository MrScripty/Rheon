//! Average each velocity component over 3D boxes before forming products.
//! Integrate moments at the same accepted endpoints as the native sampler.
use super::{Axis, Result, solver::Solver, statistics::Moments};

pub(super) const HEADER: &str =
    ",filter_nx,filter_ny,filter_nz,box_u,box_v,box_w,box_uu,box_vv,box_ww,box_uv";

pub(super) fn counts(text: &str) -> Result<[usize; 3]> {
    let mut dims = text.split('x');
    let mut n = [0; 3];
    for value in &mut n {
        *value = dims.next().ok_or("Expected --filter=NXxNYxNZ")?.parse()?;
    }
    if dims.next().is_some() {
        return Err("Expected three filter counts".into());
    }
    Ok(n)
}

pub(super) fn factors(n: [usize; 3], target: [usize; 3]) -> Result<[usize; 3]> {
    if !target[1].is_multiple_of(2)
        || n.into_iter()
            .zip(target)
            .any(|(n, t)| t == 0 || !n.is_multiple_of(t))
    {
        return Err("Filter counts must divide the grid counts and have even NY".into());
    }
    Ok(std::array::from_fn(|a| n[a] / target[a]))
}

pub(super) struct Sampler {
    target: [usize; 3],
    size: [usize; 3],
    previous: Vec<Moments>,
    current: Vec<Moments>,
    sum: Vec<Moments>,
}

impl Sampler {
    pub fn new(flow: &mut Solver, n: [usize; 3], target: [usize; 3]) -> Result<Self> {
        let size = factors(n, target)?;
        let mut previous = vec![[0.; 7]; target[1]];
        measure(flow, size, &mut previous)?;
        Ok(Self {
            target,
            size,
            previous,
            current: vec![[0.; 7]; target[1]],
            sum: vec![[0.; 7]; target[1]],
        })
    }

    pub fn sample(&mut self, flow: &mut Solver, dt: f64) -> Result<()> {
        measure(flow, self.size, &mut self.current)?;
        for (total, (a, b)) in self.sum.iter_mut().flatten().zip(
            self.previous
                .iter()
                .flatten()
                .zip(self.current.iter().flatten()),
        ) {
            *total += 0.5 * dt * (a + b);
            if !total.is_finite() {
                return Err("Nonfinite integrated box moment".into());
            }
        }
        std::mem::swap(&mut self.previous, &mut self.current);
        Ok(())
    }

    pub fn clear(&mut self) {
        self.sum.fill([0.; 7]);
    }

    pub fn row(&self, j: usize, elapsed: f64) -> String {
        let [nx, ny, nz] = self.target;
        let [u, v, w, uu, vv, ww, uv] = self.sum[j / self.size[1]].map(|x| x / elapsed);
        format!(",{nx},{ny},{nz},{u},{v},{w},{uu},{vv},{ww},{uv}")
    }
}

fn measure(flow: &mut Solver, size: [usize; 3], rows: &mut [Moments]) -> Result<()> {
    let state = match flow {
        Solver::Host(f) => f.state(),
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        Solver::Device(f) => return Ok(f.filtered_moments(size, rows)?),
    };
    let grid = state.geometry();
    let [nx, _, nz] = grid.counts();
    let [fx, fy, fz] = size;
    for (j, row) in rows.iter_mut().enumerate() {
        *row = [0.; 7];
        for z in (0..nz).step_by(fz) {
            for x in (0..nx).step_by(fx) {
                let mut velocity = [0.; 3];
                for k in z..z + fz {
                    for l in j * fy..(j + 1) * fy {
                        for i in x..x + fx {
                            let p = [i, l, k];
                            for (d, a) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
                                let mut q = p;
                                q[d] += 1;
                                let u = state.velocity(a);
                                let lo = grid.face_index(a, p).ok_or("Missing low face")?;
                                let hi = grid.face_index(a, q).ok_or("Missing high face")?;
                                velocity[d] += (u[lo] + u[hi]) * 0.5;
                            }
                        }
                    }
                }
                let [a, b, c] = velocity.map(|v| v / (fx * fy * fz) as f64);
                for (acc, v) in row.iter_mut().zip([a, b, c, a * a, b * b, c * c, a * b]) {
                    *acc += v;
                }
            }
        }
        for value in row {
            *value /= ((nx / fx) * (nz / fz)) as f64;
            if !value.is_finite() {
                return Err("Nonfinite box moment".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::parse;

    #[test]
    fn filters_are_integral_nonoverlapping_boxes() {
        let base = "modal 12 8 10 10 laminar 1 0 .001 .003 2";
        for arg in [
            "6x0x2",
            "7x4x10",
            "1x1x1",
            "1x2",
            "12x8x10x1",
            "12x4x5 --filter=6x2x5",
        ] {
            assert!(parse(&format!("{base} --filter={arg}")).is_err());
        }
        assert_eq!(
            factors([12, 8, 10], counts("6x4x5").unwrap()).unwrap(),
            [2; 3]
        );
    }

    #[test]
    fn equilibrium_box_has_shear_gradient_but_no_streamwise_variance() {
        let run = parse("modal 8 8 8 10 laminar 1 0 .001 .003 2 --filter=4x4x2").unwrap();
        let mut data = Vec::new();
        run.run(&mut data).unwrap();
        let text = String::from_utf8(data).unwrap();
        let mut lines = text.lines();
        let keys: Vec<_> = lines.next().unwrap().split(',').collect();
        let values: Vec<_> = lines
            .map(|line| line.split(',').collect::<Vec<_>>())
            .collect();
        assert_eq!(values.len(), 16);
        for pair in values.chunks_exact(2) {
            let get = |i: usize, name: &str| {
                pair[i][keys.iter().position(|&key| key == name).unwrap()]
                    .parse::<f64>()
                    .unwrap()
            };
            let mean = 0.5 * (get(0, "u") + get(1, "u"));
            assert!((get(0, "box_u") - mean).abs() < 1e-12);
            assert_eq!(get(0, "box_uu"), get(1, "box_uu"));
            assert!((get(0, "box_uu") - mean * mean).abs() < 1e-12);
            assert!(0.5 * (get(0, "uu") + get(1, "uu")) > mean * mean);
        }
    }
}
