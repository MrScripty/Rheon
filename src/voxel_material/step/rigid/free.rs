//! Free rigid motion of bodies driven by the surrounding fluid.
//!
//! Each interval moves a body at its accepted velocity. At the new pose
//! gravity, applied loads, viscous drag and the end pressure change that
//! velocity. The pressure and all free components are solved together,
//! which keeps bodies lighter than the displaced fluid stable.
use super::{Error, ForceTorque, MovingCutStep, MovingCutTank, Stage, checked};
use crate::voxel_material::RigidWallVelocity;
use crate::voxel_material::pressure::coupling::{Factor, FreeWall, Inertia, Motion};
use crate::{CollisionMesh, CutCellError, PressureError};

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
    /// Pressure that moves the fluid out of the way during the step. Mean
    /// over both poses.
    pub transport_pressure: ForceTorque,
    /// End pressure at the cell centres, solved with the velocity.
    pub pressure: ForceTorque,
    /// Weight of fluid between the cell centres and the actual surface.
    /// Completes the buoyancy of partly filled cells.
    pub hydrostatic: ForceTorque,
    pub viscosity: ForceTorque,
    pub applied: ForceTorque,
    /// Displacement added to `velocity × dt` because a wall lay too close
    /// to a grid plane. Each component is at most 0.001 voxel widths, and
    /// zero along guided axes. The body keeps its momentum.
    pub adjustment_m: [f64; 3],
}

// Shifts in voxel widths, tried in order at each time step. Measured
// over 128 poses next to grid planes, the last one resolved all of them.
const ADJUSTMENTS: [f64; 3] = [0., 1e-4, 1e-3];
// Unequal components leave planes on different axes at different distances.
const DIRECTION: [f64; 3] = [0.75, 1., 0.65];

// Sliver openings can also leave a pressure system too ill-conditioned
// to solve. The caller returns the error if the shifts do not help.
fn degenerate(err: &Error) -> bool {
    matches!(
        err,
        Error::MovingGeometry(
            CutCellError::UnresolvedCell { .. } | CutCellError::InsufficientPrecision
        ) | Error::Pressure(PressureError::Breakdown { .. })
            | Error::Divergence { .. }
    )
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

pub(super) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn transpose(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

pub(super) fn load(m: Motion) -> ForceTorque {
    let [a, b, c, d, e, f] = m;
    ForceTorque {
        force_n: [a, b, c],
        torque_n_m: [d, e, f],
    }
}

/// Unpublished body state and loads of one attempt.
pub(super) struct FreeTrial {
    pub(super) id: usize,
    start: FreeBody,
    adjustment: [f64; 3],
    applied: ForceTorque,
    end: FreeBody,
    transport: ForceTorque,
    pressure: ForceTorque,
    hydrostatic: ForceTorque,
    viscosity: ForceTorque,
}

impl FreeTrial {
    fn new(id: usize, start: FreeBody, adjustment: [f64; 3], applied: ForceTorque) -> Self {
        Self {
            id,
            start,
            adjustment,
            applied,
            end: start,
            transport: ForceTorque::default(),
            pressure: ForceTorque::default(),
            hydrostatic: ForceTorque::default(),
            viscosity: ForceTorque::default(),
        }
    }

    /// Part of the wall velocity that only serves the pose shift.
    pub(super) fn shift_velocity(&self, dt: f64) -> [f64; 3] {
        self.adjustment.map(|x| x / dt)
    }

    /// Velocity after all explicit impulses. `viscosity` acts about
    /// `centroid`. The `transport` pressure and `hydrostatic` loads act
    /// about the centre of mass.
    pub(super) fn predict(
        &mut self,
        dt: f64,
        gravity: [f64; 3],
        viscosity: ForceTorque,
        centroid: [f64; 3],
        [transport, hydrostatic]: [Motion; 2],
    ) -> Result<FreeWall, Error> {
        let mut end = self.start.at_end(dt);
        for (x, shift) in end.center_m.iter_mut().zip(self.adjustment) {
            *x += shift;
        }
        let arm = std::array::from_fn(|d| centroid[d] - end.center_m[d]);
        let shift = cross(arm, viscosity.force_n);
        self.viscosity = ForceTorque {
            force_n: viscosity.force_n,
            torque_n_m: std::array::from_fn(|d| viscosity.torque_n_m[d] + shift[d]),
        };
        self.transport = load(transport);
        self.hydrostatic = load(hydrostatic);
        let w = self.start.angular_velocity_rad_s;
        let mut impulse = [0.; 6];
        for d in 0..3 {
            let force = end.mass_kg * gravity[d]
                + self.applied.force_n[d]
                + self.viscosity.force_n[d]
                + self.transport.force_n[d]
                + self.hydrostatic.force_n[d];
            let torque = self.applied.torque_n_m[d]
                + self.viscosity.torque_n_m[d]
                + self.transport.torque_n_m[d]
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
            id: self.id,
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
    /// and its pressure backend. Set the initial fluid velocity to match a
    /// moving body with [Self::initialize_velocity]. If a wall lies too
    /// close to a grid plane, the pose moves by up to 0.001 voxel widths
    /// and [FreeBodyStep::adjustment_m] reports the shift. The pose is first order
    /// in time. Drag acts explicitly, so a very light body in a viscous
    /// fluid needs short steps. Contact with walls is not modeled. With
    /// more bodies in the tank, use [Self::step_free_bodies_up_to].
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
        let spacing = self.state().geometry().spacing();
        // Alternate the sign so repeated adjustments do not add up.
        let sign = if self.state().generation().is_multiple_of(2) {
            1.
        } else {
            -1.
        };
        let (fluid, [trial]) = self.retry(max_dt, |tank, dt| {
            let applied = applied(&start, dt);
            let mut result = Err(Error::InvalidTimeStep);
            for scale in ADJUSTMENTS {
                let shift = std::array::from_fn(|d| {
                    if start.free_translation[d] {
                        sign * scale * DIRECTION[d] * spacing[d]
                    } else {
                        0.
                    }
                });
                if scale > 0. && shift == [0.; 3] {
                    break;
                }
                let mut trial = [FreeTrial::new(0, start, shift, applied)];
                let mut wall = start.wall();
                for (v, x) in wall.translation_m_s.iter_mut().zip(shift) {
                    *v += x / dt;
                }
                result = tank
                    .step_with(dt, &[wall], &mut trial, &mut cancelled)
                    .map(|step| (step, trial));
                if !matches!(&result, Err(err) if degenerate(err)) {
                    break;
                }
            }
            result
        })?;
        *body = trial.end;
        Ok(FreeBodyStep {
            fluid,
            transport_pressure: trial.transport,
            pressure: trial.pressure,
            hydrostatic: trial.hydrostatic,
            viscosity: trial.viscosity,
            applied: trial.applied,
            adjustment_m: trial.adjustment,
        })
    }

    /// As [Self::step_free_body_up_to] for a tank with several bodies, any
    /// number of them free. `bodies` holds one entry per body in constructor
    /// order, with None for a body on a prescribed path. `motion` returns the
    /// velocity of such a body as in [Self::step_bodies_up_to], from its index
    /// and the trial duration. `applied` also receives the index of its body.
    /// Read the loads from [Self::body_loads].
    ///
    /// All pressures and velocities are solved together, so free bodies feel
    /// each other through the fluid without delay. No body shifts away from
    /// a grid plane. Bodies must keep the distance that [Self::step_bodies]
    /// asks for. The step fails when they would touch.
    pub fn step_free_bodies_up_to(
        &mut self,
        max_dt: f64,
        bodies: &mut [Option<FreeBody>],
        mut motion: impl FnMut(usize, f64) -> RigidWallVelocity,
        mut applied: impl FnMut(usize, &FreeBody, f64) -> ForceTorque,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<MovingCutStep, Error> {
        for body in bodies.iter().flatten() {
            body.validate()?;
        }
        let cut = self
            .state()
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?;
        if cut.body_count() != bodies.len() {
            return Err(Error::InvalidSolidMotion);
        }
        if !cut.is_fragmented_shell() || self.fragments.is_none() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        let (step, trials) = self.retry(max_dt, |tank, dt| {
            let mut walls = Vec::with_capacity(bodies.len());
            let mut trials = Vec::new();
            for (id, body) in bodies.iter().enumerate() {
                if let Some(body) = body {
                    walls.push(body.wall());
                    let applied = applied(id, body, dt);
                    trials.push(FreeTrial::new(id, *body, [0.; 3], applied));
                } else {
                    walls.push(motion(id, dt));
                }
            }
            let step = tank.step_with(dt, &walls, &mut trials, &mut cancelled)?;
            Ok((step, trials))
        })?;
        for trial in trials {
            bodies[trial.id] = Some(trial.end);
        }
        Ok(step)
    }
}
