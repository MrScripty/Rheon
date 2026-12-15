//! Compare nested bracket velocities and loads with a uniform fine grid.
//! voxel_interface_accuracy cpu-mg|cuda-mg FINE_N PASSES [GX [--periodic-slab]]
//! voxel_interface_accuracy cpu-mg|cuda-mg FINE_N PASSES GX --pressure-study STEPS METHOD
//! FINE_N is a multiple of 16 from 32 to 128, PASSES is 1 to 32 and GX
//! is acceleration in m/s² (default zero). The default open comparison
//! uses a 0.1 m/s inlet and three 1 ms steps with a momentum audit.
//! With --periodic-slab, supply GX explicitly to drive flow from rest
//! in a periodic box for eight 2 ms steps. The fine slab spans Y and Z.
//! --pressure-study runs one periodic slab method (cycle, span, matched or slope)
//! alongside the uniform grid for 8, 16, 32 or 64 steps ending at 16 ms.
//! It reports pressure work, impulse and normal velocity errors at the
//! interface. All pressure-study methods use three-cell transport and
//! cubic shear. The open slope comparison retains its original operators.
//! Only matched appends the mass correction work, residual and net impulse.
//! Uniform costs repeat across methods. Wall times exclude setup,
//! snapshots and field comparisons. Agreement between grids alone
//! cannot establish physical accuracy.

use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::import_mesh,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        PressureBackend, RefinedCutCells, RefinedStepReport, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStepReport as Step, WallBlock,
    },
};
use std::{error::Error, io::Write, path::Path, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[path = "voxel_interface_accuracy/pressure.rs"]
mod pressure;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 2048 << 20;
const HEADER: &str = "backend,fine_n,passes,gx_m_s2,mode,step,time_s,dt_s,uniform_pressure_x_n,uniform_viscous_x_n,uniform_drag_x_n,pressure_x_n,viscous_x_n,drag_x_n,interior_faces,interior_volume_m3,interior_rms_m_s,interior_max_m_s,interface_faces,interface_area_m2,interface_rms_m_s,interface_max_m_s,uniform_step_s,nested_step_s";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Study {
    Open,
    PeriodicSlab,
}

impl Study {
    fn schedule(self) -> (usize, f64) {
        match self {
            Self::Open => (3, 0.001),
            Self::PeriodicSlab => (8, 0.002),
        }
    }

    fn methods(self) -> [&'static str; 3] {
        match self {
            Self::Open => ["slope", "split", "moment"],
            Self::PeriodicSlab => ["zero-mean", "cubic", "cycle"],
        }
    }

    fn refine(
        self,
        parent: Simulation,
        padding: usize,
        passes: u8,
        mode: &str,
    ) -> Result<RefinedCutCells> {
        let mut flow = match self {
            Self::Open => RefinedCutCells::new(parent, padding, LIMIT)?,
            Self::PeriodicSlab => {
                RefinedCutCells::new_periodic_cut_slab(parent, Axis::X, padding, LIMIT)?
            }
        };
        flow.enable_two_way_with_pressure_passes(2, 2, passes);
        match mode {
            "slope" => flow.enable_subface_pressure()?,
            "split" => flow.enable_hydrostatic_subface_pressure()?,
            "moment" => flow.enable_moment_subface_pressure()?,
            "span" => flow.enable_full_span_subface_pressure()?,
            "matched" => flow.enable_matched_subface_pressure()?,
            "zero-mean" | "cubic" | "cycle" => flow.enable_zero_mean_subface_pressure()?,
            _ => unreachable!(),
        }
        flow.enable_viscous_coupling()?;
        let cycle =
            self == Self::PeriodicSlab && matches!(mode, "cycle" | "span" | "matched" | "slope");
        if mode == "cubic" || cycle {
            flow.enable_cubic_interface_shear()?;
        }
        if cycle {
            flow.enable_cycle_interface_advection()?;
        }
        if self == Self::Open {
            flow.initialize_coupled_inlet(|_| false)?;
        }
        Ok(flow)
    }
}

fn bracket() -> Result<CollisionMesh> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let source = import_mesh(&path, Default::default())?;
    Ok(CollisionMesh::new(
        source.vertices,
        source.triangles,
        MeshPolicy::TwoSidedSurface,
    )?)
}

fn geometry(mesh: &CollisionMesh, n: usize) -> Result<CutCellGeometry> {
    let grid = GridGeometry::new([n as u64; 3], [1. / n as f64; 3], [0.; 3])?;
    Ok(CutCellGeometry::from_closed_mesh(&grid, mesh, LIMIT)?)
}

fn inlet() -> OpenBoundaries {
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    open
}

// Match voxel_wall_refinement with the default wall model.
fn simulation(
    cut: &CutCellGeometry,
    backend: PressureBackend,
    gx: f64,
    study: Study,
) -> Result<Simulation> {
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(1., 0.001)?;
    let mut flow = Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [gx, 0., 0.],
            memory_limit: LIMIT,
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
        },
        VoxelMaterialPhysics {
            periodic_axes: [study == Study::PeriodicSlab; 3],
            open_boundaries: match study {
                Study::Open => inlet(),
                Study::PeriodicSlab => OpenBoundaries::default(),
            },
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
        cut,
    )?;
    if backend.is_cuda() {
        flow.enable_cuda_bulk(LIMIT)?;
    }
    Ok(flow)
}

fn check_clock(report: &Step, step: usize, dt: f64) -> Result<()> {
    // Only repeated addition of the accepted durations may round differently.
    let time = step as f64 * dt;
    if report.generation != step as u64
        || report.dt != dt
        || !report.time.is_finite()
        || (report.time - time).abs() > step as f64 * f64::EPSILON * time
    {
        return Err(format!(
            "step {step} expected dt={dt} s, time={time} s, got dt={}, time={}",
            report.dt, report.time
        )
        .into());
    }
    Ok(())
}

fn loads(report: &Step, step: usize, dt: f64) -> Result<[f64; 3]> {
    check_clock(report, step, dt)?;
    let load = report.solid_load.as_ref().ok_or("missing bracket load")?;
    let p = load.pressure.force_n[0];
    let v = load.viscosity.force_n[0];
    if !(p + v).is_finite() {
        return Err("nonfinite bracket force".into());
    }
    Ok([p, v, p + v])
}

struct Snapshot<V = Vec<f64>> {
    velocity: [V; 3],
    loads: [f64; 3],
    elapsed_s: f64,
}

// Release the uniform workspaces before constructing any nested solver.
fn reference(mut flow: Simulation, study: Study) -> Result<Vec<Snapshot>> {
    let (steps, dt) = study.schedule();
    let mut frames = Vec::with_capacity(steps);
    for step in 1..=steps {
        let start = Instant::now();
        let report = match study {
            Study::Open => flow.step_with_open_momentum(dt, |_| false)?.0,
            Study::PeriodicSlab => flow.step(dt, |_| false)?,
        };
        let elapsed_s = start.elapsed().as_secs_f64();
        frames.push(Snapshot {
            velocity: AXES.map(|a| flow.state().velocity(a).to_vec()),
            loads: loads(&report, step, dt)?,
            elapsed_s,
        });
    }
    Ok(frames)
}

#[derive(Default)]
struct Sum {
    value: f64,
    lost: f64,
}
impl Sum {
    fn add(&mut self, term: f64) {
        let y = term - self.lost;
        let next = self.value + y;
        self.lost = (next - self.value) - y;
        self.value = next;
    }
}

#[derive(Default)]
struct Norm {
    faces: usize,
    weight: Sum,
    square: Sum,
    peak: f64,
}

impl Norm {
    fn add(&mut self, weight: f64, difference: f64) {
        self.faces += 1;
        self.weight.add(weight);
        self.square.add(weight * difference * difference);
        self.peak = self.peak.max(difference.abs());
    }

    fn rms(&self) -> Result<f64> {
        let rms = (self.square.value / self.weight.value).sqrt();
        if !rms.is_finite() || self.weight.value <= 0. {
            return Err("empty or nonfinite velocity comparison".into());
        }
        Ok(rms)
    }
}

// Every child MAC sample coincides with a uniform MAC sample. Coarse
// bounds are in parent cells, so the index shift is twice the lower bound.
fn compare(
    uniform: &CutCellGeometry,
    reference: &[impl AsRef<[f64]>; 3],
    block: WallBlock,
    child: &CutCellGeometry,
    velocity: [&[f64]; 3],
    periodic: [bool; 3],
) -> Result<(Norm, Norm)> {
    let full = uniform.geometry();
    let grid = child.geometry();
    let shift = block.lower().map(|p| 2 * p);
    let origin = std::array::from_fn(|d| full.origin()[d] + shift[d] as f64 * full.spacing()[d]);
    if grid.spacing() != full.spacing()
        || grid.origin() != origin
        || grid.counts() != block.fine_counts()
    {
        return Err("child does not coincide with the uniform fine grid".into());
    }
    let mut interior = Norm::default();
    let mut interface = Norm::default();
    for (d, axis) in AXES.into_iter().enumerate() {
        let [nx, ny, _] = grid.face_counts(axis);
        let area = grid.cell_volume() / grid.spacing()[d];
        for (i, &a) in child.open_areas(axis).iter().enumerate() {
            let q = [i % nx, i / nx % ny, i / (nx * ny)];
            let p = std::array::from_fn(|t| q[t] + shift[t]);
            // Only the low sample of a periodic seam owns the shared
            // velocity. Both physical open or wall ends are excluded.
            if (p[d] == 0 && !periodic[d]) || p[d] == full.counts()[d] {
                continue;
            }
            let j = full
                .face_index(axis, p)
                .ok_or("face outside uniform grid")?;
            let other = uniform.open_areas(axis)[j];
            if (a == 0.) != (other == 0.) || (a - other).abs() > 1e-10 * area {
                return Err(format!("mismatched aperture on {axis:?} at {p:?}").into());
            }
            if a == 0. {
                continue;
            }
            let delta = velocity[d][i] - reference[d].as_ref()[j];
            if !periodic[d] && (q[d] == 0 || q[d] == grid.counts()[d]) {
                interface.add(a, delta);
            } else {
                let mut left = q;
                left[d] = if q[d] == 0 {
                    grid.counts()[d] - 1
                } else {
                    q[d] - 1
                };
                let l = grid.cell_index(left).ok_or("missing left cell")?;
                let r = grid.cell_index(q).ok_or("missing right cell")?;
                let wet = child.fluid_volumes();
                interior.add(0.5 * (wet[l] + wet[r]), delta);
            }
        }
    }
    Ok((interior, interface))
}

#[derive(Clone, Copy)]
struct Case<'a> {
    backend: &'a str,
    n: usize,
    passes: u8,
    gx: f64,
}

impl Case<'_> {
    fn solver(self) -> Result<PressureBackend> {
        let Self {
            backend,
            n,
            passes,
            gx,
        } = self;
        let solver = match backend {
            "cpu-mg" => PressureBackend::Multigrid,
            "cuda-mg" => PressureBackend::CudaMultigrid,
            _ => return Err("expected cpu-mg or cuda-mg".into()),
        };
        if !(32..=128).contains(&n) || !n.is_multiple_of(16) {
            return Err("FINE_N must be a multiple of 16 from 32 to 128".into());
        }
        if !(1..=32).contains(&passes) || !gx.is_finite() {
            return Err("expected 1 to 32 passes and finite GX in m/s²".into());
        }

        Ok(solver)
    }
}

// The pressure study appends diagnostics to the same measured fields.
// Borrow live reference velocities there and saved snapshots elsewhere.
struct Interval<'a> {
    case: Case<'a>,
    mode: &'a str,
    step: usize,
    dt: f64,
    nested_s: f64,
}

impl Interval<'_> {
    fn write_fields(
        self,
        uniform: &CutCellGeometry,
        frame: &Snapshot<impl AsRef<[f64]>>,
        flow: &RefinedCutCells,
        report: &RefinedStepReport,
        out: &mut impl Write,
    ) -> Result<()> {
        let Self {
            case:
                Case {
                    backend,
                    n,
                    passes,
                    gx,
                },
            mode,
            step,
            dt,
            nested_s,
        } = self;
        let fine = flow.fine();
        check_clock(&report.coarse, step, dt)?;
        let [p, v, drag] = loads(&report.fine, step, dt)?;
        let [up, uv, ud] = frame.loads;
        let (inner, boundary) = compare(
            uniform,
            &frame.velocity,
            flow.block(),
            fine.cut_cell_geometry().ok_or("missing fine bracket")?,
            AXES.map(|a| fine.velocity(a)),
            fine.periodic_axes(),
        )?;
        write!(
            out,
            "{backend},{n},{passes},{gx:.17e},{mode},{step},{:.17e},{dt:.17e},\
                 {up:.17e},{uv:.17e},{ud:.17e},{p:.17e},{v:.17e},{drag:.17e},\
                 {},{:.17e},{:.17e},{:.17e},{},{:.17e},{:.17e},{:.17e},{:.9e},{nested_s:.9e}",
            report.fine.time,
            inner.faces,
            inner.weight.value,
            inner.rms()?,
            inner.peak,
            boundary.faces,
            boundary.weight.value,
            boundary.rms()?,
            boundary.peak,
            frame.elapsed_s
        )?;
        Ok(())
    }
}

fn study(case: Case<'_>, kind: Study, mut out: impl Write) -> Result<()> {
    let solver = case.solver()?;
    let Case { n, passes, gx, .. } = case;
    let mesh = bracket()?;
    let uniform = geometry(&mesh, n)?;
    let frames = reference(simulation(&uniform, solver, gx, kind)?, kind)?;
    let coarse = geometry(&mesh, n / 2)?;
    let (_, dt) = kind.schedule();
    writeln!(out, "{HEADER}")?;
    for mode in kind.methods() {
        let parent = simulation(&coarse, solver, gx, kind)?;
        let mut flow = kind.refine(parent, n / 16, passes, mode)?;
        for (i, frame) in frames.iter().enumerate() {
            let start = Instant::now();
            let report = match kind {
                Study::Open => flow.step_with_open_momentum(dt, |_| false)?.0,
                Study::PeriodicSlab => flow.step(dt, |_| false)?,
            };
            let nested_s = start.elapsed().as_secs_f64();
            let step = i + 1;

            Interval {
                case,
                mode,
                step,
                dt,
                nested_s,
            }
            .write_fields(&uniform, frame, &flow, &report, &mut out)?;
            writeln!(out)?;
        }
    }
    Ok(())
}

fn run(args: &[String], out: impl Write) -> Result<()> {
    let [backend, n, passes, options @ ..] = args else {
        return Err("expected cpu-mg|cuda-mg FINE_N PASSES [GX [--periodic-slab | --pressure-study STEPS METHOD]]".into());
    };
    let case = Case {
        backend,
        n: n.parse()?,
        passes: passes.parse()?,
        gx: options
            .first()
            .map(|s| s.parse())
            .transpose()?
            .unwrap_or(0.),
    };
    match options {
        [] | [_] => study(case, Study::Open, out),
        [_, flag] if flag == "--periodic-slab" => study(case, Study::PeriodicSlab, out),
        [_, flag, steps, method] if flag == "--pressure-study" => {
            pressure::run(case, steps.parse()?, method, out)
        }
        _ => Err("expected [GX [--periodic-slab | --pressure-study STEPS METHOD]]".into()),
    }
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    run(&args, std::io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_cut_masses_and_interface_areas_exclude_blocked_and_physical_faces() -> Result<()> {
        let mesh = bracket()?;
        let full = geometry(&mesh, 32)?;
        // Three parent cells of padding span both X and Y, leaving only
        // two artificial Z planes at uniform indices 2 and 30.
        let block = WallBlock::around(&geometry(&mesh, 16)?, 3)?;
        let h = 1. / 32.;
        let grid = GridGeometry::new([32, 32, 28], [h; 3], [0., 0., 2. * h])?;
        let child = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT)?;
        let mut reference = AXES.map(|axis| vec![0.; full.geometry().face_len(axis)]);
        let zeros = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
        for (d, p, speed) in [
            (0, [6, 12, 12], 2.),    // full aperture, wet neighbours 1 and 0.72
            (2, [6, 11, 12], -0.25), // partial aperture, both neighbours 0.72
            (2, [7, 12, 30], -3.),   // interface
            (0, [7, 12, 12], 99.),   // solid
            (1, [7, 0, 12], 99.),    // physical
        ] {
            reference[d][full.geometry().face_index(AXES[d], p).unwrap()] = speed;
        }
        let (inner, boundary) = compare(
            &full,
            &reference,
            block,
            &child,
            zeros.each_ref().map(Vec::as_slice),
            [false; 3],
        )?;
        assert_eq!(boundary.faces, 2 * 32 * 32);
        assert_eq!(boundary.weight.value, 2.);
        assert_eq!(boundary.peak, 3.);
        assert!((boundary.rms()? - 3. / 2048_f64.sqrt()).abs() < 1e-14);
        assert_eq!(inner.peak, 2.);
        let square = (0.86 * 4. + 0.72 / 16.) * h.powi(3);
        assert!((inner.rms()?.powi(2) * inner.weight.value - square).abs() < 1e-14);

        // Both transverse seams are entirely in full cells. Each adds
        // one plane of complete dual volumes. Poison the duplicate high
        // sample so counting it in place of the low sample also fails.
        for (axis, d, p, speed) in [
            (Axis::X, 0, [0, 7, 12], -1.5),
            (Axis::Y, 1, [7, 32, 12], -999.),
        ] {
            reference[d][full.geometry().face_index(axis, p).unwrap()] = speed;
        }
        let (wrapped, ends) = compare(
            &full,
            &reference,
            block,
            &child,
            zeros.each_ref().map(Vec::as_slice),
            [true, true, false],
        )?;
        assert_eq!(ends.faces, boundary.faces);
        assert_eq!(ends.weight.value, boundary.weight.value);
        assert_eq!(ends.rms()?, boundary.rms()?);
        let seams = 2 * 32 * 28;
        assert_eq!(wrapped.faces, inner.faces + seams);
        let volume = inner.weight.value + seams as f64 * h.powi(3);
        assert!((wrapped.weight.value - volume).abs() < 1e-14);
        assert_eq!(wrapped.peak, 99.);
        let expected = square + (99. * 99. + 1.5 * 1.5) * h.powi(3);
        assert!((wrapped.square.value - expected).abs() < 1e-14);
        Ok(())
    }

    #[test]
    fn periodic_slab_compares_three_methods_on_one_clock() -> Result<()> {
        let args = ["cpu-mg", "32", "2", "1", "--periodic-slab"].map(str::to_owned);
        let mut out = Vec::new();
        run(&args, &mut out)?;
        let mut lines = std::str::from_utf8(&out)?.lines();
        assert_eq!(lines.next(), Some(HEADER));
        let mut uniform = Vec::new();
        for mode in ["zero-mean", "cubic", "cycle"] {
            for i in 0..8 {
                let row: Vec<_> = lines.next().unwrap().split(',').collect();
                assert_eq!(row.len(), HEADER.split(',').count());
                assert_eq!(row[4], mode);
                assert_eq!(row[5].parse::<usize>()?, i + 1);
                assert!((row[6].parse::<f64>()? - (i + 1) as f64 * 0.002).abs() < 1e-16);
                assert_eq!(row[7].parse::<f64>()?, 0.002);
                assert_eq!(row[18].parse::<usize>()?, 2 * 32 * 32);
                assert!((row[19].parse::<f64>()? - 2.).abs() < 1e-14);
                let reference = [row[8], row[9], row[10], row[22]];
                if mode == "zero-mean" {
                    uniform.push(reference);
                } else {
                    assert_eq!(reference, uniform[i]);
                }
                assert!(row[10].parse::<f64>()?.abs() > 0.);
                assert!(row[13].parse::<f64>()?.abs() > 0.);
            }
        }
        assert!(lines.next().is_none());
        Ok(())
    }

    #[test]
    fn invalid_comparisons_write_no_header() {
        let mut out = Vec::new();
        for (n, passes, gx) in [
            (16, 2, 0.),
            (40, 2, 0.),
            (144, 2, 0.),
            (32, 0, 0.),
            (32, 33, 0.),
            (32, 2, f64::NAN),
        ] {
            let case = Case {
                backend: "cpu-mg",
                n,
                passes,
                gx,
            };
            assert!(study(case, Study::Open, &mut out).is_err());
        }
        for suffix in [
            "--periodic-slab",
            "1 --periodic",
            "1 --periodic-slab extra",
            "NaN --periodic-slab",
        ] {
            let args = format!("cpu-mg 32 2 {suffix}")
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert!(run(&args, &mut out).is_err());
        }
        assert!(out.is_empty());
    }
}
