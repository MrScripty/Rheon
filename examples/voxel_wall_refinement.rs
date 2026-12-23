//! Compare a nested and a uniform single-fluid solve at the same time.
//! voxel_wall_refinement cpu-mg|cuda-mg edge uniform|padding [--translate-cells=X,Y,Z] [--gravity-m-s2=X,Y,Z] [--viscous-csv=FILE] [--pressure-response-csv=FILE [--wall-regions-csv=FILE]|--pressure-balance-csv=FILE [--wall-sources-csv=FILE]] [--strip-core=all|x|y|z|front|inner|tip [--outer-strips=M [--first-layers=K]]] [--planar-traction|--averaged-traction|--wall-strips=N|--edge-strips=N|--tapered-strips=N] [--strip-depth-m=D] [--strip-forcing] [--momentum=centered|incremental] [--inlet=SPEED_M_S [--ramp-s=SECONDS [--integrated-inlet]] [--coupled-inlet|--balanced-inlet]] [--two-way [--startup-passes=N] [--refresh-passes=N] [--pressure-passes=N [--subface-pressure|--adjoint-subfaces|--hydrostatic-subfaces|--moment-subfaces]] [--shared-viscosity [--subface-viscosity]|--independent-advection]] [--grow=MAX_PAD,SPEED_M_S] [--steps=N|--schedule=HISTORY.csv] [--end-time=SECONDS] [--wall-csv=FILE|--wall-fit-csv=FILE|--wall-units-csv=FILE|--wall-cubic-csv=FILE] [--history-csv=FILE] [--budget-csv=FILE [--patch-loads-csv=FILE|--patch-work-csv=FILE]] [mesh.obj]
//! --patch-work-csv adds explicit shear dissipation in W to each interval
//! load row. It requires a uniform open flow without implicit wall strips.
//! Uniform runs on 64-bit hosts support up to 256 cells per axis.
//! Above 128 the managed payload limit rises from 2 GiB to 8 GiB.
//! Coupled inlet initialization, shared viscosity and pressure passes require two-way shared advection.
//! With positive pressure passes, select at most one of --subface-pressure,
//! --adjoint-subfaces, --hydrostatic-subfaces or --moment-subfaces.
//! All support --balanced-inlet and --subface-viscosity with their usual
//! prerequisites. The moment option logs returned work, impulse and peak
//! speed change on steps that report moment transfer.
//! Gravity defaults to [1,0,0] m/s² for periodic runs and zero with an inlet.
//! The hydrostatic option removes transverse gravity head from the adjoint
//! update only on nonperiodic axes. Periodic acceleration remains driving.
//! Use --strip-forcing to predict in-step wall acceleration (experimental).
//! --averaged-traction treats velocity samples as wet-face averages on
//! eligible planar walls. This experimental method also supports nested
//! grids. Select it separately from --planar-traction and wall strips.
//! Wall strips require a uniform grid. Use 2 to 32 subdivisions per full layer.
//! Set --strip-depth-m to request a fixed refinement depth in metres.
//! With --tapered-strips=N this depth is required. Layers beyond the
//! fine band grow geometrically within their parent volumes.
//! The pressure response export requires a uniform inlet run. It measures
//! the +X pressure force on patches with a negative X area component.
//! Use --pressure-balance-csv with --budget-csv to track the whole
//! object pressure reaction and compare surface integrations instead.
//! Use --wall-sources-csv alongside the balance for wall forcing by patch.
//! With --outer-strips, pairs outside the selected core use a smaller
//! subdivision count while keeping the physical depth and coupled equations.
//! With --first-layers, require at least that many layers in the refined
//! part of a partially wet first parent, both inside and outside the core.
//! For the centred bracket, --strip-core trims the indicated edge strips
//! to complete 1/32 m tiles. Use a grid divisible by 32 and physical depth.
//! Both strip methods support a regional audit alongside the pressure
//! response for axis-aligned walls. Edge strips are experimental.
use bracket_traction::WallMethod;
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
#[path = "support/bracket_footprint.rs"]
mod bracket_footprint;
#[path = "support/bracket_open.rs"]
mod bracket_open;
#[path = "support/bracket_patches.rs"]
mod bracket_patches;
#[path = "support/bracket_response.rs"]
mod bracket_response;
#[path = "support/bracket_schedule.rs"]
mod bracket_schedule;
#[path = "support/bracket_sources.rs"]
mod bracket_sources;
#[path = "support/bracket_traction.rs"]
mod bracket_traction;
#[path = "support/bracket_viscous.rs"]
mod bracket_viscous;
#[path = "support/cut_wall.rs"]
mod cut_wall;
#[path = "support/cut_wall_work.rs"]
mod cut_wall_work;

fn payload_limit(n: u64, nested: bool) -> Result<usize, Box<dyn Error>> {
    let max = if nested || usize::BITS < 64 {
        128
    } else {
        rheon::voxel_material::MAX_VOXEL_AXIS_CELLS as u64
    };
    if !(8..=max).contains(&n) {
        return Err(format!("use a grid edge from 8 to {max}").into());
    }
    Ok(if n <= 128 {
        2048 << 20
    } else {
        usize::try_from(8_u64 << 30)?
    })
}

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
    // The periodic case starts from rest with unit density.
    // Only the complete periodic domain has no artificial boundary impulse.
    fn audit_periodic(
        &self,
        state: &VoxelMaterialState,
        gravity_x: f64,
    ) -> Result<(), Box<dyn Error>> {
        let impulse = Self::reaction(state, None, gravity_x)?;
        let difference = self.pressure + self.shear - impulse;
        println!("domain_reaction_ns={impulse:.9e} surface_minus_domain_ns={difference:.9e}");
        Ok(())
    }

    fn audit_composite(
        &self,
        flow: &RefinedCutCells,
        gravity_x: f64,
    ) -> Result<(), Box<dyn Error>> {
        let impulse = Self::composite(flow, gravity_x)?;
        let difference = self.pressure + self.shear - impulse;
        println!("composite_reaction_ns={impulse:.9e} surface_minus_composite_ns={difference:.9e}");
        Ok(())
    }

    fn composite(flow: &RefinedCutCells, gravity_x: f64) -> Result<f64, Box<dyn Error>> {
        Ok(
            Self::reaction(flow.coarse(), Some(flow.block()), gravity_x)?
                + Self::reaction(flow.fine(), None, gravity_x)?,
        )
    }

    // Integrate each wet volume exactly once. A clipped cell contributes
    // its own mass times the mean speed on its two staggered faces.
    fn reaction(
        state: &VoxelMaterialState,
        omit: Option<WallBlock>,
        gravity_x: f64,
    ) -> Result<f64, Box<dyn Error>> {
        let grid = state.geometry();
        let [nx, ny, _] = grid.counts();
        let cut = state.cut_cell_geometry().ok_or("missing wall geometry")?;
        let free_speed = gravity_x * state.time();
        let mut impulse = 0.;
        let u = state.velocity(Axis::X);
        for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
            let p = [i % nx, (i / nx) % ny, i / (nx * ny)];
            if omit.is_some_and(|b| (0..3).all(|d| (b.lower()[d]..b.upper()[d]).contains(&p[d]))) {
                continue;
            }
            let face = grid.face_index(Axis::X, p).ok_or("missing MAC face")?;
            impulse += volume * (free_speed - 0.5 * (u[face] + u[face + 1]));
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
    suffix: String,
    previous: f64,
    worst_gap: f64,
}

impl History {
    fn new(path: PathBuf, method: WallMethod) -> Result<Self, Box<dyn Error>> {
        let mut csv = BufWriter::new(File::create_new(path)?);
        let (column, suffix) = method.csv_suffix();
        writeln!(csv, "{}{column}", bracket_schedule::HEADER)?;
        Ok(Self {
            csv,
            suffix,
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
            "{},{:e},{:e},{pressure:e},{shear:e},{force:e},{},{:e}{}",
            r.generation,
            r.time,
            r.dt,
            u8::from(transfer.is_some()),
            transfer.map_or(0., |p| p[0]),
            self.suffix
        )?;
        Ok(())
    }
}

fn finish(
    state: &VoxelMaterialState,
    wall: Option<(PathBuf, cut_wall::WallOutput)>,
    inner_wall_x: Option<f64>,
) -> Result<(), Box<dyn Error>> {
    if let Some(inner_x) = inner_wall_x {
        let mut area = 0.;
        let mut mean = 0.;
        let mut peak = 0_f64;
        for sample in state.cut_wall_shear_pa() {
            let (wall, [x, y, z]) = sample?;
            let a = wall.area_vector_m2[0];
            if a <= 0. || (wall.centroid_m[0] - inner_x).abs() > 1e-10 {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubfacePressure {
    Standard,
    MassAdjoint,
    Hydrostatic,
    Moment,
}

impl SubfacePressure {
    fn flag(self) -> &'static str {
        match self {
            Self::Standard => "--subface-pressure",
            Self::MassAdjoint => "--adjoint-subfaces",
            Self::Hydrostatic => "--hydrostatic-subfaces",
            Self::Moment => "--moment-subfaces",
        }
    }

    fn parse(argument: &str) -> Option<Self> {
        [
            Self::Standard,
            Self::MassAdjoint,
            Self::Hydrostatic,
            Self::Moment,
        ]
        .into_iter()
        .find(|mode| mode.flag() == argument)
    }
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
    let mut subface_pressure: Option<SubfacePressure> = None;
    let mut subface_viscosity = false;
    let mut startup = None;
    let mut refresh = None;
    let mut pressure = None;
    let mut method = WallMethod::default();
    let mut strip_depth_m = None;
    let mut forcing = false;
    let mut momentum = None;
    let mut inlet = None;
    let mut gravity = None;
    let mut ramp = None;
    let mut integrated = false;
    let mut coupled_inlet = false;
    let mut balanced_inlet = false;
    let mut wall = None;
    let mut history = None;
    let mut budget = None;
    let mut patch_path = None;
    let mut patch_work = false;
    let mut response = None;
    let mut balance = None;
    let mut sources = None;
    let mut core = None;
    let mut outer = None;
    let mut first = None;
    let mut regions = None;
    let mut offset = None;
    let mut viscous = None;
    let mut mesh = None;
    for argument in args {
        if method.select(&argument, padding.is_some())? {
            continue;
        }
        if let Some(value) = argument.strip_prefix("--strip-depth-m=") {
            if strip_depth_m.is_some() {
                return Err("set --strip-depth-m once".into());
            }
            strip_depth_m = Some(
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|d| d.is_finite() && *d > 0.)
                    .ok_or("expected --strip-depth-m in finite positive metres")?,
            );
        } else if argument == "--strip-forcing" {
            if forcing {
                return Err("set --strip-forcing once".into());
            }
            forcing = true;
        } else if let Some(value) = argument.strip_prefix("--momentum=") {
            if momentum.is_some() {
                return Err("set --momentum once".into());
            }
            momentum = Some(match value {
                "incremental" => MomentumTransport::Incremental,
                "centered" => MomentumTransport::Centered,
                _ => return Err("choose --momentum=centered or incremental".into()),
            });
        } else if let Some(value) = argument.strip_prefix("--translate-cells=") {
            if offset.is_some() {
                return Err("set --translate-cells once".into());
            }
            offset = Some(bracket_viscous::offset(value)?);
        } else if let Some(value) = argument.strip_prefix("--gravity-m-s2=") {
            if gravity.is_some() {
                return Err("set --gravity-m-s2 once".into());
            }
            // The same three finite components as --translate-cells, in m/s².
            gravity = Some(
                bracket_viscous::offset(value)
                    .map_err(|_| "expected --gravity-m-s2=X,Y,Z with finite values")?,
            );
        } else if let Some(value) = argument.strip_prefix("--viscous-csv=") {
            if value.is_empty() || viscous.is_some() {
                return Err("set --viscous-csv once with a file path".into());
            }
            viscous = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--wall-sources-csv=") {
            if value.is_empty() || sources.is_some() {
                return Err("set --wall-sources-csv once with a file path".into());
            }
            sources = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--first-layers=") {
            if first.is_some() {
                return Err("set --first-layers once".into());
            }
            first = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| "expected an integer --first-layers count")?,
            );
        } else if let Some(value) = argument.strip_prefix("--outer-strips=") {
            if outer.is_some() {
                return Err("set --outer-strips once".into());
            }
            outer = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| "expected an integer --outer-strips count")?,
            );
        } else if let Some(value) = argument.strip_prefix("--strip-core=") {
            if core.is_some() {
                return Err("set --strip-core once".into());
            }
            core = Some(
                bracket_footprint::Core::parse(value).map_err(|e| format!("--strip-core {e}"))?,
            );
        } else if let Some(value) = argument.strip_prefix("--pressure-response-csv=") {
            if value.is_empty() || response.is_some() {
                return Err("set --pressure-response-csv once with a file path".into());
            }
            response = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--pressure-balance-csv=") {
            if value.is_empty() || balance.is_some() {
                return Err("set --pressure-balance-csv once with a file path".into());
            }
            balance = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--wall-regions-csv=") {
            if value.is_empty() || regions.is_some() {
                return Err("set --wall-regions-csv once with a file path".into());
            }
            regions = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--budget-csv=") {
            if value.is_empty() || budget.is_some() {
                return Err("set --budget-csv once with a file path".into());
            }
            budget = Some(PathBuf::from(value));
        } else if let Some((flag @ ("--patch-loads-csv" | "--patch-work-csv"), value)) =
            argument.split_once('=')
        {
            if value.is_empty() || patch_path.is_some() {
                return Err(
                    "set --patch-loads-csv or --patch-work-csv once with a file path".into(),
                );
            }
            patch_path = Some(PathBuf::from(value));
            patch_work = flag == "--patch-work-csv";
        } else if argument == "--integrated-inlet" {
            if integrated {
                return Err("set --integrated-inlet once".into());
            }
            integrated = true;
        } else if let Some(value) = argument.strip_prefix("--ramp-s=") {
            let duration = value.parse::<f64>()?;
            if ramp.is_some() || !duration.is_normal() || duration <= 0. {
                return Err("set --ramp-s once in finite positive seconds".into());
            }
            ramp = Some(duration);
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
        } else if let Some(mode) = SubfacePressure::parse(&argument) {
            if subface_pressure == Some(mode) {
                return Err(format!("set {argument} once").into());
            }
            if let Some(other) = subface_pressure {
                let mut flags = [mode.flag(), other.flag()];
                flags.sort_unstable_by(|a, b| b.cmp(a));
                return Err(format!("choose only one of {} and {}", flags[0], flags[1]).into());
            }
            subface_pressure = Some(mode);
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
            return Err("expected --translate-cells=X,Y,Z, --gravity-m-s2=X,Y,Z, --viscous-csv=FILE, --pressure-response-csv=FILE, --pressure-balance-csv=FILE, --wall-sources-csv=FILE, --strip-core=all|x|y|z|front|inner|tip, --outer-strips=M, --first-layers=K, --wall-regions-csv=FILE, --planar-traction, --averaged-traction, --wall-strips=N, --edge-strips=N, --tapered-strips=N, --strip-depth-m=D, --strip-forcing, --momentum=centered|incremental, --inlet=SPEED_M_S, --ramp-s=SECONDS, --integrated-inlet, --coupled-inlet, --balanced-inlet, --two-way, --startup-passes=N, --refresh-passes=N, --pressure-passes=N, --subface-pressure, --adjoint-subfaces, --hydrostatic-subfaces, --moment-subfaces, --shared-viscosity, --subface-viscosity, --independent-advection, --grow=MAX_PAD,SPEED_M_S, --steps=N, --schedule=HISTORY.csv, --end-time=SECONDS, --history-csv=FILE, --budget-csv=FILE, --patch-loads-csv=FILE, --patch-work-csv=FILE, --wall-csv=FILE, --wall-fit-csv=FILE, --wall-units-csv=FILE, --wall-cubic-csv=FILE or a single mesh path".into());
        } else {
            mesh = Some(PathBuf::from(argument));
        }
    }
    let limit = payload_limit(n, padding.is_some())?;
    if strip_depth_m.is_some() && method.strip_count().is_none() {
        return Err(
            "--strip-depth-m requires --wall-strips, --edge-strips or --tapered-strips".into(),
        );
    }
    if forcing
        && (method.strip_count().is_none() || momentum == Some(MomentumTransport::Incremental))
    {
        return Err(
            "--strip-forcing requires --wall-strips, --edge-strips or --tapered-strips without incremental momentum"
                .into(),
        );
    }
    if core.is_some()
        && (!matches!(method, WallMethod::EdgeStrips(_))
            || strip_depth_m.is_none()
            || !n.is_multiple_of(32)
            || mesh.is_some()
            || offset.unwrap_or([0.; 3]) != [0.; 3])
    {
        return Err("--strip-core requires the centred default bracket, an edge divisible by 32, --edge-strips and --strip-depth-m".into());
    }
    if let Some(count) = outer
        && (core.is_none() || !(2..method.strip_count().unwrap_or(0)).contains(&count))
    {
        return Err("--outer-strips requires --strip-core and a count from two up to one less than --edge-strips".into());
    }
    if let Some(count) = first
        && !(1..=outer.unwrap_or(0)).contains(&count)
    {
        return Err(
            "--first-layers requires --outer-strips and a count from one through --outer-strips"
                .into(),
        );
    }
    let core = core.map(|core| bracket_footprint::Footprint { core, outer, first });
    if let Some(path) = &sources {
        if balance.is_none() || method.strip_count().is_none() {
            return Err(
                "--wall-sources-csv requires --pressure-balance-csv and wall or edge strips".into(),
            );
        }
        if balance.as_ref() == Some(path) {
            return Err("use a distinct path for --wall-sources-csv".into());
        }
    }
    if balance.is_some() {
        if response.is_some() || regions.is_some() {
            return Err("use --pressure-balance-csv separately from --pressure-response-csv and --wall-regions-csv".into());
        }
        if padding.is_some() || inlet.is_none() || budget.is_none() {
            return Err(
                "--pressure-balance-csv requires uniform with --inlet and --budget-csv".into(),
            );
        }
    }
    if response.is_some() && (padding.is_some() || inlet.is_none()) {
        return Err("--pressure-response-csv requires uniform with --inlet".into());
    }
    if let Some(path) = &regions {
        if method.strip_count().is_none() || response.is_none() {
            return Err("--wall-regions-csv requires --pressure-response-csv and one of --wall-strips, --edge-strips or --tapered-strips".into());
        }
        if response.as_ref() == Some(path) {
            return Err("use a distinct path for --wall-regions-csv".into());
        }
    }
    for (option, output) in [
        ("--pressure-response-csv", &response),
        ("--pressure-balance-csv", &balance),
        ("--wall-sources-csv", &sources),
        ("--wall-regions-csv", &regions),
    ] {
        let Some(path) = output else { continue };
        if [
            viscous.as_ref(),
            patch_path.as_ref(),
            budget.as_ref(),
            history.as_ref(),
            wall.as_ref().map(|(p, _)| p),
            schedule.as_ref(),
            mesh.as_ref(),
        ]
        .contains(&Some(path))
        {
            return Err(format!("use a distinct path for {option}").into());
        }
    }
    if let Some(path) = &viscous {
        if padding.is_some() {
            return Err("--viscous-csv requires uniform".into());
        }
        if [
            patch_path.as_ref(),
            budget.as_ref(),
            history.as_ref(),
            wall.as_ref().map(|(p, _)| p),
            schedule.as_ref(),
            mesh.as_ref(),
        ]
        .contains(&Some(path))
        {
            return Err("use a distinct path for --viscous-csv".into());
        }
    }
    if let Some(path) = &patch_path {
        let option = if patch_work {
            "--patch-work-csv"
        } else {
            "--patch-loads-csv"
        };
        if budget.is_none() || padding.is_some() {
            return Err(format!("{option} requires uniform with --budget-csv").into());
        }
        if patch_work && method.strip_count().is_some() {
            return Err("--patch-work-csv requires explicit viscosity without wall strips".into());
        }
        if [
            budget.as_ref(),
            history.as_ref(),
            wall.as_ref().map(|(p, _)| p),
            schedule.as_ref(),
            mesh.as_ref(),
        ]
        .contains(&Some(path))
        {
            return Err(format!("use a distinct path for {option}").into());
        }
    }
    if let Some(path) = &budget {
        if inlet.is_none() {
            return Err("--budget-csv requires --inlet".into());
        }
        if [
            history.as_ref(),
            wall.as_ref().map(|(p, _)| p),
            mesh.as_ref(),
            schedule.as_ref(),
        ]
        .contains(&Some(path))
        {
            return Err("use a distinct path for --budget-csv".into());
        }
    }
    if integrated && ramp.is_none() {
        return Err("--integrated-inlet requires --ramp-s".into());
    }
    if ramp.is_some() && inlet.is_none() {
        return Err("--ramp-s requires --inlet".into());
    }
    if inlet.is_some() && momentum == Some(MomentumTransport::Incremental) {
        return Err("--inlet requires centered momentum".into());
    }
    if balanced_inlet
        && (inlet.is_none() || subface_pressure.is_none() || startup == Some(0) || coupled_inlet)
    {
        return Err("--balanced-inlet requires --inlet, positive startup passes and one of --subface-pressure, --adjoint-subfaces, --hydrostatic-subfaces or --moment-subfaces and excludes --coupled-inlet".into());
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
    if subface_viscosity && (subface_pressure.is_none() || !shared_viscosity) {
        return Err(
            "--subface-viscosity requires --shared-viscosity and one of --subface-pressure, --adjoint-subfaces, --hydrostatic-subfaces or --moment-subfaces".into(),
        );
    }
    if let Some(mode) = subface_pressure
        && (!two_way || independent || pressure.unwrap_or(0) == 0)
    {
        let option = mode.flag();
        return Err(format!("{option} requires --two-way and positive --pressure-passes and excludes --independent-advection").into());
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
    // Catch reused paths before creating companion CSVs. Each writer
    // still uses create_new to protect against a concurrent file creation.
    for (flag, path) in [
        ("--pressure-balance-csv", &balance),
        ("--wall-sources-csv", &sources),
    ] {
        if let Some(path) = path
            && path.try_exists()?
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{flag} already exists at {}", path.display()),
            )
            .into());
        }
    }
    let schedule =
        bracket_schedule::Schedule::new(steps, end.unwrap_or(0.0625), schedule.as_deref())?;
    let default = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let offset = offset.unwrap_or([0.; 3]);
    let translation = offset.map(|v| v / n as f64);
    let placement = MeshPlacement {
        translation,
        ..Default::default()
    };
    let source = import_mesh(mesh.as_ref().unwrap_or(&default), placement)?;
    if translation != [0.; 3] {
        println!("translation_m={translation:?} offset_cells={offset:?}");
    }
    let surface = CollisionMesh::new(
        source.vertices,
        source.triangles,
        MeshPolicy::TwoSidedSurface,
    )?;
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3])?;
    let cut = CutCellGeometry::from_closed_mesh(&grid, &surface, limit)?;
    let fluid = MaterialProperties::new(1., 0.001)?;
    let gravity = match gravity {
        Some(value) => {
            println!("gravity_m_s2={value:?}");
            value
        }
        None if inlet.is_some() => [0.; 3],
        None => [1., 0., 0.],
    };
    let mut simulation = VoxelMaterialSimulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity,
            memory_limit: limit,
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
    match (method, strip_depth_m) {
        (WallMethod::Full, _) => {}
        (WallMethod::Planar, _) => {
            simulation.enable_planar_wall_traction()?;
            println!("wall_traction={}", method.label());
        }
        (WallMethod::Averaged, _) => {
            simulation.enable_averaged_wall_traction()?;
            println!("wall_traction={}", method.label());
        }
        (WallMethod::Tapered(_), None) => {
            return Err("--tapered-strips requires --strip-depth-m".into());
        }
        (WallMethod::Tapered(n), Some(d)) => {
            simulation.enable_tapered_edge_wall_strips_to_depth(n, d)?
        }
        (WallMethod::Strips(n), None) => simulation.enable_wall_strips(n)?,
        (WallMethod::EdgeStrips(n), None) => simulation.enable_edge_wall_strips(n)?,
        (WallMethod::Strips(n), Some(d)) => simulation.enable_wall_strips_to_depth(n, d)?,
        (WallMethod::EdgeStrips(split), Some(d)) => {
            if let Some(mask) = core {
                let inside = |pair| mask.core.retain(n, pair);
                if let Some(reduced) = mask.outer {
                    simulation.enable_graded_edge_wall_strips_to_depth_with_minimum(
                        split,
                        reduced,
                        d,
                        mask.first.unwrap_or(1),
                        inside,
                    )?;
                    println!(
                        "wall_strip_reduced_columns={}",
                        simulation.wall_strip_reduced_columns()
                    );
                } else {
                    simulation.enable_selected_edge_wall_strips_to_depth(split, d, inside)?;
                }
                println!(
                    "strip_core={} wall_strip_excluded={}",
                    mask.label(),
                    simulation.wall_strip_excluded()
                );
            } else {
                simulation.enable_edge_wall_strips_to_depth(split, d)?;
            }
        }
    }
    if forcing {
        simulation.enable_wall_strip_forcing()?;
        println!("strip_forcing=true");
    }
    if let Some(n) = method.strip_count() {
        println!(
            "wall_strip_profile_scalars={}",
            simulation.wall_strip_profile_scalars()
        );
        println!(
            "wall_traction={} wall_strips={n} wall_strip_columns={} wall_strip_conflicts={}",
            method.label(),
            simulation.wall_strip_columns(),
            simulation.wall_strip_conflicts()
        );
        if let Some(depth) = strip_depth_m {
            println!("strip_depth_m={depth}");
        }
    }
    if let Some(duration) = ramp {
        if integrated {
            simulation.enable_integrated_inlet_ramp(duration)?;
            println!("inlet_transport=interval-mean");
        } else {
            simulation.enable_inlet_ramp(duration)?;
        }
        println!("inlet_ramp_s={duration:e}");
    }
    let mut device = backend.device_array_bytes(&grid)?;
    if backend.is_cuda() {
        simulation.enable_cuda_bulk(limit)?;
        device += VoxelMaterialSimulation::cuda_viscosity_device_bytes(&grid)?;
    }
    let applied = balance.is_some();
    if applied {
        simulation.enable_applied_pressure_response(Axis::X, || false)?;
    } else if response.is_some() {
        simulation.enable_cut_pressure_response(Axis::X, |w| w.area_vector_m2[0] < 0., || false)?;
    }
    if sources.is_some() {
        simulation.enable_wall_source_audit()?;
    } else if regions.is_some() {
        simulation.enable_wall_strip_audit()?;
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
        Some(bracket_open::OpenRun::new(history.take(), method)?)
    } else {
        None
    };
    let mut history = history.map(|path| History::new(path, method)).transpose()?;
    let mut ledger = budget
        .map(|path| {
            bracket_open::MomentumCsv::new(
                path,
                inlet.ok_or("missing velocity inlet")?,
                ramp,
                method,
                simulation.uses_integrated_inlet_ramp(),
                padding.is_some(),
            )
        })
        .transpose()?;
    let start;
    let state = if let Some(pad) = padding {
        flow = RefinedCutCells::new(simulation, pad, limit)?;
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
            match subface_pressure {
                None => {}
                Some(SubfacePressure::Standard) => {
                    flow.enable_subface_pressure()?;
                    println!("pressure=subface");
                }
                Some(SubfacePressure::MassAdjoint) => {
                    flow.enable_mass_adjoint_subface_pressure()?;
                    println!("pressure=adjoint-subfaces");
                }
                Some(SubfacePressure::Hydrostatic) => {
                    flow.enable_hydrostatic_subface_pressure()?;
                    println!("pressure=hydrostatic-subfaces");
                }
                Some(SubfacePressure::Moment) => {
                    flow.enable_moment_subface_pressure()?;
                    println!("pressure=moment-subfaces");
                }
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
            let dt = schedule.request(count, flow.fine().time())?;
            let before = flow.coarse().open_boundaries();
            let (r, audit) = if ledger.is_some() {
                let (report, audit) = flow.step_with_open_momentum(dt, |_| false)?;
                (report, Some(audit))
            } else {
                (flow.step(dt, |_| false)?, None)
            };
            schedule.check(count, r.coarse.time, r.coarse.dt)?;
            schedule.check(count, r.fine.time, r.fine.dt)?;
            if let (Some(csv), Some(audit)) = (&mut ledger, &audit) {
                csv.record(
                    &r.fine,
                    &audit.balance,
                    before,
                    flow.coarse().open_boundaries(),
                    Some((&flow, audit)),
                )?;
            }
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
                if let Some(transfer) = s.moment_transfer {
                    let [x, y, z] = transfer.impulse_ns;
                    println!(
                        "moment_step={count} returned_work_j={:.17e} moment_impulse_x_ns={x:.17e} \
                         moment_impulse_y_ns={y:.17e} moment_impulse_z_ns={z:.17e} \
                         moment_change_max_m_s={:.17e} staggered_work_j={:.17e} paired_residual_j={:.17e}",
                        transfer.returned_work_j,
                        transfer.change_max_m_s,
                        transfer.staggered_work_j,
                        transfer.paired_residual_j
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
                    Loads::composite(&flow, gravity[0])?,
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
                coarse.audit_periodic(flow.coarse(), gravity[0])?;
            }
        }
        fine.print("child");
        if open.is_none() {
            fine.audit_composite(&flow, gravity[0])?;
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
        let mut energy = viscous
            .map(|path| bracket_viscous::ViscousCsv::new(path, n, offset, method, forcing))
            .transpose()?;
        let mut patches = patch_path
            .map(|path| bracket_patches::PatchCsv::new(path, method, patch_work))
            .transpose()?;
        let mut sources = sources
            .map(|path| bracket_sources::SourceCsv::new(path, n, core, &simulation))
            .transpose()?;
        let mut response = response
            .or(balance)
            .map(|path| {
                bracket_response::ResponseCsv::new(
                    path,
                    n,
                    offset,
                    bracket_response::WallSettings {
                        method,
                        strip_depth_m,
                        forcing,
                        core,
                    },
                    if applied {
                        bracket_response::Target::Balance
                    } else {
                        bracket_response::Target::Upstream(regions)
                    },
                )
            })
            .transpose()?;
        start = Instant::now();
        while simulation.state().time() < schedule.end {
            let dt = schedule.request(count, simulation.state().time())?;
            let r = if let Some(csv) = &mut ledger {
                let before = simulation.state().open_boundaries();
                let (report, balance, loads, watts) = if patch_work {
                    let (report, balance, work) =
                        simulation.step_with_open_wall_work(dt, |_| false)?;
                    (report, balance, work.loads, Some(work.shear_dissipation_w))
                } else if patches.is_some() {
                    let (report, balance, loads) =
                        simulation.step_with_open_wall_loads(dt, |_| false)?;
                    (report, balance, loads, None)
                } else {
                    let (report, balance) = simulation.step_with_open_momentum(dt, |_| false)?;
                    (report, balance, Vec::new(), None)
                };
                schedule.check(count, report.time, report.dt)?;
                if let Some(output) = &mut patches {
                    output.record(&report, cut.walls(), &loads, watts.as_deref())?;
                }
                csv.record(
                    &report,
                    &balance,
                    before,
                    simulation.state().open_boundaries(),
                    None,
                )?;
                report
            } else {
                let report = simulation.step(dt, |_| false)?;
                schedule.check(count, report.time, report.dt)?;
                report
            };
            count += 1;
            if let Some(csv) = &mut energy {
                csv.record(&r)?;
            }
            if let Some(csv) = &mut response {
                csv.record(&r, simulation.state(), simulation.wall_strip_audit())?;
            }
            if let Some(csv) = &mut sources {
                csv.record(&r, &simulation)?;
            }
            coarse.update(r)?;
            if let Some(run) = &mut open {
                run.record(r, r.transport.open_exchange[0], false)?;
            } else if let Some(output) = &mut history {
                output.record(
                    r,
                    Loads::reaction(simulation.state(), None, gravity[0])?,
                    None,
                )?;
            }
        }
        if let Some(csv) = energy {
            csv.finish()?;
        }
        if let Some(csv) = patches {
            let kind = if patch_work { "work" } else { "loads" };
            println!("patch_{kind}_csv_rows={}", csv.finish()?);
        }
        if let Some(csv) = sources {
            println!("wall_sources_csv_rows={}", csv.finish()?);
        }
        if let Some(csv) = response {
            let region_rows = csv.finish()?;
            if applied {
                println!("pressure_balance_csv_rows={count}");
            } else {
                println!("pressure_response_csv_rows={count}");
            }
            if region_rows > 0 {
                println!("wall_regions_csv_rows={region_rows}");
            }
        }
        coarse.print("uniform");
        if open.is_none() {
            coarse.audit_periodic(simulation.state(), gravity[0])?;
        }
        simulation.state()
    };
    println!(
        "accepted_steps={count} time_s={:.9} step_seconds={:.6}",
        state.time(),
        start.elapsed().as_secs_f64()
    );
    if let Some(csv) = ledger {
        csv.finish()?;
        println!("budget_csv_rows={count}");
    }
    if let Some(run) = open {
        run.finish(count)?;
    } else if let Some(mut output) = history {
        output.csv.flush()?;
        println!(
            "history_csv_rows={count} max_force_gap_n={:.9e}",
            output.worst_gap
        );
    }
    finish(state, wall, mesh.is_none().then_some(0.42 + translation[0]))
}

#[cfg(test)]
mod arguments {
    use super::*;

    fn command(args: &str) -> Result<(), Box<dyn Error>> {
        run(args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn invalid_strip_options_are_rejected_before_loading_the_mesh() {
        for args in [
            "uniform --strip-forcing",
            "uniform --strip-forcing --planar-traction",
            "uniform --strip-forcing --averaged-traction",
            "uniform --strip-forcing=true --wall-strips=8",
            "uniform --strip-forcing --wall-strips=8 --strip-forcing",
            "uniform --wall-strips=8 --strip-forcing --momentum=incremental",
            "uniform --wall-strips",
            "uniform --wall-strips=",
            "uniform --wall-strips=1",
            "uniform --wall-strips=33",
            "uniform --wall-strips=8.5",
            "uniform --wall-strips=8 --wall-strips=2",
            "uniform --planar-traction --wall-strips=8",
            "uniform --wall-strips=8 --planar-traction",
            "uniform --averaged-traction --wall-strips=8",
            "uniform --wall-strips=8 --averaged-traction",
            "2 --wall-strips=8",
            "2 --grow=3,0.05 --wall-strips=8",
        ] {
            for option in ["--wall-strips", "--edge-strips"] {
                let args = args.replace("--wall-strips", option);
                let error = command(&format!("cpu-mg 16 {args} missing.obj")).unwrap_err();
                let expected = if args.contains("--strip-forcing") {
                    "--strip-forcing"
                } else {
                    option
                };
                assert!(error.to_string().contains(expected), "{args}: {error}");
            }
        }
    }

    #[test]
    fn invalid_strip_depth_never_opens_an_output() {
        use rheon::voxel_material::VoxelMaterialError;

        let history = std::env::temp_dir().join(format!("rheon-depth-{}.csv", std::process::id()));
        let run_depth = |args: &str| {
            let command = format!("cpu-mg 16 uniform --steps=1 --end-time=.001 {args}");
            let error = run(command
                .split_whitespace()
                .map(str::to_owned)
                .chain([format!("--history-csv={}", history.display())]))
            .unwrap_err();
            assert!(!history.exists(), "{args}");
            error
        };
        for args in [
            "--strip-depth-m=.0125",
            "--tapered-strips=4",
            "--strip-depth-m=.0125 --planar-traction",
            "--strip-depth-m=.0125 --averaged-traction",
            "--wall-strips=4 --strip-depth-m=.0125 --strip-depth-m=.025",
            "--edge-strips=4 --strip-depth-m=",
            "--wall-strips=4 --strip-depth-m=garbage",
            "--edge-strips=4 --strip-depth-m=0",
            "--wall-strips=4 --strip-depth-m=-.001",
            "--edge-strips=4 --strip-depth-m=NaN",
            "--wall-strips=4 --strip-depth-m=inf",
            "--edge-strips=4 --strip-depth-m=1e500",
        ] {
            assert!(
                run_depth(args).to_string().contains("--strip-depth-m"),
                "{args}"
            );
        }
        // At 16 cells per metre even three uncut parent cells span < 1 m.
        let h = 1. / 16.;
        for option in ["--edge-strips", "--wall-strips", "--tapered-strips"] {
            let error = run_depth(&format!("{option}=4 --strip-depth-m=1"));
            assert!(
                matches!(error.downcast_ref::<VoxelMaterialError>(),
                    Some(VoxelMaterialError::InvalidWallStripDepth { max_m })
                        if (2. * h..=3. * h).contains(max_m)),
                "{error}"
            );
        }
    }

    #[test]
    fn wall_strip_metadata_is_only_added_to_strip_exports() {
        let dir = std::env::temp_dir().join(format!("rheon-wall-method-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for method in [
            WallMethod::Full,
            WallMethod::Planar,
            WallMethod::Averaged,
            WallMethod::Strips(8),
            WallMethod::EdgeStrips(8),
            WallMethod::Tapered(8),
        ] {
            let path = dir.join("header.csv");
            let read_header = || {
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::remove_file(&path).unwrap();
                text
            };
            let strips = matches!(
                method,
                WallMethod::Strips(8) | WallMethod::EdgeStrips(8) | WallMethod::Tapered(8)
            );
            let suffix = if strips { ",wall_strips" } else { "" };
            let mut history = History::new(path.clone(), method).unwrap();
            history.csv.flush().unwrap();
            drop(history);
            assert_eq!(
                read_header(),
                format!("{}{suffix}\n", bracket_schedule::HEADER)
            );
            bracket_open::OpenRun::new(Some(path.clone()), method)
                .unwrap()
                .finish(0)
                .unwrap();
            assert_eq!(
                read_header(),
                format!("{}{suffix}\n", bracket_schedule::OPEN)
            );
            bracket_open::MomentumCsv::new(path.clone(), 0.1, Some(0.001), method, true, false)
                .unwrap()
                .finish()
                .unwrap();
            let ledger = read_header();
            assert_eq!(ledger.contains(",wall_strips,"), strips);
            assert_eq!(
                ledger.contains(",averaged,"),
                method == WallMethod::Averaged
            );
            assert_eq!(
                ledger.contains(",planar,"),
                matches!(method, WallMethod::Full | WallMethod::Planar)
            );
            bracket_patches::PatchCsv::new(path.clone(), method, false)
                .unwrap()
                .finish()
                .unwrap();
            assert!(read_header().ends_with(&format!(",shear_z_pa{suffix}\n")));
            bracket_viscous::ViscousCsv::new(path.clone(), 16, [0.; 3], method, false)
                .unwrap()
                .finish()
                .unwrap();
            let extra = if strips {
                ",implicit_damping_j,explicit_correction_j,wall_strips"
            } else {
                ""
            };
            assert!(read_header().ends_with(&format!(",spectral_bound_s_inv{extra}\n")));
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn inlet_ramp_and_momentum_csv_require_compatible_cases_and_unique_outputs() {
        for options in [
            "uniform --ramp-s=1",
            "uniform --inlet=.1 --integrated-inlet",
            "uniform --inlet=.1 --ramp-s=.001 --integrated-inlet --integrated-inlet",
            "uniform --inlet=.1 --ramp-s=0",
            "uniform --inlet=.1 --ramp-s=NaN",
            "uniform --inlet=.1 --ramp-s=.1 --ramp-s=.2",
            "uniform --budget-csv=x",
            "2 --budget-csv=x",
            "2 --inlet=.1 --budget-csv=x --schedule=x",
            "2 --inlet=.1 --budget-csv=x x",
            "uniform --inlet=.1 --budget-csv=",
            "uniform --inlet=.1 --budget-csv=x --budget-csv=y",
            "uniform --inlet=.1 --budget-csv=x --history-csv=x",
            "uniform --inlet=.1 --budget-csv=x --wall-units-csv=x",
            "uniform --inlet=.1 --patch-loads-csv=x",
            "uniform --budget-csv=x --patch-loads-csv=y",
            "2 --inlet=.1 --budget-csv=x --patch-loads-csv=y",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=y --patch-loads-csv=z",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=x",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=y --history-csv=y",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=y --wall-csv=y",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=y --schedule=y",
            "uniform --inlet=.1 --budget-csv=x --patch-loads-csv=y y",
        ] {
            let error = command(&format!("cpu-mg 8 {options}"))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("--ramp-s")
                    || error.contains("--budget-csv")
                    || error.contains("--patch-loads-csv")
                    || error.contains("--integrated-inlet"),
                "{options} {error}"
            );
        }
        for mode in ["", "--integrated-inlet"] {
            command(&format!(
                "cpu-mg 8 uniform --inlet=.1 --ramp-s=.001 --steps=2 --end-time=.002 {mode}"
            ))
            .unwrap();
        }
    }

    #[test]
    fn planar_and_averaged_traction_are_available_on_uniform_and_nested_grids() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("rheon-wall-units-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let wall = dir.join("units.csv");
        for grid in ["uniform", "2"] {
            for flag in ["--planar-traction", "--averaged-traction"] {
                let args = format!("cpu-mg 16 {grid} --steps=1 {flag}");
                run(args
                    .split_whitespace()
                    .map(str::to_owned)
                    .chain([format!("--wall-units-csv={}", wall.display())]))
                .unwrap();
                let text = fs::read_to_string(&wall).unwrap();
                fs::remove_file(&wall).unwrap();
                let mut rows = text.lines();
                let header = rows.next().unwrap();
                let averaged = flag == "--averaged-traction";
                let suffix = if averaged {
                    ",wall_stencil,cut_weight,wall_method"
                } else {
                    ",wall_stencil,cut_weight"
                };
                assert!(header.ends_with(suffix), "{grid} {flag} {header}");
                let fields = header.split(',').count();
                assert!(rows.clone().next().is_some());
                for row in rows {
                    assert_eq!(row.split(',').count(), fields);
                    assert_eq!(row.ends_with(",average"), averaged);
                }
                let error = command(&format!("{args} {flag}")).unwrap_err();
                assert_eq!(error.to_string(), format!("duplicate {flag}"));
            }
        }
        fs::remove_dir(dir).unwrap();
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
    fn adjoint_subfaces_are_exclusive_and_require_shared_pressure_passes() {
        for options in [
            "--pressure-passes=1",
            "--two-way",
            "--two-way --pressure-passes=0",
            "--two-way --pressure-passes=2 --independent-advection",
        ] {
            let args = format!("cpu-mg 16 2 {options} --adjoint-subfaces");
            let error = command(&args).unwrap_err().to_string();
            assert!(
                error.starts_with("--adjoint-subfaces requires"),
                "{args}: {error}"
            );
        }
        for flags in [
            "--subface-pressure --adjoint-subfaces",
            "--adjoint-subfaces --subface-pressure",
        ] {
            let args = format!("cpu-mg 16 2 --two-way --pressure-passes=2 {flags}");
            assert_eq!(
                command(&args).unwrap_err().to_string(),
                "choose only one of --subface-pressure and --adjoint-subfaces"
            );
        }
        let args = "cpu-mg 16 2 --two-way --pressure-passes=2 --adjoint-subfaces";
        let repeated = command(&format!("{args} --adjoint-subfaces")).unwrap_err();
        assert_eq!(repeated.to_string(), "set --adjoint-subfaces once");
        let missing = command(&format!("{args} --subface-viscosity")).unwrap_err();
        assert!(missing.to_string().contains("--shared-viscosity"));
        let incompatible = command(&format!(
            "{args} --inlet=.1 --balanced-inlet --coupled-inlet"
        ))
        .unwrap_err();
        assert!(incompatible.to_string().contains("--balanced-inlet"));
    }

    #[test]
    fn adjoint_subfaces_support_balanced_inlet_and_subface_viscosity() {
        let args = "cpu-mg 16 2 --two-way --pressure-passes=2 --adjoint-subfaces --steps=1 --end-time=.001";
        command(args).unwrap();
        command(&format!(
            "{args} --inlet=.1 --balanced-inlet --shared-viscosity --subface-viscosity"
        ))
        .unwrap();
    }

    #[test]
    fn gravity_requires_one_finite_triple() {
        for value in [
            "",
            "1",
            "1,2",
            "1,2,3,4",
            "1,2,3,",
            "1,,3",
            "x,0,0",
            "NaN,0,0",
            "1,inf,0",
            "1,2,-inf",
            "1,2,1e500",
        ] {
            let args = format!("cpu-mg 8 uniform --gravity-m-s2={value}");
            assert_eq!(
                command(&args).unwrap_err().to_string(),
                "expected --gravity-m-s2=X,Y,Z with finite values",
                "{args}"
            );
        }
        let repeated = "cpu-mg 8 uniform --gravity-m-s2=1,0,0 --gravity-m-s2=0,0,0";
        assert_eq!(
            command(repeated).unwrap_err().to_string(),
            "set --gravity-m-s2 once"
        );
    }

    fn check_exclusive_subfaces(mode: &str, incompatible: &[&str]) {
        for flags in [
            "--pressure-passes=1",
            "--two-way",
            "--two-way --pressure-passes=0",
            "--two-way --pressure-passes=2 --independent-advection",
        ] {
            let args = format!("cpu-mg 16 2 {flags} {mode}");
            let error = command(&args).unwrap_err().to_string();
            assert!(
                error.starts_with(&format!("{mode} requires")),
                "{args}: {error}"
            );
        }
        let args = "cpu-mg 16 2 --two-way --pressure-passes=2";
        for &other in incompatible {
            for flags in [format!("{other} {mode}"), format!("{mode} {other}")] {
                let error = command(&format!("{args} {flags}")).unwrap_err().to_string();
                assert!(
                    error.starts_with("choose only one of")
                        && error.contains(other)
                        && error.contains(mode),
                    "{flags}: {error}"
                );
            }
        }
        let duplicate = format!("{args} {mode} {mode}");
        assert_eq!(
            command(&duplicate).unwrap_err().to_string(),
            format!("set {mode} once")
        );
    }

    #[test]
    fn hydrostatic_subfaces_require_shared_passes_and_one_pressure_method() {
        check_exclusive_subfaces(
            "--hydrostatic-subfaces",
            &["--subface-pressure", "--adjoint-subfaces"],
        );
    }

    #[test]
    fn moment_subfaces_require_shared_passes_and_one_pressure_method() {
        check_exclusive_subfaces(
            "--moment-subfaces",
            &[
                "--subface-pressure",
                "--adjoint-subfaces",
                "--hydrostatic-subfaces",
            ],
        );
    }

    #[test]
    fn moment_subfaces_support_periodic_flow_and_balanced_inlet() {
        let args =
            "cpu-mg 16 2 --two-way --pressure-passes=2 --moment-subfaces --steps=1 --end-time=.001";
        command(args).unwrap();
        command(&format!(
            "{args} --inlet=.1 --balanced-inlet --shared-viscosity --subface-viscosity"
        ))
        .unwrap();
    }

    #[test]
    fn gravity_override_reaches_the_nested_inlet_and_periodic_reaction() {
        let path = std::env::temp_dir().join(format!("rheon-gravity-{}.csv", std::process::id()));
        let measure = |args: &str, output: &str, column: &str| {
            run(args.split_whitespace().map(str::to_owned).chain([
                "--steps=1".into(),
                "--end-time=.001".into(),
                format!("{output}={}", path.display()),
            ]))
            .unwrap();
            let csv = std::fs::read_to_string(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let mut lines = csv.lines();
            let i = lines
                .next()
                .unwrap()
                .split(',')
                .position(|c| c == column)
                .unwrap();
            let value = lines
                .next()
                .unwrap()
                .split(',')
                .nth(i)
                .unwrap()
                .parse::<f64>()
                .unwrap();
            assert!(lines.next().is_none());
            value
        };
        let inlet = "cpu-mg 16 2 --two-way --pressure-passes=2 --hydrostatic-subfaces \
            --inlet=.1 --balanced-inlet --shared-viscosity --subface-viscosity \
            --gravity-m-s2=-.5,-9.81,2e-1";
        let impulse = measure(inlet, "--budget-csv", "gravity_x_ns");
        assert!(impulse < 0. && impulse > -0.0005, "{impulse:e}");
        for grid in ["uniform", "2"] {
            let args = format!("cpu-mg 8 {grid} --gravity-m-s2=0,0,0");
            assert_eq!(measure(&args, "--history-csv", "reaction_x_n"), 0.);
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
