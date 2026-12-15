//! One coupled pressure projection in the sealed cut bracket.
//! voxel_wet_projection cpu-mg|cuda-mg CELLS_PER_M X_SHIFT_CELLS [RULE] [--ramp]
//! Compare mac, adjoint, prism, spread6, force6, diagonal6, distributed, sqrt and balanced6.
//! Omit RULE for all nine. The reference group selects the first five,
//! weights selects diagonal6 and distributed, and fast selects MAC and
//! all three diagonal variants. --ramp starts the motion from rest.
//! The additional wall rules are experiments outside the time integrator.
#[path = "voxel_wet_projection/flow.rs"]
mod flow;
#[path = "voxel_wet_projection/measure.rs"]
mod measure;
#[path = "voxel_wet_projection/metric.rs"]
mod metric;
#[path = "support/pressure_fixture.rs"]
mod pressure_fixture;
#[path = "voxel_wet_projection/solve.rs"]
mod solve;
#[path = "voxel_wet_projection/wall.rs"]
mod wall;

use metric::{Metric, Rule, links, zeros};
use pressure_fixture::{LIMIT, SETTINGS};
use rheon::{
    Axis, CutCellGeometry,
    voxel_material::{
        MaterialProjectionWorkspace as Projection, PressureBackend,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState as State,
    },
};
use std::{error::Error, fmt::Write};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const RHO: f64 = 2.;
const DT: f64 = 0.01;
const SOLID: f64 = 0.44 * 0.21 * (0.58 + 0.37);
const G: [f64; 3] = [1.1, -0.43, 0.61];
const H: [[f64; 3]; 3] = [[0.7, 0.51, -0.28], [0.51, -0.5, 0.36], [-0.28, 0.36, 0.9]];
const RULES: [Rule; 9] = [
    Rule::Mac,
    Rule::Prism,
    Rule::Adjoint,
    Rule::Spread,
    Rule::Force,
    Rule::Diagonal,
    Rule::Distributed,
    Rule::Sqrt,
    Rule::Balanced,
];
type Fields = [Vec<f64>; 3];
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn fixture(n: usize, shift_cells: f64) -> Result<Simulation> {
    if !(32..=164).contains(&n) || !(-0.5..=0.5).contains(&shift_cells) {
        return Err("expected 32 to 164 voxels/m and at most half a voxel of translation".into());
    }
    pressure_fixture::fixture(n, shift_cells / n as f64)
}

struct Case {
    name: &'static str,
    target: Fields,
    gradient: Fields,
    pressure: Vec<f64>,
    exact_force: [f64; 3],
}

impl Case {
    fn new(cut: &CutCellGeometry, shift_cells: f64, name: &'static str) -> Result<Self> {
        let hydro = name == "hydro";
        let n = cut.geometry().counts()[0];
        let h = 1. / n as f64;
        let (target, mut gradient) = if hydro {
            let mut body = zeros(cut);
            links(cut, |d, f, _, _, _| body[d][f] = G[d]);
            (zeros(cut), body)
        } else {
            (
                flow::velocity(cut, shift_cells)?,
                flow::gradient(cut, shift_cells)?,
            )
        };
        let linear = |d: usize, x: [f64; 3]| -> f64 {
            if hydro {
                0.
            } else {
                (0..3).map(|j| H[d][j] * x[j]).sum()
            }
        };
        let pressure = (0..n.pow(3))
            .map(|i| {
                let x = [i % n, i / n % n, i / n / n].map(|j| (j as f64 + 0.5) * h);
                (0..3).map(|d| x[d] * (G[d] + 0.5 * linear(d, x))).sum()
            })
            .collect();
        // Integrate the affine gradient over the two disjoint arms.
        let dx = shift_cells * h;
        let centroid = [
            (0.58 * 0.50 + 0.37 * 0.315) / 0.95 + dx,
            (0.58 * 0.315 + 0.37 * 0.605) / 0.95,
            0.50,
        ];
        let exact_force = std::array::from_fn(|d| -SOLID * (G[d] + linear(d, centroid)));
        if name == "ramp" {
            // Apply the solenoidal change as body acceleration on
            // stored velocity, independently of any pressure treatment.
            for (g, v) in gradient.iter_mut().flatten().zip(target.iter().flatten()) {
                *g += RHO * v / DT;
            }
        }
        Ok(Self {
            name,
            target,
            gradient,
            pressure,
            exact_force,
        })
    }

    fn predictor(&self, metric: &Metric<'_>) -> Fields {
        let mut input = if self.name == "ramp" {
            zeros(metric.cut)
        } else {
            let mut stored = self.target.clone();
            metric.to_stored(&mut stored);
            stored
        };
        for (v, g) in input
            .iter_mut()
            .flatten()
            .zip(self.gradient.iter().flatten())
        {
            *v += DT / RHO * g;
        }
        input
    }
}

fn study(
    backend: &str,
    n: usize,
    shift_cells: f64,
    selection: Option<&str>,
    ramp: bool,
) -> Result<String> {
    let solver = match backend {
        "cpu-mg" => PressureBackend::Multigrid,
        "cuda-mg" => PressureBackend::CudaMultigrid,
        _ => return Err("expected cpu-mg or cuda-mg".into()),
    };
    let rules: Vec<_> = RULES
        .into_iter()
        .filter(|m| match selection {
            None => true,
            Some("weights") => matches!(m, Rule::Diagonal | Rule::Distributed),
            Some("fast") => m.diagonal() || *m == Rule::Mac,
            Some("reference") => !m.diagonal() && *m != Rule::Balanced,
            Some(name) => name == m.name(),
        })
        .collect();
    if rules.is_empty() {
        return Err("unknown wall rule".into());
    }
    let owner = fixture(n, shift_cells)?;
    let state = owner.state();
    let cut = state.cut_cell_geometry().ok_or("missing cut mesh")?;
    let mut ws = Projection::new_with_backend(state, LIMIT, solver)?;
    let mut out = String::new();
    let cases: &[&str] = if ramp { &["ramp"] } else { &["hydro", "flow"] };
    for name in cases {
        let case = Case::new(cut, shift_cells, name)?;
        for &rule in &rules {
            let metric = Metric::new(cut, rule)?;
            let input = case.predictor(&metric);
            let solution = solve::project(state, &metric, &mut ws, &input)?;
            let values = measure::audit(state, &case, &metric, &input, &solution)?;
            if out.is_empty() {
                out.push_str("backend,n,shift_cells,case,method,outer,inner");
                for (key, _) in &values {
                    out.push(',');
                    out.push_str(key);
                }
                out.push('\n');
            }
            write!(
                out,
                "{backend},{n},{shift_cells},{},{},{},{}",
                case.name,
                rule.name(),
                solution.outer,
                solution.inner
            )?;
            for (key, value) in values {
                if !value.is_finite() {
                    return Err(format!("nonfinite {key}").into());
                }
                write!(out, ",{value:.17e}")?;
            }
            out.push('\n');
        }
    }
    Ok(out)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let backend = args.next().ok_or("expected cpu-mg or cuda-mg")?;
    let n = args.next().ok_or("expected voxels per metre")?.parse()?;
    let shift = args.next().ok_or("expected X shift in voxels")?.parse()?;
    let options: Vec<_> = args.collect();
    let (method, ramp) = match options.as_slice() {
        [] => (None, false),
        [flag] if flag == "--ramp" => (None, true),
        [method] => (Some(method.as_str()), false),
        [method, flag] if flag == "--ramp" => (Some(method.as_str()), true),
        _ => return Err("expected at most one rule and optional --ramp".into()),
    };
    print!("{}", study(&backend, n, shift, method, ramp)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_unknown_rules_and_unresolved_stencils() {
        for (n, s, rule) in [
            (32, 0., "unknown"),
            (31, 0., "mac"),
            (165, 0., "fast"),
            (32, f64::NAN, "weights"),
        ] {
            assert!(study("cpu-mg", n, s, Some(rule), false).is_err());
        }
    }

    #[test]
    fn ramp_applies_acceleration_in_stored_coordinates() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        let steady = Case::new(cut, 0., "flow")?;
        let ramp = Case::new(cut, 0., "ramp")?;
        for rule in [Rule::Mac, Rule::Diagonal, Rule::Balanced] {
            let metric = Metric::new(cut, rule)?;
            let a = steady.predictor(&metric);
            let b = ramp.predictor(&metric);
            let mut delta = 0_f64;
            links(cut, |d, f, _, _, _| {
                let expected = steady.target[d][f] + DT / RHO * steady.gradient[d][f];
                assert!((expected - b[d][f]).abs() < 1e-16);
                delta = delta.max((a[d][f] - b[d][f]).abs());
            });
            if rule == Rule::Mac {
                assert!(delta < 1e-16);
            } else {
                assert!(delta > 1e-7);
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "full 3D pressure comparisons in release mode"]
    fn compare_with_independent_sparse_matrices() -> Result<()> {
        // Regenerate with tools/wet_projection_oracle.py 32 0.25.
        let out = study("cpu-mg", 32, 0.25, None, false)?;
        let mut rows = out.lines();
        let names: Vec<_> = rows.next().unwrap().split(',').collect();
        for (rule, expected) in [
            ("mac", [1.4077715140e-5, 1.3024102966e-6, -0.13750960269569]),
            (
                "spread6",
                [1.8038773172e-4, 6.1542532806e-6, -0.13028229205209],
            ),
            (
                "force6",
                [2.0236201393e-4, 7.3251157815e-6, -0.13021642431603],
            ),
            (
                "diagonal6",
                [1.4096869398e-5, 1.3032438376e-6, -0.13019851090475],
            ),
            (
                "balanced6",
                [1.4104096830e-5, 1.3046809823e-6, -0.13019850898076],
            ),
        ] {
            let row = rows
                .clone()
                .map(|r| r.split(',').collect::<Vec<_>>())
                .find(|r| r[3] == "flow" && r[4] == rule)
                .unwrap();
            assert_eq!(row.len(), names.len());
            for (key, want) in ["pressure_rms_pa", "speed_rms_m_s", "force_x_n"]
                .into_iter()
                .zip(expected)
            {
                let got = row[names.iter().position(|&n| n == key).unwrap()].parse::<f64>()?;
                assert!(
                    (got - want).abs() < 2e-11,
                    "{rule} {key} got {got}, expected {want}"
                );
            }
        }
        Ok(())
    }
}
