//! Periodic translated Taylor–Green vortex. Compare a uniform grid with
//! a 2:1 block using identical physical clocks and a known decay rate.
//! `span` and `matched` use cycle transport and cubic shear. They differ
//! in the mass used for pressure corrections at the slab boundary.
//! voxel_vortex cpu-mg|cuda-mg N STEPS uniform|slope|split|moment|zero-mean|damped|affine|cubic|combined|skew|cycle|span|matched PASSES [--profile | --rates SPEED]
#[path = "support/vortex_field.rs"]
mod exact;
#[path = "support/vortex_rates.rs"]
mod reference;
#[path = "support/vortex_stages.rs"]
mod stages;
use exact::{END, NU, Sample};
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, RefinedCutCells,
        RefinedEnergy, RefinedEnergyStage, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState as State, WallBlock,
    },
};
use std::{error::Error, io::Write};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: usize = 1024 << 20;
const HEADER: &str = "backend,n,steps,mode,passes,step,time_s,dt_s,before_j,transported_j,diffused_j,after_j,paired_before_j,paired_transported_j,paired_diffused_j,paired_after_j,dissipation_w,prescribed_work_j,explicit_correction_j,projection_work_j,projection_loss_j,paired_projection_work_j,paired_projection_loss_j,interface_residual_j,paired_residual_j,momentum_x_ns,momentum_y_ns,momentum_z_ns,transfer_x_ns,transfer_y_ns,transfer_z_ns,rms_m_s,max_m_s,interface_rms_m_s,interface_max_m_s,divergence_s_inv,flux_error_m3_s";

#[derive(Clone, Copy)]
struct Case<'a> {
    backend: &'a str,
    n: usize,
    steps: usize,
    mode: &'a str,
    passes: u8,
}

impl Case<'_> {
    fn uniform(self) -> bool {
        self.mode == "uniform"
    }
    fn dt(self) -> f64 {
        END / self.steps as f64
    }
    fn simulation(self) -> Result<Simulation> {
        self.initial(exact::SPEED)
    }
    fn initial(self, speed: f64) -> Result<Simulation> {
        if !self.n.is_multiple_of(8)
            || !(16..=256).contains(&self.n)
            || !(1..=4096).contains(&self.steps)
            || !matches!(
                self.mode,
                "uniform"
                    | "slope"
                    | "split"
                    | "moment"
                    | "zero-mean"
                    | "damped"
                    | "affine"
                    | "cubic"
                    | "combined"
                    | "skew"
                    | "cycle"
                    | "span"
                    | "matched"
            )
            || self.passes > 32
            || (self.passes == 0) != self.uniform()
        {
            return Err("N must be a multiple of 8 in 16..=256. Use 1..=4096 steps, uniform with zero passes or slope, split, moment, zero-mean, damped, affine, cubic, combined, skew, cycle, span or matched with 1..=32 passes".into());
        }
        let backend = match self.backend {
            "cpu-mg" => PressureBackend::Multigrid,
            "cuda-mg" => PressureBackend::CudaMultigrid,
            _ => return Err("expected cpu-mg or cuda-mg".into()),
        };
        let ratio = if self.uniform() { 1 } else { 2 };
        let n = (self.n / ratio) as u64;
        let nz = 8 / ratio as u64;
        let h = 1. / n as f64;
        let grid = GridGeometry::new([n, n, nz], [h, h, exact::VOLUME / nz as f64], [0.; 3])?;
        let fluid = MaterialProperties::new(1., NU)?;
        let mut sim = Simulation::new_with_pressure_backend(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-10,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-8,
                    max_iterations: 2000,
                },
                memory_limit: LIMIT,
            },
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            backend,
        )?;
        if self.uniform() {
            sim.initialize_periodic_velocity(exact::translated(h, 0., speed))?;
        } else {
            sim.initialize_periodic_velocity(exact::coarse_seed(self.n, speed))?;
        }
        Ok(sim)
    }
    fn refined(self, parent: Simulation) -> Result<RefinedCutCells> {
        self.slab(parent, exact::SPEED)
    }
    fn slab(self, parent: Simulation, speed: f64) -> Result<RefinedCutCells> {
        let n = self.n;
        let mut flow = RefinedCutCells::new_periodic(
            parent,
            [n / 8, 0, 0],
            [3 * n / 8, n / 2, 4],
            LIMIT,
            exact::translated(1. / n as f64, 0., speed),
        )?;
        flow.enable_two_way_with_pressure_passes(2, 2, self.passes);
        match self.mode {
            "slope" => flow.enable_subface_pressure()?,
            "split" => flow.enable_hydrostatic_subface_pressure()?,
            "moment" => flow.enable_moment_subface_pressure()?,
            "span" => flow.enable_full_span_subface_pressure()?,
            "matched" => flow.enable_matched_subface_pressure()?,
            "zero-mean" | "damped" | "affine" | "cubic" | "combined" | "skew" | "cycle" => {
                flow.enable_zero_mean_subface_pressure()?
            }
            _ => return Err("invalid pressure method".into()),
        }
        flow.enable_viscous_coupling()?;
        match self.mode {
            "affine" | "combined" => flow.enable_affine_interface_advection()?,
            "skew" => flow.enable_skew_interface_advection()?,
            "cycle" | "span" | "matched" => flow.enable_cycle_interface_advection()?,
            _ => {}
        }
        if matches!(
            self.mode,
            "cubic" | "combined" | "skew" | "cycle" | "span" | "matched"
        ) {
            flow.enable_cubic_interface_shear()?;
        }
        if self.mode == "damped" {
            flow.enable_subface_viscosity()?;
        }
        Ok(flow)
    }
}

#[derive(Default)]
struct Interval {
    energy: RefinedEnergy,
    dissipation: f64,
    work: f64,
    correction: f64,
    residual: f64,
    paired: f64,
    transfer: [f64; 3],
    divergence: f64,
    flux: f64,
}

impl Interval {
    fn uniform(sim: &mut Simulation, dt: f64) -> Result<(Self, Sample)> {
        let mut before = Sample::default();
        before.region(sim.state(), None)?;
        before.check(false)?;
        let step = sim.step(dt, |_| false)?;
        if step.dt != dt {
            return Err(format!("time step reduced to {}. Increase STEPS", step.dt).into());
        }
        let mut after = Sample::default();
        after.region(sim.state(), None)?;
        after.check(false)?;
        let (work, loss) = exact::pressure(sim.state(), dt)?;
        let v = step.viscosity;
        let stage = |kinetic_j| RefinedEnergyStage {
            kinetic_j,
            paired_j: kinetic_j,
            ..Default::default()
        };
        let energy = RefinedEnergy {
            before: stage(before.energy()),
            transported: stage(v.kinetic_before),
            diffused: stage(v.kinetic_after),
            after: stage(after.energy()),
            projection_work_j: work,
            projection_loss_j: loss,
            paired_projection_work_j: work,
            paired_projection_loss_j: loss,
        };
        Ok((
            Self {
                energy,
                dissipation: v.dissipation,
                work: v.prescribed_work_j,
                correction: v.explicit_correction_j,
                divergence: step.projection.actual_divergence_max,
                ..Default::default()
            },
            after,
        ))
    }

    fn nested(flow: &mut RefinedCutCells, dt: f64) -> Result<(Self, Sample)> {
        let (step, e) = flow.step_with_periodic_energy(dt, |_| false)?;
        if step.coarse.dt != dt || step.fine.dt != dt {
            return Err(format!("time step reduced to {}. Increase STEPS", step.fine.dt).into());
        }
        let mut after = Sample::default();
        after.region(flow.coarse(), Some(flow.block()))?;
        after.region(flow.fine(), None)?;
        after.check(true)?;
        let v = step.interface_viscosity.ok_or("missing shared viscosity")?;
        // Compare the face-mass reduction with a separate quadrature over
        // disjoint cells and with the independently assembled strain operator.
        for (a, b) in [
            (after.energy(), e.after.kinetic_j),
            (e.transported.kinetic_j, v.kinetic_before_j),
            (e.diffused.kinetic_j, v.kinetic_after_j),
        ]
        .into_iter()
        .chain(after.momentum().into_iter().zip(e.after.momentum_ns))
        {
            if !a.is_finite() || !b.is_finite() || (a - b).abs() > 1e-12 {
                return Err(format!("inconsistent composite measurements {a} vs {b}").into());
            }
        }
        let residual = step
            .pressure_work_residual_j
            .ok_or("missing pressure residual")?;
        let moment = step
            .subface_pressure
            .ok_or("missing subface pressure")?
            .moment_transfer;
        Ok((
            Self {
                energy: e,
                dissipation: v.dissipation_w,
                work: v.prescribed_work_j,
                correction: step.coarse.viscosity.explicit_correction_j
                    + step.fine.viscosity.explicit_correction_j,
                residual,
                paired: moment.map_or(residual, |m| m.paired_residual_j),
                transfer: moment.map_or([0.; 3], |m| m.impulse_ns),
                divergence: step
                    .coarse
                    .projection
                    .actual_divergence_max
                    .max(step.fine.projection.actual_divergence_max),
                flux: step.interface_flux_error_m3_s,
            },
            after,
        ))
    }

    fn write(
        &self,
        out: &mut impl Write,
        case: Case<'_>,
        step: usize,
        t: f64,
        s: &Sample,
    ) -> Result<()> {
        let e = self.energy;
        let Case {
            backend,
            n,
            steps,
            mode,
            passes,
        } = case;
        let dt = case.dt();
        if (t - step as f64 * dt).abs() > 1e-13 {
            return Err("unexpected accepted clock".into());
        }
        write!(out, "{backend},{n},{steps},{mode},{passes},{step}")?;
        let [px, py, pz] = s.momentum();
        let [tx, ty, tz] = self.transfer;
        for x in [
            t,
            dt,
            e.before.kinetic_j,
            e.transported.kinetic_j,
            e.diffused.kinetic_j,
            e.after.kinetic_j,
            e.before.paired_j,
            e.transported.paired_j,
            e.diffused.paired_j,
            e.after.paired_j,
            self.dissipation,
            self.work,
            self.correction,
            e.projection_work_j,
            e.projection_loss_j,
            e.paired_projection_work_j,
            e.paired_projection_loss_j,
            self.residual,
            self.paired,
            px,
            py,
            pz,
            tx,
            ty,
            tz,
            s.rms(),
            s.maximum,
            s.interface_rms(),
            s.interface_max,
            self.divergence,
            self.flux,
        ] {
            if !x.is_finite() {
                return Err("nonfinite vortex measurement".into());
            }
            write!(out, ",{x:.17e}")?;
        }
        writeln!(out)?;
        Ok(())
    }
}

// Split the same disjoint volume quadrature into planes perpendicular
// to X. Include the first step to expose errors before they advect.
fn profile(
    out: &mut impl Write,
    case: Case<'_>,
    step: usize,
    state: &State,
    covered: Option<WallBlock>,
) -> Result<()> {
    let Case {
        backend,
        n,
        steps,
        mode,
        passes,
    } = case;
    let grid = state.geometry();
    let dx = grid.spacing()[0];
    let t = state.time();
    let mut planes = vec![([0.; 3], 0_f64); grid.counts()[0]];
    Sample::default().visit(state, covered, |i, d, error, mass| {
        let (squares, peak) = &mut planes[i];
        squares[d] += mass * error * error;
        *peak = peak.max(error);
    })?;
    for (i, (squares, peak)) in planes.into_iter().enumerate() {
        if covered.is_some_and(|b| (b.lower()[0]..b.upper()[0]).contains(&i)) {
            continue;
        }
        let x = grid.cell_position([i, 0, 0]).ok_or("plane")?[0];
        let [u, v, w] = squares.map(|q| (q / (exact::VOLUME * dx)).sqrt());
        writeln!(
            out,
            "{backend},{n},{steps},{mode},{passes},{step},{t:.17e},{x:.17e},{dx:.17e},{u:.17e},{v:.17e},{w:.17e},{peak:.17e}"
        )?;
    }
    Ok(())
}

fn run(case: Case<'_>, by_plane: bool, mut out: impl Write) -> Result<()> {
    let mut sim = case.simulation()?;
    if by_plane {
        writeln!(
            out,
            "backend,n,steps,mode,passes,step,time_s,x_m,dx_m,rms_x_m_s,rms_y_m_s,rms_z_m_s,max_m_s"
        )?;
    } else {
        writeln!(out, "{HEADER}")?;
    }
    if case.uniform() {
        for i in 1..=case.steps {
            let (row, sample) = Interval::uniform(&mut sim, case.dt())?;
            if !by_plane {
                row.write(&mut out, case, i, sim.state().time(), &sample)?;
            } else if i == 1 || i == case.steps {
                profile(&mut out, case, i, sim.state(), None)?;
            }
        }
    } else {
        let mut flow = case.refined(sim)?;
        for i in 1..=case.steps {
            let (row, sample) = Interval::nested(&mut flow, case.dt())?;
            if !by_plane {
                row.write(&mut out, case, i, flow.fine().time(), &sample)?;
            } else if i == 1 || i == case.steps {
                profile(&mut out, case, i, flow.coarse(), Some(flow.block()))?;
                profile(&mut out, case, i, flow.fine(), None)?;
            }
        }
    }
    out.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [backend, n, steps, mode, passes, options @ ..] = args.as_slice() else {
        return Err(
            "usage: voxel_vortex cpu-mg|cuda-mg N STEPS uniform|slope|split|moment|zero-mean|damped|affine|cubic|combined|skew|cycle|span|matched PASSES [--profile | --rates SPEED]".into(),
        );
    };
    let case = Case {
        backend,
        n: n.parse()?,
        steps: steps.parse()?,
        mode,
        passes: passes.parse()?,
    };
    let out = std::io::stdout().lock();
    match options {
        [] => run(case, false, out),
        [flag] if flag == "--profile" => run(case, true, out),
        [flag, speed] if flag == "--rates" => stages::run(case, speed.parse()?, out),
        _ => Err("expected --profile, --rates SPEED or no final option".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(mode: &str) -> Case<'_> {
        Case {
            backend: "cpu-mg",
            n: 16,
            steps: 8,
            mode,
            passes: if mode == "uniform" { 0 } else { 2 },
        }
    }

    #[test]
    fn initial_face_averages_match_the_sampled_kinetic_energy_and_momentum() -> Result<()> {
        for n in [16, 24, 32] {
            let c = Case { n, ..case("slope") };
            let flow = c.refined(c.simulation()?)?;
            let mut s = Sample::default();
            s.region(flow.coarse(), Some(flow.block()))?;
            s.region(flow.fine(), None)?;
            s.check(true)?;
            let a = std::f64::consts::PI / n as f64;
            let factor = 0.5 * ((a.sin() / a).powi(2) + ((2. * a).sin() / (2. * a)).powi(2));
            assert!((s.energy() - (1. / 128. + factor / 64.)).abs() < 1e-14);
            assert!((s.momentum()[0] - 1. / 16.).abs() < 1e-14);
            assert!(s.momentum()[1].abs() < 1e-14);
            assert!(s.maximum < 5e-15);
        }
        Ok(())
    }

    #[test]
    fn periodic_correction_removes_spurious_impulse_with_both_work_identities() -> Result<()> {
        let modes = ["moment", "zero-mean", "cycle", "span", "matched"];
        let mut drift = [0.; 5];
        for (i, mode) in modes.into_iter().enumerate() {
            let c = case(mode);
            let mut f = c.refined(c.simulation()?)?;
            let mut transfer = 0.;
            for _ in 0..c.steps {
                let (r, s) = Interval::nested(&mut f, c.dt())?;
                let e = r.energy;
                for (work, loss, end, start, residual) in [
                    (
                        e.projection_work_j,
                        e.projection_loss_j,
                        e.after.kinetic_j,
                        e.diffused.kinetic_j,
                        r.residual,
                    ),
                    (
                        e.paired_projection_work_j,
                        e.paired_projection_loss_j,
                        e.after.paired_j,
                        e.diffused.paired_j,
                        r.paired,
                    ),
                ] {
                    assert!((end - start - work + loss).abs() < 1e-15);
                    assert!((work + residual).abs() < 1e-13);
                }
                transfer += r.transfer[1];
                assert!((transfer - s.momentum()[1]).abs() < 1e-12);
                drift[i] = s.momentum()[1].abs();
            }
        }
        assert!(
            drift[0] > 1e-8 && drift[1..].iter().all(|&d| d < 1e-13),
            "drift {drift:?}"
        );
        Ok(())
    }

    #[test]
    fn refinement_reduces_the_velocity_error_on_an_identical_clock() -> Result<()> {
        let mut errors = Vec::new();
        for n in [16, 24] {
            let c = Case {
                n,
                ..case("zero-mean")
            };
            let mut f = c.refined(c.simulation()?)?;
            let mut rms = 0.;
            for _ in 0..c.steps {
                rms = Interval::nested(&mut f, c.dt())?.1.rms();
            }
            errors.push(rms);
        }
        assert!(errors[1] < errors[0], "RMS {errors:?}");
        Ok(())
    }

    #[test]
    fn headers_and_clocks_agree_in_all_runs() -> Result<()> {
        for mode in [
            "uniform",
            "slope",
            "split",
            "moment",
            "zero-mean",
            "damped",
            "affine",
            "cubic",
            "combined",
            "skew",
            "cycle",
            "span",
            "matched",
        ] {
            let mut bytes = Vec::new();
            run(case(mode), false, &mut bytes)?;
            let text = std::str::from_utf8(&bytes)?;
            let count = HEADER.split(',').count();
            assert_eq!(text.lines().count(), 9);
            for row in text.lines().skip(1) {
                assert_eq!(row.split(',').count(), count);
                assert_eq!(row.split(',').nth(3), Some(mode));
            }
            let last = text.lines().last().unwrap();
            assert_eq!(last.split(',').nth(6).unwrap().parse::<f64>()?, END);
        }
        Ok(())
    }

    #[test]
    fn planes_tile_the_domain_and_recover_the_full_error() -> Result<()> {
        for mode in ["uniform", "zero-mean", "damped", "cycle", "span", "matched"] {
            let c = case(mode);
            let mut history = Vec::new();
            let mut profile = Vec::new();
            run(c, false, &mut history)?;
            run(c, true, &mut profile)?;
            let history = std::str::from_utf8(&history)?;
            let profile = std::str::from_utf8(&profile)?;
            for step in [1, c.steps] {
                let mut square = 0.;
                let mut peak = 0_f64;
                let mut covered = [false; 16];
                for line in profile.lines().skip(1) {
                    let r: Vec<_> = line.split(',').collect();
                    if r[5].parse::<usize>()? != step {
                        continue;
                    }
                    let x = r[7].parse::<f64>()?;
                    let dx = r[8].parse::<f64>()?;
                    let start = ((x - dx / 2.) * 16.) as usize;
                    for cell in &mut covered[start..start + (dx * 16.) as usize] {
                        assert!(!*cell);
                        *cell = true;
                    }
                    for value in &r[9..12] {
                        square += dx * value.parse::<f64>()?.powi(2);
                    }
                    peak = peak.max(r[12].parse()?);
                }
                assert!(covered.into_iter().all(|v| v));
                let mut row = history.lines().nth(step).unwrap().split(',');
                let rms = row.nth(31).unwrap().parse::<f64>()?;
                assert!((square.sqrt() - rms).abs() < 1e-14);
                assert_eq!(peak, row.next().unwrap().parse::<f64>()?);
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_mixed_methods_and_retried_clocks() {
        let base = case("slope");
        for c in [
            Case {
                mode: "uniform",
                ..base
            },
            Case {
                passes: 0,
                ..case("cycle")
            },
            Case {
                passes: 0,
                ..case("span")
            },
            Case {
                passes: 0,
                ..case("matched")
            },
            case("cycles"),
            Case { steps: 0, ..base },
            Case { n: 12, ..base },
            Case {
                n: 32,
                steps: 1,
                ..base
            },
        ] {
            assert!(run(c, false, std::io::sink()).is_err());
        }
    }
}
