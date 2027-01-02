//! One fluid around fixed bodies on nested boxes, with all fields on device 0.
use super::{Error, MAX_GRID_AXIS, NonNull, c_void, status};

/// Layers around the cells of each box, and one more at the high ends.
const PAD: usize = 2;

/// Side of a parent cell with the four cells and faces behind it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowJoint {
    pub outer: i32,
    pub axis: i32,
    pub cells: [i32; 4],
    pub faces: [i32; 4],
    pub inward: f64,
    pub ease: f64,
    pub apart: f64,
    pub share: [f64; 4],
}

/// Wall with the faces around two points, for each component of the speed.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowWall {
    pub faces: [[[i32; 8]; 3]; 2],
    pub weights: [[[f64; 8]; 3]; 2],
    pub normal: [f64; 3],
    pub area: f64,
    pub reach: f64,
    /// Speeds that the turning body would have at both points.
    pub moves: [[f64; 3]; 2],
    /// Cell with the fluid at the wall.
    pub cell: i32,
}

/// An eighth of a cell of the parent, with a bit for the high half of each
/// axis.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowAround {
    pub to: i32,
    pub from: i32,
    pub part: i32,
}

/// A cell beyond a wall takes the value of a cell, or a fixed one if `from` is
/// negative.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowEdge {
    pub to: i32,
    pub from: i32,
    pub value: f64,
}

/// Water and air in one box, with densities in parts of that of water.
pub struct FlowWater<'a> {
    pub air: f64,
    pub air_viscosity: f64,
    pub gravity: f64,
    /// Height of the lowest cells above the level.
    pub base: f64,
    /// Whether all ends of the tank are walls.
    pub closed: bool,
    /// Ends of the box that touch the parent.
    pub ends: [[bool; 2]; 3],
    pub fraction: &'a [f64],
    pub room: &'a [f64],
    pub give: [&'a [f64]; 3],
    pub light: [&'a [f64]; 3],
    pub around: &'a [FlowAround],
    /// Layers of closed cells, each with the open ones beside it as bits, or
    /// 16 or 32 to follow the cell above or below.
    pub covers: [&'a [[i32; 2]]; 3],
    pub edges: &'a [FlowEdge],
}

/// A speed outside of the tank is `scale` times the one at `from` plus `add`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowCopy {
    pub axis: i32,
    pub to: i32,
    pub from: i32,
    pub scale: f64,
    pub add: f64,
}

/// Lists of one axis of a box. Each range of entries ends where the next one
/// starts, so that the ends hold one more value than the faces.
#[derive(Default)]
pub struct FlowAxis {
    /// Faces around the box that take speeds from the parent.
    pub ghosts: Vec<i32>,
    /// Covered faces with the open ones next to them.
    pub hidden: Vec<i32>,
    pub hidden_ends: Vec<i32>,
    pub hidden_from: Vec<i32>,
    /// Faces that take up friction, with the walls and their parts.
    pub slowed: Vec<i32>,
    pub slowed_ends: Vec<i32>,
    pub slowed_walls: Vec<i32>,
    pub slowed_parts: Vec<f64>,
}

/// One box. All fields share the layout of `cells + 5` values per axis.
pub struct FlowLevel<'a> {
    pub cells: [usize; 3],
    pub parent: usize,
    /// The parent's cells under the box.
    pub low: [usize; 3],
    pub high: [usize; 3],
    pub spacing: f64,
    /// Rate of turning about an axis along X, and distance in Y and Z of the
    /// first values of the fields from the axis.
    pub turn: [f64; 3],
    pub open: [&'a [f64]; 3],
    pub give: [&'a [f64]; 3],
    pub light: [&'a [f64]; 3],
    pub speeds: [&'a [f64]; 3],
    /// Conductances between cells of this box that are both in use.
    pub conductance: [&'a [f64]; 3],
    pub pressure: &'a [f64],
    pub viscosity: &'a [f64],
    /// Sorted by axis.
    pub joints: &'a [FlowJoint],
    pub walls: &'a [FlowWall],
    /// Cells with a pressure that acts on a body.
    pub pushes: &'a [i32],
    pub copies: &'a [FlowCopy],
    pub axes: &'a [FlowAxis; 3],
    pub water: Option<FlowWater<'a>>,
}

/// One grid of the multigrid cycle: first the boxes, then coarser tanks.
pub struct FlowStage<'a> {
    pub cells: [usize; 3],
    pub low: [usize; 3],
    pub conductance: [&'a [f32]; 3],
    pub inverse: &'a [f32],
}

/// What a box needs to know about moving bodies.
pub struct FlowRoom<'a> {
    /// First corner of the box.
    pub origin: [f64; 3],
    /// For both ends of each axis, whether it lets the fluid slip, has given
    /// speeds and touches the parent.
    pub ends: [[[bool; 3]; 2]; 3],
    /// Axis, face beyond a wall of the tank and the face that it mirrors.
    pub mirror: &'a [[i32; 3]],
    /// First cells and ends of the boxes inside of this one.
    pub under: &'a [[i32; 6]],
    /// Cells that the part of each body may have.
    pub cells: &'a [i32],
    /// Volume for fluid in each cell without the moving bodies, with water.
    pub volume: &'a [f64],
}

/// Distance from a body on a grid that moves with it.
pub struct FlowShape<'a> {
    pub counts: [usize; 3],
    pub low: [f64; 3],
    pub spacing: f64,
    pub values: &'a [f32],
}

/// Place and speeds of a moving body.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowPlace {
    pub turn: [[f64; 3]; 3],
    pub place: [f64; 3],
    pub velocity: [f64; 3],
    pub spin: [f64; 3],
}

/// A moving body that the water moves.
#[derive(Clone, Copy, Debug)]
pub struct FlowFree {
    /// Number among the moving bodies.
    pub body: usize,
    pub motion: FlowFreeMotion,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowFreeMotion {
    /// Center of its mass.
    pub center: [f64; 3],
    /// Velocity of the center and spin, at first without the force of the
    /// pressure and after the step with it.
    pub speed: [f64; 6],
    /// Change of the speeds for a force of the pressure over the density.
    pub gain: [[f64; 6]; 6],
}

#[derive(Clone, Copy, Debug)]
pub struct FlowParameters {
    pub speed: f64,
    pub viscosity: f64,
    pub eddy_constant: f64,
    pub courant: f64,
    pub tolerance: f64,
    pub longest: f64,
    /// Time before the step, for the waves of a [FlowSea].
    pub time: f64,
    /// Time by which the water is behind the speeds.
    pub behind: f64,
    /// Longest step that the moving bodies allow.
    pub limit: f64,
}

/// A wave in the frame of the tank.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowSeaPart {
    pub amplitude: f64,
    pub along: [f64; 2],
    pub number: f64,
    pub rate: f64,
    pub met: f64,
    pub phase: f64,
}

/// Waves of a tank and the zones along its sides, by axis and end.
#[derive(Clone, Debug)]
pub struct FlowSea {
    pub parts: Vec<FlowSeaPart>,
    pub depth: f64,
    pub level: f64,
    pub stream: f64,
    pub ends: [[f64; 2]; 2],
    pub zones: [[f64; 2]; 2],
    pub pulls: [[f64; 2]; 2],
    /// Lowest corner of each box, and whether water enters it at the low end
    /// of X.
    pub boxes: Vec<([f64; 3], bool)>,
}

impl FlowParameters {
    fn settings(&self) -> [f64; 9] {
        [
            self.speed,
            self.viscosity,
            self.eddy_constant,
            self.courant,
            self.tolerance,
            self.longest,
            self.time,
            self.behind,
            self.limit,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FlowReport {
    pub dt: f64,
    pub iterations: [usize; 3],
    /// Largest net inflow per volume.
    pub rest: f64,
    /// Rest of the last pressure, in parts of its tolerance.
    pub missed: f64,
    /// Time by which the water moved, if no bodies move.
    pub moved: f64,
}

unsafe extern "C" {
    fn rheon_flow_create(levels: i32, out: *mut *mut c_void) -> i32;
    fn rheon_flow_level(
        owner: *mut c_void,
        integers: *const i32,
        h: f64,
        turn: *const f64,
        fields: *const *const f64,
    ) -> i32;
    fn rheon_flow_lists(
        owner: *mut c_void,
        counts: *const i32,
        joints: *const FlowJoint,
        walls: *const FlowWall,
        push: *const i32,
        copies: *const FlowCopy,
        integers: *const *const i32,
        parts: *const *const f64,
    ) -> i32;
    fn rheon_flow_water(
        owner: *mut c_void,
        numbers: *const f64,
        counts: *const i32,
        fields: *const *const f64,
        around: *const FlowAround,
        covers: *const *const i32,
        edges: *const FlowEdge,
    ) -> i32;
    fn rheon_flow_read_water(owner: *mut c_void, level: i32, fractions: *mut f64) -> i32;
    fn rheon_flow_stage(owner: *mut c_void, integers: *const i32, fields: *const *const f32)
    -> i32;
    fn rheon_flow_ready(owner: *mut c_void) -> i32;
    fn rheon_flow_movers(
        owner: *mut c_void,
        count: i32,
        sizes: *const i32,
        frames: *const f64,
        values: *const *const f32,
        origins: *const f64,
        integers: *const i32,
        lists: *const *const i32,
        rooms: *const i32,
        volumes: *const *const f64,
    ) -> i32;
    fn rheon_flow_place(owner: *mut c_void, poses: *const FlowPlace, ranges: *const i32) -> i32;
    fn rheon_flow_start(
        owner: *mut c_void,
        settings: *const f64,
        report: *mut f64,
        drag: *mut f64,
    ) -> i32;
    fn rheon_flow_sea(
        flow: *mut c_void,
        integers: *const i32,
        numbers: *const f64,
        parts: *const FlowSeaPart,
    ) -> i32;
    fn rheon_flow_step(
        owner: *mut c_void,
        settings: *const f64,
        report: *mut f64,
        forces: *mut f64,
        pressures: *mut f64,
        loads: *mut f64,
        count: i32,
        bodies: *const i32,
        values: *mut f64,
    ) -> i32;
    fn rheon_flow_read(
        owner: *mut c_void,
        level: i32,
        speeds: *const *mut f64,
        pressure: *mut f64,
    ) -> i32;
    fn rheon_flow_destroy(owner: *mut c_void);
}

/// Unique owner of all boxes on the device.
pub struct FlowDevice {
    native: NonNull<c_void>,
    sizes: Vec<usize>,
    water: bool,
    /// Three force components for each wall, box by box.
    pub forces: Vec<f64>,
    /// One value for each pushed cell, box by box.
    pub pressures: Vec<f64>,
    /// For each moving body the force of the pressure, its moment about the
    /// origin, and the same of the friction, over the density.
    pub loads: Vec<[[f64; 3]; 4]>,
}

// SAFETY: The exclusive owner selects device 0 and drains its private stream
// on every call. It holds no thread-local resources or host references.
unsafe impl Send for FlowDevice {}
// SAFETY: Every native call needs exclusive access. A shared reference only
// reaches host memory.
unsafe impl Sync for FlowDevice {}

fn size(cells: [usize; 3]) -> Option<usize> {
    let fits = cells.iter().all(|n| (1..=MAX_GRID_AXIS).contains(n));
    fits.then(|| cells.iter().map(|n| n + 2 * PAD + 1).product())
}

fn check(valid: bool) -> Result<(), Error> {
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidInput)
    }
}

/// Whether each range lies after the one before and ends at `count`.
fn ranges(ends: &[i32], faces: usize, count: usize) -> bool {
    ends.len() == faces + 1
        && ends[0] == 0
        && ends[faces] as usize == count
        && ends.windows(2).all(|w| w[0] <= w[1])
}

impl FlowLevel<'_> {
    fn valid(&self, before: &[[usize; 3]]) -> bool {
        let Some(len) = size(self.cells) else {
            return false;
        };
        let plane = (self.cells[0] + 2 * PAD + 1) * (self.cells[1] + 2 * PAD + 1);
        let parent = match before.get(self.parent) {
            Some(&parent) => parent,
            // The tank is its own parent and has no joints or ghosts.
            None if before.is_empty() && self.parent == 0 => self.cells,
            None => return false,
        };
        let nested = before.is_empty()
            || (0..3).all(|d| {
                self.low[d] < self.high[d]
                    && self.high[d] <= parent[d]
                    && 2 * (self.high[d] - self.low[d]) == self.cells[d]
            });
        let outer = size(parent).unwrap_or(0);
        let all = |v: &[i32], len: usize| v.iter().all(|&q| (0..len as i32).contains(&q));
        let inner = |v: &[i32]| {
            let range = plane as i32..(len - plane) as i32;
            v.iter().all(|q| range.contains(q))
        };
        let fields = [
            self.open,
            self.give,
            self.light,
            self.speeds,
            self.conductance,
        ];
        let axes = self.axes.iter().all(|a| {
            let parts = a.slowed_walls.len();
            all(&a.ghosts, len)
                && all(&a.hidden, len)
                && all(&a.hidden_from, len)
                && ranges(&a.hidden_ends, a.hidden.len(), a.hidden_from.len())
                && all(&a.slowed, len)
                && all(&a.slowed_walls, self.walls.len())
                && ranges(&a.slowed_ends, a.slowed.len(), parts)
                && a.slowed_parts.len() == parts
                && (!before.is_empty() || a.ghosts.is_empty())
        });
        let joints = self.joints.iter().all(|j| {
            (0..3).contains(&j.axis) && all(&[j.outer], outer) && inner(&j.cells) && inner(&j.faces)
        });
        nested
            && len <= i32::MAX as usize
            && self.spacing.is_normal()
            && fields.iter().flatten().all(|v| v.len() == len)
            && self.pressure.len() == len
            && self.viscosity.len() == len
            && axes
            && joints
            && self.joints.windows(2).all(|w| w[0].axis <= w[1].axis)
            && (!before.is_empty() || self.joints.is_empty())
            && self
                .walls
                .iter()
                .all(|w| all(w.faces.as_flattened().as_flattened(), len) && all(&[w.cell], len))
            && self.water.as_ref().is_none_or(|w| {
                let fields = [w.fraction, w.room]
                    .into_iter()
                    .chain(w.give)
                    .chain(w.light);
                let covers = w.covers.iter().flat_map(|c| c.iter());
                fields.into_iter().all(|v| v.len() == len)
                    && (!before.is_empty() || w.around.is_empty())
                    && w.around.iter().all(|c| {
                        all(&[c.to], len) && all(&[c.from], outer) && (0..8).contains(&c.part)
                    })
                    && covers
                        .into_iter()
                        .all(|[q, from]| inner(&[*q]) && (1..=32).contains(from))
                    && w.edges
                        .iter()
                        .all(|c| all(&[c.to], len) && (c.from < len as i32))
            })
            && all(self.pushes, len)
            && self
                .copies
                .iter()
                .all(|c| (0..3).contains(&c.axis) && all(&[c.to, c.from], len))
    }
}

impl FlowDevice {
    /// Copy all boxes to the device, each after its parent.
    pub fn new(levels: &[FlowLevel], stages: &[FlowStage]) -> Result<Self, Error> {
        let cells: Vec<_> = levels.iter().map(|a| a.cells).collect();
        check(!levels.is_empty() && stages.len() >= levels.len())?;
        for (l, a) in levels.iter().enumerate() {
            check(a.valid(&cells[..l]))?;
            check(stages[l].cells == a.cells && stages[l].low == a.low)?;
        }
        for (k, s) in stages.iter().enumerate() {
            let len = size(s.cells).unwrap_or(0);
            check(s.conductance.iter().all(|c| c.len() == len) && s.inverse.len() == len)?;
            if k >= levels.len() {
                let fine = if k == levels.len() {
                    cells[0]
                } else {
                    stages[k - 1].cells
                };
                check(s.low == [0; 3] && s.cells == fine.map(|n| n.div_ceil(2)))?;
            }
        }
        let water = levels[0].water.is_some();
        check(levels[0].low == [0; 3] && levels.iter().all(|a| a.water.is_some() == water))?;
        let mut out = std::ptr::null_mut();
        // SAFETY: Out is a live pointer for the synchronous call.
        status("flow allocation", unsafe {
            rheon_flow_create(levels.len() as i32, &mut out)
        })?;
        let device = Self {
            native: NonNull::new(out).ok_or(Error::InvalidInput)?,
            sizes: cells.iter().filter_map(|&n| size(n)).collect(),
            water,
            forces: vec![0.; 3 * levels.iter().map(|a| a.walls.len()).sum::<usize>()],
            pressures: vec![0.; levels.iter().map(|a| a.pushes.len()).sum()],
            loads: Vec::new(),
        };
        for a in levels {
            device.add(a)?;
        }
        for s in stages {
            let n = [s.cells, s.low].concat();
            let integers: Vec<i32> = n.iter().map(|&n| n as i32).collect();
            let [x, y, z] = s.conductance.map(<[f32]>::as_ptr);
            let fields = [x, y, z, s.inverse.as_ptr()];
            // SAFETY: The checks above fixed all lengths. The call copies the
            // arrays before it returns.
            status("flow grids", unsafe {
                rheon_flow_stage(device.native.as_ptr(), integers.as_ptr(), fields.as_ptr())
            })?;
        }
        // SAFETY: The owner holds all boxes.
        status("flow sums", unsafe {
            rheon_flow_ready(device.native.as_ptr())
        })?;
        Ok(device)
    }

    fn add(&self, a: &FlowLevel) -> Result<(), Error> {
        let n = [&a.cells[..], &[a.parent], &a.low, &a.high].concat();
        let integers: Vec<i32> = n.iter().map(|&n| n as i32).collect();
        let fields = [a.open, a.give, a.light, a.speeds, a.conductance];
        let mut fields: Vec<_> = fields.as_flattened().iter().map(|v| v.as_ptr()).collect();
        fields.extend([a.pressure.as_ptr(), a.viscosity.as_ptr()]);
        let owner = self.native.as_ptr();
        // SAFETY: FlowLevel::valid fixed all lengths. The call copies the
        // arrays before it returns.
        status("flow fields", unsafe {
            rheon_flow_level(
                owner,
                integers.as_ptr(),
                a.spacing,
                a.turn.as_ptr(),
                fields.as_ptr(),
            )
        })?;
        let ends = [1, 2, 3].map(|d| a.joints.iter().filter(|j| j.axis < d).count());
        let mut counts = vec![a.joints.len()];
        counts.extend(ends);
        counts.extend([a.walls.len(), a.pushes.len(), a.copies.len()]);
        for x in a.axes {
            counts.extend([
                x.ghosts.len(),
                x.hidden.len(),
                x.hidden_from.len(),
                x.slowed.len(),
                x.slowed_walls.len(),
            ]);
        }
        let counts: Vec<i32> = counts.into_iter().map(|n| n as i32).collect();
        let lists = a.axes.each_ref().map(|x| {
            [
                x.ghosts.as_ptr(),
                x.hidden.as_ptr(),
                x.hidden_ends.as_ptr(),
                x.hidden_from.as_ptr(),
                x.slowed.as_ptr(),
                x.slowed_ends.as_ptr(),
                x.slowed_walls.as_ptr(),
            ]
        });
        let parts = a.axes.each_ref().map(|x| x.slowed_parts.as_ptr());
        // SAFETY: The counts come from the lists, whose indices valid()
        // checked. The structures have the C layout of flow.cuh.
        status("flow lists", unsafe {
            rheon_flow_lists(
                owner,
                counts.as_ptr(),
                a.joints.as_ptr(),
                a.walls.as_ptr(),
                a.pushes.as_ptr(),
                a.copies.as_ptr(),
                lists.as_flattened().as_ptr(),
                parts.as_ptr(),
            )
        })?;
        a.water.as_ref().map_or(Ok(()), |w| self.add_water(w))
    }

    fn add_water(&self, w: &FlowWater) -> Result<(), Error> {
        let numbers = [w.air, w.air_viscosity, w.gravity, w.base];
        let covers = w.covers.map(<[_]>::len);
        let counts = [&[w.around.len()][..], &covers, &[w.edges.len()]].concat();
        let mut counts: Vec<i32> = counts.into_iter().map(|n| n as i32).collect();
        counts.extend(w.ends.as_flattened().iter().map(|&end| i32::from(end)));
        counts.push(i32::from(w.closed));
        let fields = [w.fraction, w.room]
            .into_iter()
            .chain(w.give)
            .chain(w.light);
        let fields: Vec<_> = fields.map(<[f64]>::as_ptr).collect();
        let covers = w.covers.map(|c| c.as_flattened().as_ptr());
        // SAFETY: FlowLevel::valid fixed all lengths and indices. The call
        // copies the arrays before it returns.
        status("flow water", unsafe {
            rheon_flow_water(
                self.native.as_ptr(),
                numbers.as_ptr(),
                counts.as_ptr(),
                fields.as_ptr(),
                w.around.as_ptr(),
                covers.as_ptr(),
                w.edges.as_ptr(),
            )
        })
    }

    /// Let bodies move through the boxes, whose fields must not hold them yet.
    pub fn add_movers(&mut self, shapes: &[FlowShape], rooms: &[FlowRoom]) -> Result<(), Error> {
        check(self.loads.is_empty() && !shapes.is_empty())?;
        check(rooms.len() == self.sizes.len())?;
        for s in shapes {
            let fits = s.counts.iter().all(|n| (2..1 << 20).contains(n));
            let count = s.counts.iter().try_fold(1usize, |a, &n| a.checked_mul(n));
            check(fits && count == Some(s.values.len()) && s.spacing.is_normal())?;
        }
        for (a, &len) in rooms.iter().zip(&self.sizes) {
            let inside = |q: &i32| (0..len as i32).contains(q);
            check(a.volume.len() == if self.water { len } else { 0 })?;
            let mirrors = a.mirror.iter();
            check(
                a.cells.len() == shapes.len()
                    && a.cells.iter().all(|&n| n >= 0)
                    && mirrors
                        .map(|[d, a, b]| (0..3).contains(d) && inside(a) && inside(b))
                        .all(|fits| fits),
            )?;
        }
        let sizes: Vec<i32> = shapes
            .iter()
            .flat_map(|s| s.counts.map(|n| n as i32))
            .collect();
        let frames: Vec<f64> = shapes
            .iter()
            .flat_map(|s| [s.low[0], s.low[1], s.low[2], s.spacing])
            .collect();
        let values: Vec<_> = shapes.iter().map(|s| s.values.as_ptr()).collect();
        let origins: Vec<f64> = rooms.iter().flat_map(|a| a.origin).collect();
        let mut integers = Vec::new();
        for a in rooms {
            integers.extend(
                a.ends
                    .as_flattened()
                    .as_flattened()
                    .iter()
                    .map(|&b| i32::from(b)),
            );
            integers.extend([a.mirror.len() as i32, a.under.len() as i32]);
        }
        let lists: Vec<_> = rooms
            .iter()
            .flat_map(|a| {
                [
                    a.mirror.as_flattened().as_ptr(),
                    a.under.as_flattened().as_ptr(),
                ]
            })
            .collect();
        let cells: Vec<i32> = rooms.iter().flat_map(|a| a.cells.iter().copied()).collect();
        let volumes: Vec<_> = rooms.iter().map(|a| a.volume.as_ptr()).collect();
        // SAFETY: The checks above fixed all lengths and indices. The call
        // copies the arrays before it returns.
        status("moving bodies", unsafe {
            rheon_flow_movers(
                self.native.as_ptr(),
                shapes.len() as i32,
                sizes.as_ptr(),
                frames.as_ptr(),
                values.as_ptr(),
                origins.as_ptr(),
                integers.as_ptr(),
                lists.as_ptr(),
                cells.as_ptr(),
                volumes.as_ptr(),
            )
        })?;
        self.loads = vec![[[0.; 3]; 4]; shapes.len()];
        Ok(())
    }

    /// Put the moving bodies at new places. The ranges hold the first cell and
    /// the cells per axis of the changed part of each box, each followed by
    /// those of the part of every body.
    pub fn place(&mut self, bodies: &[FlowPlace], ranges: &[[i32; 6]]) -> Result<(), Error> {
        check(!bodies.is_empty() && bodies.len() == self.loads.len())?;
        check(ranges.len() == self.sizes.len() * (1 + bodies.len()))?;
        // SAFETY: The lengths fit. The native side checks the room for walls.
        status("moving bodies", unsafe {
            rheon_flow_place(
                self.native.as_ptr(),
                bodies.as_ptr(),
                ranges.as_flattened().as_ptr(),
            )
        })
    }

    /// Keep up waves at the sides of the tank. Call this at most once.
    pub fn set_sea(&mut self, sea: &FlowSea) -> Result<(), Error> {
        let count = i32::try_from(sea.parts.len()).map_err(|_| Error::InvalidInput)?;
        check(self.water && sea.boxes.len() == self.sizes.len())?;
        let inlets = sea.boxes.iter().map(|b| i32::from(b.1));
        let integers: Vec<i32> = std::iter::once(count).chain(inlets).collect();
        let sides = [sea.ends, sea.zones, sea.pulls];
        let origins = sea.boxes.iter().flat_map(|b| b.0);
        let numbers: Vec<f64> = [sea.depth, sea.level, sea.stream]
            .into_iter()
            .chain(sides.as_flattened().as_flattened().iter().copied())
            .chain(origins)
            .collect();
        // SAFETY: There is one integer for each box after the count, and 15
        // numbers come before the three of each box.
        status("flow sea", unsafe {
            rheon_flow_sea(
                self.native.as_ptr(),
                integers.as_ptr(),
                numbers.as_ptr(),
                sea.parts.as_ptr(),
            )
        })
    }

    /// Find the length of the next step of a flow with moving bodies. With
    /// water the loads then hold the friction of this step. The second value
    /// is the time by which water and bodies move.
    pub fn start(&mut self, p: FlowParameters) -> Result<[f64; 2], Error> {
        let mut out = [0.; 7];
        // SAFETY: The settings have nine values, the report seven, and the
        // loads twelve per body.
        status("flow step", unsafe {
            rheon_flow_start(
                self.native.as_ptr(),
                p.settings().as_ptr(),
                out.as_mut_ptr(),
                self.loads
                    .as_flattened_mut()
                    .as_flattened_mut()
                    .as_mut_ptr(),
            )
        })?;
        Ok([out[0], out[6]])
    }

    /// Advance all boxes. Fills the forces and pressures at the walls. The
    /// fields are of no use after an error. With moving bodies the longest
    /// step is the one to take, after [Self::start] and [Self::place].
    pub fn step(
        &mut self,
        p: FlowParameters,
        free: &mut [FlowFree],
    ) -> (FlowReport, Result<(), Error>) {
        let fits = free.iter().all(|f| f.body < self.loads.len());
        if let Err(e) = check(fits && (free.is_empty() || self.water)) {
            return (FlowReport::default(), Err(e));
        }
        let bodies: Vec<i32> = free.iter().map(|f| f.body as i32).collect();
        let mut values: Vec<_> = free.iter().map(|f| f.motion).collect();
        let mut out = [0.; 7];
        out[0] = p.longest;
        // SAFETY: Forces, pressures and loads have room for the lists of all
        // boxes and for all bodies. Each free body has 45 values.
        let code = unsafe {
            rheon_flow_step(
                self.native.as_ptr(),
                p.settings().as_ptr(),
                out.as_mut_ptr(),
                self.forces.as_mut_ptr(),
                self.pressures.as_mut_ptr(),
                self.loads
                    .as_flattened_mut()
                    .as_flattened_mut()
                    .as_mut_ptr(),
                bodies.len() as i32,
                bodies.as_ptr(),
                values.as_mut_ptr().cast(),
            )
        };
        for (free, motion) in free.iter_mut().zip(values) {
            free.motion = motion;
        }
        let report = FlowReport {
            dt: out[0],
            iterations: [out[1], out[2], out[3]].map(|n| n as usize),
            rest: out[4],
            missed: out[5],
            moved: out[6],
        };
        (report, status("flow step", code))
    }

    /// Copy the speeds and the pressure of one box.
    pub fn read(
        &mut self,
        level: usize,
        speeds: [&mut [f64]; 3],
        pressure: &mut [f64],
    ) -> Result<(), Error> {
        let len = *self.sizes.get(level).ok_or(Error::InvalidInput)?;
        check(speeds.iter().all(|u| u.len() == len) && pressure.len() == len)?;
        let speeds = speeds.map(<[f64]>::as_mut_ptr);
        // SAFETY: All four arrays have the size of the box.
        status("flow fields", unsafe {
            rheon_flow_read(
                self.native.as_ptr(),
                level as i32,
                speeds.as_ptr(),
                pressure.as_mut_ptr(),
            )
        })
    }
}

impl FlowDevice {
    /// Copy the fractions of water of one box. Needs a flow with water.
    pub fn read_water(&mut self, level: usize, fractions: &mut [f64]) -> Result<(), Error> {
        let len = *self.sizes.get(level).ok_or(Error::InvalidInput)?;
        check(self.water && fractions.len() == len)?;
        // SAFETY: The array has the size of the box, which holds water.
        status("flow water", unsafe {
            rheon_flow_read_water(self.native.as_ptr(), level as i32, fractions.as_mut_ptr())
        })
    }
}

impl Drop for FlowDevice {
    fn drop(&mut self) {
        // SAFETY: This is the only owner. The stream has no pending work.
        unsafe { rheon_flow_destroy(self.native.as_ptr()) }
    }
}
