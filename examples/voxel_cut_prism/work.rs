//! Patch means over the same two equal windows as the pressure fields.
//! Use the stage power directly. Products of interval means would lose
//! both the strain variance and the stencil's distinct velocity samples.
use super::{Case, Result, cut_wall_work::check_power};
use rheon::voxel_material::{CutWallLoad, ViscosityReport};
use std::io::Write;

const HEADER: &str = concat!(
    "shape,n,shift_x_cells,steps,scheme,patch,i,j,k,x_m,y_m,z_m,sx_m2,sy_m2,sz_m2,",
    "ramp_pa,ramp_tx_pa,ramp_ty_pa,ramp_tz_pa,ramp_w,",
    "hold_pa,hold_tx_pa,hold_ty_pa,hold_tz_pa,hold_w"
);

#[derive(Default)]
pub(super) struct Means {
    sums: [Vec<[f64; 5]>; 2],
    count: usize,
}

impl Means {
    pub fn observe(
        &mut self,
        case: &Case,
        step: usize,
        viscosity: &ViscosityReport,
        loads: &[CutWallLoad],
        watts: &[f64],
    ) -> Result<()> {
        if step != self.count + 1 || step > case.steps || loads.len() != watts.len() {
            return Err("invalid wall work sample".into());
        }
        check_power(watts, viscosity.dissipation, viscosity.work_budget)?;
        if self.count == 0 {
            self.sums = std::array::from_fn(|_| vec![[0.; 5]; loads.len()]);
        }
        let sums = &mut self.sums[usize::from(step > case.steps / 2)];
        if sums.len() != loads.len() {
            return Err("changed number of wall patches".into());
        }
        for ((sum, load), &w) in sums.iter_mut().zip(loads).zip(watts) {
            let [x, y, z] = load.shear_pa;
            for (total, value) in sum.iter_mut().zip([load.pressure_pa, x, y, z, w]) {
                *total += value;
                if !total.is_finite() {
                    return Err("nonfinite wall work history".into());
                }
            }
        }
        self.count = step;
        Ok(())
    }

    pub fn csv(&self, case: &Case) -> Result<Vec<u8>> {
        let cut = case.geometry()?;
        if self.count != case.steps || self.sums[0].len() != cut.walls().len() {
            return Err("incomplete wall work history".into());
        }
        let mut out = Vec::new();
        writeln!(out, "{HEADER}")?;
        let n = case.n;
        let (scheme, suffix) = case.scheme_label();
        for (patch, wall) in cut.walls().iter().enumerate() {
            let row = wall.cell / (2 * n);
            let (i, j, k) = (wall.cell % (2 * n), row % n, row / n);
            write!(
                out,
                "{},{n},{},{},{scheme}{suffix},{patch},{i},{j},{k}",
                case.shape.name(),
                case.shift,
                case.steps
            )?;
            for value in wall.centroid_m.into_iter().chain(wall.area_vector_m2) {
                write!(out, ",{value:.17e}")?;
            }
            for window in &self.sums {
                for sum in window[patch] {
                    write!(out, ",{:.17e}", sum / (self.count / 2) as f64)?;
                }
            }
            writeln!(out)?;
        }
        Ok(out)
    }
}
