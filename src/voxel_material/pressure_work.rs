//! Pressure tests on a stationary cut mesh. Integrate pressure times the
//! actual cell flux independently of the pressure jumps on the dual grid.
use super::{
    VoxelMaterialError as Error, VoxelMaterialState as State, checked, coordinate, divide,
    multiply,
    pressure::{HydrostaticHead, open_boundary},
};
use crate::{Axis, CutCellGeometry, PressureOperator, periodic::lower_plane};

/// Mechanical pressure work for a test velocity, per Cartesian direction.
/// Sum the three components for total power in W. The sign of force and
/// power is positive **on the fluid**. Volumes are counted once per
/// direction, including a single copy of each periodic seam.
///
/// In each direction the free, internally blocked and exterior constrained
/// volumes sum to the fluid volume. The independent work identity is
/// `free_power_w = divergence_power_w + boundary_power_w + defect_power_w`
/// up to rounding. The boundary term uses the supplied cell pressure on
/// prescribed velocity faces and the reservoir pressure on pressure ends.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CutPressureWork {
    /// Inertial volume of free MAC velocities, including pressure ends.
    pub free_volume_m3: [f64; 3],
    /// Wet half volumes at closed interior faces, excluding exterior walls.
    pub blocked_volume_m3: [f64; 3],
    /// Outer walls and prescribed normal velocities.
    pub constrained_volume_m3: [f64; 3],
    /// Aperture times pressure sample separation on free faces.
    pub flux_volume_m3: [f64; 3],
    /// Sum of pressure forces on all free velocities.
    pub free_force_n: [f64; 3],
    /// Sum of each free force times its supplied velocity.
    pub free_power_w: [f64; 3],
    /// Sum of cell pressure times net outward volume rate.
    pub divergence_power_w: [f64; 3],
    /// Negative outward pressure power on all nonperiodic ends.
    pub boundary_power_w: [f64; 3],
    /// Extra power due to unequal momentum and flux areas, summed by face.
    pub defect_power_w: [f64; 3],
    /// Sum of absolute face contributions before cancellation.
    pub abs_defect_power_w: [f64; 3],
}

/// Separate work of the known conservative acceleration and pressure on
/// free velocities. Periodic driving is excluded from the potential.
/// All forces and powers use the same signs as [CutPressureWork].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CutHydrostaticWork {
    /// Physical pressure, including hydrostatic head and pressure reservoirs.
    pub pressure: CutPressureWork,
    /// Body force on the free velocity masses, in N.
    pub gravity_force_n: [f64; 3],
    /// Body force times velocity. Includes free pressure boundary halves.
    pub gravity_power_w: [f64; 3],
    /// Volume flux times the hydrostatic pressure rise on each free link.
    /// Subtract gravity_power_w to recover pressure.defect_power_w.
    pub potential_flux_power_w: [f64; 3],
    /// Work of the reduced pressure alone. This should equal the physical
    /// pressure work plus the body-force work, up to roundoff.
    pub dynamic_power_w: [f64; 3],
    /// Add to the total cell pressure load on the solid to recover the
    /// reaction inferred from the split pressure impulse, in N.
    pub reaction_correction_n: [f64; 3],
}

#[derive(Clone, Copy)]
enum Area {
    Inertial,
    Aperture,
    Split([f64; 3]),
}

impl State {
    pub(super) fn pressure_work_density(&self) -> Result<f64, Error> {
        let wet = self
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?
            .fluid_volumes();
        let phase = self.liquid_fraction[0];
        if self.frame.is_some()
            || self.refinement_axes().contains(&true)
            || !(phase == 0. || phase == 1.)
            || wet
                .iter()
                .zip(&self.liquid_fraction)
                .any(|(&v, &f)| v > 0. && f != phase)
        {
            return Err(Error::UnsupportedPressureBalance);
        }
        Ok(self.materials.density(phase))
    }

    /// Test the standard pressure gradient against a MAC velocity field.
    /// The pressure samples are in Pa at cell centres. Dry pressure entries
    /// are ignored. Supply velocities in m/s with the same wall, inlet and
    /// seam constraints as a projection. Use the same time level for both
    /// fields when measuring physical power. This read-only operation uses
    /// no grid-sized scratch. It requires one pure stationary cut domain.
    pub fn cut_pressure_work_for(
        &self,
        pressure: &[f64],
        velocity: [&[f64]; 3],
    ) -> Result<CutPressureWork, Error> {
        Ok(self
            .pressure_work(
                pressure,
                velocity,
                self.pressure_work_density()?,
                Area::Inertial,
            )?
            .pressure)
    }

    /// The comparison in [Self::cut_pressure_work_for] using the aperture
    /// force of [super::MaterialProjectionWorkspace::project_cut_mass_adjoint].
    /// This does not change the operator used by a simulation step.
    pub fn cut_mass_adjoint_work_for(
        &self,
        pressure: &[f64],
        velocity: [&[f64]; 3],
    ) -> Result<CutPressureWork, Error> {
        Ok(self
            .pressure_work(
                pressure,
                velocity,
                self.pressure_work_density()?,
                Area::Aperture,
            )?
            .pressure)
    }

    /// Audit [super::MaterialProjectionWorkspace::project_cut_hydrostatic]
    /// on the supplied **total** pressure and free and prescribed face
    /// velocities. Use the same acceleration as for the projection.
    /// The pressure and gravity work are each computed on the physical
    /// velocity masses. A zero net contribution can conceal a nonzero
    /// mismatch between the work of gravity and the flux of potential.
    pub fn cut_hydrostatic_work_for(
        &self,
        pressure: &[f64],
        velocity: [&[f64]; 3],
        gravity_m_s2: [f64; 3],
    ) -> Result<CutHydrostaticWork, Error> {
        let rho = self.pressure_work_density()?;
        let head = HydrostaticHead::new(self, rho, gravity_m_s2)?;
        self.pressure_work(pressure, velocity, rho, Area::Split(head.jump))
    }

    fn pressure_work(
        &self,
        pressure: &[f64],
        velocity: [&[f64]; 3],
        rho: f64,
        area: Area,
    ) -> Result<CutHydrostaticWork, Error> {
        let cut = self.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        if pressure.len() != self.grid.cell_len() {
            return Err(Error::GeometryMismatch);
        }
        PressureOperator::new(&self.grid, rho)?
            .with_periodic_axes(self.periodic)?
            .with_solid(self.solid())
            .with_open_faces(open_boundary(self, false))
            .validate_velocity_f64(velocity)?;
        let mut report = CutHydrostaticWork::default();
        let work = &mut report.pressure;
        for axis in Axis::ALL {
            let d = axis.index();
            let field = Field {
                cut,
                pressure,
                speed: velocity[d],
                axis,
            };
            let mut sums = Totals::default();
            field.interior(self, area, &mut sums)?;
            if !self.periodic.0[d] {
                field.ends(self, area, &mut sums)?;
            }
            work.free_volume_m3[d] = sums.free.finish()?;
            work.blocked_volume_m3[d] = sums.blocked.finish()?;
            work.constrained_volume_m3[d] = sums.constrained.finish()?;
            work.flux_volume_m3[d] = sums.flux.finish()?;
            work.free_force_n[d] = sums.force.finish()?;
            work.free_power_w[d] = sums.power.finish()?;
            work.divergence_power_w[d] = sums.divergence.finish()?;
            work.boundary_power_w[d] = sums.boundary.finish()?;
            work.defect_power_w[d] = sums.defect.finish()?;
            work.abs_defect_power_w[d] = sums.absolute.finish()?;
            report.gravity_force_n[d] = sums.gravity.finish()?;
            report.gravity_power_w[d] = sums.body.finish()?;
            report.potential_flux_power_w[d] = sums.transport.finish()?;
            report.dynamic_power_w[d] = sums.dynamic.finish()?;
            report.reaction_correction_n[d] = sums.reaction.finish()?;
        }
        Ok(report)
    }
}

struct Field<'a> {
    cut: &'a CutCellGeometry,
    pressure: &'a [f64],
    speed: &'a [f64],
    axis: Axis,
}

impl Field<'_> {
    fn interior(&self, state: &State, area: Area, sums: &mut Totals) -> Result<(), Error> {
        let g = self.cut.geometry();
        let d = self.axis.index();
        let wet = self.cut.fluid_volumes();
        let h = g.spacing()[d];
        let aperture = self.cut.open_areas(self.axis);
        let n = g.counts()[d];
        // A cell owns the link to its negative neighbour. The lower seam
        // wraps to the last cell. The upper seam is only a flux sample.
        for (i, &v) in wet.iter().enumerate() {
            let cell = coordinate(g, i);
            let f = g.face_unchecked(self.axis, cell);
            if v > 0. {
                let mut high = cell;
                high[d] += 1;
                let next = g.face_unchecked(self.axis, high);
                let out = multiply(aperture[next], self.speed[next])?;
                let incoming = multiply(aperture[f], self.speed[f])?;
                sums.divergence.add(multiply(
                    checked(self.pressure[i])?,
                    checked(out - incoming)?,
                )?)?;
            }
            if !state.periodic.active_face(d, cell[d], n) {
                continue;
            }
            let mut prev = cell;
            prev[d] = state.periodic.previous(d, cell[d], n);
            let j = g.cell_unchecked(prev);
            let volume = checked(multiply(0.5, v)? + multiply(0.5, wet[j])?)?;
            let a = aperture[f];
            if a == 0. {
                sums.blocked.add(volume)?;
                continue;
            }
            let u = self.speed[f];
            let jump = checked(self.pressure[i] - self.pressure[j])?;
            let b = match area {
                // Avoid reporting a fictitious defect from (A*h)/h on
                // faces between two complete cells.
                Area::Inertial | Area::Split(_)
                    if v != g.cell_volume() || wet[j] != g.cell_volume() =>
                {
                    divide(volume, h)?
                }
                _ => a,
            };
            let (force, portion) = if let Area::Split(head) = area {
                let force = sums.split(a, b, jump, head[d], u)?;
                (force, head[d])
            } else {
                (multiply(-b, jump)?, jump)
            };
            let defect = multiply(multiply(checked(a - b)?, portion)?, u)?;
            sums.defect.add(defect)?;
            sums.absolute.add(defect.abs())?;
            sums.link(volume, multiply(a, h)?, force, u)?;
        }
        Ok(())
    }

    fn ends(&self, state: &State, area: Area, sums: &mut Totals) -> Result<(), Error> {
        let g = self.cut.geometry();
        let d = self.axis.index();
        let half = multiply(0.5, g.cell_volume())?;
        for mut p in lower_plane(g, d) {
            for (side, sign) in [(0, -1.), (1, 1.)] {
                p[d] = side * g.counts()[d];
                let f = g.face_unchecked(self.axis, p);
                let u = self.speed[f];
                let a = sign * self.cut.open_areas(self.axis)[f];
                let external = state
                    .open_face(self.axis, p)
                    .and_then(|face| face.pressure());
                p[d] -= side;
                let cell = self.pressure[g.cell_unchecked(p)];
                if let Some(q) = external {
                    let force = multiply(a, checked(cell - q)?)?;
                    if let Area::Split(head) = area {
                        let jump = sign * checked(q - cell)?;
                        sums.split(a.abs(), a.abs(), jump, multiply(0.5, head[d])?, u)?;
                    }
                    sums.link(half, half, force, u)?;
                } else {
                    sums.constrained.add(half)?;
                }
                sums.boundary
                    .add(multiply(-external.unwrap_or(cell), multiply(a, u)?)?)?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Totals {
    free: Sum,
    blocked: Sum,
    constrained: Sum,
    flux: Sum,
    force: Sum,
    power: Sum,
    divergence: Sum,
    boundary: Sum,
    defect: Sum,
    absolute: Sum,
    gravity: Sum,
    body: Sum,
    transport: Sum,
    dynamic: Sum,
    reaction: Sum,
}

impl Totals {
    // A is the open area and B the mass volume divided by the distance
    // between pressure samples. Their difference multiplies only the
    // known head jump, never the dynamic pressure difference.
    fn split(&mut self, a: f64, b: f64, jump: f64, head: f64, u: f64) -> Result<f64, Error> {
        let dynamic = multiply(-a, checked(jump - head)?)?;
        let gravity = multiply(b, head)?;
        self.gravity.add(gravity)?;
        self.body.add(multiply(gravity, u)?)?;
        self.transport.add(multiply(multiply(a, head)?, u)?)?;
        self.dynamic.add(multiply(dynamic, u)?)?;
        self.reaction.add(multiply(checked(b - a)?, head)?)?;
        checked(dynamic - gravity)
    }

    fn link(&mut self, volume: f64, flux: f64, force: f64, speed: f64) -> Result<(), Error> {
        self.free.add(volume)?;
        self.flux.add(flux)?;
        self.force.add(force)?;
        self.power.add(multiply(force, speed)?)
    }
}

// Compensate signed sums. In particular, the pressure work can be
// orders of magnitude smaller than opposing instantaneous face powers.
#[derive(Default)]
struct Sum {
    total: f64,
    correction: f64,
}

impl Sum {
    fn add(&mut self, value: f64) -> Result<(), Error> {
        let next = checked(self.total + value)?;
        let error = if self.total.abs() >= value.abs() {
            (self.total - next) + value
        } else {
            (value - next) + self.total
        };
        self.correction = checked(self.correction + checked(error)?)?;
        self.total = next;
        Ok(())
    }

    fn finish(self) -> Result<f64, Error> {
        checked(self.total + self.correction)
    }
}
