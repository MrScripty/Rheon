//! Heave and pitch of a hull that sails against regular waves.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_seakeeping -- 128 0.3 1.25 0.006 cuda`.
use rheon::voxel_flow::{
    FlowEnd, FlowGrid, FlowMass, FlowSea, FlowSettings, FlowSurface, FlowWave, VoxelFlow,
};
use std::{error::Error, f64::consts::TAU, path::Path, time::Instant};

#[path = "common/wigley_shape.rs"]
mod shape;
#[path = "common/volume.rs"]
mod volume;
use shape::Form;

/// The third Wigley hull that Journée tested in Delft in 1992.
const HULL: Form = Form {
    length: 3.,
    beam: 0.1,
    draft: 0.0625,
    freeboard: 0.075,
    fullness: 0.2,
};
/// Height of the center of the mass over the water at rest, and the radius of
/// gyration for pitch. Lengths are in units of that of the hull.
const CENTER: f64 = -0.0175 / 3.;
const GYRATION: f64 = 0.25;
/// The wet part of the hull when it moves. The tank ends at its middle.
const WET: [[f64; 2]; 3] = [[-0.5, 0.5], [0., 0.05], [-0.105, 0.045]];
const DEPTH: f64 = 1.25;
const TOP: f64 = 0.75;
/// Cubes per length of the largest ones, and of those that carry the waves
/// everywhere.
const LARGEST: u32 = 8;
const WAVES: u32 = 32;
const GRAVITY: f64 = 9.81;
const VISCOSITY: f64 = 1.1e-6;
const DENSITY: f64 = 1000.;
/// The bow and the stern are edges in the middle plane. Move this plane by a
/// part of a cube into the hull, so that no edge lies in a wall of the tank.
const INSET: f64 = 0.06;
/// Corners of the pictures.
const VIEW: [[f64; 3]; 2] = [[-0.875, 0., -0.125], [1.125, 0.5, 0.125]];
/// Periods in which the hull meets the waves, in all and at the end that count.
const PERIODS: f64 = 12.;
const MEASURED: f64 = 4.;

/// Mass of the water in kg that one half of the hull displaces at rest.
fn displacement(inset: f64) -> f64 {
    const PARTS: u32 = 400;
    let at = |i: u32| (f64::from(i) + 0.5) / f64::from(PARTS);
    let widths = (0..PARTS * PARTS).map(|i| {
        let (x, z) = (at(i % PARTS) - 0.5, -HULL.draft * at(i / PARTS));
        (HULL.breadth(x, z) - inset).max(0.)
    });
    let mean = widths.sum::<f64>() / f64::from(PARTS * PARTS);
    DENSITY * mean * HULL.draft * HULL.length.powi(3)
}

/// Mean and the part a cos(rate t + b) of a value over the last periods, as a
/// and b in degrees. Each row holds the time, the length of its step and the
/// values.
fn swing(rows: &[[f64; 5]], column: usize, rate: f64, from: f64) -> [f64; 3] {
    let mut sums = [0.; 4];
    for row in rows {
        let part = row[0] - (row[0] - row[1]).max(from);
        if part > 0. {
            let (sin, cos) = (rate * (row[0] - 0.5 * part)).sin_cos();
            for (sum, wave) in sums.iter_mut().zip([1., 2. * cos, -2. * sin]) {
                *sum += part * wave * row[column];
            }
            sums[3] += part;
        }
    }
    let [mean, cos, sin] = [0, 1, 2].map(|k| sums[k] / sums[3]);
    let turn = sin.atan2(cos).to_degrees().rem_euclid(360.);
    [mean, cos.hypot(sin), turn]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda, folder) = match args.as_slice() {
        [args @ .., word, folder] if word == "cuda" => (args, true, Some(Path::new(folder))),
        [args @ .., last] if last == "cuda" => (args, true, None),
        args => (args, false, None),
    };
    let [cells, froude, waves, amplitude] = args else {
        let need = "cells per length, Froude number, length and amplitude of the waves in lengths";
        return Err(format!("expected {need}, and [cuda [folder for pictures]]").into());
    };
    let n = cells.parse::<u32>()?;
    let [froude, waves, amplitude] = [froude.parse()?, waves.parse()?, amplitude.parse::<f64>()?];
    if !n.is_power_of_two()
        || !(64..=512).contains(&n)
        || !(0.1..=0.5).contains(&froude)
        || !(0.5..=3.).contains(&waves)
        || !(0.001..=0.02).contains(&amplitude)
    {
        return Err("choose 64, 128, 256 or 512 cells, a Froude number of 0.1 to 0.5, waves of 0.5 to 3 lengths and an amplitude of 0.001 to 0.02".into());
    }
    let length = HULL.length;
    let speed = froude * (GRAVITY * length).sqrt();
    let largest = f64::from(LARGEST);
    let whole = |v: f64| (v * largest).ceil() / largest;
    let zone = 1.5 * waves;
    let (front, back, side) = (whole(1. + zone), whole(1.25 + zone), whole(0.75 + waves));
    let size = [front + back, side, DEPTH + TOP];
    let mut grid = FlowGrid {
        origin_m: [-front, 0., -DEPTH].map(|v| v * length),
        spacing_m: length / largest,
        counts: size.map(|v| (v * largest).round() as usize),
        boxes: Vec::new(),
        ends: [
            [FlowEnd::Inlet, FlowEnd::Outlet],
            [FlowEnd::Slip; 2],
            [FlowEnd::Slip; 2],
        ],
    };
    // Each box leaves twice as much room around the hull as the next one. The
    // largest ones hold the whole surface.
    let h = 1. / f64::from(n);
    let mut parent = 0;
    for k in (0..(n / LARGEST).ilog2()).rev() {
        let room = f64::from(1u32 << k) * (6. * h).max(0.03);
        let [x, y, z] = WET;
        let [x, y] = if n >> k <= WAVES {
            [[-front, back], [0., side]]
        } else {
            [[x[0] - room, x[1] + room], [0., y[1] + room]]
        };
        let z = [z[0] - room, (z[1] + room).min(TOP - 0.25)];
        parent = grid.refine(parent, [x, y, z].map(|r| r.map(|v| v * length)))?;
    }
    let (mesh, _) = HULL.mesh(INSET * h)?;
    let settings = FlowSettings {
        surface: Some(FlowSurface {
            gravity_m_s2: GRAVITY,
            ..FlowSurface::new(0.)
        }),
        eddy_constant: 0.5,
        ..FlowSettings::new(speed, DENSITY, VISCOSITY)
    };
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&mesh], settings, 24 << 30)?;
    // The waves run with the stream, so the hull meets them more often than a
    // place at rest in the water.
    let wave = FlowWave {
        amplitude_m: amplitude * length,
        length_m: waves * length,
        heading_rad: 0.,
        phase_rad: 0.,
    };
    flow.set_sea(&FlowSea {
        waves: vec![wave],
        zones_m: [[zone * length; 2], [0., waves * length]],
    })?;
    // One half of the hull lies in the tank and carries its mass there. The
    // tow rope keeps the hull in place along the stream.
    let mass = displacement(INSET * h);
    let turning = mass * (GYRATION * length).powi(2);
    flow.release(
        0,
        FlowMass {
            mass_kg: mass,
            center_m: [0., 0., CENTER * length],
            inertia_kg_m2: [[turning, 0., 0.], [0., turning, 0.], [0., 0., turning]],
            free: [false, false, true, false, true, false],
        },
    )?;
    if cuda {
        flow.use_cuda()?;
    }
    let number = TAU / wave.length_m;
    let rate = TAU / wave.period_s(GRAVITY, DEPTH * length) + number * speed;
    let period = TAU / rate;
    eprintln!(
        "{} cells in {} boxes, {speed:.3} m/s, waves of {:.3} m every {period:.4} s, half of the mass {mass:.2} kg",
        flow.cell_count(),
        grid.boxes.len(),
        wave.length_m
    );
    println!("periods,dt,iterations,heave_m,pitch_deg,drag_n");
    let start = Instant::now();
    let end = PERIODS * period;
    let (mut rows, mut frames) = (Vec::new(), 0);
    while end - flow.time_s() > 1e-9 * end {
        let step = flow.step((period / 150.).min(end - flow.time_s()))?;
        let pose = flow.pose(0).ok_or("the hull is missing")?;
        let center = CENTER * length;
        let heave = pose.place_m[2] + (pose.turn[2][2] - 1.) * center;
        // The bow points against X. Positive means that it is down.
        let pitch = pose.turn[2][0].asin();
        let drag = 2. * flow.loads()[0].force_n()[0];
        rows.push([step.time_s, step.dt_s, heave, pitch, drag]);
        println!(
            "{:.4},{:.3e},{},{heave:.6},{:.4},{drag:.3}",
            step.time_s / period,
            step.dt_s,
            step.iterations[0],
            pitch.to_degrees()
        );
        // Ten pictures per period, once the motion is regular.
        let part = (step.time_s / period - PERIODS + 1.) * 10.;
        if let Some(folder) = folder.filter(|_| part >= f64::from(frames)) {
            let region = VIEW.map(|corner| corner.map(|v| v * length));
            flow.fetch()?;
            volume::write_volume(&flow, folder, frames as usize, region, length / 128.)?;
            frames += 1;
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{} steps in {elapsed:.1} s, {:.1} million cell steps/s",
        rows.len(),
        rows.len() as f64 * flow.cell_count() as f64 / elapsed / 1e6
    );
    for to in [MEASURED, 0.] {
        let until = end - to * period;
        let count = rows.iter().filter(|r| r[0] <= until * (1. + 1e-9)).count();
        let from = until - MEASURED * period;
        let [heave, pitch, drag] = [2, 3, 4].map(|c| swing(&rows[..count], c, rate, from));
        // The measured pitch is given over the slope of a wave as long as the
        // hull.
        eprintln!(
            "periods {:.0} to {:.0}: heave {:.3} at {:.0} degrees, pitch {:.3} at {:.0} degrees, sinkage {:.2} mm, trim {:.3} degrees, drag {:.2} N",
            PERIODS - to - MEASURED,
            PERIODS - to,
            heave[1] / wave.amplitude_m,
            heave[2],
            pitch[1] / (TAU * amplitude),
            pitch[2],
            -1e3 * heave[0],
            pitch[0].to_degrees(),
            drag[0]
        );
    }
    Ok(())
}
