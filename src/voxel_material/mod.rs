//! Filled, incompressible two-material MAC evolution with solid, open, and
//! matched periodic domain faces.
mod acceleration;
mod boundary;
mod capillarity;
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
mod cuda_pressure;
mod flux_tree;
mod inlet;
pub mod layered;
mod moving;
pub(crate) mod ordered;
pub use moving::{FluidFragment, FragmentAperture, FragmentConnection, MovingTransportReport};
mod pressure;
mod pressure_work;
mod regular;
mod solid_load;
mod solid_motion;
mod span;
mod sphere;
pub mod sst_column;
pub use sst_column::ChannelForcing;
mod outside;
mod state;
mod step;
mod stokes;
mod stream;
mod stretch;
mod thermal;
mod transport;
mod viscosity;
mod wall_units;

pub use boundary::{Inflow, NoSlipWalls, OpenBoundaries, OpenFace};
pub use capillarity::WallContactAngles;
pub(crate) use pressure::multigrid_reference;
pub use pressure::{
    CutPressureWeights, MaterialProjectionWorkspace, PressureBackend, ProjectedVelocity,
    ProjectionReport, RigidWallVelocity,
};
pub use pressure_work::{CutHydrostaticWork, CutPressureWork};
pub use solid_load::{CutPressureBalance, CutPressureForces, CutWallLoad, ForceTorque, SolidLoad};
pub use solid_motion::{SolidFrame, SolidMotion, TranslationReport};
pub use sphere::sphere_fractions;
pub use state::{MaterialPair, MaterialProperties, VoxelMaterialError, VoxelMaterialState};
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
pub use step::resident::{ChannelPlane, ResidentChannel, ResidentStep};
pub use step::{
    AdaptiveCutCells, AdaptiveStepReport, AlignedWallLoad, BackwardStep, BodyLoad, CrossingBodies,
    CutPressureResponse, CutWallWork, ForcedCutReport, ForcedCutSimulation, FreeBody, FreeBodyStep,
    GeometricTank, MatchedPressure, MomentTransfer, MovingCutStep, MovingCutTank, NormalPressure,
    OpenMomentum, OpenSstSimulation, OscillatingInlet, RefinedCutCells, RefinedEnergy,
    RefinedEnergyStage, RefinedOpenMomentum, RefinedStepReport, SubfacePressure, TankWallLoad,
    TemporalDifference, TemporalTolerance, VoxelConstituents, VoxelMaterialConfig,
    VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage, VoxelMaterialStepReport,
    WallBlock,
};
pub use stokes::{CutStokesReport, CutStokesSimulation};
pub use stream::{RegularWave, Sea, SeaSettings, Stream, WaveSettings};
pub use stretch::StretchedGrid;
pub use thermal::{OpenHeat, ThermalConfig, ThermalInput, ThermalReport};
pub(crate) use transport::BinaryDiffusion;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use transport::cut_phase_volumes;
pub use transport::{
    GasTagReport, MomentumTransport, OpenExchange, PhaseTransport, TransportReport,
};
pub use viscosity::{
    ChannelEddyViscosity, ChannelSstBalance, ChannelSstReport, CubicWallShear,
    CutWallCubicEstimate, CutWallEstimate, CutWallShear, CutWallYPlus, InterfaceViscosity,
    SstBoundaries, SstInflow, SstProduction, ViscosityReport, WallSourceResponse,
    WallStripFootprint, WallStripRegion, sst,
};
pub use wall_units::{CutWallStencil, CutWallUnits, WallDistances};

use crate::{Axis, GridGeometry};

/// Largest axis supported by the numerical state, solid masks and voxel
/// recordings. The memory budget usually limits the complete grid first.
pub const MAX_VOXEL_AXIS_CELLS: usize = 1000;

/// Payload sums multiply the cell count by at most a few hundred bytes. This
/// keeps them representable on 32-bit targets, where 1000³ cells would wrap.
const MAX_VOXEL_CELLS: usize = if usize::BITS >= 64 {
    MAX_VOXEL_AXIS_CELLS.pow(3)
} else {
    256_usize.pow(3)
};

pub(crate) fn supports_counts(grid: &GridGeometry) -> bool {
    grid.counts()
        .iter()
        .all(|n| (4..=MAX_VOXEL_AXIS_CELLS).contains(n))
        && grid.cell_len() <= MAX_VOXEL_CELLS
}

pub(crate) fn allocate(n: usize) -> Result<Vec<f64>, VoxelMaterialError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| VoxelMaterialError::AllocationFailed)?;
    v.resize(n, 0.0);
    Ok(v)
}

pub(crate) fn faces(grid: &GridGeometry) -> Result<[Vec<f64>; 3], VoxelMaterialError> {
    Ok([
        allocate(grid.face_len(Axis::X))?,
        allocate(grid.face_len(Axis::Y))?,
        allocate(grid.face_len(Axis::Z))?,
    ])
}

pub(crate) fn payload(
    cell_arrays: usize,
    face_arrays: usize,
    grid: &GridGeometry,
) -> Result<usize, VoxelMaterialError> {
    let face_len = Axis::ALL
        .iter()
        .try_fold(0usize, |a, &axis| a.checked_add(grid.face_len(axis)))
        .ok_or(VoxelMaterialError::CapacityOverflow)?;
    grid.cell_len()
        .checked_mul(cell_arrays)
        .and_then(|n| {
            face_len
                .checked_mul(face_arrays)
                .and_then(|m| n.checked_add(m))
        })
        .and_then(|n| n.checked_mul(std::mem::size_of::<f64>()))
        .ok_or(VoxelMaterialError::CapacityOverflow)
}

pub(crate) fn capacity<'a>(
    mut fields: impl Iterator<Item = &'a Vec<f64>>,
) -> Result<usize, VoxelMaterialError> {
    fields.try_fold(0usize, |sum, v| {
        v.capacity()
            .checked_mul(std::mem::size_of::<f64>())
            .and_then(|bytes| sum.checked_add(bytes))
            .ok_or(VoxelMaterialError::CapacityOverflow)
    })
}

pub(crate) fn check_limit(required: usize, limit: usize) -> Result<(), VoxelMaterialError> {
    if required > limit {
        Err(VoxelMaterialError::BufferLimit { required, limit })
    } else {
        Ok(())
    }
}

// Use only for linear quantities that can retain gradual underflow.
// Keep geometry, masses and relative error bounds on the stricter path.
fn finite(x: f64) -> Result<f64, VoxelMaterialError> {
    x.is_finite()
        .then_some(x)
        .ok_or(VoxelMaterialError::ArithmeticFailure)
}

fn finite_product(a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
    let value = finite(a * b)?;
    if value == 0. && a != 0. && b != 0. {
        Err(VoxelMaterialError::ArithmeticFailure)
    } else {
        Ok(value)
    }
}

// These kernels reject subnormal intermediates instead of applying a relative
// error bound where gradual underflow invalidates that bound.
pub(crate) fn checked(x: f64) -> Result<f64, VoxelMaterialError> {
    if x == 0.0 || x.is_normal() {
        Ok(x)
    } else {
        Err(VoxelMaterialError::ArithmeticFailure)
    }
}
pub(crate) fn multiply(a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
    let value = checked(a * b)?;
    if value == 0.0 && a != 0.0 && b != 0.0 {
        Err(VoxelMaterialError::ArithmeticFailure)
    } else {
        Ok(value)
    }
}
pub(crate) fn divide(a: f64, b: f64) -> Result<f64, VoxelMaterialError> {
    if !b.is_normal() || b == 0.0 {
        return Err(VoxelMaterialError::ArithmeticFailure);
    }
    let value = checked(a / b)?;
    if value == 0.0 && a != 0.0 {
        Err(VoxelMaterialError::ArithmeticFailure)
    } else {
        Ok(value)
    }
}
pub(crate) fn upper(x: f64) -> Result<f64, VoxelMaterialError> {
    checked(if x == 0.0 { 0.0 } else { x.next_up() })
}
pub(crate) fn gamma(operations: usize) -> Result<f64, VoxelMaterialError> {
    // All admitted grids/counts keep the integer exactly representable.
    if operations as u64 > (1u64 << 52) {
        return Err(VoxelMaterialError::CapacityOverflow);
    }
    let k = upper(operations as f64 * f64::EPSILON)?;
    if k >= 1.0 {
        return Err(VoxelMaterialError::ArithmeticFailure);
    }
    upper(k / (1.0 - k).next_down())
}
pub(crate) fn roundoff(operations: usize, scale: f64) -> Result<f64, VoxelMaterialError> {
    upper(multiply(gamma(operations)?, scale)?)
}
pub(crate) fn sum(values: impl Iterator<Item = f64>) -> Result<f64, VoxelMaterialError> {
    sum_checked(values.map(Ok))
}

pub(crate) fn sum_checked(
    values: impl Iterator<Item = Result<f64, VoxelMaterialError>>,
) -> Result<f64, VoxelMaterialError> {
    compensated(values, checked)
}

fn compensated(
    values: impl Iterator<Item = Result<f64, VoxelMaterialError>>,
    checked: impl Fn(f64) -> Result<f64, VoxelMaterialError>,
) -> Result<f64, VoxelMaterialError> {
    let mut sum = Compensated::default();
    for value in values {
        sum.add_with(value?, &checked)?;
    }
    checked(sum.total + sum.correction)
}

/// Running sum that also collects the rounding error of each addition.
#[derive(Default)]
struct Compensated {
    total: f64,
    correction: f64,
}

impl Compensated {
    fn add(&mut self, value: f64) -> Result<(), VoxelMaterialError> {
        self.add_with(value, &checked)
    }

    fn total(&self) -> Result<f64, VoxelMaterialError> {
        checked(self.total + self.correction)
    }

    fn add_with(
        &mut self,
        value: f64,
        checked: &impl Fn(f64) -> Result<f64, VoxelMaterialError>,
    ) -> Result<(), VoxelMaterialError> {
        checked(value)?;
        let next = checked(self.total + value)?;
        let error = if self.total.abs() >= value.abs() {
            checked((self.total - next) + value)?
        } else {
            checked((value - next) + self.total)?
        };
        self.correction = checked(self.correction + error)?;
        self.total = next;
        Ok(())
    }
}
pub(crate) fn coordinate(grid: &GridGeometry, cell: usize) -> [usize; 3] {
    let [nx, ny, _] = grid.counts();
    [cell % nx, (cell / nx) % ny, cell / (nx * ny)]
}
pub(crate) fn face_mass(
    state: &VoxelMaterialState,
    f: &[f64],
    axis: Axis,
    p: [usize; 3],
) -> Result<f64, VoxelMaterialError> {
    let grid = &state.grid;
    let materials = state.materials;
    let d = axis.index();
    if !state.face_active(axis, p) {
        return Ok(0.0);
    }
    if state.open_face(axis, p).is_some() {
        let cell = grid.cell_unchecked(boundary::adjacent_cell(grid, axis, p));
        let half = 0.5 * grid.cell_volume() * state.size(boundary::adjacent_cell(grid, axis, p));
        return multiply(half, materials.density(f[cell]));
    }
    let mut lo = p;
    lo[d] = state.periodic.previous(d, p[d], grid.counts()[d]);
    // The dual flux is the arithmetic mean of two integrated primal
    // fluxes. The same half-cell partition must be used for both masses.
    if let Some(cut) = state.cut_cell_geometry() {
        let mass = |q| {
            let cell = grid.cell_unchecked(q);
            let volume = cut.fluid_volumes()[cell] * state.size(q);
            multiply(volume, materials.density(f[cell]))
        };
        return checked(0.5 * mass(lo)? + 0.5 * mass(p)?);
    }
    let rho = checked(
        0.5 * materials.density(f[grid.cell_unchecked(lo)])
            + 0.5 * materials.density(f[grid.cell_unchecked(p)]),
    )?;
    let m = multiply(grid.cell_volume(), rho)?;
    if m <= 0.0 {
        return Err(VoxelMaterialError::ArithmeticFailure);
    }
    Ok(m)
}

/// Share of the fluid beside a face that moves at the speed of the face, with
/// openings and volumes summed over `states`. Behind a thin plate that covers
/// part of the face, the flow slows down to the full width again. The fluid
/// then carries the momentum of the flux through the opening, ρ α A h u,
/// which also balances the pressure force α A on the opening. Transport and
/// friction must use the same share, or momentum leaks in partly covered
/// voxels.
pub(crate) fn moving_share(states: &[&VoxelMaterialState], axis: Axis, p: [usize; 3]) -> f64 {
    let d = axis.index();
    let mut opening = 0.;
    let mut wet = 0.;
    for s in states {
        let Some(cut) = s.cut_cell_geometry() else {
            return 1.;
        };
        let grid = &s.grid;
        let n = grid.counts()[d];
        opening += cut.open_areas(axis)[grid.face_unchecked(axis, p)] * grid.spacing()[d];
        let volume = |q| s.wet_volume(grid.cell_unchecked(q));
        wet += if !s.periodic.0[d] && (p[d] == 0 || p[d] == n) {
            volume(boundary::adjacent_cell(grid, axis, p))
        } else {
            let mut low = p;
            low[d] = s.periodic.previous(d, p[d], n);
            0.5 * (volume(low) + volume(p))
        };
    }
    if opening < wet { opening / wet } else { 1. }
}

/// Mass in kg that carries the momentum of a face next to a moving solid.
pub(crate) fn carried_mass(
    state: &VoxelMaterialState,
    axis: Axis,
    p: [usize; 3],
) -> Result<f64, VoxelMaterialError> {
    let mass = face_mass(state, &state.liquid_fraction, axis, p)?;
    // Fixed faces and the second copy of a periodic face have none.
    if mass == 0. {
        return Ok(0.);
    }
    Ok(mass * moving_share(&[state], axis, p))
}

/// Largest geometric row sum for an explicit finite-volume diffusion
/// stencil. Including exterior faces bounds every allowed wall condition.
/// Heat and constituent transport apply their own material factors.
fn cut_diffusion_rate(cut: &crate::CutCellGeometry) -> Result<f64, VoxelMaterialError> {
    let grid = cut.geometry();
    let mut maximum = 0.0_f64;
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        if volume == 0.0 {
            continue;
        }
        let cell = coordinate(grid, i);
        let mut conductance = 0.0;
        for axis in Axis::ALL {
            let d = axis.index();
            let mut high = cell;
            high[d] += 1;
            let areas = cut.open_areas(axis);
            let pair =
                areas[grid.face_unchecked(axis, cell)] + areas[grid.face_unchecked(axis, high)];
            conductance = checked(conductance + divide(pair, grid.spacing()[d])?)?;
        }
        maximum = maximum.max(divide(conductance, volume)?);
    }
    Ok(maximum)
}
