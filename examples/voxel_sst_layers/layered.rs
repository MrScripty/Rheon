//! Retain every layer of the source channel during the open 3D solve.
use super::{Result, SstColumn};
use rheon::{
    Axis,
    voxel_material::{
        SstInflow,
        layered::{Duct, LayeredSstSimulation, Profile},
    },
};
use std::io::Write;

pub(super) fn run(column: &SstColumn, end: f64, out: &mut impl Write) -> Result<()> {
    if !end.is_normal() || end <= 0. || end > 100. {
        return Err("Supply a duration in (0, 100] seconds".into());
    }
    let ny = column.layers().len();
    let report = column.report().ok_or("missing steady profile")?;
    let drive = report.acceleration_m_s2 * column.fluid().density();
    let duct = Duct {
        nx: 8,
        nz: 4,
        dx: 0.5,
        dz: 0.5,
        y: column.faces(),
        fluid: column.fluid(),
        developed: true,
        free_lid: false,
        backflow: SstInflow {
            k: 0.001,
            omega: 10.,
        },
    };
    let u: Vec<_> = column
        .layers()
        .iter()
        .cycle()
        .take(ny * duct.nz)
        .map(|q| q.u)
        .collect();
    let scalars: Vec<_> = column
        .layers()
        .iter()
        .cycle()
        .take(u.len())
        .map(|q| SstInflow {
            k: q.k,
            omega: q.omega,
        })
        .collect();
    let mut flow = LayeredSstSimulation::new(
        duct,
        Profile {
            u: &u,
            v: &vec![0.; (ny + 1) * duct.nz],
            w: &vec![0.; u.len()],
            scalars: &scalars,
            pressure_drop_per_m: drive,
        },
        256 << 20,
    )?;
    let reference = [
        flow.velocity(Axis::X),
        flow.turbulence()[0],
        flow.turbulence()[1],
        flow.pressure(),
    ]
    .map(<[f64]>::to_vec);
    let steps = (end / 0.002).ceil().max(1.) as usize;
    let dt = end / steps as f64;
    writeln!(
        out,
        "step,time_s,n,first_h,wall_ref_pa,lower_pa,upper_pa,u_max,k_relative,omega_relative,p_max,cross_max,work_error,divergence,k_defect,omega_defect"
    )?;
    for step in 1..=steps {
        let r = flow.advance(dt, 1e-7, || false)?;
        let fields = [
            flow.velocity(Axis::X),
            flow.turbulence()[0],
            flow.turbulence()[1],
            flow.pressure(),
        ];
        let errors: [f64; 4] = std::array::from_fn(|a| {
            fields[a]
                .iter()
                .zip(&reference[a])
                .map(|(x, y)| {
                    (x - y).abs()
                        / if a == 1 || a == 2 {
                            y.abs().max(1e-12)
                        } else {
                            1.
                        }
                })
                .fold(0., f64::max)
        });
        let cross = flow
            .velocity(Axis::Y)
            .iter()
            .chain(flow.velocity(Axis::Z))
            .map(|x| x.abs())
            .fold(0., f64::max);
        let [lower, upper] = r.stress.wall_force_n.map(|v| v[0] / 8.);
        let t = r.turbulence;
        let work = (t.bulk_work - t.molecular_bulk_work - t.strain_production).abs();
        let [du, dk, dw, dp] = errors;
        writeln!(
            out,
            "{step},{},{},{},{},{lower},{upper},{du},{dk},{dw},{dp},{cross},{work},{},{},{}",
            r.time_s,
            ny / 2,
            duct.y[1],
            report.wall_shear_pa[0],
            r.max_divergence_per_s,
            t.k.defect,
            t.omega.defect
        )?;
        if errors
            .into_iter()
            .chain([
                cross,
                (lower - report.wall_shear_pa[0]).abs(),
                (upper - report.wall_shear_pa[1]).abs(),
            ])
            .any(|v| v > 1e-7)
            || work > 1e-11
        {
            return Err("developed flow drift or unmatched strain work".into());
        }
    }
    Ok(())
}

#[test]
fn steady_sst_survives_nonuniform_three_dimensional_steps() -> Result<()> {
    for growth in [0., 3.] {
        let (s, _) = super::profile(16, growth, super::SstProduction::StrainWork, 1.)?;
        run(&s, 0.012, &mut std::io::sink())?;
    }
    Ok(())
}
