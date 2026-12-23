//! Graded backward step at Re_H = 36,000 with unit H, Uref and density.
//! CPU donor (default) or limited momentum transport with no-slip walls
//! and periodic Z. A failed run may leave partial diagnostics in the new
//! directory. The transport table includes t=0. Subsequent rows sum
//! impulses and energies over one second and give instantaneous wake RMS.
//! inlet_flux.csv integrates the prescribed wet panels with Uref = 1 m/s.
//! shear.csv samples the interior XY edges at each profile station.
//! NZ=1 selects spanwise invariance and requires a zero disturbance.
//! --limited-scalars-x selects limited X transport for k and omega.
//! scalar_transport.csv records the active method on each axis.
//! --balance writes balance.csv for every accepted interval below the lip.
//! --balance --stations also divides [4, 6] at x/H = 5 and 5.5 in stations.csv.
//! station_profiles.csv and station_shear.csv sample the two additional
//! planes on the same clocks as profiles.csv and shear.csv. Requires even X_PER_H.
//! --growth samples the separated shear layer at ten experimental stations.
//! growth_profiles.csv and growth_shear.csv only include fluid rows at the lip.
//! Multi-plane growth runs include individual velocities in growth_span.csv.
//! --growth [--stresses] --regions writes growth_regions.csv on every accepted
//! interval. Floor-to-face balances span consecutive stations from 1 to 6 H
//! and their union. The tops are the nearest interior faces at 0.4, 0.5, 1
//! and 1.5 H, giving ties to the lower face and reporting duplicates once.
//! --inlet-mode A applies the stationary spanwise normal velocity factor
//! 1 + A cos(2 pi k / NZ) to both the inlet and initial U at each height.
//! --inlet-vortex V_M_S HZ prescribes a periodic crossflow from a streamfunction.
//! The speed and frequency set its amplitude and spanwise travel rate.
//! --growth --stresses also records pointwise linear and quadratic stress
//! estimates and their staggered force balance on accepted states.
//! --qcr2000 enables the separate coupled MAC stress and writes coupled.csv.
//! The pointwise diagnostics above never enter the update.
//! Optional --clock replays budgets.csv or a step,time,dt table exactly.
#[path = "voxel_graded_backstep/balance.rs"]
mod balance;
#[path = "voxel_graded_backstep/clock.rs"]
mod clock;
#[allow(dead_code)]
#[path = "voxel_plate_common/mod.rs"]
mod common;
#[path = "voxel_graded_backstep/coupled.rs"]
mod coupled;
#[path = "voxel_graded_backstep/growth.rs"]
mod growth;
#[path = "voxel_graded_backstep/point_stress.rs"]
mod point_stress;
#[path = "voxel_graded_backstep/shear.rs"]
mod shear;
#[cfg(test)]
#[path = "voxel_graded_backstep/station_tests.rs"]
mod station_tests;
#[path = "voxel_graded_backstep/vortex.rs"]
mod vortex;

use clock::{BUDGETS, Replay};
use common::{Result, output_step};
use rheon::{
    Axis,
    voxel_material::{
        MAX_VOXEL_AXIS_CELLS, MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{
            AdvectionReport, Duct, LayeredReport, LayeredSstSimulation as Flow, Ledge, Profile,
            ScalarTransport,
        },
    },
};
use std::{
    f64::consts::{PI, TAU},
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::PathBuf,
};

const USAGE: &str = "voxel_graded_backstep INLET.csv NEW_DIR X_PER_H DOWNSTREAM_H DT_MAX SAMPLES NZ SPAN_H [donor|limited [DISTURBANCE_M_S]] [--limited-scalars-x] [--balance [--stations]] [--growth [--stresses] [--regions]] [--qcr2000] [--inlet-mode A] [--inlet-vortex V_M_S HZ] [--clock PATH]";
const LIMITED_X: &str = "--limited-scalars-x";
const BALANCE: &str = "--balance";
const STATION_FLAG: &str = "--stations";
const VORTEX: &str = "--inlet-vortex";
const INLET_MODE: &str = "--inlet-mode";
const QCR: &str = "--qcr2000";
const STRESSES: &str = "--stresses";
const REGION_FLAG: &str = "--regions";
const GROWTH_FLAG: &str = "--growth";
const GROWTH: [f64; 10] = [0., 1., 1.5, 2., 2.5, 3., 4., 5., 5.5, 6.];
const NU: f64 = 1. / 36000.;
const OUTSIDE: SstInflow = SstInflow {
    k: 1e-6,
    omega: 10.,
};
const STATIONS: [f64; 4] = [1., 4., 6., 10.];
const INTERMEDIATE: [f64; 2] = [5., 5.5];
const PROFILES: &str = "step,time,x,j,y,u,v";
const TRANSPORT: &str = "step,time,mode,disturbance_m_s,impulse_x_ns,impulse_y_ns,impulse_z_ns,kinetic_transport_j,divergence_work_j,donor_dissipation_j,explicit_increment_j,reconstruction_work_j,rk_mixing_loss_j,u_rms_m_s,v_rms_m_s,w_rms_m_s,wake_rms_m_s";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Donor,
    Limited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Balance {
    Off,
    Regions,
    Stations,
}

#[derive(Debug, PartialEq)]
struct Options {
    mode: Mode,
    disturbance: f64,
    scalars: ScalarTransport,
    balance: Balance,
    growth: bool,
    stresses: bool,
    growth_regions: bool,
    coupled: bool,
    inlet_amplitude: f64,
    vortex: Option<vortex::Vortex>,
    clock: Option<PathBuf>,
}

impl Options {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut args = args.peekable();
        let positional = |s: &String| !s.starts_with("--");
        let mode = match args.next_if(positional).as_deref() {
            None | Some("donor") => Mode::Donor,
            Some("limited") => Mode::Limited,
            _ => return Err(USAGE.into()),
        };
        let disturbance = args
            .next_if(positional)
            .map(|s| s.parse::<f64>())
            .transpose()?
            .unwrap_or(0.);
        let scalars = if args.next_if_eq(LIMITED_X).is_some() {
            ScalarTransport::LimitedX
        } else {
            ScalarTransport::DonorCell
        };
        let balance = if args.next_if_eq(BALANCE).is_none() {
            Balance::Off
        } else if args.next_if_eq(STATION_FLAG).is_some() {
            Balance::Stations
        } else {
            Balance::Regions
        };
        let growth = args.next_if_eq(GROWTH_FLAG).is_some();
        let stresses = growth && args.next_if_eq(STRESSES).is_some();
        let growth_regions = growth && args.next_if_eq(REGION_FLAG).is_some();
        let coupled = args.next_if_eq(QCR).is_some();
        let inlet_amplitude = if args.next_if_eq(INLET_MODE).is_some() {
            let a = args.next().ok_or(USAGE)?.parse::<f64>()?;
            if !positive(a) || a >= 1. {
                return Err("expected 0 < inlet amplitude < 1".into());
            }
            a
        } else {
            0.
        };
        let vortex = if args.next_if_eq(VORTEX).is_some() {
            Some(vortex::Vortex::new(
                args.next().ok_or(USAGE)?.parse()?,
                args.next().ok_or(USAGE)?.parse()?,
            )?)
        } else {
            None
        };
        let clock = match args.next().as_deref() {
            None => None,
            Some("--clock") => {
                let path = args
                    .next()
                    .filter(|s| {
                        !matches!(
                            s.as_str(),
                            "" | "--clock"
                                | LIMITED_X
                                | BALANCE
                                | STATION_FLAG
                                | GROWTH_FLAG
                                | STRESSES
                                | REGION_FLAG
                                | QCR
                                | INLET_MODE
                                | VORTEX
                        )
                    })
                    .ok_or(USAGE)?;
                Some(PathBuf::from(path))
            }
            _ => return Err(USAGE.into()),
        };
        if args.next().is_some() || !(disturbance == 0. || positive(disturbance)) {
            return Err(USAGE.into());
        }
        Ok(Self {
            mode,
            disturbance,
            scalars,
            balance,
            growth,
            stresses,
            growth_regions,
            coupled,
            inlet_amplitude,
            vortex,
            clock,
        })
    }
}

#[derive(Default)]
struct Interval {
    impulse: [f64; 3],
    energy: [f64; 6],
}

impl Interval {
    fn add(&mut self, r: AdvectionReport) {
        for (sum, value) in self.impulse.iter_mut().zip(r.impulse) {
            *sum += value;
        }
        for (sum, value) in self.energy.iter_mut().zip([
            r.kinetic_transport_j,
            r.divergence_work_j,
            r.donor_dissipation_j,
            r.explicit_increment_j,
            r.reconstruction_work_j,
            r.rk_mixing_loss_j,
        ]) {
            *sum += value;
        }
    }
}

fn positive(value: f64) -> bool {
    value > 0. && value.is_normal()
}

fn check(name: &str, actual: f64, expected: f64) -> Result<()> {
    if !actual.is_finite()
        || !expected.is_finite()
        || (actual - expected).abs() > 1e-10 * (1. + expected.abs())
    {
        return Err(format!("{name} balance failed, {actual} versus {expected}").into());
    }
    Ok(())
}

struct Inlet {
    raw: String,
    height: usize,
    y: Vec<f64>,
    u: Vec<f64>,
    v: Vec<f64>,
    q: Vec<SstInflow>,
}

impl Inlet {
    fn read(reader: impl Read) -> Result<Self> {
        const LIMIT: u64 = 128 * 1024;
        let mut raw = String::new();
        reader.take(LIMIT + 1).read_to_string(&mut raw)?;
        let mut lines = raw.lines();
        if raw.len() as u64 > LIMIT || lines.next() != Some("j,y_low,y_high,u,v_high,k,omega") {
            return Err("invalid inlet header or size".into());
        }
        let mut y = vec![0.];
        let mut u = Vec::new();
        let mut v = vec![0.];
        let mut q = Vec::new();
        for (index, line) in lines.enumerate() {
            let mut fields = line.split(',');
            let mut next = || fields.next().ok_or("missing inlet field");
            let j = next()?.parse::<usize>()?;
            let lo = next()?.parse::<f64>()?;
            let hi = next()?.parse::<f64>()?;
            let speed = next()?.parse::<f64>()?;
            let transverse = next()?.parse::<f64>()?;
            let k = next()?.parse::<f64>()?;
            let omega = next()?.parse::<f64>()?;
            let state = SstInflow { k, omega };
            if fields.next().is_some()
                || j != index
                || j >= MAX_VOXEL_AXIS_CELLS
                || lo != y[index]
                || !positive(0.5 * (hi - lo))
                || hi > 9.
                || !(speed == 0. || positive(speed))
                || !transverse.is_finite()
                || !(k == 0. || positive(k))
                || !positive(omega)
                || (hi == 9. && transverse != 0.)
                || (hi <= 1. && (speed != 0. || transverse != 0. || state != OUTSIDE))
            {
                return Err(format!("invalid inlet layer {index}").into());
            }
            y.push(hi);
            u.push(speed);
            v.push(transverse);
            q.push(state);
        }
        let height = y
            .iter()
            .position(|&edge| edge == 1.)
            .ok_or("missing step edge at 1 H")?;
        if u.len() < 4 || y[u.len()] != 9. || u.len() < height + 2 || !u.iter().any(|&x| x > 0.) {
            return Err("incomplete inlet or no positive inflow".into());
        }
        Ok(Self {
            raw,
            height,
            y,
            u,
            v,
            q,
        })
    }

    fn width(&self, j: usize) -> f64 {
        self.y[j + 1] - self.y[j]
    }
}

#[cfg_attr(test, derive(Debug, Default, PartialEq))]
struct Tables<W> {
    budgets: W,
    coupled: Option<W>,
    profiles: W,
    walls: W,
    transport: W,
    shear: W,
    balance: Option<W>,
    stations: Option<StationTables<W>>,
    growth: Option<GrowthTables<W>>,
    vortex: Option<W>,
}

#[cfg_attr(test, derive(Debug, Default, PartialEq))]
struct GrowthTables<W> {
    stresses: Option<point_stress::Tables<W>>,
    regions: Option<W>,
    span: Option<W>,
    profiles: W,
    shear: W,
}

#[cfg_attr(test, derive(Debug, Default, PartialEq))]
struct StationTables<W> {
    balance: W,
    profiles: W,
    shear: W,
}

struct Case {
    input: Inlet,
    dir: PathBuf,
    x_per_h: usize,
    downstream: usize,
    dt_max: f64,
    samples: u32,
    nz: usize,
    span: f64,
    options: Options,
}

impl Case {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let file = next()?;
        let dir = next()?.into();
        let x_per_h = next()?.parse::<usize>()?;
        let downstream = next()?.parse::<usize>()?;
        let dt_max = next()?.parse()?;
        let samples = next()?.parse::<u32>()?;
        let nz = next()?.parse::<usize>()?;
        let span = next()?.parse::<f64>()?;
        let options = Options::parse(args)?;
        if x_per_h == 0
            || downstream <= 10
            || downstream
                .checked_add(4)
                .and_then(|n| n.checked_mul(x_per_h))
                .is_none_or(|nx| nx > MAX_VOXEL_AXIS_CELLS)
            || !(nz == 1 || (4..=MAX_VOXEL_AXIS_CELLS).contains(&nz))
            || (nz == 1 && options.disturbance != 0.)
            || !positive(span / nz as f64)
            || !positive(dt_max)
            || samples == 0
            || f64::from(samples) / dt_max > f64::from(u32::MAX)
        {
            return Err(USAGE.into());
        }
        let input = Inlet::read(File::open(file)?)?;
        Ok(Self {
            input,
            dir,
            x_per_h,
            downstream,
            dt_max,
            samples,
            nz,
            span,
            options,
        })
    }

    fn nx(&self) -> usize {
        (self.downstream + 4) * self.x_per_h
    }

    // The inlet lies 4 H upstream of the lip. All requested positions are
    // integers or half-integers on the admitted grid, never rounded samples.
    fn section(&self, x: f64) -> usize {
        ((x + 4.) * self.x_per_h as f64) as usize
    }

    // Discrete curl of a streamfunction on X-directed edges. The
    // continuum peak V is disturbance m/s. The compact envelopes cover
    // 0 < x/H < 4 and 0 < y/H < 2. One sinusoid spans the periodic Z
    // interval. Using the same edge samples in both differences makes
    // the fluxes cancel even when the Y widths differ.
    fn seed(&self, axis: Axis, [i, j, k]: [usize; 3]) -> f64 {
        if axis == Axis::X {
            return self.input.u[j] * self.inlet_factor(k);
        }
        let x = (i as f64 + 0.5) / self.x_per_h as f64 - 4.;
        if x <= 0. || x >= 4. {
            return 0.;
        }
        let scale = self.options.disturbance * (self.span / TAU) * (PI * x / 4.).sin().powi(4);
        let psi = |row: usize, plane: usize| {
            let y = self.input.y[row];
            if y <= 0. || y >= 2. {
                return 0.;
            }
            let phase = TAU * (plane % self.nz) as f64 / self.nz as f64;
            scale * (PI * y / 2.).sin().powi(4) * phase.sin()
        };
        if axis == Axis::Y {
            (psi(j, k + 1) - psi(j, k)) / (self.span / self.nz as f64)
        } else {
            (psi(j, k) - psi(j + 1, k)) / self.input.width(j)
        }
    }

    fn flow(&self) -> Result<Flow> {
        if (self.options.inlet_amplitude > 0. || self.options.vortex.is_some()) && self.nz < 4 {
            return Err("inlet mode requires multiple spanwise planes".into());
        }
        let intermediate = self.options.balance == Balance::Stations;
        if (intermediate || self.options.growth) && !self.x_per_h.is_multiple_of(2) {
            return Err(
                "intermediate stations require even X_PER_H to align half-integer faces".into(),
            );
        }
        let q = &self.input;
        let mut saved_bytes = self.nx() * self.nz * q.u.len() * size_of::<f64>();
        if self.options.vortex.is_some() {
            saved_bytes += (2 * q.u.len() + 1) * self.nz * size_of::<f64>();
            if !q.y.iter().any(|&y| y > 1. && y < 2.) {
                return Err(
                    "inlet vortex requires at least one interior Y face between 1 and 2 H".into(),
                );
            }
        }
        let mut u = q.u.repeat(self.nz);
        for (k, plane) in u.chunks_exact_mut(q.u.len()).enumerate() {
            let factor = self.inlet_factor(k);
            for speed in plane {
                *speed *= factor;
            }
        }
        let mut flow = Flow::new_with_backward_step(
            Duct {
                nx: self.nx(),
                nz: self.nz,
                dx: 1. / self.x_per_h as f64,
                dz: self.span / self.nz as f64,
                y: &q.y,
                fluid: MaterialProperties::new(1., NU)?,
                free_lid: false,
                developed: false,
                backflow: OUTSIDE,
            },
            Profile {
                u: &u,
                v: &q.v.repeat(self.nz),
                w: &vec![0.; q.u.len() * self.nz],
                scalars: &q.q.repeat(self.nz),
                pressure_drop_per_m: 0.,
            },
            Ledge {
                lip: 4 * self.x_per_h,
                height: q.height,
            },
            (1 << 30) - saved_bytes,
        )?;
        if self.options.coupled {
            flow.enable_quadratic_stress()?;
        }
        if self.options.mode == Mode::Limited {
            flow.enable_limited_momentum()?;
        }
        if self.options.scalars == ScalarTransport::LimitedX {
            flow.set_scalar_transport(ScalarTransport::LimitedX)?;
        }
        let mut planes = STATIONS.map(|x| self.section(x)).to_vec();
        if intermediate {
            planes.extend(INTERMEDIATE.map(|x| self.section(x)));
        }
        if self.options.growth {
            planes.extend(GROWTH.map(|x| self.section(x)));
            planes.sort_unstable();
            planes.dedup();
        }
        flow.enable_xy_shear(&planes)?;
        if self.options.balance != Balance::Off || self.options.growth_regions {
            self.enable_balance(&mut flow)?;
        }
        if self.options.disturbance > 0. {
            flow.initialize_velocity(1e-10, |axis, p| self.seed(axis, p))?;
        }
        Ok(flow)
    }

    fn inlet_flux(flow: &Flow, mut out: impl Write) -> Result<()> {
        let flux = flow.inlet_flux(1.)?;
        writeln!(
            out,
            "area_m2,volume_m3_s,mass_kg_s,momentum_x_n,turbulent_energy_w,omega_m3_s2,displacement_m,momentum_thickness_m"
        )?;
        writeln!(
            out,
            "{},{},{},{},{},{},{},{}",
            flux.area_m2,
            flux.volume_m3_s,
            flux.mass_kg_s,
            flux.momentum_x_n,
            flux.turbulent_energy_w,
            flux.omega_m3_s2,
            flux.displacement_m,
            flux.momentum_thickness_m
        )?;
        out.flush()?;
        Ok(())
    }

    fn scalar_transport(flow: &Flow) -> &'static [u8] {
        match flow.scalar_transport() {
            ScalarTransport::DonorCell => b"x,y,z\ndonor,donor,donor\n",
            ScalarTransport::LimitedX => b"x,y,z\nlimited,donor,donor\n",
        }
    }

    fn run(&self) -> Result<()> {
        let mut source = self
            .options
            .clock
            .as_ref()
            .map(File::open)
            .transpose()?
            .map(BufReader::new);
        let replay = source.as_mut().map(|r| Replay::new(r)).transpose()?;
        let mut flow = self.flow()?;
        std::fs::create_dir(&self.dir)?;
        let output = |name: &str| File::create_new(self.dir.join(name)).map(BufWriter::new);
        let mut meta = output("metadata.csv")?;
        writeln!(
            meta,
            "x_per_h,downstream_h,dt_max,samples,nz,span_h,ny,height"
        )?;
        writeln!(
            meta,
            "{},{},{},{},{},{},{},{}",
            self.x_per_h,
            self.downstream,
            self.dt_max,
            self.samples,
            self.nz,
            self.span,
            self.input.u.len(),
            self.input.height
        )?;
        meta.flush()?;
        Self::inlet_flux(&flow, output("inlet_flux.csv")?)?;
        if self.options.inlet_amplitude > 0. {
            self.inlet_mode(output("inlet_mode.csv")?)?;
        }
        File::create_new(self.dir.join("scalar_transport.csv"))?
            .write_all(Self::scalar_transport(&flow))?;
        File::create_new(self.dir.join("inlet.csv"))?.write_all(self.input.raw.as_bytes())?;
        let mut tables = Tables {
            budgets: output("budgets.csv")?,
            coupled: self
                .options
                .coupled
                .then(|| output("coupled.csv"))
                .transpose()?,
            profiles: output("profiles.csv")?,
            walls: output("walls.csv")?,
            transport: output("transport.csv")?,
            shear: output("shear.csv")?,
            balance: (self.options.balance != Balance::Off)
                .then(|| output("balance.csv"))
                .transpose()?,
            vortex: self
                .options
                .vortex
                .map(|_| output("inlet_vortex.csv"))
                .transpose()?,
            growth: if self.options.growth {
                Some(GrowthTables {
                    regions: self
                        .options
                        .growth_regions
                        .then(|| output("growth_regions.csv"))
                        .transpose()?,
                    stresses: self
                        .options
                        .stresses
                        .then(|| -> Result<_> {
                            Ok(point_stress::Tables {
                                points: output("point_stress.csv")?,
                                balance: output("quadratic_balance.csv")?,
                            })
                        })
                        .transpose()?,
                    span: (self.nz > 1)
                        .then(|| output("growth_span.csv"))
                        .transpose()?,
                    profiles: output("growth_profiles.csv")?,
                    shear: output("growth_shear.csv")?,
                })
            } else {
                None
            },
            stations: if self.options.balance == Balance::Stations {
                Some(StationTables {
                    balance: output("stations.csv")?,
                    profiles: output("station_profiles.csv")?,
                    shear: output("station_shear.csv")?,
                })
            } else {
                None
            },
        };
        self.march(&mut flow, &mut tables, replay)
    }

    fn march(
        &self,
        flow: &mut Flow,
        tables: &mut Tables<impl Write>,
        mut replay: Option<Replay<'_>>,
    ) -> Result<()> {
        let adaptive = replay.is_none();
        let Tables {
            budgets,
            coupled,
            profiles,
            walls,
            transport,
            shear,
            balance,
            stations,
            growth,
            vortex,
        } = tables;
        if (self.options.balance != Balance::Off) != balance.is_some()
            || (self.options.balance == Balance::Stations) != stations.is_some()
            || self.options.coupled != coupled.is_some()
            || self.options.coupled != flow.quadratic_stress_enabled()
            || self.options.growth != growth.is_some()
            || self.options.vortex.is_some() != vortex.is_some()
            || self.options.stresses != growth.as_ref().is_some_and(|g| g.stresses.is_some())
            || self.options.growth_regions != growth.as_ref().is_some_and(|g| g.regions.is_some())
            || growth
                .as_ref()
                .is_some_and(|g| g.span.is_some() != (self.nz > 1))
        {
            return Err("diagnostic output does not match run options".into());
        }
        writeln!(budgets, "{BUDGETS}")?;
        if let Some(out) = coupled {
            writeln!(out, "{}", coupled::HEADER)?;
        }
        writeln!(profiles, "{PROFILES}")?;
        writeln!(walls, "step,time,i,x,p_low,p_high,shear_low,shear_high")?;
        writeln!(transport, "{TRANSPORT}")?;
        writeln!(shear, "{}", shear::HEADER)?;
        if let Some(out) = balance {
            writeln!(out, "{}", balance::HEADER)?;
        }
        if let Some(extra) = stations {
            writeln!(extra.balance, "{}", balance::HEADER)?;
            writeln!(extra.profiles, "{PROFILES}")?;
            writeln!(extra.shear, "{}", shear::HEADER)?;
        }
        if let Some(out) = growth {
            if let Some(regions) = &mut out.regions {
                writeln!(regions, "{}", balance::HEADER)?;
            }
            if let Some(stresses) = &mut out.stresses {
                writeln!(stresses.points, "{}", point_stress::HEADER)?;
                writeln!(stresses.balance, "{}", point_stress::FORCES)?;
            }
            writeln!(out.profiles, "{PROFILES}")?;
            if let Some(span) = &mut out.span {
                writeln!(span, "step,time,x,j,y,k,u,v")?;
            }
            writeln!(out.shear, "{}", shear::HEADER)?;
        }
        if let Some(out) = vortex {
            writeln!(out, "{}", vortex::HEADER)?;
        }
        let mut drive = self.options.vortex.map(|v| vortex::Drive::new(v, self));
        self.transport(flow, 0, 0, &Interval::default(), transport)?;
        let mut previous = vec![0.; flow.pressure().len()];
        let mut step = 0_u64;
        let mut time = 0.;
        let mut ceiling = self.dt_max;
        for sample in 1..=self.samples {
            let mut interval = Interval::default();
            let end = f64::from(sample);
            while time < end {
                let mut dt = match &mut replay {
                    Some(clock) => clock.interval(step + 1, time, end, self.dt_max)?,
                    None => output_step(end - time, ceiling),
                };
                let mut attempts = 0;
                let report = loop {
                    attempts += 1;
                    if time + dt == end {
                        previous.copy_from_slice(flow.pressure());
                    }
                    let trial = if let Some(drive) = &mut drive {
                        flow.advance_with_tangents(dt, 1e-7, drive.sample(self, time, dt), || false)
                    } else {
                        flow.advance(dt, 1e-7, || false)
                    };
                    match trial {
                        Ok(r) => break r,
                        Err(Error::Courant { .. } | Error::ViscousStability { .. }) if adaptive => {
                            dt *= 0.5
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                if report.time_s != time + dt || report.time_s > end {
                    return Err("incorrect graded step clock".into());
                }
                step += 1;
                time = report.time_s;
                interval.add(report.advection);
                self.budget(flow, step, report, dt, attempts, budgets)?;
                if let Some(out) = coupled {
                    coupled::write(out, flow, step, dt, &report)?;
                }
                if let (Some(drive), Some(out)) = (&drive, &mut *vortex) {
                    drive.write(step, time, dt, out)?;
                }
                if let Some(out) = balance {
                    self.balance(flow, step, time, dt, self.regions(&balance::REGIONS), out)?;
                }
                if let Some(extra) = stations {
                    self.balance(
                        flow,
                        step,
                        time,
                        dt,
                        self.regions(&balance::SECTIONS),
                        &mut extra.balance,
                    )?;
                }
                if let Some(out) = growth.as_mut().and_then(|g| g.regions.as_mut()) {
                    self.balance(flow, step, time, dt, self.growth_regions(), out)?;
                }
                if time == end {
                    if sample == self.samples
                        && let Some(clock) = &mut replay
                    {
                        clock.finish()?;
                    }
                    self.profiles(flow, step, time, &STATIONS, profiles)?;
                    self.shear(flow, step, time, &STATIONS, shear)?;
                    if let Some(extra) = stations {
                        self.profiles(flow, step, time, &INTERMEDIATE, &mut extra.profiles)?;
                        self.shear(flow, step, time, &INTERMEDIATE, &mut extra.shear)?;
                        extra.balance.flush()?;
                        extra.profiles.flush()?;
                        extra.shear.flush()?;
                    }
                    if let Some(out) = growth {
                        if let Some(regions) = &mut out.regions {
                            regions.flush()?;
                        }
                        if let Some(file) = &mut out.stresses {
                            self.point_stresses(flow, step, time, &mut file.points)?;
                            point_stress::forces(flow, step, time, &mut file.balance)?;
                        }
                        self.profiles(flow, step, time, &GROWTH, &mut out.profiles)?;
                        if let Some(span) = &mut out.span {
                            self.span_profiles(flow, step, time, span)?;
                            span.flush()?;
                        }
                        self.shear(flow, step, time, &GROWTH, &mut out.shear)?;
                        out.profiles.flush()?;
                        out.shear.flush()?;
                    }
                    self.walls(flow, step, report, &previous, dt, walls)?;
                    self.transport(flow, step, sample, &interval, transport)?;
                    if let Some(out) = vortex {
                        out.flush()?;
                    }
                    if let Some(out) = coupled {
                        out.flush()?;
                    }
                    budgets.flush()?;
                    profiles.flush()?;
                    walls.flush()?;
                    transport.flush()?;
                    shear.flush()?;
                    if let Some(out) = balance {
                        out.flush()?;
                    }
                }
                if !adaptive {
                    continue;
                }
                if attempts > 1 {
                    ceiling = dt;
                } else if dt == ceiling {
                    ceiling = (dt * 1.01).min(self.dt_max);
                }
            }
            if adaptive {
                eprintln!("t={end} s, steps={step}, next dt={ceiling} s");
            } else {
                eprintln!("t={end} s, steps={step}, replay");
            }
        }
        Ok(())
    }

    // Instantaneous cell-centred fluctuations about each (i,j) span
    // mean. Integrate their squares over 0 < x/H < 8, 0 < y/H < 2 and
    // all Z, clipping the last layer to the actual overlap with the wake.
    fn wake_rms(&self, f: &Flow) -> [f64; 4] {
        let (nx, ny) = (self.nx(), self.input.u.len());
        let [u, v, w] = [Axis::X, Axis::Y, Axis::Z].map(|a| f.velocity(a));
        let mut variance = [0.; 3];
        for j in 0..ny {
            let height = self.input.y[j + 1].min(2.) - self.input.y[j];
            if height <= 0. {
                break;
            }
            let weight = height / (16. * self.x_per_h as f64 * self.nz as f64);
            for i in 4 * self.x_per_h..12 * self.x_per_h {
                let mut mean = [0.; 3];
                for k in 0..self.nz {
                    let a = i + (nx + 1) * (j + ny * k);
                    let b = i + nx * (j + (ny + 1) * k);
                    let c = i + nx * (j + ny * k);
                    let speeds = [
                        0.5 * (u[a] + u[a + 1]),
                        0.5 * (v[b] + v[b + nx]),
                        0.5 * (w[c] + w[c + nx * ny]),
                    ];
                    // Online variance keeps a uniform span exactly zero.
                    for (d, speed) in speeds.into_iter().enumerate() {
                        let change = speed - mean[d];
                        mean[d] += change / (k + 1) as f64;
                        variance[d] += weight * change * (speed - mean[d]);
                    }
                }
            }
        }
        let [x, y, z] = variance.map(f64::sqrt);
        [x, y, z, variance.iter().sum::<f64>().sqrt()]
    }

    fn transport(
        &self,
        f: &Flow,
        step: u64,
        time: u32,
        totals: &Interval,
        out: &mut impl Write,
    ) -> Result<()> {
        let mode = match self.options.mode {
            Mode::Donor => "donor",
            Mode::Limited => "limited",
        };
        write!(out, "{step},{time},{mode},{}", self.options.disturbance)?;
        for value in totals
            .impulse
            .into_iter()
            .chain(totals.energy)
            .chain(self.wake_rms(f))
        {
            if !value.is_finite() {
                return Err("nonfinite transport diagnostic".into());
            }
            write!(out, ",{value}")?;
        }
        writeln!(out)?;
        Ok(())
    }

    fn budget(
        &self,
        flow: &Flow,
        step: u64,
        r: LayeredReport,
        dt: f64,
        attempts: u32,
        out: &mut impl Write,
    ) -> Result<()> {
        let (nx, ny) = (self.nx(), self.input.u.len());
        let mut inlet = 0.;
        let mut outlet = 0.;
        for (line, u) in flow.velocity(Axis::X).chunks_exact(nx + 1).enumerate() {
            let area = self.input.width(line % ny) * (self.span / self.nz as f64);
            inlet += area * u[0];
            outlet += area * u[nx];
        }
        let imposed = self
            .input
            .u
            .iter()
            .enumerate()
            .map(|(j, speed)| speed * self.input.width(j) * self.span)
            .sum();
        check("inlet flow", inlet, imposed)?;
        check("section flow", outlet, inlet)?;
        let t = r.turbulence;
        for b in [t.k, t.omega] {
            check(
                "scalar",
                b.after,
                b.before + b.inflow - b.outflow + b.wall + b.production - b.destruction
                    + b.cross_diffusion,
            )?;
        }
        let modeled = t.bulk_work - t.molecular_bulk_work;
        check("strain work", modeled, t.strain_production)?;
        writeln!(
            out,
            "{step},{},{dt},{attempts},{},{},{},{inlet},{outlet},{},{},{},{}",
            r.time_s,
            r.max_divergence_per_s,
            r.advection.courant,
            t.courant,
            outlet - inlet,
            t.k.defect,
            t.omega.defect,
            modeled - t.strain_production
        )?;
        Ok(())
    }

    fn profiles(
        &self,
        flow: &Flow,
        step: u64,
        time: f64,
        stations: &[f64],
        out: &mut impl Write,
    ) -> Result<()> {
        let (nx, ny) = (self.nx(), self.input.u.len());
        let (u, v) = (flow.velocity(Axis::X), flow.velocity(Axis::Y));
        for &x in stations {
            let i = self.section(x);
            let floor = if x == 0. { self.input.height } else { 0 };
            for j in floor..ny {
                let mut mean_u = 0.;
                let mut mean_v = 0.;
                // Interpolate between the two cell-centred velocities
                // bracketing the station, then average along the span.
                for k in 0..self.nz {
                    for column in [i - 1, i] {
                        let a = column + (nx + 1) * (j + ny * k);
                        let b = column + nx * (j + (ny + 1) * k);
                        mean_u += 0.25 * (u[a] + u[a + 1]) / self.nz as f64;
                        mean_v += 0.25 * (v[b] + v[b + nx]) / self.nz as f64;
                    }
                }
                let y = 0.5 * (self.input.y[j] + self.input.y[j + 1]);
                writeln!(out, "{step},{time},{x},{j},{y},{mean_u},{mean_v}")?;
            }
        }
        Ok(())
    }

    fn walls(
        &self,
        flow: &Flow,
        step: u64,
        r: LayeredReport,
        previous: &[f64],
        dt: f64,
        out: &mut impl Write,
    ) -> Result<()> {
        let (nx, ny) = (self.nx(), self.input.u.len());
        let lip = 4 * self.x_per_h;
        let dx = 1. / self.x_per_h as f64;
        let (p, u) = (flow.pressure(), flow.velocity(Axis::X));
        let mut forces = [0.; 3];
        let mut ledge_pressure = 0.;
        for i in 0..nx {
            let floor = if i < lip { self.input.height } else { 0 };
            let mut pressure = [0.; 2];
            let mut shear = [0.; 2];
            for (side, (j, adjacent)) in [(floor, floor + 1), (ny - 1, ny - 2)]
                .into_iter()
                .enumerate()
            {
                let h = self.input.width(j);
                let ratio = h / (h + self.input.width(adjacent));
                for k in 0..self.nz {
                    let start = nx * (j + ny * k);
                    let near = p[i + start];
                    let far = p[i + nx * (adjacent + ny * k)];
                    pressure[side] += (near + ratio * (near - far)) / self.nz as f64;
                    // Undo only the incremental projection. The implicit
                    // stress used the prior predictor pressure already.
                    let dp = |c: usize| p[start + c] - previous[start + c];
                    for face in [i, i + 1] {
                        let jump = if face == 0 || (face <= lip && j < self.input.height) {
                            0.
                        } else if face == nx {
                            2. * dp(nx - 1)
                        } else {
                            dp(face - 1) - dp(face)
                        };
                        let speed = u[face + (nx + 1) * (j + ny * k)] - dt * jump / dx;
                        shear[side] += NU * speed / (h * self.nz as f64);
                    }
                }
            }
            let x = (i as f64 + 0.5) / self.x_per_h as f64 - 4.;
            let [low, high] = pressure;
            let [base, roof] = shear;
            if i < lip {
                ledge_pressure -= dx * self.span * low;
            }
            forces[usize::from(i >= lip)] += dx * self.span * base;
            forces[2] += dx * self.span * roof;
            writeln!(
                out,
                "{step},{},{i},{x},{low},{high},{base},{roof}",
                r.time_s
            )?;
        }
        let load = r.step_load.ok_or("missing step loads")?;
        check("ledge pressure", ledge_pressure, load.pressure_trace_n[1])?;
        check("ledge shear", forces[0], load.ledge_shear_n[0])?;
        check("base shear", forces[1], r.stress.wall_force_n[0][0])?;
        check("lid shear", forces[2], r.stress.wall_force_n[1][0])
    }
}

fn main() -> Result<()> {
    Case::parse()?.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = "j,y_low,y_high,u,v_high,k,omega
0,0,0.15,0,0,1e-6,10
1,0.15,1,0,0,1e-6,10
2,1,1.1,0.4,0.01,0.001,2
3,1.1,8,1,0,0.001,2
4,8,9,0.5,0,0.001,2
";

    #[test]
    fn invalid_layers_rejected_before_creating_output() {
        for bad in [
            INPUT.replace("1,0.15", "2,0.15"),
            INPUT.replace("1,0.15", "1,0.16"),
            INPUT.replace("0,0,1e-6", "0,0,2e-6"),
            INPUT.replace("0,0,1e-6", "1,0,1e-6"),
            INPUT.replace("1.1,0.4", "1.1,NaN"),
            INPUT.replace("8,9,0.5,0,", "8,9,0.5,0.1,"),
            INPUT.replace("8,9,", "8,8.9,"),
            INPUT
                .replace("1,0.15,1,", "1,0.15,0.9,")
                .replace("2,1,", "2,0.9,"),
        ] {
            assert!(Inlet::read(bad.as_bytes()).is_err());
        }
    }

    pub(super) fn rows(csv: &[u8]) -> Vec<Vec<f64>> {
        std::str::from_utf8(csv)
            .unwrap()
            .lines()
            .skip(1)
            .map(|line| line.split(',').map(|s| s.parse().unwrap()).collect())
            .collect()
    }

    fn parse(args: &[&str]) -> Result<Options> {
        Options::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn optional_transport_arguments_retain_the_default_and_reject_invalid_seeds() -> Result<()> {
        let default = Options {
            mode: Mode::Donor,
            disturbance: 0.,
            scalars: ScalarTransport::DonorCell,
            balance: Balance::Off,
            growth: false,
            stresses: false,
            growth_regions: false,
            coupled: false,
            inlet_amplitude: 0.,
            vortex: None,
            clock: None,
        };
        assert_eq!(parse(&[])?, default);
        assert_eq!(parse(&["donor"])?, parse(&[])?);
        for (mut args, mode, disturbance) in [
            (vec![], Mode::Donor, 0.),
            (vec!["limited"], Mode::Limited, 0.),
            (vec!["limited", "0.01"], Mode::Limited, 0.01),
            (vec!["donor", "0.01"], Mode::Donor, 0.01),
        ] {
            let mut expected = Options {
                mode,
                disturbance,
                scalars: ScalarTransport::DonorCell,
                balance: Balance::Off,
                growth: false,
                stresses: false,
                growth_regions: false,
                coupled: false,
                inlet_amplitude: 0.,
                vortex: None,
                clock: None,
            };
            assert_eq!(parse(&args)?, expected);
            let mut limited = args.clone();
            limited.push("--limited-scalars-x");
            expected.scalars = ScalarTransport::LimitedX;
            assert_eq!(parse(&limited)?, expected);
            expected.clock = Some("schedule.csv".into());
            limited.extend(["--clock", "schedule.csv"]);
            assert_eq!(parse(&limited)?, expected);
            expected.scalars = ScalarTransport::DonorCell;
            args.extend(["--clock", "schedule.csv"]);
            assert_eq!(parse(&args)?, expected);
        }
        assert!(parse(&[LIMITED_X, LIMITED_X]).is_err());
        assert!(parse(&[LIMITED_X, "donor"]).is_err());
        assert!(parse(&["limited", LIMITED_X, "0.01"]).is_err());
        assert!(parse(&["--limited-scalars-y"]).is_err());
        assert!(parse(&["--clock", LIMITED_X]).is_err());
        assert!(parse(&["--clock", "a", LIMITED_X]).is_err());
        assert!(parse(&[LIMITED_X, "--clock"]).is_err());
        assert!(parse(&["--clock"]).is_err());
        assert!(parse(&["--clock", "", "donor"]).is_err());
        assert!(parse(&["limited", "--clock", "a", "--clock", "b"]).is_err());
        for invalid in ["-1", "inf", "NaN", "1e-311", "foo"] {
            assert!(parse(&["limited", invalid]).is_err());
        }
        assert!(parse(&["centered"]).is_err());
        assert!(parse(&["0.01"]).is_err());
        assert!(parse(&["limited", "0", "extra"]).is_err());
        Ok(())
    }

    #[test]
    fn balance_follows_scalar_selection_and_precedes_clock() -> Result<()> {
        assert_eq!(parse(&["--balance"])?.balance, Balance::Regions);
        let args = parse(&[
            "limited",
            "0.02",
            LIMITED_X,
            "--balance",
            "--clock",
            "steps",
        ])?;
        assert_eq!(args.balance, Balance::Regions);
        assert_eq!(args.scalars, ScalarTransport::LimitedX);
        assert_eq!(args.clock, Some("steps".into()));
        assert!(parse(&["--balance", "--balance"]).is_err());
        assert!(parse(&["--balance", LIMITED_X]).is_err());
        assert!(parse(&["--clock", "--balance"]).is_err());
        assert!(parse(&["--clock", "steps", "--balance"]).is_err());
        Ok(())
    }

    pub(super) fn case(mode: Mode, disturbance: f64) -> Result<Case> {
        Ok(Case {
            input: Inlet::read(INPUT.as_bytes())?,
            dir: PathBuf::new(),
            x_per_h: 1,
            downstream: 11,
            dt_max: 1.,
            samples: 2,
            nz: 4,
            span: 1.5,
            options: Options {
                mode,
                disturbance,
                scalars: ScalarTransport::DonorCell,
                balance: Balance::Off,
                growth: false,
                stresses: false,
                growth_regions: false,
                coupled: false,
                inlet_amplitude: 0.,
                vortex: None,
                clock: None,
            },
        })
    }

    #[test]
    fn clock_replays_both_table_formats_with_identical_histories() -> Result<()> {
        fn simulate(case: &Case, clock: Option<Replay<'_>>) -> Result<Tables<Vec<u8>>> {
            let mut tables = Tables::default();
            case.march(&mut case.flow()?, &mut tables, clock)?;
            Ok(tables)
        }

        let mut c = case(Mode::Limited, 0.01)?;
        // Stable on the first attempt so the attempts column matches too.
        c.dt_max = 0.1;
        let original = simulate(&c, None)?;
        let mut short = String::new();
        for line in std::str::from_utf8(&original.budgets)?.lines() {
            let (prefix, _) = line.split_at(line.match_indices(',').nth(2).unwrap().0);
            short.push_str(prefix);
            short.push('\n');
        }
        // A fresh adaptive run would choose a different first interval.
        c.dt_max = 1.;
        for mut input in [original.budgets.as_slice(), short.as_bytes()] {
            let replayed = simulate(&c, Some(Replay::new(&mut input)?))?;
            assert_eq!(replayed, original);
        }
        Ok(())
    }

    #[test]
    fn scalar_method_is_independent_of_momentum_and_replays_the_donor_clock() -> Result<()> {
        let mut c = case(Mode::Donor, 0.)?;
        c.dt_max = 0.1;
        c.options = parse(&[])?;
        let mut donor = c.flow()?;
        assert_eq!(donor.scalar_transport(), ScalarTransport::DonorCell);
        assert_eq!(
            Case::scalar_transport(&donor),
            b"x,y,z\ndonor,donor,donor\n"
        );
        let mut baseline = Tables::<Vec<u8>>::default();
        c.march(&mut donor, &mut baseline, None)?;

        c.options = parse(&["--limited-scalars-x", "--clock", "budgets.csv"])?;
        c.dt_max = 1.;
        let mut limited = c.flow()?;
        assert_eq!(limited.scalar_transport(), ScalarTransport::LimitedX);
        assert_eq!(limited.momentum_transport(), donor.momentum_transport());
        assert_eq!(
            Case::scalar_transport(&limited),
            b"x,y,z\nlimited,donor,donor\n"
        );
        let mut input = baseline.budgets.as_slice();
        let mut paired = Tables::<Vec<u8>>::default();
        c.march(&mut limited, &mut paired, Some(Replay::new(&mut input)?))?;
        let original = rows(&baseline.budgets);
        let replayed = rows(&paired.budgets);
        assert_eq!(original.len(), replayed.len());
        for (a, b) in original.iter().zip(replayed) {
            assert_eq!(a[..3], b[..3]);
        }
        assert_ne!(donor.turbulence(), limited.turbulence());
        Ok(())
    }

    #[test]
    fn unstable_clock_step_fails_without_publishing_a_shorter_step() -> Result<()> {
        let mut c = case(Mode::Donor, 0.)?;
        c.samples = 1;
        c.options.balance = Balance::Regions;
        let mut f = c.flow()?;
        let mut input = "step,time,dt\n1,1,1\n".as_bytes();
        let mut tables = Tables {
            balance: Some(Vec::new()),
            ..Tables::default()
        };
        let error = c
            .march(&mut f, &mut tables, Some(Replay::new(&mut input)?))
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::Courant { .. })
        ));
        assert!(f.report().is_none());
        assert!(rows(&tables.budgets).is_empty());
        assert!(rows(&tables.shear).is_empty());
        assert!(rows(tables.balance.as_ref().unwrap()).is_empty());
        Ok(())
    }

    #[test]
    fn inlet_flux_integrates_the_full_wet_span() -> Result<()> {
        let c = case(Mode::Limited, 0.01)?;
        let mut bytes = Vec::new();
        Case::inlet_flux(&c.flow()?, &mut bytes)?;
        let table = rows(&bytes);
        let q = 0.1 * 0.4 + 6.9 + 0.5;
        let p = 0.1 * 0.16 + 6.9 + 0.25;
        let expected = [
            12.,
            1.5 * q,
            1.5 * q,
            1.5 * p,
            0.001 * 1.5 * q,
            3. * q,
            8. - q,
            q - p,
        ];
        assert_eq!(table.len(), 1);
        assert_eq!(table[0].len(), expected.len());
        for (&value, target) in table[0].iter().zip(expected) {
            check("inlet panel integral", value, target)?;
        }
        Ok(())
    }

    #[test]
    fn disturbance_is_solenoidal_periodic_and_consistent_on_refinement() -> Result<()> {
        let c = case(Mode::Donor, 0.02)?;
        let f = c.flow()?;
        let (nx, ny) = (c.nx(), c.input.u.len());
        let [u, v, w] = [Axis::X, Axis::Y, Axis::Z].map(|a| f.velocity(a));
        let mut fine = case(Mode::Limited, c.options.disturbance)?;
        fine.x_per_h = 3;
        fine.nz = 2 * c.nz;
        let refined = fine.flow()?;
        let dz = c.span / c.nz as f64;
        let mut v2 = 0.;
        let mut w2 = 0.;
        for k in 0..c.nz {
            for j in 0..ny {
                // Known overlaps of the fixture's layers with 0<y<2.
                let volume = [0.15, 0.85, 0.1, 0.9, 0.][j] * dz;
                for i in 0..nx {
                    let x = i + (nx + 1) * (j + ny * k);
                    let y = i + nx * (j + (ny + 1) * k);
                    let z = i + nx * (j + ny * k);
                    assert_eq!(u[x], c.input.u[j]);
                    let div = u[x + 1] - u[x]
                        + (v[y + nx] - v[y]) / c.input.width(j)
                        + (w[z + nx * ny] - w[z]) / dz;
                    assert!(div.abs() < 1e-13);
                    assert_eq!(w[i + nx * j], w[i + nx * (j + ny * c.nz)]);
                    if !(4..8).contains(&i) {
                        assert_eq!((v[y], w[z]), (0., 0.));
                    }
                    // The middle of three refined X cells shares the
                    // coarse X centre. The V discharges telescope in Z.
                    let middle = 3 * i + 1;
                    let v_fine =
                        |s| refined.velocity(Axis::Y)[middle + fine.nx() * (j + (ny + 1) * s)];
                    check("matched V", v[y], 0.5 * (v_fine(2 * k) + v_fine(2 * k + 1)))?;
                    let w_fine = refined.velocity(Axis::Z)[middle + fine.nx() * (j + ny * 2 * k)];
                    check("matched W", w[z], w_fine)?;
                    // The seeded sine has zero span mean analytically.
                    v2 += volume * (0.5 * (v[y] + v[y + nx])).powi(2);
                    w2 += volume * (0.5 * (w[z] + w[z + nx * ny])).powi(2);
                }
            }
        }
        let [ru, rv, rw, total] = c.wake_rms(&f);
        assert!(ru == 0. && rv > 0. && rw > 0.);
        check("wake V", rv, (v2 / (16. * c.span)).sqrt())?;
        check("wake W", rw, (w2 / (16. * c.span)).sqrt())?;
        check("wake magnitude", total, rv.hypot(rw))?;
        Ok(())
    }

    #[test]
    fn limited_transport_includes_initial_wake_and_one_second_of_work() -> Result<()> {
        let mut c = case(Mode::Limited, 0.02)?;
        c.samples = 1;
        let mut f = c.flow()?;
        let start = c.wake_rms(&f);
        let mut tables = Tables::<Vec<u8>>::default();
        c.march(&mut f, &mut tables, None)?;
        let mut lines = std::str::from_utf8(&tables.transport)?.lines();
        assert_eq!(lines.next(), Some(TRANSPORT));
        for (time, rms) in [start, c.wake_rms(&f)].into_iter().enumerate() {
            let row: Vec<_> = lines.next().unwrap().split(',').collect();
            assert_eq!(row.len(), 17);
            assert_eq!(row[1].parse::<usize>()?, time);
            assert_eq!(row[2], "limited");
            assert_eq!(row[3].parse::<f64>()?, c.options.disturbance);
            for (&actual, expected) in row[13..].iter().zip(rms) {
                assert_eq!(actual.parse::<f64>()?, expected);
            }
            if time == 0 {
                assert!(row[4..13].iter().all(|v| *v == "0"));
            } else {
                assert!(row[9].parse::<f64>()? > 0.);
                assert!(row[12].parse::<f64>()? > 0.);
            }
        }
        assert_eq!(lines.next(), None);
        Ok(())
    }

    #[test]
    fn adaptive_steps_reach_whole_seconds_and_preserve_section_flux() -> Result<()> {
        let case = case(Mode::Donor, 0.)?;
        let mut flow = case.flow()?;
        let mut tables = Tables::<Vec<u8>>::default();
        case.march(&mut flow, &mut tables, None)?;
        let data = std::str::from_utf8(&tables.transport)?;
        assert_eq!(data.lines().count(), 4);
        for row in data.lines().skip(1) {
            let columns: Vec<_> = row.split(',').collect();
            assert_eq!(&columns[2..4], &["donor", "0"]);
            assert_eq!(columns[11].parse::<f64>()?, 0.);
            assert_eq!(columns[12].parse::<f64>()?, 0.);
            assert!(columns[16].parse::<f64>()? < 1e-12);
        }
        let history = rows(&tables.budgets);
        assert!(history[0][3] > 1.);
        assert_eq!(history.last().unwrap()[1], 2.);
        let expected = (0.1 * 0.4 + 6.9 + 0.5) * case.span;
        for b in &history {
            assert_eq!(b.len(), 13);
            check("inlet", b[7], expected)?;
            check("outlet", b[8], expected)?;
        }
        let stations = rows(&tables.profiles);
        let panels = rows(&tables.walls);
        let ny = case.input.u.len();
        assert_eq!(stations.len(), 2 * STATIONS.len() * ny);
        assert_eq!(panels.len(), 2 * case.nx());
        for (n, sample) in stations.chunks_exact(ny).enumerate() {
            let mut flux = 0.;
            for (j, row) in sample.iter().enumerate() {
                assert_eq!(row[1], (1 + n / STATIONS.len()) as f64);
                assert_eq!(row[2], STATIONS[n % STATIONS.len()]);
                assert_eq!(row[3], j as f64);
                flux += row[5] * case.input.width(j) * case.span;
            }
            check("profile discharge", flux, expected)?;
        }
        for (i, row) in panels.iter().enumerate() {
            assert_eq!(row.len(), 8);
            assert_eq!(row[1], (1 + i / case.nx()) as f64);
            assert_eq!(row[3], (i % case.nx()) as f64 - 3.5);
            assert!(row.iter().all(|x| x.is_finite()));
        }
        Ok(())
    }
}
