//! Compare a nested and a uniform single-fluid solve at the same time.
//! voxel_wall_refinement cpu-mg|cuda-mg edge uniform|padding [--planar-traction] [--momentum=centered|incremental] [--inlet=SPEED_M_S [--coupled-inlet|--balanced-inlet]] [--two-way [--startup-passes=N] [--refresh-passes=N] [--pressure-passes=N [--subface-pressure]] [--shared-viscosity [--subface-viscosity]|--independent-advection]] [--grow=MAX_PAD,SPEED_M_S] [--steps=N|--schedule=HISTORY.csv] [--end-time=SECONDS] [--wall-csv=FILE|--wall-fit-csv=FILE|--wall-units-csv=FILE|--wall-cubic-csv=FILE] [--history-csv=FILE] [mesh.obj]
//! Coupled inlet initialization, shared viscosity and pressure passes require two-way shared advection.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::{MeshPlacement, import_mesh},
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, RefinedCutCells,
        VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialState,
        VoxelMaterialStepReport, WallBlock,
    },
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};
#[path = "support/bracket_open.rs"]
mod bracket_open;
#[path = "support/bracket_schedule.rs"]
mod bracket_schedule;
#[path = "support/cut_wall.rs"]
mod cut_wall;

const LIMIT: usize = 2048 << 20;

#[derive(Default)]
struct Loads {
    pressure: f64,
    shear: f64,
    peak: f64,
    divergence: f64,
}
impl Loads {
    fn update(&mut self, r: VoxelMaterialStepReport) -> Result<(), Box<dyn Error>> {
        let load = r.solid_load.ok_or("missing solid load")?;
        self.pressure += load.pressure.force_n[0] * r.dt;
        self.shear += load.viscosity.force_n[0] * r.dt;
        self.peak = self.peak.max(
            r.viscosity
                .cut_wall_shear
                .ok_or("missing wall shear")?
                .peak_magnitude_pa,
        );
        self.divergence = self.divergence.max(r.projection.actual_divergence_max);
        Ok(())
    }
    // The periodic case starts from rest with unit density and acceleration.
    // Only the complete periodic domain has no artificial boundary impulse.
    fn audit_periodic(&self, state: &VoxelMaterialState) -> Result<(), Box<dyn Error>> {
        let impulse = Self::reaction(state, None)?;
        let difference = self.pressure + self.shear - impulse;
        println!("domain_reaction_ns={impulse:.9e} surface_minus_domain_ns={difference:.9e}");
        Ok(())
    }

    fn audit_composite(&self, flow: &RefinedCutCells) -> Result<(), Box<dyn Error>> {
        let impulse = Self::composite(flow)?;
        let difference = self.pressure + self.shear - impulse;
        println!("composite_reaction_ns={impulse:.9e} surface_minus_composite_ns={difference:.9e}");
        Ok(())
    }

    fn composite(flow: &RefinedCutCells) -> Result<f64, Box<dyn Error>> {
        Ok(Self::reaction(flow.coarse(), Some(flow.block()))? + Self::reaction(flow.fine(), None)?)
    }

    // Integrate each wet volume exactly once. A clipped cell contributes
    // its own mass times the mean speed on its two staggered faces.
    fn reaction(
        state: &VoxelMaterialState,
        omit: Option<WallBlock>,
    ) -> Result<f64, Box<dyn Error>> {
        let grid = state.geometry();
        let [nx, ny, _] = grid.counts();
        let cut = state.cut_cell_geometry().ok_or("missing wall geometry")?;
        let mut impulse = 0.;
        let u = state.velocity(Axis::X);
        for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
            let p = [i % nx, (i / nx) % ny, i / (nx * ny)];
            if omit.is_some_and(|b| (0..3).all(|d| (b.lower()[d]..b.upper()[d]).contains(&p[d]))) {
                continue;
            }
            let face = grid.face_index(Axis::X, p).ok_or("missing MAC face")?;
            impulse += volume * (state.time() - 0.5 * (u[face] + u[face + 1]));
        }
        Ok(impulse)
    }

    fn print(&self, label: &str) {
        println!(
            "grid={label} pressure_impulse_ns={:.9e} viscous_impulse_ns={:.9e} peak_shear_pa={:.9e} max_divergence_s_inv={:.3e}",
            self.pressure, self.shear, self.peak, self.divergence
        );
    }
}

// The reaction uses the previous accepted domain integral even across
// growth. This exposes any momentum jump caused by the transfer.
struct History {
    csv: BufWriter<File>,
    previous: f64,
    worst_gap: f64,
}

impl History {
    fn new(path: PathBuf) -> Result<Self, Box<dyn Error>> {
        let mut csv = BufWriter::new(File::create_new(path)?);
        writeln!(csv, "{}", bracket_schedule::HEADER)?;
        Ok(Self {
            csv,
            previous: 0.,
            worst_gap: 0.,
        })
    }

    fn record(
        &mut self,
        r: VoxelMaterialStepReport,
        impulse: f64,
        transfer: Option<[f64; 3]>,
    ) -> Result<(), Box<dyn Error>> {
        let load = r.solid_load.ok_or("missing solid load")?;
        let pressure = load.pressure.force_n[0];
        let shear = load.viscosity.force_n[0];
        let force = (impulse - self.previous) / r.dt;
        let gap = (pressure + shear - force).abs();
        if !gap.is_finite() {
            return Err("nonfinite force balance".into());
        }
        self.worst_gap = self.worst_gap.max(gap);
        self.previous = impulse;
        writeln!(
            self.csv,
            "{},{:e},{:e},{pressure:e},{shear:e},{force:e},{},{:e}",
            r.generation,
            r.time,
            r.dt,
            u8::from(transfer.is_some()),
            transfer.map_or(0., |p| p[0])
        )?;
        Ok(())
    }
}

fn finish(
    state: &VoxelMaterialState,
    wall: Option<(PathBuf, cut_wall::WallOutput)>,
    bracket: bool,
) -> Result<(), Box<dyn Error>> {
    if bracket {
        let mut area = 0.;
        let mut mean = 0.;
        let mut peak = 0_f64;
        for sample in state.cut_wall_shear_pa() {
            let (wall, [x, y, z]) = sample?;
            let a = wall.area_vector_m2[0];
            if a <= 0. || (wall.centroid_m[0] - 0.42).abs() > 1e-10 {
                continue;
            }
            let magnitude = x.hypot(y).hypot(z);
            area += a;
            mean += magnitude * a;
            peak = peak.max(magnitude);
        }
        if (area - 0.1628).abs() > 1e-10 {
            return Err("incomplete bracket inner wall".into());
        }
        println!(
            "inner_area_m2={area:.8} endpoint_mean_pa={:.9e} endpoint_peak_pa={peak:.9e}",
            mean / area
        );
    }
    if let Some((path, mode)) = wall {
        cut_wall::export_wall(state, &path, mode)?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    run(std::env::args().skip(1))
}

fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let backend = match args.next().as_deref() {
        Some("cpu-mg") => PressureBackend::Multigrid,
        Some("cuda-mg") => PressureBackend::CudaMultigrid,
        _ => return Err("choose cpu-mg or cuda-mg".into()),
    };
    let n: u64 = args.next().ok_or("expected grid edge")?.parse()?;
    let padding = match args.next().as_deref() {
        Some("uniform") => None,
        Some(s) => Some(s.parse::<usize>()?),
        None => return Err("expected uniform or coarse padding count".into()),
    };
    let mut steps = None;
    let mut schedule = None;
    let mut end = None;
    let mut growth = None;
    let mut two_way = false;
    let mut independent = false;
    let mut shared_viscosity = false;
    let mut subface_pressure = false;
    let mut subface_viscosity = false;
    let mut startup = None;
    let mut refresh = None;
    let mut pressure = None;
    let mut planar = false;
    let mut momentum = None;
    let mut inlet = None;
    let mut coupled_inlet = false;
    let mut balanced_inlet = false;
    let mut wall = None;
    let mut history = None;
    let mut mesh = None;
    for argument in args {
        if argument == "--planar-traction" {
            if planar {
                return Err("duplicate --planar-traction".into());
            }
            planar = true;
        } else if let Some(value) = argument.strip_prefix("--momentum=") {
            if momentum.is_some() {
                return Err("set --momentum once".into());
            }
            momentum = Some(match value {
                "incremental" => MomentumTransport::Incremental,
                "centered" => MomentumTransport::Centered,
                _ => return Err("choose --momentum=centered or incremental".into()),
            });
        } else if let Some(value) = argument.strip_prefix("--inlet=") {
            let speed = value.parse::<f64>()?;
            if inlet.is_some() || !speed.is_finite() || speed <= 0. {
                return Err("set --inlet once with a finite positive speed in m/s".into());
            }
            inlet = Some(speed);
        } else if argument == "--balanced-inlet" {
            if balanced_inlet {
                return Err("set --balanced-inlet once".into());
            }
            balanced_inlet = true;
        } else if argument == "--coupled-inlet" {
            if coupled_inlet {
                return Err("set --coupled-inlet once".into());
            }
            coupled_inlet = true;
        } else if argument == "--two-way" {
            if padding.is_none() || two_way {
                return Err("--two-way requires a nested grid and can be set once".into());
            }
            two_way = true;
        } else if argument == "--independent-advection" {
            if independent {
                return Err("set --independent-advection once".into());
            }
            independent = true;
        } else if argument == "--subface-pressure" {
            if subface_pressure {
                return Err("set --subface-pressure once".into());
            }
            subface_pressure = true;
        } else if argument == "--subface-viscosity" {
            if subface_viscosity {
                return Err("set --subface-viscosity once".into());
            }
            subface_viscosity = true;
        } else if argument == "--shared-viscosity" {
            if shared_viscosity {
                return Err("set --shared-viscosity once".into());
            }
            shared_viscosity = true;
        } else if let Some(value) = argument.strip_prefix("--startup-passes=") {
            if startup.is_some() {
                return Err("set --startup-passes once".into());
            }
            startup = Some(value.parse::<u8>()?);
        } else if let Some(value) = argument.strip_prefix("--refresh-passes=") {
            if refresh.is_some() {
                return Err("set --refresh-passes once".into());
            }
            refresh = Some(value.parse::<u8>()?);
        } else if let Some(value) = argument.strip_prefix("--pressure-passes=") {
            if pressure.is_some() {
                return Err("set --pressure-passes once".into());
            }
            pressure = Some(value.parse::<u8>()?);
        } else if let Some(value) = argument.strip_prefix("--grow=") {
            if padding.is_none() || growth.is_some() {
                return Err("--grow requires one nested grid and one limit".into());
            }
            let (limit, speed) = value
                .split_once(',')
                .ok_or("expected --grow=MAX_PAD,SPEED_M_S")?;
            growth = Some((limit.parse::<usize>()?, speed.parse::<f64>()?));
        } else if let Some(value) = argument.strip_prefix("--steps=") {
            if steps.is_some() {
                return Err("set --steps once".into());
            }
            steps = Some(value.parse()?);
        } else if let Some(value) = argument.strip_prefix("--schedule=") {
            if schedule.is_some() || value.is_empty() {
                return Err("expected a single nonempty schedule CSV path".into());
            }
            schedule = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--end-time=") {
            if end.is_some() {
                return Err("set --end-time once".into());
            }
            end = Some(value.parse()?);
        } else if let Some(value) = argument.strip_prefix("--history-csv=") {
            if history.is_some() || value.is_empty() {
                return Err("expected a single nonempty history CSV path".into());
            }
            history = Some(PathBuf::from(value));
        } else if let Some((value, mode)) = cut_wall::WallOutput::from_argument(&argument, true) {
            if wall.is_some() || value.is_empty() {
                return Err(
                    "choose one nonempty --wall-csv, --wall-fit-csv, --wall-units-csv or --wall-cubic-csv path"
                        .into(),
                );
            }
            wall = Some((PathBuf::from(value), mode));
        } else if argument.starts_with('-') || mesh.is_some() {
            return Err("expected --planar-traction, --momentum=centered|incremental, --inlet=SPEED_M_S, --coupled-inlet, --balanced-inlet, --two-way, --startup-passes=N, --refresh-passes=N, --pressure-passes=N, --subface-pressure, --shared-viscosity, --subface-viscosity, --independent-advection, --grow=MAX_PAD,SPEED_M_S, --steps=N, --schedule=HISTORY.csv, --end-time=SECONDS, --history-csv=FILE, --wall-csv=FILE, --wall-fit-csv=FILE, --wall-units-csv=FILE, --wall-cubic-csv=FILE or a single mesh path".into());
        } else {
            mesh = Some(PathBuf::from(argument));
        }
    }
    if !(8..=128).contains(&n) {
        return Err("use a grid edge from 8 to 128".into());
    }
    if inlet.is_some() && momentum == Some(MomentumTransport::Incremental) {
        return Err("--inlet requires centered momentum".into());
    }
    if balanced_inlet
        && (inlet.is_none() || !subface_pressure || startup == Some(0) || coupled_inlet)
    {
        return Err("--balanced-inlet requires --inlet, --subface-pressure and positive startup passes and excludes --coupled-inlet".into());
    }
    if coupled_inlet && (inlet.is_none() || !two_way || independent) {
        return Err(
            "--coupled-inlet requires --inlet and --two-way and excludes --independent-advection"
                .into(),
        );
    }
    if shared_viscosity && (!two_way || independent) {
        return Err(
            "--shared-viscosity requires --two-way and excludes --independent-advection".into(),
        );
    }
    if subface_viscosity && !(subface_pressure && shared_viscosity) {
        return Err(
            "--subface-viscosity requires --subface-pressure and --shared-viscosity".into(),
        );
    }
    if subface_pressure && (!two_way || independent || pressure.unwrap_or(0) == 0) {
        return Err("--subface-pressure requires --two-way and positive --pressure-passes and excludes --independent-advection".into());
    }
    if independent && (!two_way || pressure.is_some()) {
        return Err(
            "--independent-advection requires --two-way and excludes --pressure-passes".into(),
        );
    }
    if pressure.is_some() && !two_way {
        return Err("--pressure-passes requires --two-way".into());
    }
    if refresh.is_some() && !two_way {
        return Err("--refresh-passes requires --two-way".into());
    }
    if startup.is_some() && !two_way {
        return Err("--startup-passes requires --two-way".into());
    }
    if history.is_some() && history.as_ref() == wall.as_ref().map(|(path, _)| path) {
        return Err("use distinct paths for wall and history CSVs".into());
    }
    let schedule =
        bracket_schedule::Schedule::new(steps, end.unwrap_or(0.0625), schedule.as_deref())?;
    let default = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let source = import_mesh(mesh.as_ref().unwrap_or(&default), MeshPlacement::default())?;
    let surface = CollisionMesh::new(
        source.vertices,
        source.triangles,
        MeshPolicy::TwoSidedSurface,
    )?;
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3])?;
    let cut = CutCellGeometry::from_closed_mesh(&grid, &surface, LIMIT)?;
    let fluid = MaterialProperties::new(1., 0.001)?;
    let mut simulation = VoxelMaterialSimulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: if inlet.is_some() {
                [0.; 3]
            } else {
                [1., 0., 0.]
            },
            memory_limit: LIMIT,
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
        },
        VoxelMaterialPhysics {
            periodic_axes: [inlet.is_none(); 3],
            open_boundaries: inlet.map(bracket_open::boundaries).unwrap_or_default(),
            momentum_transport: momentum.unwrap_or(MomentumTransport::Centered),
            ..Default::default()
        },
        backend,
        &cut,
    )?;
    if planar {
        simulation.enable_planar_wall_traction()?;
        println!("wall_traction=planar");
    }
    let mut device = backend.device_array_bytes(&grid)?;
    if backend.is_cuda() {
        simulation.enable_cuda_bulk(LIMIT)?;
        device += VoxelMaterialSimulation::cuda_viscosity_device_bytes(&grid)?;
    }
    println!("momentum={:?}", simulation.momentum_transport());
    let mut coarse = Loads::default();
    let mut fine = Loads::default();
    let mut flow;
    let mut mismatch = 0_f64;
    let mut correction = 0_f64;
    let mut count = 0;
    let mut open = if let Some(speed) = inlet {
        println!("inlet_speed_m_s={speed:e} outlet_pressure_pa=0 transverse=free-slip");
        Some(bracket_open::OpenRun::new(history.take())?)
    } else {
        None
    };
    let mut history = history.map(History::new).transpose()?;
    let start;
    let state = if let Some(pad) = padding {
        flow = RefinedCutCells::new(simulation, pad, LIMIT)?;
        if independent {
            flow.enable_two_way_with_independent_advection(
                startup.unwrap_or(2),
                refresh.unwrap_or(2),
            );
            println!("advection=independent");
        } else if two_way {
            flow.enable_two_way_with_pressure_passes(
                startup.unwrap_or(2),
                refresh.unwrap_or(2),
                pressure.unwrap_or(0),
            );
            if subface_pressure {
                flow.enable_subface_pressure()?;
                println!("pressure=subface");
            }
            if shared_viscosity {
                flow.enable_viscous_coupling()?;
                if subface_viscosity {
                    flow.enable_subface_viscosity()?;
                    println!("viscosity=subface");
                } else {
                    println!("viscosity=shared");
                }
            }
            if balanced_inlet {
                let passes = flow.initialize_balanced_inlet(|_| false)?;
                println!("balanced_inlet_passes={passes}");
            } else if coupled_inlet {
                let passes = flow.initialize_coupled_inlet(|_| false)?;
                println!("coupled_inlet_passes={passes}");
            }
        }
        let mut feedback = 0_f64;
        if let Some((limit, speed)) = growth {
            flow.enable_adaptive_growth(limit, speed)?;
        }
        let b = flow.block();
        println!(
            "parent={n} lower={:?} upper={:?} child={:?} host_bytes={} device_bytes={}",
            b.lower(),
            b.upper(),
            b.fine_counts(),
            flow.allocated_bytes(),
            flow.device_array_bytes()
        );
        start = Instant::now();
        while flow.fine().time() < schedule.end {
            let r = flow.step(schedule.request(count, flow.fine().time())?, |_| false)?;
            schedule.check(count, r.coarse.time, r.coarse.dt)?;
            schedule.check(count, r.fine.time, r.fine.dt)?;
            count += 1;
            if r.refresh_passes > 0 {
                println!("refresh_step={count} refresh_passes={}", r.refresh_passes);
            }
            if let (Some(peak), Some(rms), Some(impulse), Some(work)) = (
                r.pressure_residual_max_m_s,
                r.pressure_residual_rms_m_s,
                r.pressure_impulse_residual_ns,
                r.pressure_work_residual_j,
            ) {
                println!(
                    "pressure_step={count} pressure_passes={} pressure_residual_max_m_s={peak:.9e} pressure_residual_rms_m_s={rms:.9e} pressure_impulse_residual_ns={impulse:?} pressure_work_residual_j={work:.9e}",
                    r.pressure_passes
                );
            }
            if let Some(s) = r.subface_pressure {
                println!(
                    "subface_step={count} subface_max_m_s={:.9e} subface_rms_m_s={:.9e} \
                     subface_applied_j={:.9e} subface_residual_j={:.9e} subface_trace_j={:.9e}",
                    s.maximum_m_s, s.rms_m_s, s.applied_work_j, s.residual_work_j, s.trace_work_j
                );
                if let (Some(peak), Some(free)) = (s.moment_correction_max_m_s, s.free_rms_m_s) {
                    println!(
                        "moment_step={count} moment_correction_max_m_s={peak:.9e} free_rms_m_s={free:.9e}"
                    );
                }
            }
            if let Some(v) = r.interface_viscosity {
                let [x, y, z] = v.impulse_into_fine_ns;
                println!(
                    "viscosity_step={count} kinetic_before_j={:.9e} kinetic_after_j={:.9e} \
                     dissipation_w={:.9e} shear_dissipation_w={:.9e} prescribed_work_j={:.9e} \
                     normal_trace_work_j={:.9e} work_error_w={:.9e} work_budget_w={:.9e} \
                     identity_error_j={:.9e} arithmetic_budget_j={:.9e} spectral_bound_s_inv={:.9e} \
                     impulse_into_fine_ns=[{x:.9e},{y:.9e},{z:.9e}]",
                    v.kinetic_before_j,
                    v.kinetic_after_j,
                    v.dissipation_w,
                    v.shear_dissipation_w,
                    v.prescribed_work_j,
                    v.normal_trace_work_j,
                    v.work_error_w,
                    v.work_budget_w,
                    v.identity_error_j,
                    v.arithmetic_budget_j,
                    v.spectral_bound_s_inv,
                );
            }
            if count == 1 && two_way {
                println!("startup_passes={}", r.startup_passes);
            }
            if let Some(delta) = r.transfer_momentum_change_ns {
                println!(
                    "transfer_momentum_change_ns={delta:?} transfer_x_over_dt_n={:.9e}",
                    delta[0] / r.fine.dt
                );
            }
            if let Some(divergence) = r.transfer_divergence_s_inv {
                println!(
                    "expanded_step={count} child={:?} transfer_divergence_s_inv={divergence:.4e} host_bytes={} device_bytes={}",
                    flow.block().fine_counts(),
                    flow.allocated_bytes(),
                    flow.device_array_bytes()
                );
            }
            feedback = feedback.max(r.feedback_max_m_s.unwrap_or(0.));
            if !shared_viscosity {
                coarse.update(r.coarse)?;
            }
            fine.update(r.fine)?;
            if let Some(run) = &mut open {
                run.record(
                    r.fine,
                    r.composite_open_exchange[0],
                    r.transfer_divergence_s_inv.is_some(),
                )?;
            } else if let Some(output) = &mut history {
                output.record(
                    r.fine,
                    Loads::composite(&flow)?,
                    r.transfer_momentum_change_ns,
                )?;
            }
            mismatch = mismatch.max(r.interface_flux_error_m3_s);
            correction = correction.max(r.parent_flux_correction_m3_s);
        }
        let last = flow.last_report().ok_or("expected at least one step")?;
        println!(
            "final_boundary_discrepancy_m_s={:?} padding_limited={:?}",
            last.boundary_discrepancy_m_s, last.padding_limited
        );
        if two_way {
            println!("coupling=two-way max_predictor_change_m_s={feedback:.6e}");
        }
        if !shared_viscosity {
            coarse.print("parent");
            if open.is_none() {
                coarse.audit_periodic(flow.coarse())?;
            }
        }
        fine.print("child");
        if open.is_none() {
            fine.audit_composite(&flow)?;
        }
        println!(
            "max_interface_error_m3_s={mismatch:.4e} max_parent_correction_m3_s={correction:.4e}"
        );
        flow.fine()
    } else {
        println!(
            "uniform={n} host_bytes={} device_bytes={device}",
            simulation.allocated_bytes()
        );
        start = Instant::now();
        while simulation.state().time() < schedule.end {
            let r = simulation.step(schedule.request(count, simulation.state().time())?, |_| {
                false
            })?;
            schedule.check(count, r.time, r.dt)?;
            count += 1;
            coarse.update(r)?;
            if let Some(run) = &mut open {
                run.record(r, r.transport.open_exchange[0], false)?;
            } else if let Some(output) = &mut history {
                output.record(r, Loads::reaction(simulation.state(), None)?, None)?;
            }
        }
        coarse.print("uniform");
        if open.is_none() {
            coarse.audit_periodic(simulation.state())?;
        }
        simulation.state()
    };
    println!(
        "accepted_steps={count} time_s={:.9} step_seconds={:.6}",
        state.time(),
        start.elapsed().as_secs_f64()
    );
    if let Some(run) = open {
        run.finish(count)?;
    } else if let Some(mut output) = history {
        output.csv.flush()?;
        println!(
            "history_csv_rows={count} max_force_gap_n={:.9e}",
            output.worst_gap
        );
    }
    finish(state, wall, mesh.is_none())
}

#[cfg(test)]
mod arguments {
    use super::*;

    fn command(args: &str) -> Result<(), Box<dyn Error>> {
        run(args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn planar_traction_is_available_on_uniform_and_nested_grids() {
        for grid in ["uniform", "2"] {
            let args = format!("cpu-mg 16 {grid} --steps=1 --planar-traction");
            command(&args).unwrap();
            let error = command(&format!("{args} --planar-traction")).unwrap_err();
            assert!(error.to_string().contains("duplicate --planar-traction"));
        }
    }

    #[test]
    fn subfaces_require_shared_transport_and_positive_pressure_passes() {
        for options in [
            "--pressure-passes=1",
            "--two-way",
            "--two-way --pressure-passes=0",
            "--two-way --pressure-passes=2 --independent-advection",
            "--two-way --pressure-passes=2 --subface-pressure",
        ] {
            let args = format!("cpu-mg 16 2 {options} --subface-pressure");
            let error = command(&args).unwrap_err().to_string();
            assert!(error.contains("--subface-pressure"), "{args}: {error}");
        }
    }

    #[test]
    fn subface_viscosity_requires_both_types_of_coupling() {
        for missing_or_repeated in [
            "--subface-pressure",
            "--shared-viscosity",
            "--subface-pressure --shared-viscosity --subface-viscosity",
        ] {
            let args = format!(
                "cpu-mg 16 2 --two-way --pressure-passes=2 {missing_or_repeated} --subface-viscosity"
            );
            let error = command(&args).unwrap_err().to_string();
            assert!(error.contains("--subface-viscosity"), "{args}: {error}");
        }
    }

    #[test]
    fn balanced_inlet_requires_subfaces_and_matching_initialization() {
        for options in [
            "--subface-pressure",
            "--inlet=0.1",
            "--inlet=0.1 --subface-pressure --startup-passes=0",
            "--inlet=0.1 --subface-pressure --coupled-inlet",
            "--inlet=0.1 --subface-pressure --balanced-inlet",
        ] {
            let args =
                format!("cpu-mg 16 2 --two-way --pressure-passes=2 {options} --balanced-inlet");
            let error = command(&args).unwrap_err().to_string();
            assert!(error.contains("--balanced-inlet"), "{args}: {error}");
        }
        command("cpu-mg 16 2 --two-way --pressure-passes=2 --subface-pressure --balanced-inlet --inlet=0.1 --steps=1 --end-time=0.001").unwrap();
    }

    #[test]
    fn coupled_inlet_requires_a_nested_inlet_with_shared_advection() {
        for options in [
            "2 --two-way",
            "2 --inlet=0.1",
            "uniform --inlet=0.1 --two-way",
            "2 --inlet=0.1 --two-way --independent-advection",
            "2 --inlet=0.1 --two-way --coupled-inlet",
        ] {
            let args = format!("cpu-mg 8 {options} --coupled-inlet");
            let error = command(&args).unwrap_err().to_string();
            assert!(
                error.contains("--coupled-inlet") || error.contains("nested grid"),
                "{args}: {error}"
            );
        }
    }

    #[test]
    fn coupled_inlet_accepts_either_viscosity_mode() {
        for viscosity in ["", "--shared-viscosity"] {
            command(&format!(
                "cpu-mg 8 2 --coupled-inlet {viscosity} --two-way --inlet=0.1 --steps=1 --end-time=0.001"
            )).unwrap();
        }
    }
}
