//! Pressure and viscous loads on a 0.25 m square prism spanning a periodic metre.
//! voxel_prism_drag cpu-mg|cuda-mg N STEPS donor|centered [shift_x_cells]
//! The 2 × 1 × 1 m duct has slip sides. The inlet ramps from rest over
//! the first half of the run and holds for the second. The streamwise
//! resolution is 2N, with N cells across the duct and four along the span.
//! X impulses act on the fluid. Pressure, shear and normal reaction act
//! on the prism. Outlet discharge and backflow are positive volumes.
use rheon::{
    GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        OpenMomentum, PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialStepReport,
    },
};
use std::{error::Error, io::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const PERIODIC: [bool; 3] = [false, false, true];
const SPEED: f64 = 0.25;
const RAMP: f64 = 1. / 16.;
const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-10,
    absolute_residual: 1e-12,
    divergence_limit: 1e-7,
    max_iterations: 2000,
};
const HEADER: &str = concat!(
    "backend,n,steps,scheme,shift_x_cells,step,time_s,dt_s,pressure_n,shear_n,applied_pressure_n,",
    "normal_n,constrained_shear_n,dual_blocked_n,closure_ns,divergence_s_inv,iterations,",
    "momentum_before_ns,momentum_after_ns,transport_ns,dual_exterior_ns,prescribed_change_ns,",
    "exterior_pressure_ns,exterior_viscosity_ns,inlet_m3,outlet_m3,backflow_m3,lift_n,span_force_n"
);

struct Case {
    backend: PressureBackend,
    n: usize,
    steps: usize,
    scheme: MomentumTransport,
    shift: isize,
}

impl Case {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let backend = match args.next().as_deref() {
            Some("cpu-mg") => PressureBackend::Multigrid,
            Some("cuda-mg") => PressureBackend::CudaMultigrid,
            _ => return Err("expected cpu-mg or cuda-mg".into()),
        };
        let n: usize = args.next().ok_or("missing voxels per metre")?.parse()?;
        if !(8..=128).contains(&n) || !n.is_multiple_of(8) {
            return Err("expected a multiple of 8 from 8 to 128 voxels per metre".into());
        }
        let steps: usize = args.next().ok_or("missing step count")?.parse()?;
        if !(2..=4096).contains(&steps) || !steps.is_multiple_of(2) {
            return Err("expected an even step count from 2 to 4096".into());
        }
        let scheme = match args.next().as_deref() {
            Some("donor") => MomentumTransport::DonorCell,
            Some("centered") => MomentumTransport::Centered,
            _ => return Err("expected donor or centered".into()),
        };
        let shift = args.next().map_or(Ok(0), |v| v.parse())?;
        if args.next().is_some() {
            return Err("unexpected argument after shift_x_cells".into());
        }
        let eighth = isize::try_from(n / 8)?;
        if !(2 - 5 * eighth..=9 * eighth - 2).contains(&shift) {
            return Err("leave at least two cells between the prism and each opening".into());
        }
        Ok(Self {
            backend,
            n,
            steps,
            scheme,
            shift,
        })
    }

    fn simulation(&self) -> Result<Simulation> {
        let n = u64::try_from(self.n)?;
        let h = 1. / self.n as f64;
        let grid = GridGeometry::new([2 * n, n, 4], [h, h, 0.25], [0.; 3])?;
        let unit = self.n / 8;
        let x = (5 * unit)
            .checked_add_signed(self.shift)
            .ok_or("invalid left edge")?;
        let solid = SolidBox::new_with_periodic_axes(
            &grid,
            [x, 3 * unit, 0],
            [x + 2 * unit, 5 * unit, 4],
            PERIODIC,
        )?;
        let inflow = Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 300.,
        };
        let mut open = OpenBoundaries::default();
        open.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: SPEED,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.,
                inflow,
            }),
        ];
        let fluid = MaterialProperties::new(1., 0.01)?;
        let fractions = vec![1.; grid.cell_len()];
        let mut sim = Simulation::new_with_pressure_backend(
            grid,
            MaterialPair::new(fluid, fluid),
            &fractions,
            VoxelMaterialConfig {
                pressure: SETTINGS,
                gravity: [0.; 3],
                memory_limit: 512 << 20,
            },
            VoxelMaterialPhysics {
                periodic_axes: PERIODIC,
                solid_box: Some(solid),
                open_boundaries: open,
                momentum_transport: self.scheme,
                ..Default::default()
            },
            self.backend,
        )?;
        sim.enable_integrated_inlet_ramp(RAMP)?;
        Ok(sim)
    }

    fn history(&self) -> Result<Vec<u8>> {
        let mut simulation = self.simulation()?;
        let dt = 2. * RAMP / self.steps as f64;
        let mut csv = Vec::new();
        writeln!(csv, "{HEADER}")?;
        for step in 1..=self.steps {
            let mut stage = None;
            let (report, budget) = simulation
                .step_with_open_momentum(dt, |current| {
                    stage = Some(current);
                    false
                })
                .map_err(|error| {
                    format!("step {step}, last observed stage {stage:?}, {error:?}")
                })?;
            if report.dt != dt || (report.time - step as f64 * dt).abs() > 1e-13 {
                let minimum = 2. * (RAMP * report.viscosity.spectral_bound).ceil();
                return Err(format!(
                    "step {step} changed the requested clock (requested {dt} s, accepted {} s). \
                     Increase STEPS. The viscous stability limit alone requires at least {minimum} steps.",
                    report.dt
                )
                .into());
            }
            self.record(step, report, budget, &mut csv)?;
        }
        Ok(csv)
    }

    fn record(
        &self,
        step: usize,
        r: VoxelMaterialStepReport,
        b: OpenMomentum,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let dt = r.dt;
        let load = r.solid_load.ok_or("missing prism load")?;
        let p = load.pressure.force_n;
        let shear = load.viscosity.force_n;
        let [low, high] = r.transport.open_exchange[0];
        let inlet = low.volume_in_m3[0] - low.volume_out_m3[0];
        let outlet = high.volume_out_m3[0];
        let backflow = high.volume_in_m3[0];
        // Primitive of the inlet profile over its unit cross section.
        let volume = |t: f64| {
            let s = (t / RAMP).min(1.);
            SPEED * (RAMP * s.powi(3) * (1. - 0.5 * s) + (t - RAMP).max(0.))
        };
        if !r.interval_start.is_finite()
            || !r.phase_masses[0].is_finite()
            || inlet < 0.
            || backflow < 0.
            || outlet < 0.
            || (inlet - (volume(r.time) - volume(r.interval_start))).abs() > 1e-12
            || (inlet + backflow - outlet).abs() > 1e-10
            || (r.phase_masses[0] - (2. - 0.25 * 0.25)).abs() > 1e-10
            || r.phase_masses[1] != 0.
        {
            return Err(format!("step {step} failed the inlet volume or mass balance").into());
        }
        for d in 0..3 {
            let lateral = [p[d], shear[d], p[d] + shear[d]];
            if !b.solid_pressure_ns[d].is_finite()
                || !b.solid_viscosity_ns[d].is_finite()
                || !p[d].is_finite()
                || !shear[d].is_finite()
                || (b.solid_pressure_ns[d] - dt * p[d]).abs() > 1e-13
                || (b.solid_viscosity_ns[d] - dt * shear[d]).abs() > 1e-13
                || !b.closure_ns[d].is_finite()
                || b.closure_ns[d].abs() > 1e-10
                || (d != 0 && lateral.iter().any(|v| v.abs() > 1e-7))
            {
                return Err(format!(
                    "step {step} failed load, symmetry or momentum checks on axis {d}, \
                     pressure {} N, shear {} N, closure {} N s",
                    p[d], shear[d], b.closure_ns[d]
                )
                .into());
            }
        }
        let applied = (b.solid_pressure_ns[0] - b.pressure_discretization_ns[0]) / dt;
        let closure = b.closure_ns.into_iter().map(f64::abs).fold(0., f64::max);
        let forces = [
            r.time,
            dt,
            p[0],
            shear[0],
            applied,
            b.solid_normal_ns[0] / dt,
            b.constrained_shear_ns[0] / dt,
            b.dual_blocked_ns[0] / dt,
            closure,
            r.projection.actual_divergence_max,
        ];
        let balance = [
            b.momentum_before_ns[0],
            b.momentum_after_ns[0],
            b.transport_ns[0],
            b.dual_exterior_ns[0],
            b.prescribed_change_ns[0],
            b.pressure_ns[0].iter().sum(),
            b.viscosity_ns[0].iter().sum(),
            inlet,
            outlet,
            backflow,
            p[1] + shear[1],
            p[2] + shear[2],
        ];
        if !forces.iter().chain(&balance).all(|v| v.is_finite())
            || !(0.0..=SETTINGS.divergence_limit).contains(&r.projection.actual_divergence_max)
        {
            return Err(format!("invalid result at step {step}").into());
        }
        let backend = if self.backend == PressureBackend::Multigrid {
            "cpu-mg"
        } else {
            "cuda-mg"
        };
        let scheme = if self.scheme == MomentumTransport::Centered {
            "centered"
        } else {
            "donor"
        };
        write!(
            out,
            "{backend},{},{},{scheme},{},{step}",
            self.n, self.steps, self.shift
        )?;
        for value in forces {
            write!(out, ",{value:.17e}")?;
        }
        write!(out, ",{}", r.projection.pressure.iterations)?;
        for value in balance {
            write!(out, ",{value:.17e}")?;
        }
        writeln!(out)?;
        Ok(())
    }
}

fn main() -> Result<()> {
    let csv = Case::parse(std::env::args().skip(1))?.history()?;
    let mut out = std::io::stdout().lock();
    out.write_all(&csv)?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(args: &str) -> Result<Case> {
        Case::parse(args.split_whitespace().map(String::from))
    }

    #[test]
    fn arguments_preserve_aligned_faces_and_two_cells_at_both_ends() {
        for (args, message) in [
            ("cpu 8 8 donor", "expected cpu-mg or cuda-mg"),
            (
                "cpu-mg 7 8 donor",
                "expected a multiple of 8 from 8 to 128 voxels per metre",
            ),
            (
                "cpu-mg 12 8 donor",
                "expected a multiple of 8 from 8 to 128 voxels per metre",
            ),
            (
                "cpu-mg 136 8 donor",
                "expected a multiple of 8 from 8 to 128 voxels per metre",
            ),
            (
                "cpu-mg 8 0 donor",
                "expected an even step count from 2 to 4096",
            ),
            (
                "cpu-mg 8 7 donor",
                "expected an even step count from 2 to 4096",
            ),
            (
                "cpu-mg 8 4098 donor",
                "expected an even step count from 2 to 4096",
            ),
            ("cpu-mg 8 8 linear", "expected donor or centered"),
            (
                "cpu-mg 8 8 donor -4",
                "leave at least two cells between the prism and each opening",
            ),
            (
                "cpu-mg 8 8 donor 8",
                "leave at least two cells between the prism and each opening",
            ),
            (
                "cpu-mg 8 8 donor 0 1",
                "unexpected argument after shift_x_cells",
            ),
        ] {
            assert_eq!(case(args).err().unwrap().to_string(), message);
        }
        for args in [
            "cpu-mg 8 8 donor -999999999999999999999",
            "cpu-mg 18446744073709551616 8 donor",
            "cpu-mg -8 8 donor",
        ] {
            assert!(case(args).err().unwrap().is::<std::num::ParseIntError>());
        }
        for (shift, x) in [(-3, 2), (0, 5), (7, 12)] {
            let simulation = case(&format!("cpu-mg 8 4 donor {shift}"))
                .unwrap()
                .simulation()
                .unwrap();
            assert_eq!(
                simulation.state().solid_box().unwrap().bounds(),
                ([x, 3, 0], [x + 2, 5, 4])
            );
        }
        assert!(case("cuda-mg 128 4096 centered").is_ok());
    }

    #[test]
    fn an_automatically_shortened_step_rejects_the_entire_history() {
        let error = case("cpu-mg 32 2 centered").unwrap().history().unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("step 1 changed the requested clock (requested 0.0625 s, accepted ")
        );
    }

    fn history(args: &str) -> String {
        String::from_utf8(case(args).unwrap().history().unwrap()).unwrap()
    }

    #[test]
    fn planar_startup_preserves_zero_spanwise_velocity() {
        let mut sim = case("cpu-mg 16 16 centered").unwrap().simulation().unwrap();
        for step in 1..=16 {
            sim.step_with_open_momentum(0.125 / 16., |_| false).unwrap();
            let z = sim.state().velocity(rheon::Axis::Z);
            let peak = z.iter().fold(0.0_f64, |m, x| m.max(x.abs()));
            assert_eq!(peak, 0., "spanwise speed at step {step}");
        }
    }
    #[test]
    fn ramp_and_hold_match_volume_momentum_and_signed_force_balance() {
        for args in ["cpu-mg 16 8 centered", "cpu-mg 16 8 donor -1"] {
            let result = history(args);
            let mut lines = result.lines();
            let names: Vec<_> = lines.next().unwrap().split(',').collect();
            assert_eq!(names.len(), 29);
            let mut inlet = 0.;
            let mut previous = 0.;
            for step in 1..=8 {
                let row: Vec<_> = lines.next().unwrap().split(',').collect();
                assert_eq!(names.len(), row.len());
                let get = |name: &str| {
                    row[names.iter().position(|&h| h == name).unwrap()]
                        .parse::<f64>()
                        .unwrap()
                };
                assert_eq!(get("step"), step as f64);
                assert_eq!(get("time_s"), step as f64 / 64.);
                assert_eq!(get("dt_s"), 1. / 64.);
                assert_eq!(get("momentum_before_ns"), previous);
                inlet += get("inlet_m3");
                if step == 4 {
                    assert!((inlet - 1. / 128.).abs() < 1e-13);
                }
                // Each section transports the same fluid volume per second.
                // Integrating the section flux down the 2 m duct gives P_x.
                let speed = [0.0390625, 0.125, 0.2109375, 0.25][step.min(4) - 1];
                previous = get("momentum_after_ns");
                assert!((previous - 2. * speed).abs() < 1e-10);
                let change = previous - get("momentum_before_ns");
                let external = get("exterior_pressure_ns")
                    + get("exterior_viscosity_ns")
                    + get("dual_exterior_ns")
                    + get("prescribed_change_ns");
                let reaction = get("applied_pressure_n")
                    + get("shear_n")
                    + get("normal_n")
                    + get("constrained_shear_n")
                    - get("dual_blocked_n");
                assert!((change + reaction / 64. - external).abs() <= get("closure_ns") + 1e-15);
                assert!(get("pressure_n") > 0. && get("shear_n") > 0.);
            }
            assert!(lines.next().is_none());
            assert!((inlet - 3. / 128.).abs() < 1e-13);
        }
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires a CUDA device"]
    fn cuda_matches_cpu_through_the_entire_ramp_and_hold() {
        let cpu = history("cpu-mg 16 8 centered 1");
        let gpu = history("cuda-mg 16 8 centered 1");
        assert_eq!(gpu.lines().count(), 9);
        for (a, b) in cpu.lines().zip(gpu.lines()).skip(1) {
            let row = |s: &str| {
                s.split(',')
                    .skip(6)
                    .take(8)
                    .map(|v| v.parse::<f64>().unwrap())
                    .collect::<Vec<_>>()
            };
            for (x, y) in row(a).into_iter().zip(row(b)) {
                assert!((x - y).abs() < 1e-10, "{x} {y}");
            }
        }
    }
}
