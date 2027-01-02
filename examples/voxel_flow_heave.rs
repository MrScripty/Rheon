//! A floating sphere that falls into water and bobs, after the tests of Kramer
//! and others, Energies 14, 269 (2021).
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_heave -- 32 0.1 cuda`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowEnd, FlowGrid, FlowMass, FlowPose, FlowSettings, FlowSurface, VoxelFlow},
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

const DIAMETER: f64 = 0.3;
const MASS: f64 = 7.056;
/// Height of the center of the mass over that of the sphere.
const CENTER: f64 = -0.0348;
const DENSITY: f64 = 998.2;
const GRAVITY: f64 = 9.82;
const DEPTH: f64 = 0.9;
/// Measured period in s.
const PERIOD: f64 = 0.76;
/// Turns in linear theory for a small drop in deep water: periods and heights
/// over the drop. The mass and the damping of the water of a half sphere
/// depend on the frequency (Hulme, J. Fluid Mech. 121, 1982), so the first
/// swing makes smaller waves than the later ones.
const LINEAR: [[f64; 2]; 6] = [
    [0.504, -0.867],
    [1.007, 0.635],
    [1.503, -0.465],
    [1.997, 0.346],
    [2.493, -0.257],
    [2.988, 0.191],
];
/// Half of the sides of the tank. Waves return only after the measurement.
const SIDE: f64 = 2.1;

fn sphere() -> Result<CollisionMesh, Box<dyn Error>> {
    const PARTS: usize = 96;
    const RINGS: usize = 48;
    let mut points = vec![[0., 0., -0.5 * DIAMETER], [0., 0., 0.5 * DIAMETER]];
    for r in 1..RINGS {
        let (out, up) = (PI * r as f64 / RINGS as f64).sin_cos();
        for p in 0..PARTS {
            let (sin, cos) = (TAU * p as f64 / PARTS as f64).sin_cos();
            points.push([out * cos, out * sin, -up].map(|v| 0.5 * DIAMETER * v));
        }
    }
    let at = |ring: usize, p: usize| 2 + ring * PARTS + p % PARTS;
    let mut faces = Vec::new();
    for p in 0..PARTS {
        faces.extend([[0, at(0, p + 1), at(0, p)]]);
        faces.extend([[1, at(RINGS - 2, p), at(RINGS - 2, p + 1)]]);
        for r in 0..RINGS - 2 {
            let [a, b, c, d] = [at(r, p), at(r, p + 1), at(r + 1, p + 1), at(r + 1, p)];
            faces.extend([[a, b, c], [a, c, d]]);
        }
    }
    Ok(CollisionMesh::new(
        points,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let (cells, drop, courant) = match args {
        [cells, drop] => (cells, drop, 1.),
        [cells, drop, part] => (cells, drop, part.parse()?),
        _ => {
            let need = "cells per diameter, drop in diameters, [part of the usual step]";
            return Err(format!("expected {need} and [cuda]").into());
        }
    };
    let (n, drop) = (cells.parse::<u32>()?, drop.parse::<f64>()? * DIAMETER);
    if !n.is_power_of_two() || !(8..=128).contains(&n) || !(0.01..=0.151).contains(&drop) {
        return Err("choose 8, 16, 32, 64 or 128 cells and a drop of 0.05 to 0.5".into());
    }
    let first = 0.5 * DIAMETER;
    let top = 6. * first;
    let mut grid = FlowGrid {
        origin_m: [-SIDE, -SIDE, -DEPTH],
        spacing_m: first,
        counts: [2. * SIDE, 2. * SIDE, DEPTH + top].map(|v| (v / first).round() as usize),
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let mut parent = 0;
    for k in 0..(n / 2).ilog2() {
        // The first box holds the whole surface. The room around the sphere
        // then halves from box to box.
        let part = 1. / f64::from(1 << k);
        let side = if k == 0 { SIDE } else { 0.19 + 1.6 * part };
        let low = 0.19 + 0.7 * drop + 0.4 * part;
        let high = 0.19 + drop + 0.4 * part;
        parent = grid.refine(parent, [[-side, side], [-side, side], [-low, high]])?;
    }
    let surface = FlowSurface {
        gravity_m_s2: GRAVITY,
        ..FlowSurface::new(0.)
    };
    let settings = FlowSettings {
        surface: Some(surface),
        courant,
        ..FlowSettings::new(1., DENSITY, 1e-6)
    };
    let mesh = sphere()?;
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&mesh], settings, 8 << 30)?;
    let pose = FlowPose {
        place_m: [0., 0., drop],
        ..FlowPose::default()
    };
    flow.set_pose(0, pose)?;
    let solid = FlowMass::solid(&mesh, 0.5 * DENSITY);
    let mass = FlowMass {
        mass_kg: MASS,
        center_m: [0., 0., CENTER],
        ..solid
    };
    flow.release(0, mass)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());
    println!("time,dt,iterations,height,speed,force");
    let (start, mut steps) = (Instant::now(), 0);
    // Times and heights at which the sphere turns around.
    let mut turns: Vec<[f64; 2]> = Vec::new();
    let mut last = [0., 0., drop];
    while flow.time_s() < 3.2 * PERIOD {
        let step = flow.step(PERIOD / 100.)?;
        steps += 1;
        let (Some(pose), Some(motion)) = (flow.pose(0), flow.motion(0)) else {
            return Err("the sphere is missing".into());
        };
        let (z, speed) = (pose.place_m[2], motion.velocity_m_s[2]);
        let t = step.time_s;
        if last[1] * speed < 0. {
            let part = last[1] / (last[1] - speed);
            turns.push([
                last[0] + part * (t - last[0]),
                last[2] + part * (z - last[2]),
            ]);
        }
        last = [t, speed, z];
        println!(
            "{t:.5},{:.3e},{},{:.5},{speed:.5},{:.4}",
            step.dt_s,
            step.iterations[0],
            z / drop,
            flow.loads()[0].force_n()[2]
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.1} million cell steps/s",
        f64::from(steps) * flow.cell_count() as f64 / elapsed / 1e6
    );
    for (k, ([t, z], linear)) in turns.iter().zip(LINEAR).enumerate() {
        eprintln!(
            "turn {} at {:.3} periods, height {:.3} drops, in linear theory {:.3} and {:.3}",
            k + 1,
            t / PERIOD,
            z / drop,
            linear[0],
            linear[1]
        );
    }
    Ok(())
}
