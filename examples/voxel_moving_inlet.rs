//! A water front advances through a moving bracket in a fixed, one-metre cube.
//!
//! ```sh
//! cargo run --release --example voxel_moving_inlet
//! cargo run --release --example voxel_moving_inlet -- --cells 16 --steps 12
//! cargo run --release --example voxel_moving_inlet -- --mesh examples/scenes/cut-octahedron.obj
//! cargo run --release --example voxel_moving_inlet -- --fields bracket-run
//! ```
//!
//! Pass `--scale 0.001 --translate 0.5 0.5 0.5` for a part centred on the
//! origin in millimetres. Leave one cell clear on all sides during motion.
//!
//! Initial water fills x <= 0.5 m, including only the free space around the
//! part. Pure water enters at x = 0. Air can return through the 0 Pa gauge
//! outlet at x = 1. Gravity and surface tension are disabled to isolate
//! interface transport. Motion is prescribed in the world frame.
//!
//! Each CSV row describes one accepted interval. Net inlet and outlet are
//! cumulative volumes of both phases, positive downstream. Net water is
//! the cumulative signed inflow across both ends. The mixed cell percentage
//! counts fluid-bearing voxels with more than 1% and less than 99% water.
//! A voxel average can hide separate pockets of pure water and air. The
//! split control counts apply this test to the individual fluid regions.
//! Sweep diagnostics qualify the moving-volume projection. End diagnostics
//! qualify the projection onto the wall velocity at the accepted pose.
//!
//! `--fields DIR` creates a new directory in an existing, trusted local
//! parent on a filesystem supporting hard links. It includes time zero and
//! every accepted pose. Only consume the directory once `manifest.json`
//! exists. Interrupted runs leave partial files in place and require a fresh
//! directory for a retry.

#[path = "voxel_moving_inlet/fields.rs"]
mod fields;

use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::{MeshPlacement, import_mesh},
    voxel_material::{
        Inflow, MAX_VOXEL_AXIS_CELLS, MaterialPair, MovingCutTank, OpenFace, PressureBackend,
        RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, io::Write, path::PathBuf, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const INLET_M_S: f64 = 0.25;
const MAX_DT_S: f64 = 0.02;
const HELP: &str =
    "voxel_moving_inlet [--cells N] [--steps N] [--mesh PATH] [--scale S] [--translate X Y Z] [--fields DIR]
Defaults to 10 cells/m, 12 accepted intervals, and examples/scenes/cut-bracket.obj.
Use one watertight OBJ, glTF or GLB shell. Export STL as indexed OBJ first.
Position in metres = S * source position + (X, Y, Z). Source axes are preserved.
Keep at least one cell clear of all six sides of [0,1]^3 throughout the motion.
The solid turns at 0.35 rad/s about its centroid along +Y and moves +Z at 0.03 m/s.
Increase --cells for unresolved geometry. The solver budget is 512 MiB.
Use --fields DIR to create a new field archive including time zero.
The parent directory must exist on a filesystem supporting hard links.
CSV goes to stdout. Diagnostics go to stderr.";

struct Case {
    cells: u32,
    steps: usize,
    mesh: PathBuf,
    placement: MeshPlacement,
    fields: Option<PathBuf>,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            cells: 10,
            steps: 12,
            mesh: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj"),
            placement: MeshPlacement::default(),
            fields: None,
        }
    }
}

fn options() -> Result<Option<Case>> {
    let mut case = Case::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(key) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|v| v.into_string().ok())
                .ok_or_else(|| format!("expected a number for {key:?}"))
        };
        match key.to_str() {
            Some("--help" | "-h") => return Ok(None),
            Some("--cells") => case.cells = number()?.parse()?,
            Some("--steps") => case.steps = number()?.parse()?,
            Some("--mesh") => case.mesh = args.next().ok_or("missing --mesh path")?.into(),
            Some("--fields") => {
                case.fields = Some(args.next().ok_or("missing --fields directory")?.into())
            }
            Some("--scale") => case.placement.scale = number()?.parse()?,
            Some("--translate") => {
                for x in &mut case.placement.translation {
                    *x = number()?.parse()?;
                }
            }
            _ => return Err(format!("unknown option {key:?}. Use --help").into()),
        }
    }
    if !(4..=MAX_VOXEL_AXIS_CELLS).contains(&usize::try_from(case.cells)?) || case.steps == 0 {
        return Err(
            format!("use 4 to {MAX_VOXEL_AXIS_CELLS} cells/m and a positive step count").into(),
        );
    }
    Ok(Some(case))
}

fn motion(tank: &MovingCutTank) -> RigidWallVelocity {
    // Re-read the accepted centre, including any time-step reduction.
    RigidWallVelocity {
        pivot_m: tank.state().cut_cell_geometry().unwrap().solid_centroid_m(),
        translation_m_s: [0., 0., 0.03],
        angular_velocity_rad_s: [0., 0.35, 0.],
    }
}

fn initialize(case: &Case) -> Result<MovingCutTank> {
    let imported = import_mesh(&case.mesh, case.placement)?;
    let mesh = CollisionMesh::new(
        imported.vertices,
        imported.triangles,
        MeshPolicy::TwoSidedSurface,
    )?;
    let grid = GridGeometry::at_cell_density([case.cells.into(); 3], case.cells, [0.; 3])?;
    let mut physics = VoxelMaterialPhysics::default();
    let water = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: INLET_M_S,
            inflow: water,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 0.,
                ..water
            },
        }),
    ];
    let config = VoxelMaterialConfig {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-16,
            divergence_limit: 1e-7,
            max_iterations: 2000,
        },
        memory_limit: 512 << 20,
    };
    let air = vec![0.; grid.cell_len()];
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid,
        MaterialPair::water_air(),
        &air,
        config,
        physics,
        PressureBackend::Multigrid,
        &mesh,
    )?;
    tank.initialize_liquid_half_space([1., 0., 0.], 0.5)?;
    tank.initialize_velocity(
        motion(&tank),
        |axis, _| if axis == Axis::X { INLET_M_S } else { 0. },
    )?;
    Ok(tank)
}

#[derive(Default)]
struct Interface {
    water_m3: f64,
    fluid_cells: usize,
    mixed_cells: usize,
    split_controls: usize,
    mixed_split_controls: usize,
}

fn measure(tank: &MovingCutTank) -> Interface {
    let state = tank.state();
    let cut = state.cut_cell_geometry().unwrap();
    let mut totals = Interface::default();
    let mixed = |f: f64| usize::from(f > 0.01 && f < 0.99);
    for (&v, &f) in cut.fluid_volumes().iter().zip(state.liquid_fraction()) {
        if v > 0. {
            totals.water_m3 += v * f;
            totals.fluid_cells += 1;
            totals.mixed_cells += mixed(f);
        }
    }
    // Each parent cell above already includes the volume of its controls.
    for part in tank.fragments() {
        totals.split_controls += 1;
        totals.mixed_split_controls += mixed(part.liquid_fraction);
    }
    totals
}

fn run(case: &Case, mut out: impl Write) -> Result<()> {
    let mut tank = initialize(case)?;
    let initial = measure(&tank);
    let mut archive = case
        .fields
        .as_deref()
        .map(|path| fields::Archive::create(path, &tank, initial.water_m3))
        .transpose()?;
    eprintln!(
        "{}³ cells, x <= 0.5 m initially contains {:.12} m³ of water. Inlet speed {INLET_M_S} m/s.",
        case.cells, initial.water_m3
    );
    writeln!(
        out,
        concat!(
            "step,time_s,dt_s,retries,solid_z_m,net_inlet_m3,net_outlet_m3,net_water_m3,",
            "water_m3,abs_water_error_m3,fluid_cells,mixed_cells_pct,split_cells,",
            "split_controls,mixed_split_controls,peak_abs_pressure_pa,",
            "sweep_iters,sweep_res_l2_m3_s2,sweep_max_div_s_inv,",
            "end_iters,end_res_l2_m3_s2,end_max_div_s_inv"
        )
    )?;
    let (mut inlet, mut outlet, mut net_water) = (0., 0., 0.);
    for step in 1..=case.steps {
        let wall = motion(&tank);
        let r = tank
            .step_up_to(MAX_DT_S, |_| wall, |_| false)
            .map_err(|e| format!("step {step} at {} s failed — {e}", tank.state().time()))?;
        // Use accepted signed transfers including any pressure-end backflow.
        let [entry, exit] = r.transport.open_exchange[0];
        inlet += entry.volume_in_m3.iter().sum::<f64>() - entry.volume_out_m3.iter().sum::<f64>();
        outlet += exit.volume_out_m3.iter().sum::<f64>() - exit.volume_in_m3.iter().sum::<f64>();
        net_water += entry.volume_in_m3[0] - entry.volume_out_m3[0] + exit.volume_in_m3[0]
            - exit.volume_out_m3[0];
        if let Some(archive) = &mut archive {
            archive.sample(
                &tank,
                r.transport.phase_volumes[0],
                [inlet, outlet, net_water],
            )?;
        }
        let f = measure(&tank);
        let peak_pa = tank
            .state()
            .pressure()
            .ok_or("missing accepted pressure")?
            .iter()
            .copied()
            .chain(tank.fragments().filter_map(|part| part.pressure_pa))
            .map(f64::abs)
            .fold(0., f64::max);
        let sweep = r.sweep_projection;
        let end = r.projection;
        writeln!(
            out,
            "{},{:.12},{:.12},{},{:.12},{inlet:.12},{outlet:.12},{net_water:.12},{:.12},{:.4e},{},{:.6},{},{},{},{:.6e},{},{:.4e},{:.4e},{},{:.4e},{:.4e}",
            r.generation,
            r.time,
            r.dt,
            r.retries,
            motion(&tank).pivot_m[2],
            r.transport.phase_volumes[0],
            r.cumulative_phase_errors_m3[0],
            f.fluid_cells,
            100. * f.mixed_cells as f64 / f.fluid_cells as f64,
            r.transport.split_cells,
            f.split_controls,
            f.mixed_split_controls,
            peak_pa,
            sweep.pressure.iterations,
            sweep.pressure.true_residual_l2,
            sweep.actual_divergence_max,
            end.pressure.iterations,
            end.pressure.true_residual_l2,
            end.actual_divergence_max
        )?;
    }
    if let Some(archive) = archive {
        out.flush()?;
        archive.finish(&tank)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match options().and_then(|case| match case {
        Some(c) => run(&c, std::io::stdout().lock()),
        None => Ok(writeln!(std::io::stdout().lock(), "{HELP}")?),
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("voxel_moving_inlet failed — {e}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn bracket_displaces_water_and_passes_inlet_flow() -> Result<()> {
    let mut csv = Vec::new();
    let case = Case::default();
    run(&case, &mut csv)?;
    let csv = std::str::from_utf8(&csv)?;
    let mut lines = csv.lines();
    let fields = lines.next().unwrap().split(',').collect::<Vec<_>>();
    // Two non-overlapping rectangles of the bracket lie upstream of x = 0.5.
    let initial_water = 0.5 - 0.44 * (0.58 * 0.21 + (0.5 - 0.42) * 0.21);
    let mut rows = 0;
    let mut split = false;
    for row in lines {
        let values = row
            .split(',')
            .map(str::parse::<f64>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(fields.len(), values.len());
        assert!(values.iter().all(|v| v.is_finite()));
        let read = |name: &str| values[fields.iter().position(|s| *s == name).unwrap()];
        let t = read("time_s");
        // All injected water stays upstream of the outlet in this short run.
        let through = 0.25 * t; // 1 m² inlet
        assert!(through > 0.);
        for key in ["net_inlet_m3", "net_outlet_m3", "net_water_m3"] {
            assert!((read(key) - through).abs() < 1e-10);
        }
        assert!((read("water_m3") - initial_water - through).abs() < 1e-10);
        assert!((read("solid_z_m") - 0.5 - 0.03 * t).abs() < 1e-10);
        assert!(read("abs_water_error_m3") < 1e-10);
        assert!(read("sweep_max_div_s_inv") < 1e-7 && read("end_max_div_s_inv") < 1e-7);
        assert!(read("peak_abs_pressure_pa") > 0.);
        assert!(read("fluid_cells") < 1000.);
        assert!(read("mixed_cells_pct") > 0. && read("mixed_cells_pct") < 20.);
        split |= read("split_cells") > 0. && read("split_controls") > read("split_cells");
        rows += 1;
    }
    assert_eq!(rows, case.steps);
    assert!(split);
    Ok(())
}

#[test]
fn rejects_a_bracket_without_clearance() {
    use rheon::{CutCellError, voxel_material::VoxelMaterialError};
    let mut case = Case::default();
    case.placement.translation[0] = 0.2;
    let error = initialize(&case)
        .err()
        .expect("part reaches the exterior layer");
    assert!(matches!(
        error.downcast_ref::<VoxelMaterialError>(),
        Some(VoxelMaterialError::MovingGeometry(
            CutCellError::ExteriorClearance
        ))
    ));
}
