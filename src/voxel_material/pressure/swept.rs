//! Pressure impulse for transport between two poses in a fixed grid.
mod birth;
mod openings;
mod rows;
use super::{
    FragmentInput, MaterialProjectionWorkspace, PressureSolver, ProjectionReport,
    RigidWallVelocity, SweepProjection, open_boundary, projection_error,
};
use crate::cut_cell::fragments::SweptAperture;
use crate::cut_cell::{SLIVER as SMALLEST, swept::BRIEF};
use crate::pressure::validate_pressure_settings;
use crate::voxel_material::{
    Compensated, VoxelMaterialError as Error, VoxelMaterialState as State, checked, coordinate,
    divide,
    moving::Walls,
    multiply,
    ordered::{in_rows, update},
    roundoff, sum,
};
use crate::{Axis, CutCellGeometry, PressureError, PressureOperator, PressureSettings};
pub(super) use openings::Openings;

pub(super) struct Sweep<'a> {
    pub state: &'a State,
    pub old: &'a CutCellGeometry,
    pub next: &'a CutCellGeometry,
    pub wall: Walls<'a>,
    pub dt: f64,
    pub physical_ends: bool,
    pub fragments: Option<FragmentInput<'a>>,
    pub apertures: Option<Openings>,
}

impl MaterialProjectionWorkspace {
    /// Constrain outgoing transport in m³/s to (V_old − V_next)/dt. The
    /// pressure in Pa is a correction, with zero Dirichlet data at pressure
    /// ends. No physical end pressure is applied a second time.
    pub(in crate::voxel_material) fn project_sweep(
        &mut self,
        state: &State,
        next: &CutCellGeometry,
        wall: Walls<'_>,
        dt: f64,
        (settings, scratch_limit): (PressureSettings, usize),
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<SweepProjection<'_>, Error> {
        self.check_projection(state, &mut cancelled)?;
        if state.stretch.is_some() {
            // Only the solve for divided voxels knows the sizes.
            return Err(Error::UnsupportedCutCellPhysics);
        }
        validate_pressure_settings(dt, settings)?;
        state.open.validate(state.periodic.0)?;
        let old = wall.validate(state)?;
        if next.geometry() != state.geometry()
            || next.spanning_axis() != old.spanning_axis()
            || next.body_count() != old.body_count()
        {
            return Err(Error::GeometryMismatch);
        }
        if next.has_split_cells() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        if matches!(self.pressure, PressureSolver::Channel(_)) {
            return Err(Error::InvalidSettings);
        }
        let sweep = Sweep {
            state,
            old,
            next,
            wall,
            dt,
            physical_ends: false,
            fragments: None,
            apertures: Openings::new(old, next, wall, dt, scratch_limit, false, &mut cancelled)?,
        };
        let open = open_boundary(state, true);
        let base = PressureOperator::new(&self.grid, 1.)?
            .with_periodic_axes(state.periodic)?
            .with_solid(state.solid())
            .with_open_faces(open);
        base.validate_velocity_f64(state.velocity.each_ref().map(Vec::as_slice))?;
        // Reuse both ordinary MAC buffers. The conductances are dead after
        // the linear solve and can then hold the corrected normal velocities.
        let rates = &mut self.velocity;
        let weights = &mut self.face_density;
        let projected = std::mem::take(&mut self.projected);
        let resting = projected && sweep.resting();
        #[cfg(test)]
        let resting = resting && self.left_out.is_some();
        if resting {
            self.rhs.fill(0.);
            sweep.fill_faces(rates, weights, Some(&self.rhs), &mut cancelled)?;
            if let Some(report) =
                sweep.unchanged(rates, 0., &mut self.divergence, settings, &mut cancelled)?
            {
                #[cfg(test)]
                {
                    self.left_out = self.left_out.map(|n| n + 1);
                }
                return Ok(SweepProjection {
                    rates,
                    velocity: weights,
                    report,
                    pressure: &self.rhs,
                    geometry_residual_m3: 0.,
                });
            }
        }
        if projected {
            self.pressure.start_projected();
        }
        sweep.fill_faces(rates, weights, None, &mut cancelled)?;
        let operator = base.prepare_swept_box(
            next,
            weights.each_ref().map(Vec::as_slice),
            &mut self.divergence,
        )?;
        let geometry_residual_m3 = sweep.assemble_rhs(rates, &mut self.rhs, &mut cancelled)?;
        let mut result = self.pressure.solve_rhs(
            &operator,
            state,
            &self.rhs,
            dt,
            settings.with_margin(),
            &mut cancelled,
        );
        if let Err(Error::Pressure(PressureError::IncompatibleRhs {
            sum,
            rounding_budget,
        })) = result
            && operator.has_gauge()
        {
            sweep.close_roundoff(
                &mut self.rhs,
                geometry_residual_m3,
                sum,
                rounding_budget,
                &mut cancelled,
            )?;
            result = self.pressure.solve_rhs(
                &operator,
                state,
                &self.rhs,
                dt,
                settings.with_margin(),
                &mut cancelled,
            );
        }
        let pressure = result.map_err(projection_error)?;
        let solved = self.pressure.pressure();
        let velocity = weights;
        sweep.fill_faces(rates, velocity, Some(solved), &mut cancelled)?;
        let actual_divergence_max = sweep.verify(rates, &mut cancelled)?;
        if actual_divergence_max > settings.divergence_limit {
            return Err(Error::Divergence {
                actual: actual_divergence_max,
                limit: settings.divergence_limit,
            });
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(SweepProjection {
            rates,
            velocity,
            report: ProjectionReport {
                pressure,
                actual_divergence_max,
            },
            pressure: solved,
            geometry_residual_m3,
        })
    }
}

impl Sweep<'_> {
    // For an affine velocity field the aperture-weighted mean is exactly
    // the velocity evaluated at the mean position and mean time. The
    // pivot moves with the prescribed translation during the interval.
    pub(super) fn opening_speed(
        &self,
        d: usize,
        aperture: SweptAperture,
        wall: RigidWallVelocity,
    ) -> Result<f64, Error> {
        let time = multiply(self.dt, aperture.time_fraction)?;
        wall.at(time)?.speed(d, aperture.centroid_m)
    }

    /// Nothing moves, so the flow of the last step may still fit. Then the
    /// solve can be left out together with its system.
    pub(super) fn resting(&self) -> bool {
        self.wall.stationary() && self.old.fluid_volumes() == self.next.fluid_volumes()
    }

    /// Report of the flow without any pressure, if it already meets the
    /// limit of the solver. `local` is the largest divergence of a part of a
    /// divided voxel.
    pub(super) fn unchanged(
        &self,
        rates: &[Vec<f64>; 3],
        local: f64,
        source: &mut [f64],
        settings: PressureSettings,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<ProjectionReport>, Error> {
        self.balances(rates, source, cancelled)?;
        let volume = self.old.fluid_volumes();
        let grid = self.state.geometry();
        let worst = crate::parallel::maximum(local, source.len(), |i| {
            // A flow into a solid has no volume and never passes.
            match (source[i], volume[i]) {
                (0., _) => 0.,
                (_, 0.) => f64::INFINITY,
                (q, v) => q.abs() / (v * self.state.size(coordinate(grid, i))),
            }
        });
        if !(0. ..=settings.with_margin().divergence_limit).contains(&worst) {
            return Ok(None);
        }
        update(source, cancelled, |_, value| {
            *value = divide(*value, self.dt)?;
            Ok(())
        })?;
        Ok(Some(ProjectionReport {
            pressure: crate::pressure::unsolved_report(source, worst),
            actual_divergence_max: worst,
        }))
    }

    fn volumes(&self, i: usize) -> (f64, f64) {
        (self.old.fluid_volumes()[i], self.next.fluid_volumes()[i])
    }

    // Endpoint clipping is done independently, while rigid motion preserves
    // total volume. Limit clipping noise in units of a cell volume, counting
    // only cells whose measured volumes differ, even in an open domain.
    // Each of them can hold the smallest volume instead of its own.
    pub(super) fn assemble_rhs(
        &self,
        rates: &[Vec<f64>; 3],
        rhs: &mut [f64],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let grid = self.state.geometry();
        let mut changed = 0;
        let mut residual = Compensated::default();
        self.balances(rates, rhs, cancelled)?;
        update(rhs, cancelled, |_, value| {
            *value = divide(*value, self.dt)?;
            Ok(())
        })?;
        let still = std::ptr::eq(self.old, self.next);
        for i in 0..if still { 0 } else { grid.cell_len() } {
            let (a, b) = self.volumes(i);
            if a != b {
                changed += 1;
                residual.add(a - b)?;
            }
        }
        let residual = residual.total()?;
        let entered = self.old.crossed() != <[[bool; 2]; 3]>::default();
        if entered && self.state.open.has_pressure() {
            // A solid that passes through a wall pushes fluid out of the
            // opening or draws it in. This is no geometric error.
            return Ok(0.);
        }
        if residual.abs() > SMALLEST * grid.cell_volume() * changed as f64 {
            return Err(Error::InvalidSolidMotion);
        }
        Ok(residual)
    }

    // Paired rates on a sealed grid sum to zero. The remaining defect
    // must be explained by the measured endpoint discrepancy, plus the
    // roundoff of converting changed volumes to rates and then RHS units.
    // Spread only that defect across the changed rows, with equal
    // divergence per affected volume. The solver repeats its strict
    // compatibility test and verify() checks the original volumes.
    pub(super) fn close_roundoff(
        &self,
        rhs: &mut [f64],
        residual_m3: f64,
        defect: f64,
        rounding_budget: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let weight = |i| {
            let (old, next) = self.volumes(i);
            if old != next { old.max(next) } else { 0. }
        };
        let total = sum((0..rhs.len()).map(weight))?;
        let source_budget = checked(residual_m3.abs() + roundoff(32, total)?)?;
        let bound = checked(rounding_budget + divide(divide(source_budget, self.dt)?, self.dt)?)?;
        if total == 0. || defect.abs() > bound {
            return Err(PressureError::IncompatibleRhs {
                sum: defect,
                rounding_budget,
            }
            .into());
        }
        for (i, value) in rhs.iter_mut().enumerate() {
            if i % 1024 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let volume = weight(i);
            if volume > 0. {
                let part = divide(volume, total)?;
                *value = checked(*value - multiply(defect, part)?)?;
            }
        }
        Ok(())
    }

    // `share` is the part of the distance that lies in the low voxel.
    // The predictor extends pressure inertia only. The transported phase
    // volumes and momenta come entirely from the conservative sweep.
    fn density(
        &self,
        [low, high]: [usize; 2],
        share: f64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let materials = self.state.materials();
        let rho = |i: usize| materials.density(self.state.liquid_fraction()[i]);
        let old = self.old.fluid_volumes();
        Ok(match (old[low] > 0., old[high] > 0.) {
            (true, true) => share * rho(low) + (1. - share) * rho(high),
            (true, false) => rho(low),
            (false, true) => rho(high),
            (false, false) => {
                let pair = [low, high]
                    .map(|cell| crate::cut_cell::fragments::FragmentOwner { cell, part: 0 });
                self.birth_density(pair, cancel)?
            }
        })
    }

    // Only a pure axial translation admits a one-dimensional reconstruction
    // of the mean aperture from the endpoint volume difference.
    fn displacement(&self, d: usize) -> Result<Option<f64>, Error> {
        let [wall] = self.wall.0 else { return Ok(None) };
        let u = wall.translation_m_s;
        if wall.angular_velocity_rad_s == [0.; 3]
            && !std::ptr::eq(self.old, self.next)
            && u[d] != 0.
            && u[(d + 1) % 3] == 0.
            && u[(d + 2) % 3] == 0.
            && self.old.spanning_axis() != Some(Axis::ALL[d])
            && self.old.crossed()[d] == [false; 2]
        {
            let shift = multiply(u[d], self.dt)?;
            // A displacement below clipping precision cannot resolve an
            // area by differencing volumes. Keep the endpoint aperture.
            let tolerance = roundoff(32, self.state.geometry().spacing()[d])?;
            Ok((shift.abs() > tolerance).then_some(shift))
        } else {
            Ok(None)
        }
    }

    fn pressure_jump(
        &self,
        pressure: &[f64],
        d: usize,
        n: usize,
        left: usize,
        right: usize,
    ) -> f64 {
        if left != right {
            return pressure[left] - pressure[right];
        }
        // Both indices refer to the same interior cell at a nonperiodic
        // end. Its pressure acts over a half-cell at a pressure opening.
        let side = usize::from(n != 0);
        if let Some(p) = self.state.open.0[d][side].and_then(|b| b.pressure()) {
            let end = if self.physical_ends { p } else { 0. };
            [-2., 2.][side] * (pressure[left] - end)
        } else {
            0.
        }
    }

    // First pass assembles Q* and K. Re-evaluating the same mean areas and
    // predictors after the solve avoids a third MAC field and a division by
    // a tiny aperture to recover velocity.
    pub(super) fn fill_faces(
        &self,
        rates: &mut [Vec<f64>; 3],
        field: &mut [Vec<f64>; 3],
        pressure: Option<&[f64]>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let grid = self.state.geometry();
        for axis in Axis::ALL {
            let d = axis.index();
            let periodic = self.state.periodic;
            let count = grid.counts()[d];
            let shift = self.displacement(d)?;
            let length = count + usize::from(!periodic.0[d]);
            let [nx, ny, nz] = grid.face_counts(axis);
            let fields = (&mut rates[d], &mut field[d]);
            if shift.is_some() {
                self.uncovered(axis, fields.0)?;
            }
            in_rows(
                [nx, ny, nz],
                fields.0,
                fields.1,
                cancelled,
                || (),
                |(), p, rates, values| {
                    // The seam repeats the first plane.
                    let count = match d {
                        0 => rates.len().min(length.saturating_sub(p[0])),
                        _ if p[d] < length => rates.len(),
                        _ => 0,
                    };
                    let (rates, values) = (&mut rates[..count], &mut values[..count]);
                    self.face_row(axis, p, shift, pressure, rates, values)
                },
                Ok,
            )?;
            periodic.copy_seam(grid, axis, &mut rates[d]);
            periodic.copy_seam(grid, axis, &mut field[d]);
        }
        Ok(())
    }

    /// Volume that an axial translation uncovers lower in the line of each
    /// face. The area of the face follows from it.
    fn uncovered(&self, axis: Axis, out: &mut [f64]) -> Result<(), Error> {
        let grid = self.state.geometry();
        let d = axis.index();
        let [nx, ny, nz] = grid.face_counts(axis);
        let below = [1, nx, nx * ny][d];
        for k in 0..nz {
            for j in 0..ny {
                let row = grid.face_unchecked(axis, [0, j, k]);
                for x in 0..nx {
                    let mut low = [x, j, k];
                    out[row + x] = if low[d] == 0 {
                        0.
                    } else {
                        low[d] -= 1;
                        let (a, b) = self.volumes(grid.cell_unchecked(low));
                        checked(out[row + x - below] + (a - b))?
                    };
                }
            }
        }
        Ok(())
    }

    /// Rate and field value of one face. `axial` holds the displacement of
    /// an axial translation and the volume uncovered lower in the line.
    fn face_flow(
        &self,
        axis: Axis,
        p: [usize; 3],
        axial: Option<(f64, f64)>,
        pressure: Option<&[f64]>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<[f64; 2], Error> {
        let grid = self.state.geometry();
        let h = grid.spacing();
        let d = axis.index();
        let n = p[d];
        let periodic = self.state.periodic;
        let count = grid.counts()[d];
        let full = h[(d + 1) % 3] * h[(d + 2) % 3];
        let old = self.old.open_areas(axis);
        let next = self.next.open_areas(axis);
        let i = grid.face_unchecked(axis, p);
        let mut lo = p;
        let mut hi = p;
        if n == 0 && periodic.0[d] {
            lo[d] = count - 1;
        } else {
            lo[d] = n.saturating_sub(1);
            hi[d] = n.min(count - 1);
        }
        let left = grid.cell_unchecked(lo);
        let right = grid.cell_unchecked(hi);
        // A partitioned opening is assembled independently for
        // each patch, including its own density and predictor.
        let blocked = old[i] == 0. && next[i] == 0.;
        let partial = old[i] != full || next[i] != full;
        let crosses = self
            .apertures
            .as_ref()
            .filter(|s| (partial && !blocked) || s.may_cross(axis, i, blocked))
            .filter(|s| !partial || old[i] != next[i] || !s.at_rest(axis, i));
        if (partial || crosses.is_some())
            && (self.partition(left).is_some() || self.partition(right).is_some())
        {
            return Ok([0.; 2]);
        }
        if blocked {
            // A temporary opening between two blocked poses
            // is absent from the union graph. Split the time
            // interval so the opening has a real endpoint.
            if let Some(sweep) = crosses
                && sweep.face(axis, i).map_err(Error::MovingGeometry)?.area_m2 > BRIEF * full
            {
                return Err(Error::MovingGeometry(crate::CutCellError::UnresolvedCell {
                    cell: left,
                }));
            }
            return Ok([0.; 2]);
        }
        let mut area = 0.5 * old[i] + 0.5 * next[i];
        let mut opening = None;
        if let Some(sweep) = crosses {
            let measure = sweep.face(axis, i).map_err(Error::MovingGeometry)?;
            area = checked(measure.area_m2)?;
            if area > 0. {
                opening = Some(measure);
            } else {
                // The mean rounds to zero. Keep the link of the open end.
                area = 0.5 * old[i] + 0.5 * next[i];
            }
        } else if let Some((delta, prefix)) = axial {
            // A_hi − A_lo = (V_old − V_next) / displacement
            // with a fully open low end. At precision loss keep
            // any endpoint link in the connected union graph.
            let mean = checked(full + divide(prefix, delta)?)?;
            if mean > 0. {
                area = mean.min(full);
            }
        }
        // A solid that passes through a closed wall can uncover it.
        let outer = !periodic.0[d]
            && (n == 0 || n == count)
            && self.state.open.0[d][usize::from(n != 0)].is_none();
        let mut speed = if old[i] > 0. || outer {
            self.state.velocity[d][i]
        } else if let (Some(measure), Some(sweep)) = (opening, crosses) {
            let wall = self.wall.get(sweep.body(axis, i))?;
            self.opening_speed(d, measure, wall)?
        } else {
            let wall = match crosses {
                Some(sweep) => self.wall.get(sweep.body(axis, i))?,
                None => self.wall.single()?,
            };
            wall.speed(
                d,
                grid.face_position(axis, p).ok_or(Error::GeometryMismatch)?,
            )?
        };
        let share = self.state.low_share(d, lo[d], hi[d]);
        let mut rho = self.density([left, right], share, cancelled)?;
        if left == right
            && self.state.open.0[d][usize::from(n != 0)].is_some_and(|b| b.pressure().is_some())
        {
            rho += self.state.inertia_outside(d, n != 0, p);
        }
        let mut rho_h = multiply(rho, h[d])?;
        if let Some(stretch) = &self.state.stretch {
            // Solve for the flux per lattice area. See [State::unscale].
            let scale = stretch.area(d, p);
            speed *= scale;
            rho_h *= stretch.gap(d, n) / scale;
        }
        let value = if let Some(pressure) = pressure {
            let jump = self.pressure_jump(pressure, d, n, left, right);
            speed = checked(speed + divide(multiply(self.dt, jump)?, rho_h)?)?;
            speed
        } else {
            divide(area, rho_h)?
        };
        Ok([multiply(area, speed)?, value])
    }

    // A shared signed rate on each face gives the same binary64 input to
    // both cells. Include displacement in the compensated local sum.
    pub(super) fn imbalance(&self, i: usize, rates: &[Vec<f64>; 3]) -> Result<f64, Error> {
        let grid = self.state.geometry();
        let p = coordinate(grid, i);
        let (old, next) = self.volumes(i);
        let source = divide(old - next, self.dt)?;
        sum(Axis::ALL
            .into_iter()
            .flat_map(|axis| {
                let d = axis.index();
                let mut hi = p;
                hi[d] += 1;
                [
                    rates[d][grid.face_unchecked(axis, p)],
                    -rates[d][grid.face_unchecked(axis, hi)],
                ]
            })
            .chain([source]))
    }

    // Always check the original unmodified volumes against the returned
    // rates. The larger endpoint volume keeps births and deaths well scaled.
    pub(super) fn verify(
        &self,
        rates: &[Vec<f64>; 3],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        self.worst_balance(rates, cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::periodic::lower_plane;
    use crate::solid_mask::OccupiedSolid;
    use crate::voxel_material::{Inflow, MaterialPair, OpenFace, PressureBackend};
    use crate::{CollisionMesh, GridGeometry, MeshPolicy};

    const LIMIT: usize = 32 << 20;
    const H: f64 = 0.125;
    const DT: f64 = 0.125;
    const SETTINGS: PressureSettings = PressureSettings {
        max_iterations: 2500,
        relative_residual: 1e-12,
        absolute_residual: 1e-13,
        divergence_limit: 1e-8,
    };
    const WALL: RigidWallVelocity = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [0.5; 3],
    };
    const INFLOW: Inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 293.15,
    };
    const OUTLET: OpenFace = OpenFace::Pressure {
        pressure_pa: 101325.,
        inflow: INFLOW,
    };

    fn cut(bounds: [[f64; 2]; 3], angle: f64) -> CutCellGeometry {
        let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
        let (s, c) = angle.sin_cos();
        let vertices = (0_usize..8)
            .map(|i| {
                let [x, y, z] = std::array::from_fn(|d| bounds[d][i >> d & 1] - 4.);
                [4. + c * x - s * y, 4. + s * x + c * y, 4. + z].map(|v| H * v)
            })
            .collect();
        let triangles = vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ];
        let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
        CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap()
    }

    fn state(cut: &CutCellGeometry, periodic_axes: [bool; 3]) -> State {
        let grid = cut.geometry();
        let fraction: Vec<_> = (0..grid.cell_len())
            .map(|i| f64::from(coordinate(grid, i)[1] < 4))
            .collect();
        State::new_with_solid(
            grid.clone(),
            MaterialPair::water_air(),
            &fraction,
            periodic_axes,
            Some(OccupiedSolid::Cut(cut.clone())),
            LIMIT,
        )
        .unwrap()
    }

    // Scaling the density of a uniform fluid scales the pressure impulse
    // by the same factor. A face uncovered between two dry cells must
    // respect this even though neither cell has an initial density.
    #[test]
    fn newly_exposed_faces_respect_uniform_density_scaling() {
        let mut bounds = [[2.875, 5.125], [2.22, 5.88], [2.125, 5.75]];
        let start = cut(bounds, 0.);
        bounds[0] = bounds[0].map(|v| v + 0.25);
        let end = cut(bounds, 0.);
        let wall = RigidWallVelocity {
            translation_m_s: [0.25 * H / DT, 0., 0.],
            ..WALL
        };
        let project = |fraction| {
            let mut st = state(&start, [false; 3]);
            for (f, v) in st.liquid_fraction.iter_mut().zip(start.fluid_volumes()) {
                if *v > 0. {
                    *f = fraction;
                }
            }
            let mut ws = MaterialProjectionWorkspace::new(&st, LIMIT).unwrap();
            let result = ws
                .project_sweep(&st, &end, Walls(&[wall]), DT, (SETTINGS, LIMIT), || false)
                .unwrap();
            result.velocity.clone()
        };
        let air = project(0.);
        let water = project(1.);
        let i = start.geometry().face_unchecked(Axis::Y, [3, 4, 3]);
        assert_eq!(start.open_areas(Axis::Y)[i], 0.);
        assert!(end.open_areas(Axis::Y)[i] > 0. && air[1][i].abs() > 1e-6);
        let error = air
            .iter()
            .flatten()
            .zip(water.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0., f64::max);
        assert!(
            error < 1e-9,
            "density scaling changed velocity by {error:e} m/s"
        );
    }

    // A piston crossing a plane at one third of the interval exposes the
    // face for one or two thirds of dt. Endpoint averaging gives 1/2 and
    // would create a spurious pressure impulse in this translating solution.
    fn translating(axis: Axis, sign: f64, wrap: bool) {
        let d = axis.index();
        let dx = sign * 0.375;
        let speed = dx * H / DT;
        let mut bounds = [[2.375, 5.625]; 3];
        bounds[d] = if sign > 0. {
            [1.875, 4.875]
        } else {
            [2.25, 5.25]
        };
        let start = cut(bounds, 0.);
        let [lo, hi] = bounds[d];
        bounds[d] = [lo + dx, hi + dx];
        let end = cut(bounds, 0.);
        let mut periodic = [false; 3];
        periodic[d] = wrap;
        let mut state = state(&start, periodic);
        let mut wall = WALL;
        wall.translation_m_s[d] = speed;
        if !wrap {
            let inlet = usize::from(sign < 0.);
            state.open.0[d][inlet] = Some(OpenFace::VelocityInlet {
                speed_m_s: speed.abs(),
                inflow: INFLOW,
            });
            state.open.0[d][1 - inlet] = Some(OUTLET);
        }
        for (v, &a) in state.velocity[d].iter_mut().zip(start.open_areas(axis)) {
            if a > 0. {
                *v = speed;
            }
        }
        let mut workspace = MaterialProjectionWorkspace::new(&state, LIMIT).unwrap();
        let result = workspace
            .project_sweep(&state, &end, Walls(&[wall]), DT, (SETTINGS, LIMIT), || {
                false
            })
            .unwrap();
        assert!(result.geometry_residual_m3.abs() < 1e-16);
        assert!(result.report.actual_divergence_max < 1e-11);
        assert!(result.pressure.iter().all(|p| p.abs() < 1e-10));
        let grid = start.geometry();
        let mut opened = false;
        let mut closed = false;
        for mut p in lower_plane(grid, d) {
            let cross =
                |i: usize| ((p[i] as f64 + 1.).min(5.625) - (p[i] as f64).max(2.375)).max(0.);
            let blocked = cross((d + 1) % 3) * cross((d + 2) % 3);
            for n in 0..=8 {
                p[d] = n;
                let face = grid.face_unchecked(axis, p);
                let x = n as f64;
                let time = (x.max(x - dx).min(hi) - x.min(x - dx).max(lo)).max(0.) / dx.abs();
                let area = (1. - time * blocked) * H * H;
                let expected = if area > 0. { speed } else { 0. };
                assert!((result.velocity[d][face] - expected).abs() < 2e-12);
                assert!((result.rates[d][face] - speed * area).abs() < 2e-14);
                opened |= start.open_areas(axis)[face] == 0. && end.open_areas(axis)[face] > 0.;
                closed |= start.open_areas(axis)[face] > 0. && end.open_areas(axis)[face] == 0.;
            }
        }
        assert!(opened && closed);
    }

    #[test]
    fn translated_flow_crosses_grid_planes_in_both_directions_and_at_open_and_periodic_ends() {
        for axis in Axis::ALL {
            for sign in [-1., 1.] {
                translating(axis, sign, false);
                translating(axis, sign, true);
            }
        }
    }

    #[test]
    fn nonbinary_matched_sweep_keeps_a_nearly_zero_sealed_rhs_compatible() {
        let mut bounds = [[2.13, 5.42], [2.345, 5.633], [1.234, 4.723]];
        let start = cut(bounds, 0.);
        let dt = 0.0075;
        let speed = 0.127;
        let mut wall = WALL;
        wall.translation_m_s[0] = speed;
        bounds[0] = bounds[0].map(|x| x + speed * dt / H);
        let end = cut(bounds, 0.);
        let mut state = state(&start, [true, false, false]);
        for (v, &a) in state.velocity[0].iter_mut().zip(start.open_areas(Axis::X)) {
            if a > 0. {
                *v = speed;
            }
        }
        let mut workspace = MaterialProjectionWorkspace::new(&state, LIMIT).unwrap();
        let out = workspace
            .project_sweep(&state, &end, Walls(&[wall]), dt, (SETTINGS, LIMIT), || {
                false
            })
            .unwrap();
        assert!(out.geometry_residual_m3.abs() < 1e-16);
        assert!(out.report.actual_divergence_max < 1e-10);
        for (v, &a) in out.velocity[0].iter().zip(start.open_areas(Axis::X)) {
            let expected = if a > 0. { speed } else { 0. };
            assert!((v - expected).abs() < 1e-10);
        }
    }

    const BOX: [[f64; 2]; 3] = [[2.25, 5.75], [2.875, 5.125], [2.25, 5.75]];
    const ANGLE: f64 = 0.19;
    const ROTATE: RigidWallVelocity = RigidWallVelocity {
        angular_velocity_rad_s: [0., 0., ANGLE / DT],
        ..WALL
    };

    fn rotating(backend: PressureBackend, open: bool) {
        let (from, to) = if open { (ANGLE, 0.) } else { (0., ANGLE) };
        let mut wall = ROTATE;
        wall.angular_velocity_rad_s[2] = (to - from) / DT;
        let start = cut(BOX, from);
        let end = cut(BOX, to);
        let grid = start.geometry();
        let mut state = state(&start, [false; 3]);
        if open {
            state.open.0[0][1] = Some(OUTLET);
        }
        let mut ws = MaterialProjectionWorkspace::new_with_backend(&state, LIMIT, backend).unwrap();
        let out = ws
            .project_sweep(&state, &end, Walls(&[wall]), DT, (SETTINGS, LIMIT), || {
                false
            })
            .unwrap();
        if backend.is_cuda() {
            let mut cpu = MaterialProjectionWorkspace::new(&state, LIMIT).unwrap();
            let reference = cpu
                .project_sweep(&state, &end, Walls(&[wall]), DT, (SETTINGS, LIMIT), || {
                    false
                })
                .unwrap();
            // An open pressure end fixes the constant. A sealed solve
            // may pin a different wet cell on each backend.
            let offset = if open {
                0.
            } else {
                out.pressure[0] - reference.pressure[0]
            };
            let mut dp = 0f64;
            let mut du = 0f64;
            let mut dq = 0f64;
            for (i, (&p, &q)) in out.pressure.iter().zip(reference.pressure).enumerate() {
                if start.fluid_volumes()[i] > 0. || end.fluid_volumes()[i] > 0. {
                    dp = dp.max((p - q - offset).abs());
                }
            }
            for d in 0..3 {
                for (a, b) in out.velocity[d].iter().zip(&reference.velocity[d]) {
                    du = du.max((a - b).abs());
                }
                for (a, b) in out.rates[d].iter().zip(&reference.rates[d]) {
                    dq = dq.max((a - b).abs());
                }
            }
            eprintln!(
                "{backend:?} open={open}, CPU differences {dp:e} Pa, {du:e} m/s, {dq:e} m³/s"
            );
            assert!(dp < 1e-7 && du < 1e-9 && dq < H * H * 1e-9);
        }
        let mut work = 0.;
        let mut impulse = 0.;
        let mut changed = 0;
        let mut peak: f64 = 0.;
        let mut through_end = false;
        // Geometry tests check the moments independently of pressure.
        // Here use the same physical areas to check the pressure impulse
        // and velocity on every face of the union graph.
        let moments = crate::cut_cell::swept::MeshSweep::new(
            &start,
            &end,
            wall.pivot_m,
            [0.; 3],
            [0., 0., to - from],
            LIMIT,
            || false,
        )
        .unwrap();
        let mut differs = false;
        for (i, &p) in out.pressure.iter().enumerate() {
            let old = start.fluid_volumes()[i];
            let new = end.fluid_volumes()[i];
            let at = coordinate(grid, i);
            let mut net = 0.;
            if (old == 0.) != (new == 0.) {
                changed += 1;
            }
            for axis in Axis::ALL {
                let d = axis.index();
                let mut high = at;
                high[d] += 1;
                let f = grid.face_unchecked(axis, high);
                let low = grid.face_unchecked(axis, at);
                net += out.rates[d][f] - out.rates[d][low];
                let old_area = start.open_areas(axis)[f];
                let measure = moments.face(axis, f).unwrap();
                let area = measure.area_m2;
                differs |=
                    (area - 0.5 * (old_area + end.open_areas(axis)[f])).abs() > H * H * 0.001;
                let v = out.velocity[d][f];
                assert_eq!(out.rates[d][f], area * v);
                if area == 0. {
                    assert_eq!(v, 0.);
                    continue;
                }
                let [x, y, _] = measure.centroid_m;
                let predictor = if old_area == 0. {
                    [0.5 - y, x - 0.5, 0.][d] * (to - from) / DT
                } else {
                    0.
                };
                if high[d] == 8 {
                    if open && d == 0 {
                        let rho = state.density(i).unwrap();
                        impulse += 0.5 * H * area * rho * v * v;
                        through_end |= v.abs() > 1e-8;
                    } else {
                        assert_eq!(v, 0.);
                    }
                    continue;
                }
                let j = grid.cell_unchecked(high);
                let rho = match (old == 0., start.fluid_volumes()[j] == 0.) {
                    (false, false) => (state.density(i).unwrap() + state.density(j).unwrap()) / 2.,
                    (false, true) => state.density(i).unwrap(),
                    (true, false) => state.density(j).unwrap(),
                    (true, true) => {
                        // Rotation about Z exposes two vertical edges of
                        // this box. Each new Z face has old fluid only
                        // on its own side of the horizontal layer.
                        assert_eq!(axis, Axis::Z);
                        let fraction = f64::from(at[1] < 4);
                        state.materials().density(fraction)
                    }
                };
                let expected = predictor + DT * (p - out.pressure[j]) / (H * rho);
                assert!((v - expected).abs() < 1e-13);
                impulse += H * area * rho * v * (v - predictor);
            }
            if old.max(new) > 0. {
                let divergence = (net - (old - new) / DT).abs() / old.max(new);
                peak = peak.max(divergence);
                work += p * (old - new);
            } else {
                assert_eq!(p, 0.);
                assert_eq!(net, 0.);
            }
        }
        assert_eq!(changed, 4);
        assert!(differs);
        assert_eq!(through_end, open);
        eprintln!(
            "{backend:?} open={open}, divergence {peak:e}, work {work:e}, error {:e}",
            (work - impulse).abs()
        );
        assert!(peak < 1e-8 && (peak - out.report.actual_divergence_max).abs() < 1e-11);
        assert!(work.abs() > 1e-8 && (work - impulse).abs() < 1e-10);
    }

    #[test]
    fn swept_rotation_resolves_new_cells_and_balances_work_at_zero_pressure_correction() {
        for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
            rotating(backend, false);
            rotating(backend, true);
        }
    }

    #[test]
    #[ignore = "requires the cuda feature and a CUDA device"]
    fn cuda_swept_rotation_resolves_new_cells_and_balances_work() {
        for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
            rotating(backend, false);
            rotating(backend, true);
        }
    }

    #[test]
    fn rejected_sweep_preserves_state_and_reuses_admitted_buffers() {
        let start = cut(BOX, 0.);
        let end = cut(BOX, ANGLE);
        let mut bounds = BOX;
        bounds[0][1] += 0.01;
        let changed_volume = cut(bounds, ANGLE);
        let mut state = state(&start, [false; 3]);
        state.open.0[0][1] = Some(OUTLET);
        let mut ws = MaterialProjectionWorkspace::new(&state, LIMIT).unwrap();
        let retained = ws.allocated_bytes();
        let mut calls = 0;
        assert!(matches!(
            ws.project_sweep(
                &state,
                &end,
                Walls(&[ROTATE]),
                DT,
                (SETTINGS, LIMIT),
                || {
                    calls += 1;
                    calls == 4
                }
            ),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            ws.project_sweep(
                &state,
                &changed_volume,
                Walls(&[ROTATE]),
                DT,
                (SETTINGS, LIMIT),
                || false
            ),
            Err(Error::InvalidSolidMotion)
        ));
        let mut invalid = ROTATE;
        invalid.pivot_m[2] = f64::NAN;
        assert!(matches!(
            ws.project_sweep(
                &state,
                &end,
                Walls(&[invalid]),
                DT,
                (SETTINGS, LIMIT),
                || false
            ),
            Err(Error::InvalidSolidMotion)
        ));
        assert!(
            ws.project_sweep(
                &state,
                &end,
                Walls(&[ROTATE]),
                0.,
                (SETTINGS, LIMIT),
                || false
            )
            .is_err()
        );
        assert!(
            ws.project_sweep(
                &state,
                &end,
                Walls(&[ROTATE]),
                DT,
                (SETTINGS, LIMIT),
                || false
            )
            .is_ok()
        );
        assert_eq!(ws.allocated_bytes(), retained);
        assert_eq!(state.generation(), 0);
        assert!(state.velocity.iter().flatten().all(|&x| x == 0.));
    }
}
