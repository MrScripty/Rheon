//! One fluid of constant density that flows past bodies at rest or in motion,
//! or water with air above it.
//!
//! The tank holds cubes of equal size. Boxes inside of each other, each with
//! half the spacing of the one around it, put small cubes only near the
//! bodies. See `docs/implementation/voxel-flow.md`.
mod body;
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
mod cuda;
#[cfg(all(test, feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
mod cuda_tests;
mod fields;
mod floating;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod floating_tests;
mod grid;
mod mixture;
mod momentum;
mod moving;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod moving_tests;
mod plane;
mod poisson;
mod sea;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod sea_tests;
mod shape;
mod sides;
mod surface;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod surface_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
use crate::{CollisionMesh, CutCellError};
use body::{Body, Friction};
use fields::Fields;
pub use floating::FlowMass;
pub use grid::{FlowBox, FlowEnd, FlowGrid};
use poisson::Poisson;
pub use sea::{FlowSea, FlowWave};
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum FlowError {
    /// A value is not finite, has the wrong sign or is out of range.
    InvalidSettings,
    /// The tank or a box has more than 1000 cells along an axis, or a box does
    /// not fit into the one around it with two cells to spare.
    InvalidGrid,
    Geometry(CutCellError),
    /// The pressure iterations did not reach the tolerance. Holds the
    /// remaining part of it.
    Pressure(f64),
    /// A speed or a load is no longer finite.
    Unstable,
    /// The GPU is missing, too small or has failed.
    Cuda(String),
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSettings => f.write_str("invalid flow settings"),
            Self::InvalidGrid => {
                f.write_str("a box of the flow grid is too large or does not fit into its parent")
            }
            Self::Geometry(e) => e.fmt(f),
            Self::Pressure(rest) => {
                write!(f, "pressure error is {rest:.1e} times the tolerance")
            }
            Self::Unstable => f.write_str("the flow is not finite"),
            Self::Cuda(e) => f.write_str(e),
        }
    }
}
impl std::error::Error for FlowError {}

impl From<CutCellError> for FlowError {
    fn from(e: CutCellError) -> Self {
        Self::Geometry(e)
    }
}

/// Fluid that enters at the low end of X and leaves at the high end, where
/// the pressure is zero. The other four walls let it slip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowSettings {
    pub speed_m_s: f64,
    pub density_kg_m3: f64,
    pub kinematic_viscosity_m2_s: f64,
    /// Constant of the WALE model for eddies smaller than a cell, often 0.5.
    /// Use 0 for a laminar flow.
    pub eddy_constant: f64,
    /// Cells that the fluid may cross per step, summed over the axes. The
    /// largest value is 1.2.
    pub courant: f64,
    /// Root mean square of the net flow of the cells that may remain after a
    /// step, in parts of the flow of the stream through one of their sides.
    pub tolerance: f64,
    /// For bodies that turn, such as a propeller.
    pub turn: Option<FlowTurn>,
    /// For water with air above it. The density and the viscosity of the
    /// settings are then those of the water.
    pub surface: Option<FlowSurface>,
}

/// Air above water, and the weight of both along Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowSurface {
    pub gravity_m_s2: f64,
    /// Height of the water at the start and far away.
    pub level_m: f64,
    pub air_density_kg_m3: f64,
    pub air_viscosity_m2_s: f64,
}

impl FlowSurface {
    /// Air at room temperature.
    pub fn new(level_m: f64) -> Self {
        Self {
            gravity_m_s2: 9.81,
            level_m,
            air_density_kg_m3: 1.2,
            air_viscosity_m2_s: 1.5e-5,
        }
    }
}

/// Steady turning of all bodies about an axis along X, positive from Y to Z.
/// The grid turns with them. So the tank must be much wider than the bodies,
/// and the speed of its side walls does not matter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowTurn {
    pub rate_rad_s: f64,
    /// Y and Z of the axis.
    pub center_m: [f64; 2],
}

impl FlowSettings {
    pub fn new(speed_m_s: f64, density_kg_m3: f64, kinematic_viscosity_m2_s: f64) -> Self {
        Self {
            speed_m_s,
            density_kg_m3,
            kinematic_viscosity_m2_s,
            eddy_constant: 0.,
            courant: 1.,
            tolerance: 1e-5,
            turn: None,
            surface: None,
        }
    }

    fn valid(&self) -> bool {
        let positive = |v: f64| v.is_normal() && v > 0.;
        positive(self.speed_m_s)
            && positive(self.density_kg_m3)
            && (0. ..f64::INFINITY).contains(&self.kinematic_viscosity_m2_s)
            && (0. ..=1.).contains(&self.eddy_constant)
            && positive(self.courant)
            && self.courant <= 1.2
            && (1e-10..=1e-2).contains(&self.tolerance)
            && self.surface.is_none_or(|s| {
                let finite = |v: f64| (0. ..f64::INFINITY).contains(&v);
                finite(s.gravity_m_s2)
                    && s.level_m.is_finite()
                    && positive(s.air_density_kg_m3)
                    && finite(s.air_viscosity_m2_s)
                    && self.turn.is_none()
            })
            && self.turn.is_none_or(|t| {
                t.rate_rad_s.is_finite() && t.center_m.iter().all(|c| c.is_finite())
            })
    }
}

/// Force of the fluid on a body and its moment about the origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlowLoad {
    pub pressure_n: [f64; 3],
    pub friction_n: [f64; 3],
    pub pressure_nm: [f64; 3],
    pub friction_nm: [f64; 3],
}

impl FlowLoad {
    pub fn force_n(&self) -> [f64; 3] {
        std::array::from_fn(|d| self.pressure_n[d] + self.friction_n[d])
    }

    /// Moment about a point.
    pub fn moment_nm(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [fx, fy, fz] = self.force_n();
        let arm = [y * fz - z * fy, z * fx - x * fz, x * fy - y * fx];
        std::array::from_fn(|d| self.pressure_nm[d] + self.friction_nm[d] - arm[d])
    }
}

/// Place of a moving body. At the start the mesh keeps its own coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowPose {
    /// Where the origin of the mesh is.
    pub place_m: [f64; 3],
    /// Rows of the rotation from the axes of the mesh to those of the tank.
    pub turn: [[f64; 3]; 3],
}

impl Default for FlowPose {
    fn default() -> Self {
        Self {
            place_m: [0.; 3],
            turn: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        }
    }
}

/// Speeds of a moving body.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlowMotion {
    /// Velocity of the origin of the mesh.
    pub velocity_m_s: [f64; 3],
    /// Right-handed turning about that origin, along the axes of the tank.
    pub spin_rad_s: [f64; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlowStep {
    pub time_s: f64,
    pub dt_s: f64,
    /// Pressure iterations of the three stages.
    pub iterations: [usize; 3],
    /// Largest net inflow of a cell during the step, in parts of its volume.
    pub net_inflow: f64,
}

pub struct VoxelFlow {
    settings: FlowSettings,
    /// The tank and then the boxes, each after its parent.
    levels: Vec<Fields>,
    poisson: Poisson,
    /// What each box holds of the bodies.
    bodies: Vec<Body>,
    sources: Vec<Vec<f64>>,
    change: Vec<Vec<f64>>,
    loads: Vec<FlowLoad>,
    water: Option<mixture::Water>,
    sea: Option<sea::Sea>,
    moving: Option<moving::Moving>,
    /// Order of the sweeps of the water.
    odd: bool,
    time: f64,
    /// Length of the last step, or zero before the first one.
    last: f64,
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    device: Option<cuda::Device>,
    /// Whether the GPU holds newer fields.
    stale: bool,
}

/// Length of a step in s, pressure iterations, largest net flow of a cell per
/// volume and friction of the walls of each box.
type Moved = (f64, [usize; 3], f64, Vec<Friction>);

/// Stages of a Runge-Kutta method that keeps the total variation low. Each
/// takes a part of the speeds at the start and a part of the moved ones.
const STAGES: [[f64; 2]; 3] = [[0., 1.], [0.75, 0.25], [1. / 3., 2. / 3.]];

impl VoxelFlow {
    /// The bodies may pass through the slip walls and the ends of boxes.
    /// `limit` bounds the memory for their geometry in bytes.
    pub fn new(
        grid: &FlowGrid,
        meshes: &[&CollisionMesh],
        settings: FlowSettings,
        limit: usize,
    ) -> Result<Self, FlowError> {
        Self::with_moving(grid, meshes, &[], settings, limit)
    }

    /// The same with bodies that move at the speeds of [Self::set_motion].
    /// Their numbers follow those of the fixed ones. Parts of them that are
    /// thinner than a cell may vanish. They cannot be combined with a turning
    /// grid yet.
    pub fn with_moving(
        grid: &FlowGrid,
        meshes: &[&CollisionMesh],
        moving: &[&CollisionMesh],
        settings: FlowSettings,
        limit: usize,
    ) -> Result<Self, FlowError> {
        if !settings.valid()
            || !moving.is_empty() && settings.turn.is_some()
            || moving.len() >= usize::from(u8::MAX)
        {
            return Err(FlowError::InvalidSettings);
        }
        let patches = grid.patches()?;
        let stream = grid.ends[0][0] == FlowEnd::Inlet;
        let fields = patches.iter().map(|p| Fields::new(p, &settings, stream));
        let mut levels: Vec<Fields> = fields.collect();
        let mut bodies: Vec<Body> = Vec::new();
        for l in (0..levels.len()).rev() {
            let children: Vec<_> = (l + 1..levels.len())
                .filter(|&c| patches[c].parent == l)
                .collect();
            let (a, b) = levels.split_at_mut(l + 1);
            let finer: Vec<&Fields> = children.iter().map(|c| &b[c - l - 1]).collect();
            bodies.push(Body::new(&mut a[l], &finer, meshes, limit)?);
            if l > 0 {
                let parent = a[patches[l].parent].patch.shape;
                a[l].join(parent);
            }
        }
        bodies.reverse();
        let zero = || {
            let sizes = levels.iter().map(|f| f.p.len());
            sizes.map(|n| vec![0.; n]).collect::<Vec<_>>()
        };
        let finest = patches.iter().map(|p| p.h).fold(f64::MAX, f64::min);
        let mut flow = Self {
            poisson: Poisson::new(&levels),
            sources: zero(),
            change: zero(),
            loads: vec![FlowLoad::default(); meshes.len() + moving.len()],
            water: None,
            sea: None,
            moving: None,
            odd: false,
            settings,
            bodies,
            levels,
            time: 0.,
            last: 0.,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            device: None,
            stale: false,
        };
        if !moving.is_empty() {
            let movers = moving.iter().map(|m| moving::Mover::new(m, finest));
            let mut all = moving::Moving::new(&mut flow.levels, movers.collect(), meshes.len());
            all.advance(&mut flow.levels, &flow.bodies, 0., 1.);
            flow.poisson.refresh(&flow.levels);
            flow.moving = Some(all);
        }
        flow.water = settings
            .surface
            .map(|set| mixture::Water::new(set, &settings, &flow.levels));
        flow.load_water();
        // Start with the flow that has no swirl.
        flow.exchange();
        flow.project(1e-3 * settings.tolerance, &[])?;
        Ok(flow)
    }

    /// Set the speeds that a moving body has after the time given to the next
    /// [Self::step]. They change evenly until then, also if the step turns
    /// out shorter. The first speeds hold from the start.
    pub fn set_motion(&mut self, body: usize, motion: FlowMotion) -> Result<(), FlowError> {
        let fixed = self.fixed_count();
        let moving = self.moving.as_mut().ok_or(FlowError::InvalidSettings)?;
        moving.check(&motion)?;
        let id = body.checked_sub(fixed).ok_or(FlowError::InvalidSettings)?;
        let mover = moving.movers.get_mut(id);
        mover.ok_or(FlowError::InvalidSettings)?.target = motion;
        Ok(())
    }

    /// Put a moving body somewhere else. Call this before the first step.
    pub fn set_pose(&mut self, body: usize, pose: FlowPose) -> Result<(), FlowError> {
        let fixed = self.fixed_count();
        let moving = self.moving.as_mut().ok_or(FlowError::InvalidSettings)?;
        let id = body.checked_sub(fixed).ok_or(FlowError::InvalidSettings)?;
        let mover = moving.movers.get_mut(id);
        if !pose.valid() {
            return Err(FlowError::InvalidSettings);
        }
        mover.ok_or(FlowError::InvalidSettings)?.pose = pose;
        self.last = 0.;
        self.move_bodies(0., 1.);
        self.poisson.refresh(&self.levels);
        self.load_water();
        self.exchange();
        self.project(1e-3 * self.settings.tolerance, &[])?;
        Ok(())
    }

    /// Let the water move a body from now on, also against gravity. This
    /// needs [FlowSettings::surface]. Speeds of [Self::set_motion] only hold
    /// where [FlowMass::free] says so.
    pub fn release(&mut self, body: usize, mass: FlowMass) -> Result<(), FlowError> {
        if self.water.is_none() {
            return Err(FlowError::InvalidSettings);
        }
        self.mover(body)?.release(mass)
    }

    /// Push a free body with a force at its center and a moment, both along
    /// the axes of the tank, until another call.
    pub fn push(
        &mut self,
        body: usize,
        force_n: [f64; 3],
        moment_nm: [f64; 3],
    ) -> Result<(), FlowError> {
        let free = self.mover(body)?.free.as_mut();
        let ([a, b, c], [d, e, f]) = (force_n, moment_nm);
        if ![a, b, c, d, e, f].iter().all(|v| v.is_finite()) {
            return Err(FlowError::InvalidSettings);
        }
        free.ok_or(FlowError::InvalidSettings)?.push = [a, b, c, d, e, f];
        Ok(())
    }

    fn mover(&mut self, body: usize) -> Result<&mut moving::Mover, FlowError> {
        let id = body.checked_sub(self.fixed_count());
        let all = self.moving.as_mut().map(|m| &mut m.movers);
        let mover = all.zip(id).and_then(|(all, id)| all.get_mut(id));
        mover.ok_or(FlowError::InvalidSettings)
    }

    /// Speeds of a moving body, or nothing for a fixed one.
    pub fn motion(&self, body: usize) -> Option<FlowMotion> {
        let id = body.checked_sub(self.fixed_count())?;
        Some(self.moving.as_ref()?.movers.get(id)?.motion)
    }

    /// Place of a moving body at the present time, or nothing for a fixed one.
    pub fn pose(&self, body: usize) -> Option<FlowPose> {
        let id = body.checked_sub(self.fixed_count())?;
        let mover = self.moving.as_ref()?.movers.get(id)?;
        // With water the places are half a step behind the speeds.
        let behind = if self.water.is_some() {
            0.5 * self.last
        } else {
            0.
        };
        Some(mover.pose_after(behind))
    }

    fn fixed_count(&self) -> usize {
        self.loads.len() - self.moving.as_ref().map_or(0, |m| m.movers.len())
    }

    pub fn cell_count(&self) -> usize {
        self.levels.iter().map(|f| f.patch.shape.cells()).sum()
    }

    pub fn time_s(&self) -> f64 {
        self.time
    }

    /// Load on each body at the end of the last step.
    pub fn loads(&self) -> &[FlowLoad] {
        &self.loads
    }

    /// Pressure in Pa, with the weight of the water, and velocity in m/s in
    /// the smallest cell that holds a point, or nothing outside of the tank. Both are zero in solid cells.
    /// Turning bodies and points keep their places, and the velocity has the
    /// directions of the axes that turn with them.
    /// Call [Self::fetch] first if the flow is on the GPU.
    pub fn sample(&self, point_m: [f64; 3]) -> Option<(f64, [f64; 3])> {
        self.levels.iter().enumerate().rev().find_map(|(l, f)| {
            let (shape, h) = (f.patch.shape, f.patch.h);
            let at = |d: usize| (point_m[d] - f.patch.origin[d]) / h;
            let p: [f64; 3] = std::array::from_fn(at);
            if !(0..3).all(|d| p[d] >= 0. && p[d] < shape.n[d] as f64) {
                return None;
            }
            let q = shape.cell(p.map(|p| p as usize));
            let speed = std::array::from_fn(|d| {
                let t = shape.stride[d];
                let open = f.open[d][q] + f.open[d][q + t];
                let flow = f.flow[d][q] + f.flow[d][q + t];
                let solid = f.solid(d, q / shape.m[0] % shape.m[1], q / shape.stride[2]);
                if open > 0. { flow / open + solid } else { 0. }
            });
            let water = self.water.as_ref();
            let pressure = water.map_or(f.p[q], |w| w.pressure(l, f, q));
            Some((pressure * self.settings.density_kg_m3, speed))
        })
    }

    /// Part of the smallest cell at a point that no body fills, or nothing
    /// outside of the tank. Call [Self::fetch] first if the flow is on the GPU.
    pub fn open_at(&self, point_m: [f64; 3]) -> Option<f64> {
        self.levels.iter().enumerate().rev().find_map(|(l, f)| {
            let at = |d: usize| (point_m[d] - f.patch.origin[d]) / f.patch.h;
            let p: [f64; 3] = std::array::from_fn(at);
            if !(0..3).all(|d| p[d] >= 0. && p[d] < f.patch.shape.n[d] as f64) {
                return None;
            }
            let q = f.patch.shape.cell(p.map(|p| p as usize));
            let sides = (0..3).map(|d| f.open[d][q] + f.open[d][q + f.patch.shape.stride[d]]);
            let water = self.water.as_ref();
            Some(water.map_or_else(|| sides.sum::<f64>() / 6., |w| w.boxes[l].room[q]))
        })
    }

    /// Move the flow to the first NVIDIA GPU, where all later steps run. The
    /// results differ from those of the CPU only by rounding and by what the
    /// pressure tolerance leaves. Needs the `cuda` feature.
    pub fn use_cuda(&mut self) -> Result<(), FlowError> {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            self.fetch()?;
            let failed = |e: rheon_cuda::Error| FlowError::Cuda(e.to_string());
            self.with_movers(0., |moving, levels, _| moving.lift(levels));
            self.poisson.refresh(&self.levels);
            self.load_water();
            let mut device = cuda::Device::new(self).map_err(failed)?;
            if let Some(moving) = &mut self.moving {
                device.add_moving(moving, &self.levels).map_err(failed)?;
            }
            self.with_movers(0., |moving, levels, _| moving.restore(levels));
            self.device = Some(device);
            Ok(())
        }
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        Err(FlowError::Cuda("built without the cuda feature".into()))
    }

    /// Copy the fields from the GPU, for [Self::sample]. Does nothing if the
    /// host holds the newest ones.
    pub fn fetch(&mut self) -> Result<(), FlowError> {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if self.stale && self.device.is_some() {
            self.with_movers(0., |moving, levels, _| moving.restore(levels));
        }
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if let Some(device) = self.device.as_mut().filter(|_| self.stale) {
            let read = device.read(&mut self.levels, self.water.as_mut());
            read.map_err(|e| FlowError::Cuda(e.to_string()))?;
            for f in &mut self.levels {
                f.set_flows();
            }
        }
        self.stale = false;
        Ok(())
    }

    /// Advance on the GPU. Returns the length of the step, the iterations,
    /// the largest net flow per volume and the friction of all walls.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    fn step_cuda(&mut self, longest: f64) -> Result<Option<Moved>, FlowError> {
        let Some(device) = &mut self.device else {
            return Ok(None);
        };
        self.stale = true;
        let whole = longest;
        let mut longest = longest;
        let last = self.last;
        let mut free = Vec::new();
        if let Some(moving) = &mut self.moving {
            let most = longest.min(moving.longest(&self.levels));
            let started = device.start(&self.settings, [most, self.time, last]);
            longest = started.map_err(|e| match e {
                rheon_cuda::Error::Breakdown => FlowError::Unstable,
                e => FlowError::Cuda(e.to_string()),
            })?;
            let before = moving.poses().to_vec();
            let part = longest / whole;
            let moved = if self.water.is_some() {
                0.5 * (last + longest)
            } else {
                longest
            };
            let placed = device.place(moving, &self.levels, moved, part);
            placed.map_err(|e| FlowError::Cuda(e.to_string()))?;
            if let Some(set) = &self.settings.surface {
                let (density, gravity) = (self.settings.density_kg_m3, set.gravity_m_s2);
                free = device.launch(moving, &before, density, gravity, [longest, part])?;
            }
        }
        let (report, friction) = device.step(
            &self.settings,
            [longest, self.time, last],
            &mut self.levels,
            &self.bodies,
            &mut free,
        );
        for body in free {
            if let Some(moving) = &mut self.moving {
                moving.movers[body.body].settle(body.motion.speed);
            }
        }
        let friction = friction.map_err(|e| match e {
            rheon_cuda::Error::Breakdown if report.dt > 0. && report.missed.is_finite() => {
                FlowError::Pressure(report.missed)
            }
            rheon_cuda::Error::Breakdown => FlowError::Unstable,
            e => FlowError::Cuda(e.to_string()),
        })?;
        Ok(Some((report.dt, report.iterations, report.rest, friction)))
    }

    /// Advance by at most `longest` seconds.
    pub fn step(&mut self, longest: f64) -> Result<FlowStep, FlowError> {
        if !(longest > 0. && longest.is_finite()) {
            return Err(FlowError::InvalidSettings);
        }
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        let moved = self.step_cuda(longest)?;
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        let moved: Option<Moved> = None;
        let on_host = moved.is_none();
        let (dt, iterations, rest, friction) = match moved {
            Some(moved) => moved,
            None => self.step_host(longest)?,
        };
        self.loads.fill(FlowLoad::default());
        let density = self.settings.density_kg_m3;
        let boxes = self.bodies.iter().zip(&self.levels).zip(&friction);
        let pressure = |l: usize, q: usize| match &self.water {
            // The GPU adds the weight of the water itself.
            Some(water) if on_host => water.pressure(l, &self.levels[l], q),
            _ => self.levels[l].p[q],
        };
        for (l, ((body, f), friction)) in boxes.enumerate() {
            let pressure = |q| pressure(l, q);
            body.add_loads(f, friction, density, pressure, &mut self.loads);
        }
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if let (false, true, Some(device)) = (on_host, self.moving.is_some(), &self.device) {
            let fixed = self.fixed_count();
            for (load, parts) in self.loads[fixed..].iter_mut().zip(device.loads()) {
                let [push, push_moment, drag, drag_moment] = parts.map(|v| v.map(|v| v * density));
                *load = FlowLoad {
                    pressure_n: push,
                    friction_n: drag,
                    pressure_nm: push_moment,
                    friction_nm: drag_moment,
                };
            }
        }
        if let Some(moving) = self.moving.as_ref().filter(|_| on_host) {
            for (l, (body, f)) in moving.bodies.iter().zip(&self.levels).enumerate() {
                body.add_pushes(f, density, |q| pressure(l, q), &mut self.loads);
                // With water the friction acts before the bodies move.
                if let Some(friction) = friction.get(self.levels.len() + l) {
                    body.add_drag(friction, density, &mut self.loads);
                }
            }
            for (load, drag) in self.loads.iter_mut().zip(&moving.drag) {
                for d in 0..3 {
                    load.friction_n[d] += drag.friction_n[d];
                    load.friction_nm[d] += drag.friction_nm[d];
                }
            }
        }
        let finite = |load: &FlowLoad| load.force_n().iter().all(|f| f.is_finite());
        if !self.loads.iter().all(finite) {
            return Err(FlowError::Unstable);
        }
        self.time += dt;
        self.last = dt;
        Ok(FlowStep {
            time_s: self.time,
            dt_s: dt,
            iterations,
            net_inflow: rest * dt,
        })
    }

    fn step_host(&mut self, longest: f64) -> Result<Moved, FlowError> {
        if self.water.is_some() {
            return self.step_surface(longest);
        }
        let set = self.settings;
        for f in &mut self.levels {
            for d in 0..3 {
                f.old[d].copy_from_slice(&f.u[d]);
            }
            f.viscosity(set.kinematic_viscosity_m2_s, set.eddy_constant);
        }
        let fastest = self.levels.iter().map(Fields::rate).fold(0., f64::max);
        let mut dt = longest.min(set.courant / fastest);
        if dt.is_nan() {
            return Err(FlowError::Unstable);
        }
        if let Some(moving) = &self.moving {
            dt = dt.min(moving.longest(&self.levels));
            self.move_bodies(dt, dt / longest);
            self.poisson.refresh(&self.levels);
        }
        let mut friction: Vec<Friction> = Vec::new();
        let mut iterations = [0; 3];
        for (stage, parts) in STAGES.into_iter().enumerate() {
            let last = stage + 1 == STAGES.len();
            let nu = set.kinematic_viscosity_m2_s;
            let moving = self.moving.iter().flat_map(|m| m.bodies.iter());
            let all = self.bodies.iter().zip(&self.levels);
            friction = all
                .chain(moving.zip(&self.levels))
                .map(|(body, f)| body.friction(f, |_| [nu, 1.]))
                .collect();
            let count = self.levels.len();
            for l in (0..count).rev() {
                let (a, b) = self.levels.split_at_mut(l);
                let parent = b[0].patch.parent;
                b[0].advance(a.get(parent), dt, parts);
                self.bodies[l].slow(&mut b[0], &friction[l], parts[1] * dt);
                if let Some(moving) = &self.moving {
                    let friction = &friction[count + l];
                    moving.bodies[l].slow(&mut b[0], friction, parts[1] * dt);
                }
            }
            self.exchange();
            // The next stage removes what the first two leave.
            let tolerance = if last {
                set.tolerance
            } else {
                10. * set.tolerance
            };
            iterations[stage] = self.project(tolerance, &[])?;
            if let Some(moving) = &mut self.moving {
                // The stages share what a moving wall pushes. Only their
                // mean gives the momentum that the body loses in the step.
                moving.add_pressure(stage, &self.change, dt);
                if last {
                    moving.take_pressure(&mut self.levels);
                }
            } else if last {
                // The correction is a pressure over density times a time.
                for (f, change) in self.levels.iter_mut().zip(&self.change) {
                    for (p, change) in f.p.iter_mut().zip(change) {
                        *p += change / (parts[1] * dt);
                    }
                }
            }
        }
        for l in (1..self.levels.len()).rev() {
            let (a, b) = self.levels.split_at_mut(l);
            b[0].restrict_pressure(&mut a[b[0].patch.parent]);
        }
        Ok((dt, iterations, self.poisson.largest_rest(), friction))
    }

    /// Set the values around the boxes and under finer boxes.
    fn exchange(&mut self) {
        self.exchange_speeds();
        for f in &mut self.levels {
            f.set_flows();
        }
    }

    /// The same without the flow through the faces.
    fn exchange_speeds(&mut self) {
        for l in (1..self.levels.len()).rev() {
            let (a, b) = self.levels.split_at_mut(l);
            b[0].restrict(&mut a[b[0].patch.parent]);
        }
        for l in 0..self.levels.len() {
            let (a, b) = self.levels.split_at_mut(l);
            if let Some(parent) = a.get(b[0].patch.parent) {
                b[0].surround(parent);
            }
            self.bodies[l].extend(&mut b[0]);
            if let Some(moving) = &self.moving {
                moving.bodies[l].extend(&mut b[0]);
            }
            b[0].outside(self.settings.speed_m_s);
            if let Some(sea) = &self.sea {
                sea.enter(&mut b[0]);
            }
        }
    }

    /// Remove the net flow of each cell. Returns the number of iterations.
    fn project(
        &mut self,
        tolerance: f64,
        coupled: &[floating::Coupled],
    ) -> Result<usize, FlowError> {
        for (l, (f, source)) in self.levels.iter().zip(&mut self.sources).enumerate() {
            f.net_flow(source);
            if let Some(moving) = &self.moving {
                moving.net_flow(l, f, source);
            }
        }
        let target = tolerance * self.settings.speed_m_s;
        let iterations = self
            .poisson
            .solve(&self.sources, &mut self.change, target, coupled)?;
        for (l, f) in self.levels.iter_mut().enumerate() {
            f.push(&self.change[l]);
            f.push_joints(&self.change[l], &self.change[f.patch.parent]);
        }
        self.exchange();
        Ok(iterations)
    }
}
