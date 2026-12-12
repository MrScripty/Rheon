//! Run a water/air column around a fixed solid in a one-metre cube.
//! voxel_cut_cell cpu-mg|cuda-mg edge steps hydrostatic|collapse [--planar-traction] [--momentum=donor|limited|centered|incremental] [--wall-csv=FILE|--wall-fit-csv=FILE|--wall-units-csv=FILE|--wall-cubic-csv=FILE] [--local] [--cuda-viscosity|--cuda-bulk] [--adaptive[=m3,m/s,N,Nm]] [--until-ms=10] [--dt-ms=2] [mesh.obj|mesh.gltf|mesh.glb]
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    mesh_import::{MeshPlacement, import_mesh},
    voxel_material::{
        AdaptiveCutCells, MaterialPair, MomentumTransport, PressureBackend, TemporalTolerance,
        VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage,
        VoxelMaterialState,
    },
};
use std::{error::Error, path::Path, time::Instant};

#[path = "support/cut_cylinder.rs"]
mod cut_cylinder;
use cut_cylinder::{RADIUS, SIDES, cylinder};

const LIMIT: usize = 1024 << 20;

enum Solver {
    Single(Box<VoxelMaterialSimulation>),
    Controlled(Box<AdaptiveCutCells>),
}
impl Solver {
    fn state(&self) -> &VoxelMaterialState {
        match self {
            Self::Single(s) => s.state(),
            Self::Controlled(s) => s.state(),
        }
    }
    fn allocated_bytes(&self) -> usize {
        match self {
            Self::Single(s) => s.allocated_bytes(),
            Self::Controlled(s) => s.allocated_bytes(),
        }
    }
}

#[path = "support/cut_wall.rs"]
mod cut_wall;
use cut_wall::{WallOutput, export_wall};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let backend = match args.next().as_deref() {
        Some("cpu-mg") => PressureBackend::Multigrid,
        Some("cuda-mg") => PressureBackend::CudaMultigrid,
        _ => return Err("choose cpu-mg or cuda-mg".into()),
    };
    let n: usize = args.next().ok_or("expected even grid edge")?.parse()?;
    let steps: usize = args.next().ok_or("expected step count")?.parse()?;
    if !(8..=128).contains(&n) || !n.is_multiple_of(2) || !(1..=4096).contains(&steps) {
        return Err("use an even grid edge from 8 to 128 and 1 to 4096 steps".into());
    }
    let hydrostatic = match args.next().as_deref() {
        Some("hydrostatic") => true,
        Some("collapse") => false,
        _ => return Err("choose hydrostatic or collapse".into()),
    };
    let mut adaptive = None;
    let mut local = false;
    let mut planar = false;
    let mut momentum_transport = MomentumTransport::DonorCell;
    let mut cuda_viscosity = false;
    let mut cuda_bulk = false;
    let mut path = None;
    let mut wall_csv = None;
    let mut dt = 0.002;
    let mut until = None;
    let seconds = |value: &str| -> Result<f64, Box<dyn Error>> {
        let value = value.parse::<f64>()? * 1e-3;
        if !value.is_normal() || value <= 0.0 {
            return Err("expected a positive finite duration in milliseconds".into());
        }
        Ok(value)
    };
    for argument in args {
        if argument == "--planar-traction" {
            if planar {
                return Err("duplicate --planar-traction".into());
            }
            planar = true;
        } else if let Some(mode) = argument.strip_prefix("--momentum=") {
            momentum_transport = match mode {
                "donor" => MomentumTransport::DonorCell,
                "limited" => MomentumTransport::LimitedLinear,
                "centered" => MomentumTransport::Centered,
                "incremental" => MomentumTransport::Incremental,
                _ => return Err("choose --momentum=donor, limited, centered or incremental".into()),
            };
        } else if let Some((value, mode)) = WallOutput::from_argument(&argument, false) {
            if value.is_empty() || wall_csv.is_some() {
                return Err(
                    "choose one nonempty --wall-csv, --wall-fit-csv, --wall-units-csv or --wall-cubic-csv path"
                        .into(),
                );
            }
            wall_csv = Some((value.to_owned(), mode));
        } else if argument == "--local" {
            local = true;
        } else if argument == "--adaptive" || argument.starts_with("--adaptive=") {
            let values = argument
                .strip_prefix("--adaptive=")
                .unwrap_or("1e-4,0.01,0.1,0.01");
            let mut parts = values.split(',');
            let mut next = || {
                parts
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
                    .ok_or("expected --adaptive=phase_m3,speed_m_s,force_n,torque_nm")
            };
            adaptive = Some(TemporalTolerance {
                phase_m3: next()?,
                speed_m_s: next()?,
                force_n: next()?,
                torque_n_m: next()?,
            });
            if parts.next().is_some() {
                return Err("expected four adaptive tolerances".into());
            }
        } else if argument == "--cuda-bulk" {
            cuda_bulk = true;
            cuda_viscosity = true;
        } else if argument == "--cuda-viscosity" {
            cuda_viscosity = true;
        } else if let Some(value) = argument.strip_prefix("--dt-ms=") {
            dt = seconds(value)?;
        } else if let Some(value) = argument.strip_prefix("--until-ms=") {
            until = Some(seconds(value)?);
        } else if argument.starts_with("--") || path.is_some() {
            return Err(
                "expected --planar-traction, --momentum=donor|limited|centered|incremental, --wall-csv=FILE, --wall-fit-csv=FILE, --wall-units-csv=FILE, --wall-cubic-csv=FILE, --local, --adaptive, --cuda-viscosity, --cuda-bulk, --dt-ms=N, --until-ms=N or one mesh path"
                    .into(),
            );
        } else {
            path = Some(argument);
        }
    }
    if cuda_bulk {
        if momentum_transport == MomentumTransport::LimitedLinear {
            return Err("--cuda-bulk supports donor, centered or incremental momentum".into());
        }
        local |= momentum_transport == MomentumTransport::DonorCell;
    }
    if local && momentum_transport != MomentumTransport::DonorCell {
        return Err("--local requires donor cell momentum".into());
    }
    let mesh = if let Some(file) = &path {
        let mesh = import_mesh(Path::new(file), MeshPlacement::default())?;
        CollisionMesh::new(mesh.vertices, mesh.triangles, MeshPolicy::TwoSidedSurface)?
    } else {
        cylinder()?
    };
    let grid = GridGeometry::new([n as u64; 3], [1.0 / n as f64; 3], [0.0; 3])?;
    let start = Instant::now();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT)?;
    let smallest = cut
        .fluid_volumes()
        .iter()
        .copied()
        .filter(|v| *v > 0.0)
        .fold(f64::INFINITY, f64::min);
    println!(
        "geometry_bytes={} construction_bytes={} setup_s={:.6} solid_m3={:.15} patches={} dry_cells={} minimum_fluid_fraction={:.4e}",
        cut.allocated_bytes(),
        cut.construction_bytes(),
        start.elapsed().as_secs_f64(),
        cut.solid_volume_m3(),
        cut.walls().len(),
        cut.occupied_count(),
        smallest / grid.cell_volume()
    );
    let mut fractions = vec![0.0; grid.cell_len()];
    for (i, f) in fractions.iter_mut().enumerate() {
        let coordinate = if hydrostatic { i / (n * n) } else { i % n };
        *f = f64::from(coordinate < n / 2);
    }
    let pair = MaterialPair::water_air();
    let expected = (path.is_none() && hydrostatic).then(|| {
        // Polygon area times height, with equal displaced volumes of water and air.
        let angle = std::f64::consts::TAU / SIDES as f64;
        let volume = 0.25 * SIDES as f64 * RADIUS.powi(2) * angle.sin();
        9.81 * volume * 0.5 * (pair.liquid().density() + pair.gas().density())
    });
    let config = VoxelMaterialConfig {
        gravity: [0.0, 0.0, -9.81],
        memory_limit: LIMIT,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
    };
    let mut device = backend.device_array_bytes(&grid)?;
    if cuda_viscosity {
        device += VoxelMaterialSimulation::cuda_viscosity_device_bytes(&grid)?;
    }
    let construct = if local {
        VoxelMaterialSimulation::new_with_subcycled_cut_cells
    } else {
        VoxelMaterialSimulation::new_with_cut_cells
    };
    let mut sim = construct(
        grid,
        pair,
        &fractions,
        config,
        VoxelMaterialPhysics {
            momentum_transport,
            ..Default::default()
        },
        backend,
        &cut,
    )?;
    if planar {
        sim.enable_planar_wall_traction()?;
        println!("wall_traction=planar");
    }
    if cuda_bulk {
        sim.enable_cuda_bulk(LIMIT)?;
    } else if cuda_viscosity {
        sim.enable_cuda_viscosity(LIMIT)?;
    }
    let mut sim = if let Some(tolerance) = adaptive {
        println!("adaptive_tolerances={tolerance:?}");
        Solver::Controlled(Box::new(AdaptiveCutCells::new(sim, tolerance)?))
    } else {
        Solver::Single(Box::new(sim))
    };
    println!(
        "backend={backend:?} local={local} cuda_viscosity={cuda_viscosity} cuda_bulk={cuda_bulk} host_array_bytes={} device_array_bytes={device}",
        sim.allocated_bytes()
    );
    let mut initial_mass = None;
    let mut total = 0.0;
    let mut attempts = 0;
    let mut times = [0.0; 4];
    // Decimal millisecond increments can accumulate just below the target.
    // Bound this comparison by the number of additions and always print
    // the actual clock. Avoid another solve for a roundoff-sized remainder.
    let reached =
        |time: f64| until.is_some_and(|end| end - time <= 2.0 * steps as f64 * f64::EPSILON * end);
    for _ in 0..steps {
        let remaining = until.map_or(dt, |end| end - sim.state().time());
        if reached(sim.state().time()) {
            break;
        }
        let start = Instant::now();
        let mut last = start;
        let mut stage = 0;
        let mut observe = |event| {
            let next = match event {
                VoxelMaterialStage::BeforeTransport => 0,
                VoxelMaterialStage::Viscosity => 1,
                VoxelMaterialStage::Gravity => 2,
                VoxelMaterialStage::Projection => 3,
                _ => return false,
            };
            if next != stage {
                let now = Instant::now();
                times[stage] += now.duration_since(last).as_secs_f64();
                last = now;
                stage = next;
            }
            false
        };
        let (r, control) = match &mut sim {
            Solver::Single(s) => (s.step(dt.min(remaining), &mut observe)?, None),
            Solver::Controlled(s) => {
                let report = s.step(dt.min(remaining), &mut observe)?;
                (report.halves[1], Some(report))
            }
        };
        times[stage] += last.elapsed().as_secs_f64();
        let elapsed = start.elapsed().as_secs_f64();
        total += elapsed;
        attempts += control.map_or(r.attempts, |c| c.trials);
        if let Some(c) = control {
            println!(
                "interval_s={:.7e} next_s={:.7e} trials={} rejected={} max_ratio={:.6e} difference_m3={:.6e} difference_m_s={:.6e} difference_n={:.6e} difference_nm={:.6e} estimated_pressure_force_n={:?}",
                c.dt,
                c.suggested_dt,
                c.trials,
                c.rejected_intervals,
                c.difference.maximum_ratio,
                c.difference.phase_m3,
                c.difference.speed_m_s,
                c.difference.force_n,
                c.difference.torque_n_m,
                c.estimated_pressure_load.force_n
            );
        }
        let force = r.solid_load.ok_or("missing load")?.pressure.force_n;
        let speed = [Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .flat_map(|a| sim.state().velocity(a))
            .map(|u| u.abs())
            .fold(0.0_f64, f64::max);
        let initial = initial_mass.get_or_insert(r.phase_masses);
        let drift = [0, 1].map(|d| r.phase_masses[d] - initial[d]);
        println!(
            "step={} attempts={} phase_steps={} momentum_steps={} dt_s={:.5e} seconds={elapsed:.5} iterations={} divergence_s_inv={:.4e} max_component_m_s={speed:.4e} pressure_force_n={force:?} mass_change_kg={drift:?}",
            r.generation,
            r.attempts,
            r.transport.phase_substeps,
            r.transport.momentum_substeps,
            r.dt,
            r.projection.pressure.iterations,
            r.projection.actual_divergence_max
        );
        if let Some(shear) = r.viscosity.cut_wall_shear {
            println!(
                "momentum={momentum_transport:?} wall_mean_pa={:.8e} wall_peak_pa={:.8e} peak_xyz_m={:?}",
                shear.mean_magnitude_pa, shear.peak_magnitude_pa, shear.peak_centroid_m
            );
        }
        if let Some(buoyancy) = expected {
            let error = (force[2] - buoyancy).abs();
            println!("expected_buoyancy_n={buoyancy:.12} error_n={error:.4e}");
            if error > 1e-7 || force[0].abs().max(force[1].abs()) > 1e-7 || speed > 1e-8 {
                return Err("hydrostatic cylinder check failed".into());
            }
        }
    }
    println!(
        "accepted_s={:.10} attempts={attempts} step_seconds={total:.6} transport_s={:.6} viscosity_s={:.6} gravity_s={:.6} projection_and_acceptance_s={:.6}",
        sim.state().time(),
        times[0],
        times[1],
        times[2],
        times[3]
    );
    if until.is_some() && !reached(sim.state().time()) {
        return Err("step budget exhausted before the requested end time".into());
    }
    if let Some((path, mode)) = wall_csv {
        export_wall(sim.state(), Path::new(&path), mode)?;
    }
    Ok(())
}
