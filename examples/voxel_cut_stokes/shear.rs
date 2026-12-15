//! Attribute signed patch errors before and after the pressure projection.
use super::{
    AXES, PERIOD, Result, Solution, amplitude, distance, exact, material, regions, traction,
};
use rheon::voxel_material::{CutWallStencil, PressureBackend};
use std::{collections::BTreeMap, fmt::Write};

const HEADER: &str = concat!(
    "backend,n,shift_cells,steps,method,step,face,region,patches,area_m2,stencil_m2,",
    "unit_pa2_m2,operator_pa2_m2,input_pa2_m2,cross_pa2_m2,error_pa2_m2,peak_pa,applied_pa2_m2,",
    "unit_x_n,unit_y_n,unit_z_n,operator_x_n,operator_y_n,operator_z_n,",
    "endpoint_x_n,endpoint_y_n,endpoint_z_n,applied_x_n,applied_y_n,applied_z_n,",
    "analytic_x_n,analytic_y_n,analytic_z_n,reaction_x_n,reaction_y_n,reaction_z_n\n"
);
type Vector = [f64; 3];
type Key = (&'static str, &'static str);

struct Patch {
    group: Key,
    area: f64,
    eligible: bool,
    target: Vector,
    operator: Vector,
}

#[derive(Default)]
struct Sum {
    count: usize,
    area: f64,
    stencil: f64,
    unit: f64,
    operator: f64,
    input: f64,
    cross: f64,
    error: f64,
    peak: f64,
    applied: f64,
    force: [Vector; 4],
}

impl Sum {
    fn add(&mut self, patch: &Patch, end: Vector, applied: Vector, a: f64, start: f64) {
        let w = patch.area;
        self.count += 1;
        self.area += w;
        if patch.eligible {
            self.stencil += w;
        }
        let mut local = 0.;
        for d in 0..3 {
            let t = patch.target[d];
            let s = patch.operator[d];
            let formula = s - t;
            let input = end[d] - a * s;
            local += (end[d] - a * t).powi(2);
            self.unit += w * t * t;
            self.operator += w * formula * formula;
            self.input += w * input * input;
            self.cross += w * a * formula * input;
            self.applied += w * (applied[d] - start * t).powi(2);
            for (sum, value) in self.force.iter_mut().zip([t, s, end[d], applied[d]]) {
                sum[d] += w * value;
            }
        }
        self.peak = self.peak.max(local.sqrt());
        self.error += w * local;
    }
    fn write(&self, out: &mut String, analytic: Vector, reaction: Vector) -> Result<()> {
        let fields = [
            self.area,
            self.stencil,
            self.unit,
            self.operator,
            self.input,
            self.cross,
            self.error,
            self.peak,
            self.applied,
        ];
        for number in fields
            .into_iter()
            .chain(self.force.into_iter().flatten())
            .chain(analytic)
            .chain(reaction)
        {
            if !number.is_finite() {
                return Err("nonfinite regional result".into());
            }
            write!(out, ",{number:.17e}")?;
        }
        out.push('\n');
        Ok(())
    }
}

fn samples(
    solution: &Solution<'_>,
    backend: PressureBackend,
    shift: f64,
    rule: &str,
) -> Result<Vec<Patch>> {
    let grid = solution.cut.geometry();
    let sim = traction::prescribe(solution.cut, shift, backend, rule)?;
    sim.state()
        .cut_wall_units()
        .map(|row| {
            let p = row?;
            let w = p.wall;
            Ok(Patch {
                group: regions::classify(w, solution.offset, grid.spacing()[0])?,
                area: distance(w.area_vector_m2, [0.; 3]),
                eligible: p.stencil != CutWallStencil::FullCell,
                target: exact::shear_pa(w, solution.offset),
                operator: p.shear_pa,
            })
        })
        .collect()
}

pub(super) fn run(
    name: &str,
    backend: PressureBackend,
    solution: &Solution<'_>,
    shift: f64,
    steps: usize,
    rule: &str,
) -> Result<String> {
    let grid = solution.cut.geometry();
    let n = grid.counts()[0];
    let patches = samples(solution, backend, shift, rule)?;
    let mut sim = material::simulation(solution.cut, backend, rule, true)?;
    let convection = exact::convection(solution.cut, shift)?;
    let mut input = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    let mut out = String::from(HEADER);
    for step in 1..=steps {
        solution.drive(&mut input, &convection, step, steps);
        let (r, applied) = sim.step_with_wall_shear(
            PERIOD / steps as f64,
            input.each_ref().map(Vec::as_slice),
            |_| false,
        )?;
        if applied.len() != patches.len() {
            return Err("wrong number of applied stresses".into());
        }
        let a = amplitude(step, steps);
        let start = amplitude(step - 1, steps);
        let mut groups = BTreeMap::<Key, Sum>::new();
        let mut end = sim.state().cut_wall_shear_pa();
        for (patch, load) in patches.iter().zip(applied) {
            let (_, stress) = end.next().ok_or("missing endpoint stress")??;
            groups
                .entry(patch.group)
                .or_default()
                .add(patch, stress, load, a, start);
        }
        if end.next().is_some() || groups.len() != 16 {
            return Err("incomplete bracket partition".into());
        }
        let reaction = r.step.viscosity.wall_reaction.force_n;
        for ((face, region), sum) in groups {
            write!(
                out,
                "{name},{n},{shift},{steps},{rule},{step},{face},{region},{}",
                sum.count
            )?;
            sum.write(&mut out, solution.shear_force, reaction)?;
        }
    }
    Ok(out)
}
