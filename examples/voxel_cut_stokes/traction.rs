//! Isolate the embedded shear operator on exact, unit-amplitude face means.
use super::{
    AXES, Norm, PressureBackend, Result, distance, exact, flow, material, pressure_geometry,
};
use rheon::voxel_material::ForcedCutSimulation;
use std::fmt::Write;

pub(super) fn prescribe(
    cut: &rheon::CutCellGeometry,
    shift: f64,
    backend: PressureBackend,
    rule: &str,
) -> Result<ForcedCutSimulation> {
    // Start at rest so that advection and viscosity do no work. The
    // source is the desired velocity divided by a power-of-two interval.
    // Only sample the result when every accepted face equals its target.
    const DT: f64 = 1. / 4096.;
    let input = flow::velocity(cut, shift)?.map(|mut field| {
        for x in &mut field {
            *x /= DT;
        }
        field
    });
    let mut sim = material::simulation(cut, backend, rule, false)?;
    sim.step(DT, input.each_ref().map(Vec::as_slice), |_| false)?;
    let state = sim.state();
    for (axis, field) in AXES.into_iter().zip(&input) {
        let velocity = state.velocity(axis);
        if velocity.len() != field.len() || velocity.iter().zip(field).any(|(a, b)| *a != DT * b) {
            return Err("projection modified a prescribed face".into());
        }
    }
    Ok(sim)
}

pub(crate) fn run(
    name: &str,
    backend: PressureBackend,
    n: usize,
    shift: f64,
    average: bool,
) -> Result<String> {
    if !(32..=164).contains(&n) || !(-0.5..=0.5).contains(&shift) {
        return Err("expected 32–164 cells/m, shift up to half a cell".into());
    }
    let offset = shift / n as f64;
    let cut = pressure_geometry::geometry(n, offset)?;
    let exact_force = exact::shear_force_n(offset);
    let mut out = String::from(concat!(
        "backend,n,shift_cells,rule,iterations,divergence_s_inv,area_m2,",
        "unit_shear_rms_pa,shear_error_rms_pa,shear_error_max_pa,",
        "force_error_n,sample_error_n,quadrature_error_n\n"
    ));
    for rule in if average {
        &["average"][..]
    } else {
        &["donor", "planar"][..]
    } {
        let sim = prescribe(&cut, shift, backend, rule)?;
        let state = sim.state();
        let (mut norm, mut error) = (Norm::default(), Norm::default());
        let (mut measured, mut sampled) = ([0.; 3], [0.; 3]);
        for row in state.cut_wall_shear_pa() {
            let (wall, tau) = row?;
            let area = distance(wall.area_vector_m2, [0.; 3]);
            let reference = exact::shear_pa(wall, offset);
            norm.add(distance(reference, [0.; 3]), area);
            error.add(distance(tau, reference), area);
            for d in 0..3 {
                measured[d] += area * tau[d];
                sampled[d] += area * reference[d];
            }
        }
        let projection = sim.last_report().ok_or("missing projection")?.projection;

        write!(
            out,
            "{name},{n},{shift},{rule},{}",
            projection.pressure.iterations
        )?;
        for x in [
            projection.actual_divergence_max,
            norm.weight,
            norm.rms(),
            error.rms(),
            error.peak,
            distance(measured, exact_force),
            distance(measured, sampled),
            distance(sampled, exact_force),
        ] {
            if !x.is_finite() {
                return Err("invalid shear comparison".into());
            }
            write!(out, ",{x:.17e}")?;
        }
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_reference_geometry_range() {
        for (n, shift) in [(31, 0.), (165, 0.), (32, 0.51), (32, f64::NAN)] {
            assert!(run("cpu-mg", PressureBackend::Multigrid, n, shift, false).is_err());
        }
    }

    #[test]
    fn both_rules_preserve_the_input_and_integrate_the_same_surface() {
        let data = run("cpu-mg", PressureBackend::Multigrid, 32, 0.25, false).unwrap();
        let mut lines = data.lines();
        let fields: Vec<_> = lines.next().unwrap().split(',').collect();
        let mut reference = None;
        for method in ["donor", "planar"] {
            let row: Vec<_> = lines.next().unwrap().split(',').collect();
            assert_eq!(fields.len(), row.len());
            let field = |name| row[fields.iter().position(|&f| f == name).unwrap()];
            let read = |name| field(name).parse::<f64>().unwrap();
            assert_eq!(field("rule"), method);
            assert_eq!(read("iterations"), 0.);
            assert!(read("divergence_s_inv") < 1e-12);
            let area = read("area_m2");
            assert!((area - (2. * 0.95 * 0.21 + 4. * 0.58 * 0.44)).abs() < 1e-12);
            let sample = read("sample_error_n");
            let quadrature = read("quadrature_error_n");
            let target = (read("unit_shear_rms_pa"), quadrature);
            assert_eq!(reference.get_or_insert(target), &target);
            let rms = read("shear_error_rms_pa");
            assert!(rms > 0. && rms < read("shear_error_max_pa"));
            assert!(sample <= area * rms);
            assert!((read("force_error_n") - sample).abs() <= quadrature + 1e-18);
        }
        assert_eq!(lines.next(), None);
    }
}
