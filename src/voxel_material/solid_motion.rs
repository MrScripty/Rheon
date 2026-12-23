//! Translation in a solid-attached grid. No cells are created or removed as the
//! body moves through a periodic boundary.
use super::{
    MaterialProjectionWorkspace, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialState,
    capacity, check_limit, checked, divide, face_mass, faces, multiply, payload, roundoff,
    sum_checked,
};
use crate::{Axis, GridGeometry};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "desktop",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case", deny_unknown_fields)
)]
pub enum SolidMotion {
    #[default]
    Fixed,
    Prescribed {
        initial_velocity_m_s: [f64; 3],
        acceleration_m_s2: [f64; 3],
    },
    FreeTranslation {
        axes: [bool; 3],
        mass_kg: f64,
        initial_velocity_m_s: [f64; 3],
        applied_force_n: [f64; 3],
    },
}

impl SolidMotion {
    pub fn uses_coupled_response(self) -> bool {
        matches!(self, Self::FreeTranslation { .. })
    }

    pub fn initial_velocity(self) -> [f64; 3] {
        match self {
            Self::Fixed => [0.0; 3],
            Self::Prescribed {
                initial_velocity_m_s,
                ..
            }
            | Self::FreeTranslation {
                initial_velocity_m_s,
                ..
            } => initial_velocity_m_s,
        }
    }

    /// Validate a configuration compatible with the legacy moving-solid
    /// format, which cannot store open-face data. For a live simulation or
    /// RVM22 with transverse openings, use [Self::validate_in_frame].
    pub fn validate(
        self,
        solid: bool,
        periodic: [bool; 3],
        has_open_faces: bool,
    ) -> Result<(), VoxelMaterialError> {
        if self != Self::Fixed && has_open_faces {
            return Err(VoxelMaterialError::InvalidSolidMotion);
        }
        self.validate_in_frame(solid, periodic)
    }

    /// Validate motion in a solid-attached simulation. Openings must be
    /// transverse to all moving axes. Validate them independently with
    /// [super::OpenBoundaries::validate] using the same periodic axes.
    pub fn validate_in_frame(
        self,
        solid: bool,
        periodic: [bool; 3],
    ) -> Result<(), VoxelMaterialError> {
        let valid_vector = |values: [f64; 3], axes: [bool; 3]| {
            values
                .into_iter()
                .zip(axes)
                .all(|(v, active)| v == 0.0 || (active && v.is_normal()))
        };
        let velocity = self.initial_velocity();
        let valid = match self {
            Self::Fixed => return Ok(()),
            Self::Prescribed {
                acceleration_m_s2, ..
            } => {
                periodic.contains(&true)
                    && valid_vector(velocity, periodic)
                    && valid_vector(acceleration_m_s2, periodic)
            }
            Self::FreeTranslation {
                axes,
                mass_kg,
                applied_force_n,
                ..
            } => {
                axes.contains(&true)
                    && (0..3).all(|d| !axes[d] || periodic[d])
                    && mass_kg.is_normal()
                    && mass_kg > 0.0
                    && valid_vector(velocity, axes)
                    && valid_vector(applied_force_n, axes)
            }
        };
        if !solid || !valid {
            return Err(VoxelMaterialError::InvalidSolidMotion);
        }
        Ok(())
    }
}

/// Unwrapped displacement and inertial velocity of the solid-attached grid.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct SolidFrame {
    pub translation_m: [f64; 3],
    pub velocity_m_s: [f64; 3],
}

/// Two-way translational impulse over one accepted interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TranslationReport {
    pub fluid_impulse_on_solid_n_s: [f64; 3],
    pub combined_momentum_residual_kg_m_s: [f64; 3],
}

pub(crate) struct MotionWorkspace {
    basis: [Vec<f64>; 3],
    allocated_bytes: usize,
}

impl MotionWorkspace {
    pub(crate) fn new(grid: &GridGeometry, limit: usize) -> Result<Self, VoxelMaterialError> {
        check_limit(payload(0, 1, grid)?, limit)?;
        let basis = faces(grid)?;
        let allocated_bytes = capacity(basis.iter())?;
        check_limit(allocated_bytes, limit)?;
        Ok(Self {
            basis,
            allocated_bytes,
        })
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    pub(crate) fn solve(
        &mut self,
        inputs: TranslationInputs<'_>,
        projection: &mut MaterialProjectionWorkspace,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<FrameUpdate, VoxelMaterialError> {
        let TranslationInputs {
            motion,
            old,
            candidate,
            config,
            before_mass,
            after_mass,
            net_open_mass_kg,
            relative_open_impulse_ns,
            domain_wall_force_n,
        } = inputs;
        let SolidMotion::FreeTranslation {
            axes,
            mass_kg,
            applied_force_n,
            ..
        } = motion
        else {
            return Err(VoxelMaterialError::InvalidSolidMotion);
        };
        let frame = old
            .solid_frame()
            .ok_or(VoxelMaterialError::InvalidSolidMotion)?;
        let projected = projection.project(
            candidate,
            candidate.velocity.each_ref().map(Vec::as_slice),
            dt,
            config.pressure,
            &mut cancelled,
        )?;
        let reference = momentum(candidate, Axis::ALL.map(|a| projected.velocity(a)), axes)?;
        let before = momentum(old, old.velocity.each_ref().map(Vec::as_slice), axes)?;
        let total_before = checked(before_mass + mass_kg)?;
        let total_after = checked(after_mass + mass_kg)?;
        let mut matrix = [[0.0; 3]; 3];
        let mut target = [0.0; 3];
        let mut rhs = [0.0; 3];
        let mut applied_impulse = [0.0; 3];
        for axis in Axis::ALL {
            let d = axis.index();
            if !axes[d] {
                matrix[d][d] = 1.0;
                continue;
            }
            applied_impulse[d] = multiply(
                dt,
                checked(multiply(mass_kg, config.gravity[d])? + applied_force_n[d])?,
            )?;
            let wall_reaction =
                super::sum(domain_wall_force_n.iter().flatten().map(|force| force[d]))?;
            let fluid_force = checked(multiply(after_mass, config.gravity[d])? - wall_reaction)?;
            // The openings have no pressure traction along a periodic axis.
            // Convert the actual staggered transport impulse to the inertial
            // frame at the velocity used for this interval's mass flux.
            let open_impulse = checked(
                relative_open_impulse_ns[d] + multiply(net_open_mass_kg, frame.velocity_m_s[d])?,
            )?;
            let external = checked(applied_impulse[d] + multiply(dt, fluid_force)? + open_impulse)?;
            target[d] =
                checked(before[d] + multiply(total_before, frame.velocity_m_s[d])? + external)?;
            rhs[d] = checked(
                before[d] - reference[d]
                    + multiply(total_before - total_after, frame.velocity_m_s[d])?
                    + external,
            )?;

            // A column is the change in projected momentum per 1 m/s frame
            // increment. With inlets or imposed pressure the projection is
            // affine. Difference two solves with identical boundary data and
            // dt to remove the response to that data exactly once.
            let affine = !candidate.open.is_empty();
            for (field, predictor) in self.basis.iter_mut().zip(&candidate.velocity) {
                if affine {
                    field.copy_from_slice(predictor);
                } else {
                    field.fill(0.0);
                }
            }
            fill_shift(candidate, axis, -1.0, &mut self.basis[d])?;
            let unit = projection.project(
                candidate,
                self.basis.each_ref().map(Vec::as_slice),
                if affine { dt } else { 1.0 },
                config.pressure,
                &mut cancelled,
            )?;
            let response = momentum(candidate, Axis::ALL.map(|a| unit.velocity(a)), axes)?;
            for row in 0..3 {
                matrix[row][d] = if affine {
                    checked(response[row] - reference[row])?
                } else {
                    response[row]
                };
            }
            matrix[d][d] = checked(matrix[d][d] + total_after)?;
        }
        let delta = solve_response(matrix, rhs)?;
        let next = integrate_frame(frame, delta, dt)?;
        Ok(FrameUpdate {
            delta,
            next,
            momentum: Some(MomentumTarget {
                axes,
                mass_kg,
                after_mass,
                target,
                applied_impulse,
                old_velocity: frame.velocity_m_s,
            }),
        })
    }
}

pub(crate) struct TranslationInputs<'a> {
    pub motion: SolidMotion,
    pub old: &'a VoxelMaterialState,
    pub candidate: &'a VoxelMaterialState,
    pub config: VoxelMaterialConfig,
    pub before_mass: f64,
    pub after_mass: f64,
    pub net_open_mass_kg: f64,
    pub relative_open_impulse_ns: [f64; 3],
    pub domain_wall_force_n: [[[f64; 3]; 2]; 3],
}

pub(crate) struct FrameUpdate {
    pub delta: [f64; 3],
    pub next: SolidFrame,
    momentum: Option<MomentumTarget>,
}

struct MomentumTarget {
    axes: [bool; 3],
    mass_kg: f64,
    after_mass: f64,
    target: [f64; 3],
    applied_impulse: [f64; 3],
    old_velocity: [f64; 3],
}

impl FrameUpdate {
    pub(crate) fn prescribed(
        frame: SolidFrame,
        acceleration: [f64; 3],
        dt: f64,
    ) -> Result<Self, VoxelMaterialError> {
        let mut delta = [0.0; 3];
        for (d, step) in delta.iter_mut().enumerate() {
            *step = multiply(acceleration[d], dt)?;
        }
        Ok(Self {
            delta,
            next: integrate_frame(frame, delta, dt)?,
            momentum: None,
        })
    }

    pub(crate) fn finish(
        &self,
        accepted: &VoxelMaterialState,
        divergence_limit: f64,
    ) -> Result<Option<TranslationReport>, VoxelMaterialError> {
        let Some(target) = &self.momentum else {
            return Ok(None);
        };
        let relative = momentum(
            accepted,
            accepted.velocity.each_ref().map(Vec::as_slice),
            target.axes,
        )?;
        let total_mass = checked(target.mass_kg + target.after_mass)?;
        let mut residual = [0.0; 3];
        let mut reaction = [0.0; 3];
        for d in 0..3 {
            if !target.axes[d] {
                continue;
            }
            let total = checked(relative[d] + multiply(total_mass, self.next.velocity_m_s[d])?)?;
            residual[d] = checked(total - target.target[d])?;
            let scale = total.abs()
                + target.target[d].abs()
                + total_mass * (target.old_velocity[d].abs() + self.next.velocity_m_s[d].abs());
            let length = accepted.grid.spacing()[d] * accepted.grid.counts()[d] as f64;
            let budget = checked(roundoff(256, scale)? + total_mass * divergence_limit * length)?;
            if residual[d].abs() > budget {
                return Err(VoxelMaterialError::Balance {
                    stage: "coupled translation momentum",
                    actual: residual[d].abs(),
                    budget,
                });
            }
            reaction[d] =
                checked(multiply(target.mass_kg, self.delta[d])? - target.applied_impulse[d])?;
        }
        Ok(Some(TranslationReport {
            fluid_impulse_on_solid_n_s: reaction,
            combined_momentum_residual_kg_m_s: residual,
        }))
    }
}

fn integrate_frame(
    frame: SolidFrame,
    delta: [f64; 3],
    dt: f64,
) -> Result<SolidFrame, VoxelMaterialError> {
    let mut next = frame;
    for (d, delta) in delta.into_iter().enumerate() {
        next.velocity_m_s[d] = checked(frame.velocity_m_s[d] + delta)?;
        let mean = checked(frame.velocity_m_s[d] + 0.5 * delta)?;
        next.translation_m[d] = checked(frame.translation_m[d] + multiply(dt, mean)?)?;
    }
    Ok(next)
}

/// Add a uniform change to the dynamic faces, retaining the zero normal
/// trace on the solid. The operated axes are periodic by admission.
pub(crate) fn shift_predictor(
    state: &mut VoxelMaterialState,
    velocity_change: [f64; 3],
) -> Result<(), VoxelMaterialError> {
    let grid = &state.grid;
    for axis in Axis::ALL {
        let d = axis.index();
        let change = velocity_change[d];
        if change == 0.0 {
            continue;
        }
        let [nx, ny, nz] = grid.face_counts(axis);
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let p = [x, y, z];
                    if state.face_active(axis, p) {
                        let i = grid.face_unchecked(axis, p);
                        state.velocity[d][i] = checked(state.velocity[d][i] + change)?;
                    }
                }
            }
        }
        debug_assert!(state.periodic.0[d]);
        state.periodic.copy_seam(grid, axis, &mut state.velocity[d]);
    }
    Ok(())
}

fn fill_shift(
    state: &VoxelMaterialState,
    axis: Axis,
    change: f64,
    values: &mut [f64],
) -> Result<(), VoxelMaterialError> {
    let [nx, ny, nz] = state.grid.face_counts(axis);
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let p = [x, y, z];
                if state.face_active(axis, p) {
                    let i = state.grid.face_unchecked(axis, p);
                    values[i] = checked(values[i] + change)?;
                }
            }
        }
    }
    state.periodic.copy_seam(&state.grid, axis, values);
    Ok(())
}

// On a periodic axis, summing cell-centered momentum with the mean of the
// two neighboring speeds is equivalent to summing the canonical dual masses.
fn momentum(
    state: &VoxelMaterialState,
    velocity: [&[f64]; 3],
    axes: [bool; 3],
) -> Result<[f64; 3], VoxelMaterialError> {
    let mut result = [0.0; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        if !axes[d] {
            continue;
        }
        let [nx, ny, _] = state.grid.face_counts(axis);
        let terms = velocity[d].iter().enumerate().filter_map(|(i, &u)| {
            if u == 0.0 {
                return None;
            }
            let face = [i % nx, i / nx % ny, i / (nx * ny)];
            if !state.face_active(axis, face) {
                return None;
            }
            Some(
                face_mass(state, &state.liquid_fraction, axis, face)
                    .and_then(|mass| multiply(mass, u)),
            )
        });
        result[d] = sum_checked(terms)?;
    }
    Ok(result)
}

fn solve_response(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Result<[f64; 3], VoxelMaterialError> {
    for column in 0..3 {
        let pivot = (column..3)
            .max_by(|&i, &j| a[i][column].abs().total_cmp(&a[j][column].abs()))
            .unwrap();
        a.swap(column, pivot);
        b.swap(column, pivot);
        let diagonal = a[column][column];
        if !diagonal.is_normal() {
            return Err(VoxelMaterialError::InvalidMotionResponse);
        }
        let pivot_row = a[column];
        for row in column + 1..3 {
            let factor = divide(a[row][column], diagonal)?;
            for (entry, pivot) in a[row].iter_mut().zip(pivot_row).skip(column + 1) {
                *entry = checked(*entry - multiply(factor, pivot)?)?;
            }
            b[row] = checked(b[row] - multiply(factor, b[column])?)?;
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let mut remaining = b[row];
        for (col, &value) in x.iter().enumerate().skip(row + 1) {
            remaining = checked(remaining - multiply(a[row][col], value)?)?;
        }
        x[row] = divide(remaining, a[row][row])?;
    }
    Ok(x)
}
