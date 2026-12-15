//! One oscillation of a prescribed no-slip curl field. Compare velocity,
//! stress and interval pressure at their respective time levels.
#[path = "material.rs"]
mod material;
#[path = "regions.rs"]
mod regions;
#[path = "shear.rs"]
mod shear;
#[path = "traction.rs"]
pub(super) mod traction;
use super::{
    AXES, Fields, G, H, MU, RHO, Result, SOLID, exact, flow, pressure_geometry, simulation,
};
use rheon::{
    CutCellGeometry,
    voxel_material::{CutStokesReport, CutStokesSimulation as Simulation, PressureBackend},
};
use std::{f64::consts::TAU, fmt::Write};

const PERIOD: f64 = 0.008;
const METHODS: [&str; 3] = ["mac", "diagonal6", "split6"];

#[derive(Default)]
struct Norm {
    total: f64,
    weight: f64,
    peak: f64,
}

struct Errors {
    fields: [f64; 9],
    // Nominal MAC face centre and aperture averages, then the wall
    // patch centroid and outward normal. Retain the first of tied peaks.
    speed: [f64; 6],
    wall: [f64; 6],
}
impl Norm {
    fn add(&mut self, x: f64, w: f64) {
        self.total += w * x * x;
        self.weight += w;
        self.peak = self.peak.max(x.abs());
    }
    fn rms(&self) -> f64 {
        (self.total / self.weight).sqrt()
    }
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

fn amplitude(i: usize, steps: usize) -> f64 {
    if (2 * i).is_multiple_of(steps) {
        0.
    } else {
        (TAU * i as f64 / steps as f64).sin()
    }
}

struct Solution<'a> {
    cut: &'a CutCellGeometry,
    velocity: Fields,
    gradient: Fields,
    laplacian: Fields,
    pressure: Vec<f64>,
    pressure_force: [f64; 3],
    shear_force: [f64; 3],
    offset: f64,
}

impl<'a> Solution<'a> {
    fn new(cut: &'a CutCellGeometry, shift: f64) -> Result<Self> {
        let n = cut.geometry().counts()[0];
        let offset = shift / n as f64;
        let linear = |d: usize, x: [f64; 3]| (0..3).map(|j| H[d][j] * x[j]).sum::<f64>();
        let pressure = (0..n.pow(3))
            .map(|i| {
                let x = [i % n, i / n % n, i / (n * n)].map(|j| (j as f64 + 0.5) / n as f64);
                (0..3).map(|d| x[d] * (G[d] + 0.5 * linear(d, x))).sum()
            })
            .collect();
        let centre = [
            (0.58 * 0.5 + 0.37 * 0.315) / 0.95 + offset,
            (0.58 * 0.315 + 0.37 * 0.605) / 0.95,
            0.5,
        ];
        Ok(Self {
            cut,
            offset,
            pressure,
            velocity: flow::velocity(cut, shift)?,
            gradient: flow::gradient(cut, shift)?,
            laplacian: exact::laplacian(cut, shift)?,
            pressure_force: std::array::from_fn(|d| -SOLID * (G[d] + linear(d, centre))),
            shear_force: exact::shear_force_n(offset),
        })
    }

    fn forcing(
        &self,
        split: Option<&Simulation<'_>>,
        input: &mut Fields,
        step: usize,
        steps: usize,
    ) {
        let dt = PERIOD / steps as f64;
        let angle = TAU / steps as f64;
        let a = (amplitude(step, steps) - amplitude(step - 1, steps)) / dt;
        let mean = (((step - 1) as f64 * angle).cos() - (step as f64 * angle).cos()) / angle;
        for (d, axis) in AXES.into_iter().enumerate() {
            // Only the split experiment knows which acceleration
            // is already divergence free in aperture coordinates.
            let scale = split.and_then(|sim| sim.velocity_scale(axis));
            for (i, value) in input[d].iter_mut().enumerate() {
                let drive = a * self.velocity[d][i] / scale.map_or(1., |t| t[i]);
                *value = drive + (self.gradient[d][i] - MU * mean * self.laplacian[d][i]) / RHO;
            }
        }
    }

    fn errors<'b>(
        &self,
        speeds: [&[f64]; 3],
        p: &[f64],
        patches: impl Iterator<
            Item = std::result::Result<
                (&'b rheon::CutCellWall, [f64; 3]),
                rheon::voxel_material::VoxelMaterialError,
            >,
        >,
        a: f64,
    ) -> Result<Errors> {
        let mut speed = Norm::default();
        let mut target = Norm::default();
        let mut peak_speed = [0.; 6];
        let mut peak_wall = [0.; 6];
        let n = self.cut.geometry().counts()[0];
        for (d, axis) in AXES.into_iter().enumerate() {
            let area = self.cut.open_areas(axis);
            let stride = n.pow(d as u32);
            for (i, &u) in speeds[d].iter().enumerate() {
                if !(1..n).contains(&(i / stride % (n + 1))) || area[i] == 0. {
                    continue;
                }
                let exact = a * self.velocity[d][i];
                if speed.weight == 0. || (u - exact).abs() > speed.peak {
                    let grid = self.cut.geometry();
                    let [nx, ny, _] = grid.face_counts(axis);
                    let q = [i % nx, i / nx % ny, i / nx / ny];
                    let [x, y, z] = grid.face_position(axis, q).ok_or("invalid MAC face")?;
                    peak_speed = [d as f64, x, y, z, u, exact];
                }
                speed.add(u - exact, area[i]);
                target.add(self.velocity[d][i], area[i]);
            }
        }
        let wet = self.cut.fluid_volumes();
        let mean = (0..p.len())
            .map(|i| wet[i] * (p[i] - self.pressure[i]))
            .sum::<f64>()
            / (1. - SOLID);
        let mut pressure = Norm::default();
        for (i, &v) in wet.iter().enumerate() {
            if v > 0. {
                pressure.add(p[i] - self.pressure[i] - mean, v);
            }
        }
        let mut shear = Norm::default();
        let mut stress = Norm::default();
        for row in patches {
            let (wall, tau) = row?;
            let reference = exact::shear_pa(wall, self.offset);
            let area = distance(wall.area_vector_m2, [0.; 3]);
            let error = distance(tau, reference.map(|v| a * v));
            if shear.weight == 0. || error > shear.peak {
                peak_wall[..3].copy_from_slice(&wall.centroid_m);
                peak_wall[3..].copy_from_slice(&wall.area_vector_m2.map(|v| v / area));
            }
            shear.add(error, area);
            stress.add(distance(reference, [0.; 3]), area);
        }
        Ok(Errors {
            speed: peak_speed,
            wall: peak_wall,
            fields: [
                speed.rms(),
                speed.peak,
                target.rms(),
                pressure.rms(),
                pressure.peak,
                shear.rms(),
                shear.peak,
                stress.rms(),
                stress.peak,
            ],
        })
    }

    fn measure(
        &self,
        sim: &Simulation<'_>,
        r: &CutStokesReport,
        step: usize,
        steps: usize,
    ) -> Result<Vec<f64>> {
        let a = amplitude(step, steps);
        let mut values = vec![sim.time(), a];
        values.extend(
            self.errors(
                AXES.map(|axis| sim.velocity(axis)),
                sim.pressure().ok_or("missing interval pressure")?,
                sim.cut_wall_shear_pa(),
                a,
            )?
            .fields,
        );
        let start = amplitude(step - 1, steps);
        let v = r.viscosity;
        values.extend([
            distance(v.wall_reaction.force_n, self.shear_force.map(|x| x * start)),
            distance(r.pressure_force_n, self.pressure_force),
            distance(r.quadratic_force_n, self.pressure_force),
            distance(r.solid_normal_n, [0.; 3]),
            r.projection.actual_divergence_max,
            v.spectral_bound,
            v.kinetic_before,
            v.kinetic_after,
            v.dissipation,
            v.explicit_correction_j,
            r.body_work_j,
            r.pressure_work_j,
            r.flux_work_j,
            r.projection_loss_j,
            r.kinetic_after_j,
            r.energy_error_j,
            distance(r.impulse_error_ns, [0.; 3]),
        ]);
        if values.iter().any(|v| !v.is_finite()) {
            return Err("nonfinite comparison".into());
        }
        Ok(values)
    }
}

pub(super) fn run(
    name: &str,
    backend: PressureBackend,
    n: usize,
    shift: f64,
    steps: usize,
    method: Option<&str>,
) -> Result<String> {
    if !(32..=164).contains(&n)
        || !(-0.5..=0.5).contains(&shift)
        || !(4..=4096).contains(&steps)
        || method.is_some_and(|m| {
            !m.strip_prefix("regions-")
                .is_some_and(|rule| material::METHODS.contains(&rule))
                && !METHODS.contains(&m)
                && !material::METHODS.contains(&m)
                && !matches!(
                    m,
                    "material" | "outer" | "donor-peaks" | "outer-peaks" | "average-outer"
                )
        })
    {
        return Err(
            "expected 32–164 cells/m, shift up to half a cell, 4–4096 steps and a known method"
                .into(),
        );
    }
    let cut = pressure_geometry::geometry(n, shift / n as f64)?;
    let solution = Solution::new(&cut, shift)?;
    if let Some(rule) = method.and_then(|m| m.strip_prefix("regions-")) {
        return shear::run(name, backend, &solution, shift, steps, rule);
    }
    if let Some(mode) = method.filter(|m| !METHODS.contains(m)) {
        return material::run(name, backend, &solution, shift, steps, mode);
    }
    let mut input = AXES.map(|a| vec![0.; cut.geometry().face_len(a)]);
    let mut out = String::from(concat!(
        "backend,n,shift_cells,steps,method,step,iterations,time_s,amplitude,speed_rms_m_s,speed_max_m_s,unit_rms_m_s,",
        "pressure_rms_pa,pressure_max_pa,shear_rms_pa,shear_max_pa,unit_shear_rms_pa,unit_shear_max_pa,",
        "shear_force_error_n,pressure_force_error_n,quadratic_force_error_n,normal_reaction_n,divergence_s_inv,bound_s_inv,",
        "before_j,viscous_j,dissipation_w,explicit_j,body_j,pressure_j,flux_j,projection_loss_j,after_j,energy_error_j,impulse_error_ns\n"
    ));
    for rule in METHODS
        .into_iter()
        .filter(|m| method.is_none_or(|s| *m == s))
    {
        let mut sim = simulation(&cut, backend, (rule != "mac").then_some(6))?;
        for step in 1..=steps {
            solution.forcing((rule == "split6").then_some(&sim), &mut input, step, steps);
            let r = sim.step(
                PERIOD / steps as f64,
                input.each_ref().map(Vec::as_slice),
                || false,
            )?;
            write!(
                out,
                "{name},{n},{shift},{steps},{rule},{step},{}",
                r.projection.pressure.iterations
            )?;
            for v in solution.measure(&sim, &r, step, steps)? {
                write!(out, ",{v:.17e}")?;
            }
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_histories_before_geometry_work() {
        for (n, x, k, m) in [
            (31, 0., 8, "mac"),
            (32, 0.51, 8, "centered"),
            (32, 0., 0, "donor"),
            (32, 0., 8, "unknown"),
        ] {
            assert!(run("cpu-mg", PressureBackend::Multigrid, n, x, k, Some(m)).is_err());
        }
    }

    #[test]
    #[ignore = "one complete cycle of both equations in release mode"]
    fn cycle_changes_direction_and_returns_close_to_rest() -> Result<()> {
        for method in ["mac", "split6", "centered", "donor-peaks", "outer-peaks"] {
            let out = run(
                "cpu-mg",
                PressureBackend::Multigrid,
                32,
                0.,
                8,
                Some(method),
            )?;
            assert_eq!(out.lines().count(), 9);
            for (i, line) in out.lines().skip(1).enumerate() {
                let row: Vec<_> = line.split(',').collect();
                let value = |k: usize| row[k].parse::<f64>().unwrap();
                if method.ends_with("-peaks") {
                    assert_eq!(
                        row[4],
                        if method == "outer-peaks" {
                            "donor-outer"
                        } else {
                            "donor"
                        }
                    );
                    assert_eq!(row.len(), 40);
                    assert_eq!(value(10), (value(32) - value(33)).abs());
                    let axis = value(28);
                    assert!([0., 1., 2.].contains(&axis));
                    for j in 0..3 {
                        let index = 32. * value(29 + j);
                        let offset = if j as f64 == axis { 0. } else { 0.5 };
                        assert_eq!(index.fract(), offset);
                        assert!((0.21 - 1e-12..=0.79 + 1e-12).contains(&value(34 + j)));
                    }
                    assert!(
                        (distance([value(37), value(38), value(39)], [0.; 3]) - 1.).abs() < 1e-12
                    );
                } else {
                    assert_eq!(row[4], method);
                }
                assert_eq!(value(8), amplitude(i + 1, 8));
                assert!(value(9) < 5e-6);
                assert!(value(10) < 1e-4);
                if i == 1 || i == 5 {
                    assert!(value(14) > 0. && value(14) < 0.4 * value(16));
                }
                if i == 7 {
                    assert_eq!(value(8), 0.);
                    assert!(value(14) < 1e-6);
                }
            }
        }
        Ok(())
    }
}
