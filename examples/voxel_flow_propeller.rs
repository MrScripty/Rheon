//! Thrust and torque of a ship propeller in open water. The blades are those of
//! the model DTMB 4119, a common test for programs of this kind.
//! Run with `cargo run --release --features parallel --example voxel_flow_propeller -- 96 0.833 4`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowGrid, FlowSettings, FlowTurn, VoxelFlow},
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

/// The diameter, the turns per second and the density are 1. The water flows
/// along X, and the shaft lies on the X axis.
const BLADES: usize = 3;
/// Radius over the tip radius, then chord and pitch over the diameter, then
/// largest thickness and camber over the chord.
const SECTIONS: [[f64; 5]; 10] = [
    [0.2, 0.3200, 1.105, 0.20550, 0.01429],
    [0.3, 0.3625, 1.102, 0.15530, 0.02318],
    [0.4, 0.4048, 1.098, 0.11800, 0.02303],
    [0.5, 0.4392, 1.093, 0.09016, 0.02182],
    [0.6, 0.4610, 1.088, 0.06960, 0.02072],
    [0.7, 0.4622, 1.084, 0.05418, 0.02003],
    [0.8, 0.4347, 1.081, 0.04206, 0.01967],
    [0.9, 0.3613, 1.079, 0.03321, 0.01817],
    [0.95, 0.2775, 1.077, 0.03228, 0.01631],
    [1.0, 0.0, 1.075, 0.03160, 0.01175],
];
/// Section NACA 66 (modified): distance from the leading edge over the chord
/// and half of the thickness over the largest thickness. More points would
/// move the surface by less than 0.001 diameters.
const THICKNESS: [[f64; 2]; 11] = [
    [0., 0.],
    [0.0125, 0.1044],
    [0.05, 0.2066],
    [0.15, 0.3521],
    [0.3, 0.4637],
    [0.45, 0.5],
    [0.6, 0.4653],
    [0.7, 0.4035],
    [0.8, 0.311],
    [0.9, 0.1877],
    [1., 0.0333],
];
/// Turns per second times the squared diameter over the viscosity.
const REYNOLDS: f64 = 6.71e5;
/// Advance ratio, thrust and torque of two experiments at the design point.
const DESIGN: f64 = 0.833;
const MEASURED: [[f64; 2]; 2] = [[0.150, 0.0285], [0.146, 0.0280]];

/// Water around the propeller, in diameters.
const TANK: [[f64; 2]; 3] = [[-6., 10.], [-8., 8.], [-8., 8.]];
/// Half of the length of the round part of the hub, and lengths of its ends.
const HUB: f64 = 0.2;
const NOSE: f64 = 0.2;
const TAIL: f64 = 0.3;

/// Height of the mean line NACA a = 0.8 over its largest height.
fn camber(x: f64) -> f64 {
    const A: f64 = 0.8;
    let log = |v: f64| if v > 0. { v * v * v.ln() } else { 0. };
    let g = -(A * A * (0.5 * A.ln() - 0.25) + 0.25) / (1. - A);
    let b = 1. - A;
    let h = (0.5 * b * b * b.ln() - 0.25 * b * b) / b + g;
    let height = |x: f64| {
        let [p, q] = [A - x, 1. - x];
        let part = 0.5 * log(p.abs()) - 0.5 * log(q) + 0.25 * q * q - 0.25 * p * p;
        let ends = if x > 0. { x * x.ln() } else { 0. };
        (part / b - ends + g - h * x) / (TAU * (A + 1.))
    };
    // The largest height, for a lift coefficient of 1.
    height(x) / 0.067_9
}

/// Points of the blade section at a radius over the tip radius, as pairs of
/// the coordinate along the shaft and the angle about it. The first list runs
/// from the leading to the trailing edge along the side that faces the stream.
fn section(at: f64) -> [Vec<[f64; 2]>; 2] {
    let k = SECTIONS[1..].iter().position(|s| at <= s[0]);
    let [a, b] = [0, 1].map(|i| SECTIONS[k.unwrap_or(SECTIONS.len() - 2) + i]);
    let t = (at - a[0]) / (b[0] - a[0]);
    let mix = |i: usize| a[i] + t * (b[i] - a[i]);
    // The tip is round.
    let chord = if b[1] == 0. {
        a[1] * (1. - t).max(0.).sqrt()
    } else {
        mix(1)
    };
    let r = 0.5 * at;
    let (sin, cos) = (mix(2) / (TAU * r)).atan().sin_cos();
    [1., -1.].map(|side| {
        THICKNESS
            .iter()
            .map(|&[x, y]| {
                // Close the blunt trailing edge.
                let half = (y - 0.0333 * x) * mix(3);
                let along = (x - 0.5) * chord;
                let up = (mix(4) * camber(x) + side * half) * chord;
                [along * sin - up * cos, (along * cos + up * sin) / r]
            })
            .collect()
    })
}

/// Collects points and triangles. Points are given as X, radius and angle.
#[derive(Default)]
struct Shape {
    points: Vec<[f64; 3]>,
    faces: Vec<[usize; 3]>,
}

impl Shape {
    fn point(&mut self, x: f64, r: f64, angle: f64) -> usize {
        let (sin, cos) = angle.sin_cos();
        self.points.push([x, r * cos, r * sin]);
        self.points.len() - 1
    }

    /// Join two rows of points. The outer side is on the right of the way
    /// along the rows and on to the second one. Shared points give triangles.
    fn join(&mut self, low: &[usize], high: &[usize]) {
        for (a, b) in low.windows(2).zip(high.windows(2)) {
            for face in [[a[0], a[1], b[1]], [a[0], b[1], b[0]]] {
                if face[0] != face[1] && face[1] != face[2] && face[2] != face[0] {
                    self.faces.push(face);
                }
            }
        }
    }
}

/// Blades and hub as one closed surface.
fn propeller() -> Result<CollisionMesh, Box<dyn Error>> {
    /// Points on the hub from a blade to the middle between two blades.
    const ARC: usize = 4;
    /// Rows of points on each end of the hub.
    const RINGS: usize = 5;
    let hub = 0.5 * SECTIONS[0][0];
    let last = THICKNESS.len() - 1;
    let radii = SECTIONS[..9].iter().map(|s| s[0]).chain([0.98, 0.995]);
    let radii = radii.collect::<Vec<_>>();
    let mut shape = Shape::default();
    // Closed rows of points around the hub in front of and behind the blades.
    let mut rows = [Vec::new(), Vec::new()];
    // Points in the middle between a blade and the next one.
    let gap = PI / BLADES as f64;
    let root = section(SECTIONS[0][0]);
    let [front, back] = [root[0][0][0] - 0.04, root[0][last][0] + 0.04];
    let middle = |i: usize| front + (back - front) * i as f64 / last as f64;
    let between = (0..BLADES)
        .map(|blade| {
            let angle = (2 * blade + 1) as f64 * gap;
            (0..=last)
                .map(|i| shape.point(middle(i), hub, angle))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for blade in 0..BLADES {
        let turn = (2 * blade) as f64 * gap;
        let mut below: Option<[Vec<usize>; 2]> = None;
        let mut first = None;
        for &at in &radii {
            let sides = section(at);
            let mut add = |[x, angle]: [f64; 2]| shape.point(x, 0.5 * at, turn + angle);
            let upper = sides[0].iter().map(|&p| add(p)).collect::<Vec<_>>();
            // Both sides share the edges.
            let mut lower = vec![upper[0]];
            lower.extend(sides[1][1..last].iter().map(|&p| add(p)));
            lower.push(upper[last]);
            if let Some([a, b]) = &below {
                shape.join(a, &upper);
                shape.join(&lower, b);
            }
            first.get_or_insert_with(|| [upper.clone(), lower.clone()]);
            below = Some([upper, lower]);
        }
        let ([tip_upper, tip_lower], Some(foot)) = (below.unwrap_or_default(), first) else {
            return Err("no sections".into());
        };
        shape.join(&tip_upper, &tip_lower);
        // The hub on both sides of the blade.
        for (side, foot) in foot.iter().enumerate() {
            let sign = [1., -1.][side];
            let edge = &between[if side == 0 {
                blade
            } else {
                (blade + BLADES - 1) % BLADES
            }];
            let mut near = foot.clone();
            for step in 1..=ARC {
                let t = step as f64 / ARC as f64;
                let far = if step == ARC {
                    edge.clone()
                } else {
                    let point = |i: usize| {
                        let [x, angle] = root[side][i];
                        let x = x + t * (middle(i) - x);
                        shape.point(x, hub, turn + angle + t * (sign * gap - angle))
                    };
                    (0..=last).map(point).collect()
                };
                if side == 0 {
                    shape.join(&far, &near);
                } else {
                    shape.join(&near, &far);
                }
                near = far;
                // Every point of the outline once, by its angle.
                let count = 2 * ARC * BLADES;
                let place =
                    (2 * ARC * blade + count).wrapping_add_signed(sign as isize * step as isize);
                if step < ARC || side == 0 {
                    rows[0].push((place % count, near[0]));
                    rows[1].push((place % count, near[last]));
                }
            }
        }
        rows[0].push((2 * ARC * blade, foot[0][0]));
        rows[1].push((2 * ARC * blade, foot[0][last]));
    }
    // Close the hub with half ellipsoids.
    for (end, mut row) in rows.into_iter().enumerate() {
        row.sort_unstable();
        let mut row = row.into_iter().map(|(_, id)| id).collect::<Vec<_>>();
        row.push(row[0]);
        let (sign, length) = [(-1., NOSE), (1., TAIL)][end];
        let mut join = |shape: &mut Shape, next: Vec<usize>| {
            if end == 0 {
                shape.join(&next, &row);
            } else {
                shape.join(&row, &next);
            }
            row = next;
        };
        let count = 2 * ARC * BLADES;
        for ring in 0..RINGS {
            let (sin, cos) = (0.5 * PI * ring as f64 / RINGS as f64).sin_cos();
            let mut next = (0..count)
                .map(|i| {
                    let angle = TAU * i as f64 / count as f64;
                    shape.point(sign * (HUB + length * sin), hub * cos, angle)
                })
                .collect::<Vec<_>>();
            next.push(next[0]);
            join(&mut shape, next);
        }
        let tip = shape.point(sign * (HUB + length), 0., 0.);
        join(&mut shape, vec![tip; count + 1]);
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(shape.points, shape.faces, policy)?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [cells, advance, turns] = args else {
        return Err("expected cells per diameter, advance ratio, turns and [cuda]".into());
    };
    let cells = cells.parse::<u32>()?;
    let advance = advance.parse::<f64>()?;
    let end = turns.parse::<f64>()?;
    if !(32..=512).contains(&cells)
        || !(0.1..=2.).contains(&advance)
        || !(0.01..=100.).contains(&end)
    {
        return Err("choose 32 to 512 cells, an advance of 0.1 to 2 and up to 100 turns".into());
    }
    // Cubes of twice this width surround the hub, and the finest the blades.
    let h = 1. / f64::from(cells);
    let boxes = (cells / 2).ilog2() - 1;
    let body = [[-HUB - NOSE, HUB + TAIL], [-0.5, 0.5], [-0.5, 0.5]];
    let mut grid = FlowGrid::around(body, TANK, 2. * h, boxes, 0.)?;
    let reach = 0.5 + 6. * h;
    let blades = [
        [-0.12 - 6. * h, 0.12 + 6. * h],
        [-reach, reach],
        [-reach, reach],
    ];
    grid.refine(boxes as usize, blades)?;
    // A right-handed propeller that pushes against the stream.
    let settings = FlowSettings {
        eddy_constant: 0.5,
        turn: Some(FlowTurn {
            rate_rad_s: -TAU,
            center_m: [0.; 2],
        }),
        ..FlowSettings::new(advance, 1., 1. / REYNOLDS)
    };
    let mut flow = VoxelFlow::new(&grid, &[&propeller()?], settings, 16 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());
    println!("turns,thrust,torque,friction_thrust,friction_torque");
    let (start, mut steps, mut next) = (Instant::now(), 0., 0.);
    let (mut mean, mut duration) = ([0.; 2], 0.);
    while end - flow.time_s() > 1e-9 * end {
        let step = flow.step(end - flow.time_s())?;
        steps += 1.;
        let load = flow.loads()[0];
        let values = [-load.force_n()[0], load.moment_nm([0.; 3])[0]];
        if step.time_s > 0.75 * end {
            for (m, v) in mean.iter_mut().zip(values) {
                *m += v * step.dt_s;
            }
            duration += step.dt_s;
        }
        if step.time_s >= next || step.time_s >= end {
            next += end / 40.;
            let [thrust, torque] = values;
            println!(
                "{:.3},{thrust:.5},{torque:.6},{:.5},{:.6}",
                step.time_s, -load.friction_n[0], load.friction_nm[0]
            );
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    let speed = steps * flow.cell_count() as f64 / seconds / 1e6;
    eprintln!("{steps} steps in {seconds:.1} s, {speed:.2} million cells per second");
    let [thrust, torque] = mean.map(|m| m / duration);
    eprintln!(
        "last quarter: thrust {thrust:.4}, torque {torque:.5}, efficiency {:.3}",
        advance * thrust / (TAU * torque)
    );
    if advance == DESIGN {
        for [thrust, torque] in MEASURED {
            eprintln!("measured: thrust {thrust:.4}, torque {torque:.5}");
        }
    }
    Ok(())
}
