//! Hands a flow to the GPU, which then holds all of its fields.
use super::{
    FlowSettings, VoxelFlow,
    body::{Body, Friction},
    fields::Fields,
    grid::{End, PAD},
};
use rheon_cuda::{
    FlowAxis, FlowCopy, FlowDevice, FlowJoint, FlowLevel, FlowParameters, FlowReport, FlowWall,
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

fn axis(f: &Fields, body: &Body, d: usize) -> FlowAxis {
    let hidden = body.hidden[d].iter();
    let (hidden, hidden_ends, from) = pack(hidden.map(|(q, near)| (*q, near.clone())));
    let mut slowed: BTreeMap<usize, Vec<(usize, f64)>> = BTreeMap::new();
    for (id, w) in body.walls.iter().enumerate() {
        for (q, part) in w.takes[d] {
            if part > 0. && f.give[d][q] > 0. {
                let part = part * f.light[d][q] / f.patch.h.powi(3);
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
        share: j.share,
    });
    each.collect()
}

impl Device {
    pub fn new(flow: &VoxelFlow) -> Result<Self, rheon_cuda::Error> {
        struct Lists {
            viscosity: Vec<f64>,
            joints: Vec<FlowJoint>,
            walls: Vec<FlowWall>,
            pushes: Vec<i32>,
            copies: Vec<FlowCopy>,
            axes: [FlowAxis; 3],
        }
        let nu = flow.settings.kinematic_viscosity_m2_s;
        let boxes = flow.levels.iter().zip(&flow.bodies);
        let lists: Vec<Lists> = boxes
            .map(|(f, body)| Lists {
                viscosity: vec![nu; f.nu.len()],
                joints: joints(f),
                walls: walls(body),
                pushes: body.pushes.iter().map(|p| index(p.cell)).collect(),
                copies: copies(f, flow.settings.speed_m_s),
                axes: std::array::from_fn(|d| axis(f, body, d)),
            })
            .collect();
        let conductance = flow.poisson.conductances();
        let levels: Vec<FlowLevel> = flow
            .levels
            .iter()
            .zip(&lists)
            .zip(conductance)
            .map(|((f, a), c)| FlowLevel {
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
            })
            .collect();
        let stages: Vec<_> = flow.poisson.grids().collect();
        Ok(Self(FlowDevice::new(&levels, &stages)?))
    }

    /// Advance all boxes. Returns the friction of the walls of each box.
    pub fn step(
        &mut self,
        set: &FlowSettings,
        longest: f64,
        levels: &mut [Fields],
        bodies: &[Body],
    ) -> (FlowReport, Result<Vec<Friction>, rheon_cuda::Error>) {
        let (report, done) = self.0.step(FlowParameters {
            speed: set.speed_m_s,
            viscosity: set.kinematic_viscosity_m2_s,
            eddy_constant: set.eddy_constant,
            courant: set.courant,
            tolerance: set.tolerance,
            longest,
        });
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
    pub fn read(&mut self, levels: &mut [Fields]) -> Result<(), rheon_cuda::Error> {
        for (l, f) in levels.iter_mut().enumerate() {
            let speeds = f.u.each_mut().map(Vec::as_mut_slice);
            self.0.read(l, speeds, &mut f.p)?;
        }
        Ok(())
    }
}
