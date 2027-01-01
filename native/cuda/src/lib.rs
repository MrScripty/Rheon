//! Safe, synchronous boundary for the CUDA pressure and cut-cell kernels.
//!
//! The native owner holds the private stream, cuBLAS handle and device
//! allocations. Each call selects its device and completes use of borrowed
//! host buffers before returning. Rust owns the only handle to the allocation.
#![deny(unsafe_op_in_unsafe_fn)]

use std::{ffi::c_void, fmt, ptr::NonNull};
mod channel;
pub use channel::{ChannelDevice, ChannelRows};
mod correction;
mod cut;
pub use cut::{CutWorkspace, MomentumInput};
mod flow;
pub use flow::{
    FlowAround, FlowAxis, FlowCopy, FlowDevice, FlowEdge, FlowFree, FlowFreeMotion, FlowJoint,
    FlowLevel, FlowParameters, FlowPlace, FlowReport, FlowRoom, FlowSea, FlowSeaPart, FlowShape,
    FlowStage, FlowWall, FlowWater,
};
mod phase;
pub use phase::{PhaseInput, PhaseOutput};
mod projection;
pub use projection::{PreparedProjection, ProjectionInput};
mod sweep;
pub use sweep::{SweepInput, SweepWorkspace};

/// One symmetric edge per axis per cell. A zero edge denotes no coupling.
/// The lower edge of coordinate zero connects to the last cell on that axis.
/// Multigrid interprets an isolated unit identity row as solid. Fluid cells
/// occupy a single connected component and each has an incident fluid edge.
pub struct Stencil<'a> {
    pub diagonal: &'a [f64],
    pub dirichlet: &'a [f64],
    pub lower: [&'a [f64]; 3],
}

/// A sparse symmetric correction of the stencil, the sum of sign·c·cᵀ over
/// its columns. An entry stands for w·(x[a] − x[b]). The second cell is
/// u32::MAX for w·x[a]. The preconditioner does not see the correction.
#[derive(Clone, Copy)]
pub struct Correction<'a> {
    /// End of the entries of each column.
    pub ends: &'a [usize],
    pub signs: &'a [f64],
    pub cells: &'a [[u32; 2]],
    pub weights: &'a [f64],
}

unsafe extern "C" {
    fn rheon_cuda_pcg_correct(
        owner: *mut c_void,
        counts: *const i32,
        integers: *const *const i32,
        reals: *const *const f64,
    ) -> i32;
    fn rheon_cuda_pcg_create(nx: i32, ny: i32, count: i32, output: *mut *mut c_void) -> i32;
    fn rheon_cuda_pcg_levels(
        owner: *mut c_void,
        levels: i32,
        counts: *const i32,
        first: *const i32,
        length: usize,
    ) -> i32;
    fn rheon_cuda_pcg_destroy(owner: *mut c_void);
    fn rheon_cuda_pcg_start(
        owner: *mut c_void,
        fields: *const *const f64,
        rhs: *const f64,
        gauge: i32,
    ) -> i32;
    fn rheon_cuda_pcg_seed(owner: *mut c_void, pressure: *const f64) -> i32;
    fn rheon_cuda_pcg_advance(owner: *mut c_void, norm: *mut f64) -> i32;
    fn rheon_cuda_pcg_continue(owner: *mut c_void, replacement: *const f64) -> i32;
    fn rheon_cuda_pcg_read(owner: *mut c_void, pressure: *mut f64) -> i32;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    Breakdown,
    UnsupportedDevice,
    NoDevice,
    Runtime { operation: &'static str, code: i32 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput => f.write_str("invalid CUDA shape, coefficients or state"),
            Self::Breakdown => f.write_str("CUDA pressure recurrence broke down"),
            Self::UnsupportedDevice => f.write_str("CUDA requires compute capability 7.5 or later"),
            Self::NoDevice => f.write_str("the CUDA runtime cannot see an NVIDIA GPU"),
            Self::Runtime { operation, code } => {
                if *code >= 20_000 {
                    write!(f, "{operation} failed with cuFFT status {}", code - 20_000)
                } else if *code >= 10_000 {
                    write!(f, "{operation} failed with cuBLAS status {}", code - 10_000)
                } else {
                    write!(f, "{operation} failed with CUDA status {code}")
                }
            }
        }
    }
}

impl std::error::Error for Error {}

fn status(operation: &'static str, code: i32) -> Result<(), Error> {
    match code {
        0 => Ok(()),
        -1 => Err(Error::Breakdown),
        -2 => Err(Error::UnsupportedDevice),
        -3 => Err(Error::NoDevice),
        -4 => Err(Error::InvalidInput),
        code => Err(Error::Runtime { operation, code }),
    }
}

pub struct Workspace {
    native: NonNull<c_void>,
    count: usize,
    counts: [usize; 3],
    multigrid: bool,
}

const MAX_GRID_AXIS: usize = 1000;
/// Levels below the finest one, as in multigrid.cuh.
const MAX_COARSE_LEVELS: usize = 24;
/// The two five-field fine allocations use 80 bytes per cell. The multigrid
/// hierarchy adds eight fields per coarse cell through the last 2³ level.
/// Levels that keep some layers single need more, see [Workspace::set_levels].
pub const MAX_CELLS: usize = MAX_GRID_AXIS.pow(3);
// Kernels index cells and one face component with signed 32-bit integers.
// Field offsets within a shared allocation use size_t.
const _: () = assert!(MAX_CELLS + MAX_CELLS / 4 + 1024 <= i32::MAX as usize);
const _: () = assert!(MAX_CELLS * 8 * size_of::<f64>() <= isize::MAX as usize);

// SAFETY: Every native operation selects the same device on the calling thread
// and drains the private stream before returning. No work, host pointers or
// callbacks can remain attached to the old thread. Mutable access is exclusive.
unsafe impl Send for Workspace {}

impl Workspace {
    pub fn new(counts: [usize; 3]) -> Result<Self, Error> {
        Self::create(counts, false)
    }

    pub fn with_multigrid(counts: [usize; 3]) -> Result<Self, Error> {
        if counts.iter().any(|&n| !(4..=MAX_GRID_AXIS).contains(&n)) {
            return Err(Error::InvalidInput);
        }
        let mut workspace = Self::create(counts, true)?;
        let mut levels = Vec::new();
        let mut counts = counts;
        while counts.iter().any(|&n| n > 2) {
            levels.push(counts.map(|n| {
                let pairs = (0..n as u32).step_by(2);
                pairs.chain([n as u32]).collect::<Vec<_>>()
            }));
            counts = counts.map(|n| n.div_ceil(2));
        }
        workspace.set_levels(&levels)?;
        Ok(workspace)
    }

    /// Replace the coarser levels of multigrid. Each level lists, for every
    /// axis, the first finer layer of each layer, and the end. A layer holds
    /// one or two finer ones. The last level has at most two layers per axis.
    pub fn set_levels(&mut self, levels: &[[Vec<u32>; 3]]) -> Result<(), Error> {
        if !self.multigrid || levels.is_empty() || levels.len() > MAX_COARSE_LEVELS {
            return Err(Error::InvalidInput);
        }
        let mut finer = self.counts;
        let mut counts = Vec::with_capacity(3 * levels.len());
        let mut entries = Vec::new();
        for level in levels {
            for (first, finer) in level.iter().zip(&mut finer) {
                let ends = first.first() == Some(&0) && first.last() == Some(&(*finer as u32));
                let pairs = first
                    .windows(2)
                    .all(|w| matches!(w[1].checked_sub(w[0]), Some(1 | 2)));
                if first.len() < 2 || !ends || !pairs {
                    return Err(Error::InvalidInput);
                }
                *finer = first.len() - 1;
                counts.push(*finer as i32);
                entries.extend(first.iter().map(|&i| i as i32));
            }
        }
        if finer.iter().any(|&n| n > 2) {
            return Err(Error::InvalidInput);
        }
        // SAFETY: Native reads three counts per level, and for each of them
        // one entry more than its value. The loop above wrote exactly these.
        // Every layer lies within the finer level, so all indices that the
        // kernels derive are in range. The native side copies both arrays
        // and drains its stream before it returns.
        status("create pressure levels", unsafe {
            rheon_cuda_pcg_levels(
                self.native.as_ptr(),
                levels.len() as i32,
                counts.as_ptr(),
                entries.as_ptr(),
                entries.len(),
            )
        })
    }

    pub fn is_multigrid(&self) -> bool {
        self.multigrid
    }

    fn create(counts: [usize; 3], multigrid: bool) -> Result<Self, Error> {
        let [nx, ny, nz] = counts;
        let count = nx
            .checked_mul(ny)
            .and_then(|plane| plane.checked_mul(nz))
            .ok_or(Error::InvalidInput)?;
        if count == 0 || count > MAX_CELLS {
            return Err(Error::InvalidInput);
        }
        let nx = i32::try_from(nx).map_err(|_| Error::InvalidInput)?;
        let ny = i32::try_from(ny).map_err(|_| Error::InvalidInput)?;
        let native_count = i32::try_from(count).map_err(|_| Error::InvalidInput)?;
        let mut native = std::ptr::null_mut();
        // SAFETY: Each dimension is positive, nx*ny divides count, and the
        // bound above covers the fine allocations and signed cell indices.
        // Native writes a single pointer to this uniquely borrowed stack slot.
        status("initialize pressure device", unsafe {
            rheon_cuda_pcg_create(nx, ny, native_count, &mut native)
        })?;
        Ok(Self {
            native: NonNull::new(native).ok_or(Error::InvalidInput)?,
            count,
            counts,
            multigrid,
        })
    }

    pub fn begin(&mut self, stencil: Stencil<'_>, rhs: &[f64]) -> Result<Solve<'_>, Error> {
        self.begin_with_reference(stencil, rhs, None)
    }

    /// The multigrid stencil keeps all incident edges of the chosen pressure
    /// reference. Jacobi receives an already eliminated stencil and no index.
    pub fn begin_with_reference(
        &mut self,
        stencil: Stencil<'_>,
        rhs: &[f64],
        reference: Option<usize>,
    ) -> Result<Solve<'_>, Error> {
        self.begin_with_correction(stencil, None, rhs, reference)
    }

    /// Solve with the stencil plus a sparse correction. The sum must keep the
    /// definiteness of the stencil and vanish for a constant pressure if a
    /// reference is given.
    pub fn begin_with_correction(
        &mut self,
        stencil: Stencil<'_>,
        correction: Option<Correction<'_>>,
        rhs: &[f64],
        reference: Option<usize>,
    ) -> Result<Solve<'_>, Error> {
        let gauge = match reference {
            Some(i) if self.multigrid && i < self.count => {
                i32::try_from(i).map_err(|_| Error::InvalidInput)?
            }
            Some(_) => return Err(Error::InvalidInput),
            None => -1,
        };
        let [x, y, z] = stencil.lower;
        let fields = [stencil.diagonal, stencil.dirichlet, x, y, z];
        // The device checks the values themselves.
        if rhs.len() != self.count || fields.iter().any(|field| field.len() != self.count) {
            return Err(Error::InvalidInput);
        }
        self.correct(correction)?;
        let pointers = fields.map(<[f64]>::as_ptr);
        // SAFETY: All five field pointers and the RHS point to initialized
        // slices of count elements. Native drains outstanding uploads before
        // returning, including on failure. The workspace is exclusively owned
        // and no pointer outlives the borrowed Rust storage. A nonnegative
        // gauge is checked against the original device vector extent above.
        status("upload pressure system", unsafe {
            rheon_cuda_pcg_start(self.native.as_ptr(), pointers.as_ptr(), rhs.as_ptr(), gauge)
        })?;
        Ok(Solve {
            workspace: self,
            phase: Phase::Ready,
        })
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // SAFETY: This is the only owning handle. Solve borrows it exclusively
        // and cannot outlive it. The stream has completed every issued call.
        unsafe { rheon_cuda_pcg_destroy(self.native.as_ptr()) };
    }
}

#[derive(PartialEq, Eq)]
enum Phase {
    Ready,
    Advanced,
    Failed,
}

pub struct Solve<'a> {
    workspace: &'a mut Workspace,
    phase: Phase,
}

impl Solve<'_> {
    /// Replace the zero pressure at the start of a solve. The first residual
    /// must belong to this pressure, which is zero at the reference cell.
    pub fn start_from(&mut self, pressure: &[f64]) -> Result<(), Error> {
        if self.phase != Phase::Ready
            || pressure.len() != self.workspace.count
            || pressure.iter().any(|x| !x.is_finite())
        {
            return Err(Error::InvalidInput);
        }
        self.phase = Phase::Failed;
        // SAFETY: The checked slice matches the device vector and remains
        // borrowed until the native copy has completed.
        status("upload first pressure", unsafe {
            rheon_cuda_pcg_seed(self.workspace.native.as_ptr(), pressure.as_ptr())
        })?;
        self.phase = Phase::Ready;
        Ok(())
    }

    pub fn advance(&mut self) -> Result<f64, Error> {
        if self.phase != Phase::Ready {
            return Err(Error::InvalidInput);
        }
        self.phase = Phase::Failed;
        let mut norm = 0.0;
        // SAFETY: A successful begin/continue initialized all referenced device
        // vectors. Native synchronously fills the sole writable scalar slot.
        status("advance pressure iteration", unsafe {
            rheon_cuda_pcg_advance(self.workspace.native.as_ptr(), &mut norm)
        })?;
        self.phase = Phase::Advanced;
        Ok(norm)
    }

    pub fn read(&mut self, pressure: &mut [f64]) -> Result<(), Error> {
        if self.phase != Phase::Advanced || pressure.len() != self.workspace.count {
            return Err(Error::InvalidInput);
        }
        self.phase = Phase::Failed;
        // SAFETY: The accepted native iteration initialized the device vector.
        // The exclusive output slice matches its size and the copy is complete
        // before native returns.
        status("read pressure candidate", unsafe {
            rheon_cuda_pcg_read(self.workspace.native.as_ptr(), pressure.as_mut_ptr())
        })?;
        self.phase = Phase::Advanced;
        Ok(())
    }

    pub fn continue_with(&mut self, residual: Option<&[f64]>) -> Result<(), Error> {
        if self.phase != Phase::Advanced
            || residual.is_some_and(|values| {
                values.len() != self.workspace.count || values.iter().any(|x| !x.is_finite())
            })
        {
            return Err(Error::InvalidInput);
        }
        self.phase = Phase::Failed;
        // SAFETY: Valid residual storage is checked above and remains borrowed
        // through the completed call. Null explicitly reuses the initialized
        // device residual from the preceding iteration.
        status("precondition pressure residual", unsafe {
            rheon_cuda_pcg_continue(
                self.workspace.native.as_ptr(),
                residual.map_or(std::ptr::null(), <[f64]>::as_ptr),
            )
        })?;
        self.phase = Phase::Ready;
        Ok(())
    }
}

#[cfg(test)]
mod scale_tests;
