//! Hands a flow to the GPU, which then holds all of its fields.
use super::{
    FlowError, FlowPose, FlowSettings, VoxelFlow,
    body::{Body, Friction},
    fields::Fields,
    grid::{End, PAD},
    mixture::Water,
    moving::{Moving, Region},
    sea::Sea,
    surface::{Edge, Near, Surface},
};
use rheon_cuda::{
    FlowAround, FlowAxis, FlowCopy, FlowDevice, FlowEdge, FlowFree, FlowFreeMotion, FlowJoint,
    FlowLevel, FlowParameters, FlowPlace, FlowReport, FlowRoom, FlowSea, FlowSeaPart, FlowShape,
    FlowWall, FlowWater,
};
use std::collections::BTreeMap;

pub(super) struct Device(FlowDevice);

fn index(q: usize) -> i32 {
    // The native boundary rejects boxes that do not fit.
    i32::try_from(q).unwrap_or(-1)
}

/// Lists of entries by face, one after the other.
fn pack<T>(lists: impl IntoIterator<Item = (usize, Vec<T>)>) -> (Vec<i32>, Vec<i32>, Vec<T>) {
    let (mut faces, mut ends, mut all) = (Vec::new(), vec![0], Vec::new());
    for (face, list) in lists {
        faces.push(index(face));
        all.extend(list);
        ends.push(index(all.len()));
    }
    (faces, ends, all)
}

/// Faces of an axis around the box that take their speeds from the parent.
fn ghosts(f: &Fields, d: usize) -> Vec<i32> {
    let (s, ends) = (f.patch.shape, f.patch.ends);
    let pad = PAD as isize;
    let range = |e: usize| {
        let n = s.n[e] as isize + isize::from(e == d);
        let more = [0, 1].map(|side| if ends[e][side] == End::Parent { pad } else { 0 });
        // The layout has room for one layer less beyond the last face.
        (-more[0]..(n + more[1]).min(s.m[e] as isize - pad), 0..n)
    };
    let [x, y, z] = [range(0), range(1), range(2)];
    let mut all = Vec::new();
    for k in z.0.clone() {
        for j in y.0.clone() {
            for i in x.0.clone() {
                if !(x.1.contains(&i) && y.1.contains(&j) && z.1.contains(&k)) {
                    all.push(index(s.at([i, j, k])));
                }
            }
        }
    }
    all
}

/// Speeds beyond the walls of the tank, each from a speed inside. The rules
/// follow each other, so that later ones may refer to earlier ones.
fn copies(f: &Fields, speed: f64) -> Vec<FlowCopy> {
    let mut all: [BTreeMap<usize, (usize, f64, f64)>; 3] = Default::default();
    f.beyond(speed, |d, to, from, scale, add| {
        let (from, a, b) = all[d].get(&from).copied().unwrap_or((from, 1., 0.));
        all[d].insert(to, (from, scale * a, scale * b + add));
    });
    let each = all.into_iter().enumerate();
    each.flat_map(|(d, all)| {
        all.into_iter()
            .map(move |(to, (from, scale, add))| FlowCopy {
                axis: d as i32,
                to: index(to),
                from: index(from),
                scale,
                add,
            })
    })
    .collect()
}

fn axis(f: &Fields, body: &Body, light: &[f64], d: usize) -> FlowAxis {
    let hidden = body.hidden[d].iter();
    let (hidden, hidden_ends, from) = pack(hidden.map(|(q, near)| (*q, near.clone())));
    let mut slowed: BTreeMap<usize, Vec<(usize, f64)>> = BTreeMap::new();
    for (id, w) in body.walls.iter().enumerate() {
        for (q, part) in w.takes[d] {
            if part > 0. && f.give[d][q] > 0. {
                let part = part * light[q] / f.patch.h.powi(3);
                slowed.entry(q).or_default().push((id, part));
            }
        }
    }
    let (slowed, slowed_ends, parts) = pack(slowed);
    FlowAxis {
        ghosts: ghosts(f, d),
        hidden,
        hidden_ends,
        hidden_from: from.into_iter().map(index).collect(),
        slowed,
        slowed_ends,
        slowed_walls: parts.iter().map(|p| index(p.0)).collect(),
        slowed_parts: parts.iter().map(|p| p.1).collect(),
    }
}

fn walls(body: &Body) -> Vec<FlowWall> {
    let each = body.walls.iter().map(|w| {
        let mut wall = FlowWall {
            faces: [[[0; 8]; 3]; 2],
            weights: [[[0.; 8]; 3]; 2],
            normal: w.normal,
            area: w.area,
            reach: w.reach,
            moves: w.moves,
            cell: index(w.cell),
        };
        for (k, points) in w.points.iter().enumerate() {
            for (d, points) in points.iter().enumerate() {
                for (t, &(q, weight)) in points.iter().enumerate() {
                    wall.faces[k][d][t] = index(q);
                    wall.weights[k][d][t] = weight;
                }
            }
        }
        wall
    });
    each.collect()
}

fn joints(f: &Fields) -> Vec<FlowJoint> {
    let each = f.joints.iter().map(|j| FlowJoint {
        outer: index(j.outer),
        axis: j.axis as i32,
        cells: j.cells.map(index),
        faces: j.faces.map(index),
        inward: j.inward,
        ease: j.ease,
        apart: j.apart,
        share: j.share,
    });
    each.collect()
}

/// Lists of cells that take their water from others.
struct Wet {
    around: Vec<FlowAround>,
    covers: [Vec<[i32; 2]>; 3],
    edges: Vec<FlowEdge>,
}

impl Wet {
    fn new(w: &Surface) -> Self {
        let around = w.around.iter().map(|c| FlowAround {
            to: index(c.to),
            from: index(c.from),
            part: c.part as i32,
        });
        let covers = w.hidden.each_ref().map(|layer| {
            let from = |from: Near| match from {
                Near::Beside(cells) => cells as i32,
                Near::Above => 16,
                Near::Below => 32,
            };
            layer.iter().map(|c| [index(c.at), from(c.from)]).collect()
        });
        let edges = w.edges.iter().map(|&(to, from)| {
            let (from, value) = match from {
                Edge::Cell(q) => (index(q), 0.),
                Edge::Value(v) => (-1, v),
            };
            FlowEdge {
                to: index(to),
                from,
                value,
            }
        });
        Self {
            around: around.collect(),
            covers,
            edges: edges.collect(),
        }
    }

    fn lend<'a>(&'a self, water: &'a Water, l: usize, f: &Fields) -> FlowWater<'a> {
        let (set, w) = (&water.set, &water.boxes[l]);
        FlowWater {
            air: water.air,
            air_viscosity: set.air_viscosity_m2_s,
            gravity: set.gravity_m_s2,
            base: f.patch.origin[2] - set.level_m,
            closed: water.closed,
            ends: f.patch.ends.map(|e| e.map(|e| e == End::Parent)),
            fraction: &w.f,
            room: &w.room,
            give: w.give.each_ref().map(Vec::as_slice),
            light: water.light[l].each_ref().map(Vec::as_slice),
            around: &self.around,
            covers: self.covers.each_ref().map(Vec::as_slice),
            edges: &self.edges,
        }
    }
}

fn lend_sea(sea: &Sea, levels: &[Fields]) -> FlowSea {
    let parts = sea.parts.iter().map(|p| FlowSeaPart {
        amplitude: p.amplitude,
        along: p.along,
        number: p.number,
        rate: p.rate,
        met: p.met,
        phase: p.phase,
    });
    let boxes = levels
        .iter()
        .map(|f| (f.patch.origin, f.patch.ends[0][0] == End::Inlet));
    FlowSea {
        parts: parts.collect(),
        depth: sea.depth,
        level: sea.level,
        stream: sea.stream,
        ends: sea.ends,
        zones: sea.zones,
        pulls: sea.pulls,
        boxes: boxes.collect(),
    }
}

fn parameters(set: &FlowSettings, [longest, time, behind, limit]: [f64; 4]) -> FlowParameters {
    FlowParameters {
        speed: set.speed_m_s,
        viscosity: set.kinematic_viscosity_m2_s,
        eddy_constant: set.eddy_constant,
        courant: set.courant,
        tolerance: set.tolerance,
        longest,
        time,
        behind,
        limit,
    }
}

/// First cell and cells per axis, or nothing.
fn range(region: Option<Region>) -> [i32; 6] {
    region.map_or([0; 6], |r| {
        let [x, y, z] = r.map(|[a, b]| [a as i32, (b - a) as i32]);
        [x[0], y[0], z[0], x[1], y[1], z[1]]
    })
}

/// Faces beyond the walls of the tank, each with one inside that it mirrors.
fn mirrors(f: &Fields) -> Vec<[i32; 3]> {
    let mut all: [BTreeMap<usize, usize>; 3] = Default::default();
    f.mirrored(|d, to, from| {
        let from = all[d].get(&from).copied().unwrap_or(from);
        all[d].insert(to, from);
    });
    let each = all.into_iter().enumerate();
    each.flat_map(|(d, all)| {
        all.into_iter()
            .map(move |(to, from)| [d as i32, index(to), index(from)])
    })
    .collect()
}

impl Device {
    /// Let the bodies move. The fields on the device must not hold them yet.
    pub fn add_moving(
        &mut self,
        moving: &mut Moving,
        levels: &[Fields],
    ) -> Result<(), rheon_cuda::Error> {
        let shapes = moving.movers.iter().map(|m| FlowShape {
            counts: m.shape.n,
            low: m.shape.low,
            spacing: m.shape.h,
            values: &m.shape.values,
        });
        let shapes: Vec<_> = shapes.collect();
        let lists = levels.iter().enumerate().map(|(l, f)| {
            let under = levels.iter().skip(l + 1).filter(|g| g.patch.parent == l);
            let under = under.map(|g| {
                let [a, b, c] = g.patch.low.map(|v| v as i32);
                let [x, y, z] = g.patch.high.map(|v| v as i32);
                [a, b, c, x, y, z]
            });
            let bodies = 0..moving.movers.len();
            let cells = bodies.map(|b| index(moving.room(b, f)));
            (mirrors(f), under.collect(), cells.collect())
        });
        let lists: Vec<(Vec<_>, Vec<_>, Vec<_>)> = lists.collect();
        let rooms =
            levels
                .iter()
                .zip(&lists)
                .enumerate()
                .map(|(l, (f, (mirror, under, cells)))| {
                    let end = |e: End| {
                        [
                            e == End::Slip,
                            matches!(e, End::Slip | End::Inlet),
                            e == End::Parent,
                        ]
                    };
                    FlowRoom {
                        origin: f.patch.origin,
                        ends: f.patch.ends.map(|e| e.map(end)),
                        mirror,
                        under,
                        cells,
                        volume: moving.volumes(l),
                    }
                });
        let rooms: Vec<_> = rooms.collect();
        self.0.add_movers(&shapes, &rooms)?;
        self.place(moving, levels, 0., 1.)
    }

    /// Place the bodies for a step, a part of its longest time, and move them
    /// to its end.
    pub fn place(
        &mut self,
        moving: &mut Moving,
        levels: &[Fields],
        dt: f64,
        part: f64,
    ) -> Result<(), rheon_cuda::Error> {
        let parts = moving.walk(levels, dt, part);
        let ranges: Vec<_> = parts
            .into_iter()
            .flat_map(|(dirty, all)| std::iter::once(dirty).chain(all).map(range))
            .collect();
        let bodies = moving.movers.iter().zip(moving.poses());
        let bodies: Vec<_> = bodies
            .map(|(m, pose)| FlowPlace {
                turn: pose.turn,
                place: pose.place_m,
                velocity: m.motion.velocity_m_s,
                spin: m.motion.spin_rad_s,
            })
            .collect();
        self.0.place(&bodies, &ranges)
    }

    /// Speeds of the free bodies of a step without the force of the pressure,
    /// after [Self::start] and [Self::place]. `before` holds the places before.
    pub fn launch(
        &self,
        moving: &Moving,
        before: &[FlowPose],
        density: f64,
        gravity: f64,
        [dt, part]: [f64; 2],
    ) -> Result<Vec<FlowFree>, FlowError> {
        let mut all = Vec::new();
        for (body, (m, before)) in moving.movers.iter().zip(before).enumerate() {
            let Some(center) = m.center() else { continue };
            let [_, _, [a, b, c], [d, e, f]] = self.0.loads[body];
            let drag = [a, b, c, d, e, f].map(|v| v * density);
            let (speed, gain) = m
                .launch(before, drag, gravity, dt, part)
                .ok_or(FlowError::InvalidSettings)?;
            let gain = gain.map(|row| row.map(|v| v * density));
            all.push(FlowFree {
                body,
                motion: FlowFreeMotion {
                    center,
                    speed,
                    gain,
                },
            });
        }
        Ok(all)
    }

    /// Find the length of a step with moving bodies, and the time by which
    /// water and bodies move. `times` are the longest step, the present time,
    /// how far the water is behind, and the longest step for the bodies.
    pub fn start(
        &mut self,
        set: &FlowSettings,
        times: [f64; 4],
    ) -> Result<[f64; 2], rheon_cuda::Error> {
        self.0.start(parameters(set, times))
    }

    /// Loads on the moving bodies in the last step, over the density.
    pub fn loads(&self) -> &[[[f64; 3]; 4]] {
        &self.0.loads
    }

    pub fn new(flow: &VoxelFlow) -> Result<Self, rheon_cuda::Error> {
        struct Lists {
            viscosity: Vec<f64>,
            joints: Vec<FlowJoint>,
            walls: Vec<FlowWall>,
            pushes: Vec<i32>,
            copies: Vec<FlowCopy>,
            axes: [FlowAxis; 3],
            wet: Option<Wet>,
        }
        let nu = flow.settings.kinematic_viscosity_m2_s;
        let boxes = flow.levels.iter().zip(&flow.bodies).enumerate();
        let lists: Vec<Lists> = boxes
            .map(|(l, (f, body))| Lists {
                viscosity: vec![nu; f.nu.len()],
                joints: joints(f),
                walls: walls(body),
                pushes: body.pushes.iter().map(|p| index(p.cell)).collect(),
                copies: copies(f, flow.settings.speed_m_s),
                axes: std::array::from_fn(|d| {
                    let light = flow.water.as_ref().map_or(&f.light[d], |w| &w.light[l][d]);
                    axis(f, body, light, d)
                }),
                wet: flow.water.as_ref().map(|w| Wet::new(&w.boxes[l])),
            })
            .collect();
        let conductance = flow.poisson.conductances();
        let levels: Vec<FlowLevel> = flow
            .levels
            .iter()
            .zip(&lists)
            .zip(conductance)
            .enumerate()
            .map(|(l, ((f, a), c))| FlowLevel {
                cells: f.patch.shape.n,
                parent: f.patch.parent,
                low: f.patch.low,
                high: f.patch.high,
                spacing: f.patch.h,
                turn: [f.turn, f.arm[0], f.arm[1]],
                open: f.open.each_ref().map(Vec::as_slice),
                give: f.give.each_ref().map(Vec::as_slice),
                light: f.light.each_ref().map(Vec::as_slice),
                speeds: f.u.each_ref().map(Vec::as_slice),
                conductance: c.each_ref().map(Vec::as_slice),
                pressure: &f.p,
                viscosity: &a.viscosity,
                joints: &a.joints,
                walls: &a.walls,
                pushes: &a.pushes,
                copies: &a.copies,
                axes: &a.axes,
                water: flow
                    .water
                    .as_ref()
                    .zip(a.wet.as_ref())
                    .map(|(water, wet)| wet.lend(water, l, f)),
            })
            .collect();
        let stages: Vec<_> = flow.poisson.grids().collect();
        let mut device = FlowDevice::new(&levels, &stages)?;
        if let Some(sea) = &flow.sea {
            device.set_sea(&lend_sea(sea, &flow.levels))?;
        }
        Ok(Self(device))
    }

    /// Advance all boxes. Returns the friction of the walls of each box.
    pub fn step(
        &mut self,
        set: &FlowSettings,
        times: [f64; 4],
        levels: &mut [Fields],
        bodies: &[Body],
        free: &mut [FlowFree],
    ) -> (FlowReport, Result<Vec<Friction>, rheon_cuda::Error>) {
        let (report, done) = self.0.step(parameters(set, times), free);
        if let Err(e) = done {
            return (report, Err(e));
        }
        let (mut forces, mut pressures) = (&self.0.forces[..], &self.0.pressures[..]);
        let mut all = Vec::new();
        for (f, body) in levels.iter_mut().zip(bodies) {
            let (own, rest) = forces.split_at(3 * body.walls.len());
            forces = rest;
            all.push(Friction(own.as_chunks::<3>().0.to_vec()));
            let (own, rest) = pressures.split_at(body.pushes.len());
            pressures = rest;
            for (push, p) in body.pushes.iter().zip(own) {
                f.p[push.cell] = *p;
            }
        }
        (report, Ok(all))
    }

    /// Copy the speeds and pressures of all boxes to the host.
    pub fn read(
        &mut self,
        levels: &mut [Fields],
        water: Option<&mut Water>,
    ) -> Result<(), rheon_cuda::Error> {
        for (l, f) in levels.iter_mut().enumerate() {
            let speeds = f.u.each_mut().map(Vec::as_mut_slice);
            self.0.read(l, speeds, &mut f.p)?;
        }
        for (l, w) in water.into_iter().flat_map(|w| &mut w.boxes).enumerate() {
            self.0.read_water(l, &mut w.f)?;
        }
        Ok(())
    }
}
