//! Ramp and hold drag on a square or diamond in a 2 × 1 × 1 m slip duct.
//! voxel_cut_prism [--fields NEW.csv] [--work NEW.csv] [--aperture|--corner|--wedge] cpu-mg|cuda-mg N STEPS donor|centered square|diamond [shift_x_cells]
//! N is cells per metre in X and Y. Four layers span the periodic Z axis.
//! The first 29 fields match voxel_prism_drag with fractional shifts allowed.
//! Each remaining force pair integrates one eighth of the lateral area.
//! --fields also saves ramp and hold averages for pressure and face velocity.
//! --work saves mean pressure, traction and shear dissipation on each patch.
//! --aperture tests transverse shear on triangular wet sections.
//! --corner includes that treatment and applies the corner rule too.
//! --wedge extends the corner rule to cells with two wall directions.
//! The scheme column carries the selected suffix -aperture, -corner or -wedge.
//! --pressure N square|diamond [shift_x_cells] reads one pressure plane
//! (2*N*N values in Pa, X fastest, separated by whitespace) from stdin.
#[path = "voxel_cut_prism/bands.rs"]
mod bands;
#[path = "support/cut_wall_work.rs"]
mod cut_wall_work;
#[path = "voxel_cut_prism/fields.rs"]
mod fields;
#[path = "voxel_cut_prism/history.rs"]
mod history;
#[path = "voxel_cut_prism/pressure.rs"]
mod pressure;
#[cfg(test)]
#[path = "voxel_cut_prism/pressure_tests.rs"]
mod pressure_tests;
#[cfg(test)]
#[path = "voxel_cut_prism/tests.rs"]
mod tests;
#[path = "voxel_cut_prism/work.rs"]
mod work;

use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation,
    },
};
use std::{error::Error, io::Write, path::PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: usize = 512 << 20;
const PRESSURE: PressureSettings = PressureSettings {
    relative_residual: 1e-10,
    absolute_residual: 1e-12,
    divergence_limit: 1e-7,
    max_iterations: 2000,
};
const SPEED: f64 = 0.25;
const RAMP: f64 = 1. / 16.;
const SIDE: f64 = 0.25;

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Square,
    Diamond,
}
impl Shape {
    fn radius(self) -> f64 {
        match self {
            Self::Square => SIDE / 2.,
            Self::Diamond => SIDE * std::f64::consts::FRAC_1_SQRT_2,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Diamond => "diamond",
        }
    }
}

enum WallRule {
    FullCell,
    Aperture,
    Corner,
    Wedge,
}

struct Case {
    wall: WallRule,
    backend: PressureBackend,
    n: usize,
    steps: usize,
    scheme: MomentumTransport,
    shape: Shape,
    shift: f64,
}

impl Case {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut args = args.peekable();
        let wall = if args.next_if(|s| s == "--aperture").is_some() {
            WallRule::Aperture
        } else if args.next_if(|s| s == "--corner").is_some() {
            WallRule::Corner
        } else if args.next_if(|s| s == "--wedge").is_some() {
            WallRule::Wedge
        } else {
            WallRule::FullCell
        };
        let backend = match args.next().as_deref() {
            Some("cpu-mg") => PressureBackend::Multigrid,
            Some("cuda-mg") => PressureBackend::CudaMultigrid,
            Some("--aperture" | "--corner" | "--wedge") => {
                return Err("choose at most one of --aperture, --corner or --wedge".into());
            }
            _ => return Err("expected cpu-mg or cuda-mg".into()),
        };
        let n: usize = args.next().ok_or("missing voxels per metre")?.parse()?;
        if !(8..=128).contains(&n) || !n.is_multiple_of(8) {
            return Err("expected a multiple of 8 in 8..=128".into());
        }
        let steps: usize = args.next().ok_or("missing step count")?.parse()?;
        if !(2..=65536).contains(&steps) || !steps.is_multiple_of(2) {
            return Err("expected an even step count in 2..=65536".into());
        }
        let scheme = match args.next().as_deref() {
            Some("donor") => MomentumTransport::DonorCell,
            Some("centered") => MomentumTransport::Centered,
            _ => return Err("expected donor or centered".into()),
        };
        let shape = match args.next().as_deref() {
            Some("square") => Shape::Square,
            Some("diamond") => Shape::Diamond,
            _ => return Err("expected square or diamond".into()),
        };
        let shift = args.next().map_or(Ok(0.), |v| v.parse::<f64>())?;
        if args.next().is_some() {
            return Err("unexpected argument after shift_x_cells".into());
        }
        let case = Self {
            wall,
            backend,
            n,
            steps,
            scheme,
            shape,
            shift,
        };
        let margin = shape.radius() + 2. / n as f64;
        if !(margin..=2. - margin).contains(&case.center()) {
            return Err("expected finite shift leaving two cells at each opening".into());
        }
        Ok(case)
    }

    fn center(&self) -> f64 {
        0.75 + self.shift / self.n as f64
    }

    fn scheme_label(&self) -> (&'static str, &'static str) {
        let scheme = if self.scheme == MomentumTransport::Centered {
            "centered"
        } else {
            "donor"
        };
        let suffix = match self.wall {
            WallRule::FullCell => "",
            WallRule::Aperture => "-aperture",
            WallRule::Corner => "-corner",
            WallRule::Wedge => "-wedge",
        };
        (scheme, suffix)
    }

    fn geometry(&self) -> Result<CutCellGeometry> {
        let h = 1. / self.n as f64;
        let n = u64::try_from(self.n)?;
        let grid = GridGeometry::new([2 * n, n, 4], [h, h, 0.25], [0.; 3])?;
        // Counterclockwise footprint as seen from the high Z end.
        let r = self.shape.radius();
        let base = match self.shape {
            Shape::Square => [[-r, -r], [r, -r], [r, r], [-r, r]],
            Shape::Diamond => [[-r, 0.], [0., -r], [r, 0.], [0., r]],
        };
        let vertices = [0., 1.]
            .into_iter()
            .flat_map(|z| base.map(|[x, y]| [self.center() + x, 0.5 + y, z]))
            .collect();
        let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
        for i in 0..4 {
            let j = (i + 1) % 4;
            triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
        }
        let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid)?;
        let cut = CutCellGeometry::from_periodic_prism(&grid, &mesh, Axis::Z, LIMIT)?;
        if (cut.solid_volume_m3() - SIDE.powi(2)).abs() > 1e-11 {
            return Err("incorrect prism volume".into());
        }
        Ok(cut)
    }

    fn simulation(&self, cut: &CutCellGeometry) -> Result<Simulation> {
        let grid = cut.geometry();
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
        let mut sim = Simulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            VoxelMaterialConfig {
                pressure: PRESSURE,
                gravity: [0.; 3],
                memory_limit: LIMIT,
            },
            VoxelMaterialPhysics {
                periodic_axes: [false, false, true],
                open_boundaries: open,
                momentum_transport: self.scheme,
                ..Default::default()
            },
            self.backend,
            cut,
        )?;
        match self.wall {
            WallRule::FullCell => {}
            WallRule::Aperture => sim.enable_prism_aperture_traction()?,
            WallRule::Corner => sim.enable_prism_corner_traction()?,
            WallRule::Wedge => sim.enable_prism_wedge_traction()?,
        }
        sim.enable_integrated_inlet_ramp(RAMP)?;
        Ok(sim)
    }

    fn history(&self) -> Result<Vec<u8>> {
        self.run(None, None)
    }

    fn run(
        &self,
        mut fields: Option<&mut fields::Means>,
        mut work: Option<&mut work::Means>,
    ) -> Result<Vec<u8>> {
        let cut = self.geometry()?;
        let bands = bands::Bands::new(self, &cut)?;
        let mut sim = self.simulation(&cut)?;
        let dt = 2. * RAMP / self.steps as f64;
        let mut clock = 0.;
        let mut csv = Vec::new();
        writeln!(csv, "{}", history::HEADER)?;
        for step in 1..=self.steps {
            let mut stage = None;
            let cancelled = |current| {
                stage = Some(current);
                false
            };
            let trial = if work.is_some() {
                sim.step_with_open_wall_work(dt, cancelled)
                    .map(|(r, b, w)| (r, b, w.loads, Some(w.shear_dissipation_w)))
            } else {
                sim.step_with_open_wall_loads(dt, cancelled)
                    .map(|(r, b, loads)| (r, b, loads, None))
            };
            let (r, b, loads, power) =
                trial.map_err(|e| format!("step {step}, last observed stage {stage:?}, {e:?}"))?;
            if r.dt != dt || r.interval_start != clock || r.time != clock + dt {
                let minimum = 2. * (RAMP * r.viscosity.spectral_bound).ceil();
                return Err(format!(
                    "step {step} changed the requested clock (requested {dt} s, accepted {} s). \
                     Increase STEPS. The viscous limit alone requires at least {minimum} steps.",
                    r.dt
                )
                .into());
            }
            clock = r.time;
            let bins = bands.forces(&loads)?;
            history::check_momentum(&cut, sim.state().velocity(Axis::X), &r, &b)?;
            self.record(&mut csv, step, &r, &b, &bins, bands.min_wet_fraction)?;
            if let Some(means) = fields.as_deref_mut() {
                means.observe(self, step, &sim)?;
            }
            if let Some((means, power)) = work.as_deref_mut().zip(power) {
                means.observe(self, step, &r.viscosity, &loads, &power)?;
            }
        }
        Ok(csv)
    }
}

fn outputs(
    args: &mut std::iter::Peekable<impl Iterator<Item = String>>,
) -> Result<[Option<PathBuf>; 2]> {
    let mut paths = [None, None];
    for (path, flag) in paths.iter_mut().zip(["--fields", "--work"]) {
        if args.next_if(|s| s == flag).is_some() {
            let name = args
                .next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(|| format!("expected a new output file after {flag}"))?;
            let candidate = std::path::absolute(name)?;
            let parent = candidate
                .parent()
                .ok_or("expected an output directory")?
                .canonicalize()?;
            let destination = parent.join(candidate.file_name().ok_or("expected a filename")?);
            if destination.try_exists()? {
                return Err(format!("expected a new file after {flag}").into());
            }
            *path = Some(destination);
        }
    }
    if paths[0].is_some() && paths[0] == paths[1] {
        return Err("expected distinct files for --fields and --work".into());
    }
    Ok(paths)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1).peekable();
    let csv = if args.next_if(|s| s == "--pressure").is_some() {
        let mut geometry = args;
        let n = geometry.next().ok_or("missing voxels per metre")?;
        let setup = ["cpu-mg".into(), n, "2".into(), "centered".into()];
        let case = Case::parse(setup.into_iter().chain(geometry))?;
        pressure::evaluate(&case, std::io::stdin().lock())?
    } else {
        let [fields_path, work_path] = outputs(&mut args)?;
        let case = Case::parse(args)?;
        if fields_path.is_none() && work_path.is_none() {
            case.history()?
        } else {
            let mut fields = fields_path.as_ref().map(|_| fields::Means::new(&case));
            let mut work = work_path.as_ref().map(|_| work::Means::default());
            let csv = case.run(fields.as_mut(), work.as_mut())?;
            let fields_data = fields.as_ref().map(|m| m.csv(&case)).transpose()?;
            let work_data = work.as_ref().map(|m| m.csv(&case)).transpose()?;
            for (path, data) in [fields_path.zip(fields_data), work_path.zip(work_data)]
                .into_iter()
                .flatten()
            {
                std::fs::File::create_new(path)?.write_all(&data)?;
            }
            csv
        }
    };
    let mut out = std::io::stdout().lock();
    out.write_all(&csv)?;
    out.flush()?;
    Ok(())
}
