//! Time means over identical periodic planes. Pressure belongs to a
//! time interval, velocity to an endpoint. Average consecutive endpoint
//! samples before comparing against the fitted midpoint velocity.
use super::{Axis, Case, Result, Simulation};
use std::io::Write;

pub(super) struct Means {
    sums: [Vec<[f64; 3]>; 2],
    previous: Vec<[f64; 2]>,
    count: usize,
}

fn plane(values: &[f64], size: usize) -> Result<&[f64]> {
    if values.len() != 4 * size || values[size..] != values[..3 * size] {
        return Err("expected identical periodic planes".into());
    }
    Ok(&values[..size])
}

impl Means {
    pub fn new(case: &Case) -> Self {
        let size = 2 * case.n * case.n;
        Self {
            sums: std::array::from_fn(|_| vec![[0.; 3]; size]),
            previous: vec![[0.; 2]; size],
            count: 0,
        }
    }

    pub fn observe(&mut self, case: &Case, step: usize, sim: &Simulation) -> Result<()> {
        let state = sim.state();
        let n = case.n;
        let size = 2 * n * n;
        if step != self.count + 1 || step > case.steps || self.previous.len() != size {
            return Err("out-of-order pressure sample".into());
        }
        let pressure = plane(state.pressure().ok_or("missing interval pressure")?, size)?;
        let u = plane(state.velocity(Axis::X), size + n)?;
        let v = plane(state.velocity(Axis::Y), size + 2 * n)?;
        let window = usize::from(step > case.steps / 2);
        for (k, sum) in self.sums[window].iter_mut().enumerate() {
            let old = &mut self.previous[k];
            let next = [u[k + k / (2 * n)], v[k]];
            sum[0] += pressure[k];
            for d in 0..2 {
                sum[d + 1] += 0.5 * (old[d] + next[d]);
            }
            *old = next;
        }
        self.count = step;
        Ok(())
    }

    pub fn csv(&self, case: &Case) -> Result<Vec<u8>> {
        if self.count != case.steps {
            return Err("incomplete pressure history".into());
        }
        let cut = case.geometry()?;
        let g = cut.geometry();
        let mut out = Vec::new();
        writeln!(
            out,
            "shape,n,shift_x_cells,steps,i,j,wet,ax,ay,ramp_pa,ramp_u,ramp_v,hold_pa,hold_u,hold_v"
        )?;
        let n = case.n;
        let side = g.spacing()[0] * g.spacing()[2];
        for (k, ramp) in self.sums[0].iter().enumerate() {
            let (i, j) = (k % (2 * n), k / (2 * n));
            let wet = cut.fluid_volumes()[k] / g.cell_volume();
            let ax = cut.open_areas(Axis::X)[k + j] / side;
            let ay = cut.open_areas(Axis::Y)[k] / side;
            write!(
                out,
                "{},{n},{},{},{i},{j},{wet:.17e},{ax:.17e},{ay:.17e}",
                case.shape.name(),
                case.shift,
                case.steps
            )?;
            for sum in ramp.iter().chain(&self.sums[1][k]) {
                let value = sum / (self.count / 2) as f64;
                if !value.is_finite() {
                    return Err("nonfinite mean field".into());
                }
                write!(out, ",{value:.17e}")?;
            }
            writeln!(out)?;
        }
        Ok(out)
    }
}
