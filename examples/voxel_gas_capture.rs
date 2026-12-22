//! Gas from an initially submerged pocket rising toward an inverted cup.
//! Run with `cargo run --release --example voxel_gas_capture -- sphere 24 20`
//! for 2 s. The optional last argument writes frame pairs of X-fast
//! little-endian f64 fields (water or -1 in solids, then tagged gas).
//! Place `--interface-substeps` before the shape to allow full film export.
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidMask,
    voxel_material::{
        GeometricTank, MaterialPair, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation,
        sphere_fractions,
    },
};
use std::io::{BufWriter, Write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CHARGE: f64 = 228. / (12. * 12. * 12.);
const LIMIT: usize = 1 << 30;
const NO_TAG: [[f64; 2]; 3] = [[0.; 2]; 3];

#[derive(Clone, Copy)]
enum Shape {
    Stepped,
    Sphere,
}

struct Scene {
    scale: usize,
    shape: Shape,
    tension: f64,
}

// Subdivide the original Lab voxels exactly to keep the cup geometry
// fixed. Only the submerged pocket changes between the two controls.
struct Cell {
    y: usize,
    r2: f64,
}

impl Cell {
    fn solid(&self) -> bool {
        (11..=15).contains(&self.y) && self.r2 < 36. && (self.y == 15 || self.r2 >= 25.)
    }

    fn inside(&self) -> bool {
        (11..15).contains(&self.y) && self.r2 < 25.
    }
}

impl Scene {
    fn cell(&self, id: usize) -> Cell {
        let m = self.scale;
        let x = (id % (18 * m) / m) as f64 - 8.5;
        let z = (id / (18 * 22 * m * m * m)) as f64 - 8.5;
        Cell {
            y: id / (18 * m) % (22 * m) / m,
            r2: x * x + z * z,
        }
    }

    fn build(&self, substeps: bool) -> Result<GeometricTank> {
        let m = self.scale;
        let grid = GridGeometry::at_cell_density(
            [18, 22, 18].map(|n| (n * m) as u64),
            (12 * m) as u32,
            [0.; 3],
        )?;
        let mut charge = match self.shape {
            Shape::Stepped => (0..grid.cell_len())
                .map(|id| {
                    let c = self.cell(id);
                    f64::from(c.r2 + (c.y as f64 - 5.).powi(2) <= 3.7_f64.powi(2))
                })
                .collect(),
            Shape::Sphere => sphere_fractions(
                &grid,
                [0.75, 5.5 / 12., 0.75],
                (3. * 228. / (4. * std::f64::consts::PI * 12_f64.powi(3))).cbrt(),
                LIMIT,
            )?,
        };
        let mut dry = Vec::new();
        let mut water = Vec::with_capacity(charge.len());
        for (id, t) in charge.iter_mut().enumerate() {
            let c = self.cell(id);
            if c.solid() {
                dry.push([
                    id % (18 * m),
                    id / (18 * m) % (22 * m),
                    id / (18 * 22 * m * m),
                ]);
            }
            let f = if c.solid() || c.y >= 18 { 0. } else { 1. - *t };
            water.push(f);
            // Tag the full representable gas complement below the rim.
            *t = if c.y < 11 { 1. - f } else { 0. };
        }
        if dry.len() != 240 * m.pow(3)
            || (grid.cell_volume() * charge.iter().sum::<f64>() - CHARGE).abs() > 1e-12
        {
            return Err("unexpected initial geometry".into());
        }
        let mask = SolidMask::from_cells(&grid, dry)?;
        let sim = VoxelMaterialSimulation::new_with_solid_mask(
            grid,
            MaterialPair::water_air(),
            &water,
            VoxelMaterialConfig {
                pressure: PressureSettings {
                    relative_residual: 1e-9,
                    absolute_residual: 1e-14,
                    divergence_limit: 1e-6,
                    max_iterations: 1600,
                },
                memory_limit: LIMIT,
                gravity: [0., -9.81, 0.],
            },
            VoxelMaterialPhysics {
                surface_tension_n_m: self.tension,
                ..Default::default()
            },
            PressureBackend::Multigrid,
            &mask,
        )?;
        let mut tank = if substeps {
            GeometricTank::with_interface_substeps(sim)?
        } else {
            GeometricTank::new(sim)?
        };
        tank.enable_gas_tag(&charge, NO_TAG)?;
        Ok(tank)
    }
}

#[derive(Default)]
struct Checks {
    divergence: f64,
    courant: f64,
    phase_error: f64,
    tag_error: f64,
    retries: usize,
}

impl Checks {
    fn advance(&mut self, run: &mut GeometricTank, time: f64, cap: f64) -> Result<()> {
        while time - run.state().time() > 1e-13 {
            let s = run.state();
            let speed = [Axis::X, Axis::Y, Axis::Z]
                .map(|a| s.velocity(a).iter().fold(0f64, |m, u| m.max(u.abs())))
                .iter()
                .sum::<f64>();
            let mut dt = (time - s.time())
                .min(0.02 / cap)
                .min(0.42 * s.geometry().spacing()[0] / speed / cap);
            let step = loop {
                match run.step(dt, |_| false) {
                    Ok(step) => break step,
                    Err(Error::Courant { .. } | Error::ViscousStability { .. }) if dt > 1e-8 => {
                        self.retries += 1;
                        dt *= 0.5;
                    }
                    Err(err) => return Err(err.into()),
                }
            };
            self.retries += step.attempts - 1;
            let transport = step.transport;
            self.divergence = self.divergence.max(step.projection.actual_divergence_max);
            self.courant = self
                .courant
                .max(transport.volume_courant.max(transport.mass_courant));
            for (actual, base) in transport.phase_volumes.into_iter().zip([5364., 1524.]) {
                self.phase_error = self.phase_error.max((actual - base / 12_f64.powi(3)).abs());
            }
            let tag = run.gas_tag_report().ok_or("missing label")?;
            self.tag_error = self.tag_error.max((tag.volume_m3 - CHARGE).abs());
            if self.divergence > 1e-6
                || self.courant > 0.5
                || self.phase_error > 1e-11
                || self.tag_error > 1e-11
                || tag.balance_error_m3 > tag.budget_m3
                || tag.volume_in_m3 != NO_TAG
                || tag.volume_out_m3 != NO_TAG
            {
                return Err("conservation or stability check failed".into());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Inventory {
    below: f64,
    inside: f64,
    outside: f64,
    above: f64,
    all_inside: f64,
    overlap: f64,
    mixed: usize,
}

fn sample(
    scene: &Scene,
    run: &GeometricTank,
    mut output: Option<&mut BufWriter<std::fs::File>>,
) -> Result<Inventory> {
    let tag = run.tagged_gas_fraction().ok_or("missing label")?;
    let mut v = Inventory::default();
    let dv = run.state().geometry().cell_volume();
    for (i, (&f, &t)) in run.state().liquid_fraction().iter().zip(tag).enumerate() {
        let c = scene.cell(i);
        if let Some(out) = &mut output {
            out.write_all(&if c.solid() { -1f64 } else { f }.to_le_bytes())?;
        }
        if c.solid() {
            if f != 0. || t != 0. {
                return Err("phase in solid".into());
            }
            continue;
        }
        if !(0.0..=1. - f).contains(&t) {
            return Err("unbounded label".into());
        }
        v.mixed += usize::from(f > 0.01 && f < 0.99);
        v.overlap += dv * t.min(1. - f - t);
        if c.y < 11 {
            v.below += dv * t;
        } else if c.inside() {
            v.inside += dv * t;
            v.all_inside += dv * (1. - f);
        } else if c.y < 16 {
            v.outside += dv * t;
        } else {
            v.above += dv * t;
        }
    }
    if (v.below + v.inside + v.outside + v.above - CHARGE).abs() > 1e-11 {
        return Err("label partition does not close".into());
    }
    if let Some(out) = output {
        for t in tag {
            out.write_all(&t.to_le_bytes())?;
        }
        out.flush()?;
    }
    Ok(v)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let substeps = args
        .first()
        .is_some_and(|arg| arg == "--interface-substeps");
    let [shape, density, end, optional @ ..] = &args[usize::from(substeps)..] else {
        return Err("usage: voxel_gas_capture [--interface-substeps] stepped|sphere cells/m tenths [step divisor] [surface tension N/m] [new field file]".into());
    };
    let shape = match shape.as_str() {
        "stepped" => Shape::Stepped,
        "sphere" => Shape::Sphere,
        _ => return Err("expected stepped or sphere".into()),
    };
    let density: usize = density.parse()?;
    let end: u32 = end.parse()?;
    let cap: u32 = optional.first().map_or(Ok(1), |s| s.parse())?;
    let tension: f64 = optional.get(1).map_or(Ok(0.), |s| s.parse())?;
    if ![12, 24, 36, 48].contains(&density)
        || !(1..=100).contains(&end)
        || ![1, 2, 4].contains(&cap)
        || ![0., 0.072].contains(&tension)
        || optional.len() > 3
    {
        return Err(
            "use 12/24/36/48 cells/m, 1..100 tenths, divisor 1/2/4, tension 0 or 0.072".into(),
        );
    }
    let scene = Scene {
        scale: density / 12,
        shape,
        tension,
    };
    let mut run = scene.build(substeps)?;
    let mut output = optional
        .get(2)
        .map(std::fs::File::create_new)
        .transpose()?
        .map(BufWriter::new);
    let mut checks = Checks::default();
    let mut csv = std::io::stdout().lock();
    writeln!(
        csv,
        "s,steps,retries,below_m3,inside_m3,outside_m3,above_m3,all_inside_m3,overlap_m3,mixed_share,max_phase_err_m3,max_tag_err_m3,max_div,max_c"
    )?;
    for tick in 0..=end {
        let t = f64::from(tick) / 10.;
        checks.advance(&mut run, t, f64::from(cap))?;
        let v = sample(&scene, &run, output.as_mut())?;
        let share = v.mixed as f64 / (6888 * scene.scale.pow(3)) as f64;
        writeln!(
            csv,
            "{},{},{},{},{},{},{},{},{},{share},{},{},{},{}",
            run.state().time(),
            run.state().generation(),
            checks.retries,
            v.below,
            v.inside,
            v.outside,
            v.above,
            v.all_inside,
            v.overlap,
            checks.phase_error,
            checks.tag_error,
            checks.divergence,
            checks.courant
        )?;
    }
    Ok(())
}
