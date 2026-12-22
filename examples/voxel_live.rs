//! Native JSON-lines worker for Surrogate Lab. See docs/implementation/voxel-live.md.
#[path = "voxel_live/flow.rs"]
mod flow;
#[path = "voxel_live/paddle.rs"]
mod paddle;
#[path = "voxel_live/scene.rs"]
mod scene;
#[path = "voxel_live/section.rs"]
mod section;
#[cfg(test)]
#[path = "voxel_live/tests.rs"]
mod tests;

use flow::{AXES, Run};
use scene::{Blade, Scene, block_bounds, coordinate};
use serde_json::{Value, json};
use std::{
    error::Error,
    io::{self, BufRead, Write},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

impl Run {
    fn model(&self) -> Value {
        let grid = self.state().geometry();
        let mut model = json!({
            "engine":"rheon","scenario":self.scene.name(),
            "solver":match self.scene {
                Scene::Dam{..}=>"Rheon · Water/Air PLIC",
                Scene::Paddle=>"Rheon · solid blade PLIC",
                Scene::ForcedPaddle=>"Rheon · forced blade PLIC",
                _=>"Rheon · oscillating flow PLIC",
            },
            "grid":grid.counts(),"extent_m":grid.upper(),
            "voxel_size_m":grid.spacing()[0],"voxels_per_m":self.density,
            "pressure_method":"multigrid","pressure_solver":self.pressure_label()
        });
        if matches!(self.scene, Scene::Dam { .. }) {
            model["transfer_x_m"] =
                json!(block_bounds(grid.counts()).1[0] as f64 * grid.spacing()[0]);
        }
        model
    }

    fn wall_error(&self) -> f64 {
        let state = self.state();
        let grid = state.geometry();
        let mut peak = 0_f64;
        for (d, axis) in AXES.into_iter().enumerate() {
            let n = grid.face_counts(axis);
            for (i, u) in state.velocity(axis).iter().enumerate() {
                let p = coordinate(i, n);
                let blocked = state.floor_block_bounds().is_some_and(|(lo, hi)| {
                    (0..3).all(|a| p[a] >= lo[a] && p[a] < hi[a] + usize::from(a == d))
                });
                if blocked || p[d] == 0 || p[d] == n[d] - 1 {
                    peak = peak.max(u.abs());
                }
            }
        }
        peak
    }

    fn sample(&self) -> Result<Value> {
        let state = self.state();
        let grid = state.geometry();
        let t = state.time();
        let [nx, _, _] = grid.counts();
        let end = block_bounds(grid.counts()).1[0];
        let blade = Blade::new(t, self.swing);
        let piston = self.scene.piston(t);
        let mut mixed = 0.;
        let mut beyond = 0.;
        let mut alpha = state.liquid_fraction().to_vec();
        for (i, f) in alpha.iter_mut().enumerate() {
            let cell = coordinate(i, grid.counts());
            let p = grid.cell_position(cell).ok_or("invalid cell")?;
            let blocked = match self.scene {
                Scene::Dam { .. } => state
                    .floor_block_bounds()
                    .is_some_and(|(lo, hi)| (0..3).all(|d| cell[d] >= lo[d] && cell[d] < hi[d])),
                Scene::Paddle | Scene::ForcedPaddle => blade.covers(p),
                _ => piston.is_some_and(|x| p[0] < x),
            };
            if *f > 0.01 && *f < 0.99 {
                let weight = piston.map_or_else(
                    || {
                        state
                            .cut_cell_geometry()
                            .map_or(1., |g| g.fluid_volumes()[i] / grid.cell_volume())
                    },
                    |x| ((cell[0] + 1) as f64 - x / grid.spacing()[0]).clamp(0., 1.),
                );
                mixed += *f * weight;
            }
            if i % nx >= end {
                beyond += *f;
            }
            // -1 is exclusively a rendering mask. Never modify solver state.
            if blocked {
                *f = -1.;
            }
        }
        let water = self.water();
        let mixed_m3 = self.mixed_water(mixed * grid.cell_volume());
        let mut stats = json!({
            "t_s":t,"water_m3":water,"mixed_water_m3":mixed_m3,
            "max_spanwise_speed_m_s":state.velocity(rheon::Axis::Z).iter().fold(0_f64,|a,v|a.max(v.abs())),
            "max_divergence_s_inv":self.divergence,
            "volume_error_m3":(water+self.discharged-self.initial_water).abs(),
        });
        if matches!(self.scene, Scene::Dam { .. }) {
            stats["wall_error_m_s"] = json!(self.wall_error());
            stats["water_beyond_block_m3"] = json!(beyond * grid.cell_volume());
        } else {
            stats["discharged_water_m3"] = json!(self.discharged);
        }
        Ok(
            json!({"model":(state.generation()==0).then(||self.model()),"frame":{"t_s":t,"alpha":alpha},"diagnostics":stats}),
        )
    }
}

fn command(input: &mut impl BufRead) -> io::Result<bool> {
    if input.fill_buf()?.is_empty() {
        return Ok(false);
    }
    let mut bytes = [0; 5];
    input.read_exact(&mut bytes)?;
    if bytes != *b"step\n" {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(true)
}

fn emit(run: &Run, output: &mut impl Write) -> Result<()> {
    let mut record = serde_json::to_vec(&run.sample()?)?;
    record.push(b'\n');
    output.write_all(&record)?;
    output.flush()?;
    Ok(())
}

fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .take(7)
        .map(|s| s.into_string())
        .collect::<std::result::Result<Vec<_>, _>>();
    if matches!(args.as_deref(), Ok([flag]) if flag=="--dam-release") {
        return match section::record(io::stdout().lock()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("release recording failed: {error}");
                ExitCode::from(4)
            }
        };
    }
    let Some((scene, grid, density, swing)) = args.ok().and_then(|args| Scene::parse(&args)) else {
        eprintln!("usage: voxel_live SCENARIO NX NY NZ VOXELS_PER_M DEGREES");
        return ExitCode::from(2);
    };
    let mut run = match Run::new(scene, grid, density, swing) {
        Ok(run) => run,
        Err(e) => {
            eprintln!("initialization failed: {e}");
            return ExitCode::from(3);
        }
    };
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        if let Err(e) = emit(&run, &mut output) {
            eprintln!("frame failed: {e}");
            return ExitCode::from(5);
        }
        match command(&mut input) {
            Ok(false) => return ExitCode::SUCCESS,
            Err(_) => {
                eprintln!("expected step followed by LF");
                return ExitCode::from(6);
            }
            Ok(true) => {}
        }
        if let Err(e) = run.advance() {
            eprintln!("step failed at {} s: {e}", run.state().time());
            return ExitCode::from(4);
        }
    }
}
