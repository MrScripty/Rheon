//! Free rigid motion of one body driven by the surrounding fluid.
//!
//! Each interval moves the body at its accepted velocity. At the new pose
//! gravity, applied loads, viscous drag and the end pressure change that
//! velocity. The pressure and all free components are solved together,
//! which keeps bodies lighter than the displaced fluid stable.
use super::{Error, ForceTorque, MovingCutStep, MovingCutTank, Stage, checked};
use crate::CollisionMesh;
use crate::voxel_material::RigidWallVelocity;
use crate::voxel_material::pressure::coupling::{Factor, FreeWall, Inertia, Motion};

/// Mass properties and velocity of one rigid body in world axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeBody {
    pub mass_kg: f64,
    /// Centre of mass in metres. Need not coincide with the solid centroid.
    pub center_m: [f64; 3],
    /// Symmetric inertia tensor about the centre of mass at this pose.
    pub inertia_kg_m2: [[f64; 3]; 3],
    pub velocity_m_s: [f64; 3],
    pub angular_velocity_rad_s: [f64; 3],
    /// World directions in which the centre of mass can accelerate.
    /// The other components keep their velocity, as on a guided slide.
    pub free_translation: [bool; 3],
    /// World axes about which the body can change its rotation.
    pub free_rotation: [bool; 3],
}

/// One accepted interval of a free body. Loads act on the body over the
/// interval, with moments about its centre of mass at the end pose.
#[derive(Debug, Clone, Copy)]
pub struct FreeBodyStep {
    pub fluid: MovingCutStep,
    /// End pressure at the cell centres, solved with the velocity.
    pub pressure: ForceTorque,
    /// Weight of fluid between the cell centres and the actual surface.
    /// Completes the buoyancy of partly filled cells.
    pub hydrostatic: ForceTorque,
    pub viscosity: ForceTorque,
    pub applied: ForceTorque,
}

impl FreeBody {
    /// Uniform solid at rest with every component free. The mesh must be a
    /// closed shell. Either orientation is accepted.
    pub fn uniform(mesh: &CollisionMesh, density_kg_m3: f64) -> Result<Self, Error> {
        let vertices = mesh.vertices();
        let origin = *vertices.first().ok_or(Error::GeometryMismatch)?;
        let mut volume = 0.;
        let mut first = [0.; 3];
        let mut second = [[0.; 3]; 3];
        for t in mesh.triangles() {
            let p: [[f64; 3]; 3] =
                std::array::from_fn(|i| std::array::from_fn(|d| vertices[t[i]][d] - origin[d]));
            let [a, b, c] = p;
            let six = a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
            volume += six / 6.;
            let total: [f64; 3] = std::array::from_fn(|d| a[d] + b[d] + c[d]);
            for i in 0..3 {
                first[i] += six * total[i] / 24.;
                for j in 0..3 {
                    let pairs: f64 = p.iter().map(|v| v[i] * v[j]).sum();
                    second[i][j] += six * (pairs + total[i] * total[j]) / 120.;
                }
            }
        }
        let mean: [f64; 3] = std::array::from_fn(|d| first[d] / volume);
        let mass_kg = checked(density_kg_m3 * volume.abs())?;
        let spread = |i: usize, j: usize| second[i][j] / volume - mean[i] * mean[j];
        let trace = spread(0, 0) + spread(1, 1) + spread(2, 2);
        let body = Self {
            mass_kg,
            center_m: std::array::from_fn(|d| origin[d] + mean[d]),
            inertia_kg_m2: std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    let diagonal = if i == j { trace } else { 0. };
                    // Average the two products to keep exact symmetry.
                    mass_kg * (diagonal - 0.5 * (spread(i, j) + spread(j, i)))
                })
            }),
            velocity_m_s: [0.; 3],
            angular_velocity_rad_s: [0.; 3],
            free_translation: [true; 3],
            free_rotation: [true; 3],
        };
        body.validate()?;
        Ok(body)
    }

    fn free(&self) -> [bool; 6] {
        let [a, b, c] = self.free_translation;
        let [d, e, f] = self.free_rotation;
        [a, b, c, d, e, f]
    }

    fn validate(&self) -> Result<(), Error> {
        let i = &self.inertia_kg_m2;
        if !self.mass_kg.is_normal()
            || self.mass_kg <= 0.
            || self
                .center_m
                .iter()
                .chain(&self.velocity_m_s)
                .chain(&self.angular_velocity_rad_s)
                .chain(i.iter().flatten())
                .any(|v| !v.is_finite())
            || (0..3).any(|a| (0..a).any(|b| i[a][b] != i[b][a]))
        {
            return Err(Error::InvalidSolidMotion);
        }
        // Reject an indefinite tensor before the first trial.
        Factor::new(self.matrix(), [true; 6]).map(|_| ())
    }

    fn matrix(&self) -> Inertia {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| match (i < 3, j < 3) {
                (true, true) if i == j => self.mass_kg,
                (false, false) => self.inertia_kg_m2[i - 3][j - 3],
                _ => 0.,
            })
        })
    }

    pub(super) fn wall(&self) -> RigidWallVelocity {
        let flush = |v: f64| if v.is_subnormal() { 0. } else { v };
        RigidWallVelocity {
            translation_m_s: self.velocity_m_s.map(flush),
            angular_velocity_rad_s: self.angular_velocity_rad_s.map(flush),
            pivot_m: self.center_m.map(flush),
        }
    }

    // Rotate the tensor by the same finite rotation as the mesh.
    fn at_end(&self, dt: f64) -> Self {
        let w = self.angular_velocity_rad_s;
        let speed = w[0].hypot(w[1]).hypot(w[2]);
        let mut next = *self;
        next.center_m = std::array::from_fn(|d| self.center_m[d] + dt * self.velocity_m_s[d]);
        if speed == 0. {
            return next;
        }
        let axis = w.map(|v| v / speed);
        let (s, c) = (0.5 * dt * speed).sin_cos();
        let turn = |x: [f64; 3]| {
            let a = cross(axis, x);
            let b = cross(axis, a);
            std::array::from_fn::<_, 3, _>(|d| x[d] + 2. * s * (c * a[d] + s * b[d]))
        };
        // R I Rᵀ: rotate the columns, then the rows of the result.
        let columns = transpose(transpose(self.inertia_kg_m2).map(turn));
        let full = columns.map(turn);
        next.inertia_kg_m2 =
            std::array::from_fn(|i| std::array::from_fn(|j| 0.5 * (full[i][j] + full[j][i])));
        next
    }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn transpose(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

fn load(m: Motion) -> ForceTorque {
    let [a, b, c, d, e, f] = m;
    ForceTorque {
        force_n: [a, b, c],
        torque_n_m: [d, e, f],
    }
}

/// Unpublished body state and loads of one attempt.
pub(super) struct FreeTrial {
    start: FreeBody,
    applied: ForceTorque,
    end: FreeBody,
    pressure: ForceTorque,
    hydrostatic: ForceTorque,
    viscosity: ForceTorque,
}

impl FreeTrial {
    fn new(start: FreeBody, applied: ForceTorque) -> Self {
        Self {
            start,
            applied,
            end: start,
            pressure: ForceTorque::default(),
            hydrostatic: ForceTorque::default(),
            viscosity: ForceTorque::default(),
        }
    }

    /// Velocity after all explicit impulses. `viscosity` acts about
    /// `centroid`, and `hydrostatic` about the centre of mass.
    pub(super) fn predict(
        &mut self,
        dt: f64,
        gravity: [f64; 3],
        viscosity: ForceTorque,
        centroid: [f64; 3],
        hydrostatic: Motion,
    ) -> Result<FreeWall, Error> {
        let end = self.start.at_end(dt);
        let arm = std::array::from_fn(|d| centroid[d] - end.center_m[d]);
        let shift = cross(arm, viscosity.force_n);
        self.viscosity = ForceTorque {
            force_n: viscosity.force_n,
            torque_n_m: std::array::from_fn(|d| viscosity.torque_n_m[d] + shift[d]),
        };
        self.hydrostatic = load(hydrostatic);
        let w = self.start.angular_velocity_rad_s;
        let mut impulse = [0.; 6];
        for d in 0..3 {
            let force = end.mass_kg * gravity[d]
                + self.applied.force_n[d]
                + self.viscosity.force_n[d]
                + self.hydrostatic.force_n[d];
            let torque = self.applied.torque_n_m[d]
                + self.viscosity.torque_n_m[d]
                + self.hydrostatic.torque_n_m[d];
            // Conserve I ω while the tensor turns with the body.
            let spin: f64 = (0..3)
                .map(|j| (end.inertia_kg_m2[d][j] - self.start.inertia_kg_m2[d][j]) * w[j])
                .sum();
            impulse[d] = checked(dt * force)?;
            impulse[3 + d] = checked(dt * torque - spin)?;
        }
        let inertia = end.matrix();
        let free = end.free();
        let change = Factor::new(inertia, free)?.solve(impulse);
        self.end = end;
        let mut body = FreeWall {
            id: 0,
            inertia,
            free,
            velocity: end.wall(),
            reaction: [0.; 6],
        };
        body.advance(&change)?;
        Ok(body)
    }

    pub(super) fn finish(&mut self, wall: &FreeWall) {
        self.end.velocity_m_s = wall.velocity.translation_m_s;
        self.end.angular_velocity_rad_s = wall.velocity.angular_velocity_rad_s;
        self.pressure = load(wall.reaction);
    }
}

impl MovingCutTank {
    /// Advance at most `max_dt` seconds with the body driven by the fluid.
    /// `applied` returns external loads in N and N m about the centre of
    /// mass, excluding gravity. It receives the accepted body and the trial
    /// duration. The retry rules follow [Self::step_up_to]. On success
    /// `body` holds the new pose and velocity. An error leaves it unchanged.
    ///
    /// Requires a tank from [Self::new_with_fragmented_shell] with one body
    /// and a CPU pressure backend. Set the initial fluid velocity to match a
    /// moving body with [Self::initialize_velocity]. The pose is first order
    /// in time. Drag acts explicitly, so a very light body in a viscous
    /// fluid needs short steps. Contact with walls is not modeled.
    pub fn step_free_body_up_to(
        &mut self,
        max_dt: f64,
        body: &mut FreeBody,
        mut applied: impl FnMut(&FreeBody, f64) -> ForceTorque,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<FreeBodyStep, Error> {
        body.validate()?;
        let cut = self
            .state()
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?;
        if cut.body_count() != 1 || !cut.is_fragmented_shell() || self.fragments.is_none() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        let start = *body;
        let (fluid, trial) = self.retry(max_dt, |tank, dt| {
            let mut trial = FreeTrial::new(start, applied(&start, dt));
            let step = tank.step_with(dt, &[start.wall()], Some(&mut trial), &mut cancelled)?;
            Ok((step, trial))
        })?;
        *body = trial.end;
        Ok(FreeBodyStep {
            fluid,
            pressure: trial.pressure,
            hydrostatic: trial.hydrostatic,
            viscosity: trial.viscosity,
            applied: trial.applied,
        })
    }
}
