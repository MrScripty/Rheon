//! Momentum transport of a moving tank for faces in open fluid.
use super::{Error, MAX_GRID_AXIS, NonNull, c_void, status};

unsafe extern "C" {
    fn rheon_sweep_create(counts: *const i32, out: *mut *mut c_void) -> i32;
    fn rheon_sweep_destroy(owner: *mut c_void);
    fn rheon_sweep_begin(
        owner: *mut c_void,
        parameters: *const f64,
        limited: i32,
        flux: *const *const f64,
        fractions: *const *const f64,
        widths: *const *const f64,
        gaps: *const *const f64,
    ) -> i32;
    fn rheon_sweep_momentum(
        owner: *mut c_void,
        axis: i32,
        share: f64,
        weights: *mut f64,
        initial: *const f64,
        shift: *const f64,
        out: *mut f64,
        error: *mut f64,
    ) -> i32;
}

/// Fields that all three axes share.
pub struct SweepInput<'a> {
    /// Time step, volume of a voxel, density of the liquid and the gas, the
    /// rounding factor of the mass balance and its fixed allowance in kg.
    pub parameters: [f64; 6],
    /// Reconstruct the speeds at the sides instead of taking the donor's.
    pub limited: bool,
    /// Mass flow in kg/s through the faces of each axis.
    pub flux: [&'a [f64]; 3],
    /// Liquid fraction before and after the step.
    pub fractions: [&'a [f64]; 2],
    /// Width of each layer and distance between the centers next to each
    /// plane, in units of the lattice.
    pub layers: Option<[[&'a [f64]; 3]; 2]>,
}

/// Arrays on the first device, reused by every step.
pub struct SweepWorkspace {
    native: NonNull<c_void>,
    counts: [usize; 3],
    ready: bool,
    limited: bool,
}

// SAFETY: The exclusive owner selects device 0 and drains its private stream
// on every call. It holds no thread-local resources or host references.
unsafe impl Send for SweepWorkspace {}
// SAFETY: Every native call needs exclusive access. A shared reference only
// reaches the sizes.
unsafe impl Sync for SweepWorkspace {}

impl SweepWorkspace {
    pub fn new(counts: [usize; 3]) -> Result<Self, Error> {
        if counts.iter().any(|n| !(4..=MAX_GRID_AXIS).contains(n)) {
            return Err(Error::InvalidInput);
        }
        let native_counts = counts.map(|n| n as i32);
        let mut out = std::ptr::null_mut();
        // SAFETY: The axis cap keeps every face index within i32. Native
        // reads three counts and writes one pointer to a live slot.
        status("allocate moving transport", unsafe {
            rheon_sweep_create(native_counts.as_ptr(), &mut out)
        })?;
        Ok(Self {
            native: NonNull::new(out).ok_or(Error::InvalidInput)?,
            counts,
            ready: false,
            limited: false,
        })
    }

    fn faces(&self, d: usize) -> usize {
        let cells = self.counts.iter().product::<usize>();
        cells + cells / self.counts[d]
    }

    /// Copy the fields of a step to the device.
    pub fn begin(&mut self, input: SweepInput<'_>) -> Result<(), Error> {
        self.ready = false;
        let cells = self.counts.iter().product::<usize>();
        let [step @ .., allowance] = input.parameters;
        let layers = input.layers.is_none_or(|[widths, gaps]| {
            (0..3).all(|d| widths[d].len() == self.counts[d] && gaps[d].len() == self.counts[d] + 1)
        });
        if step.iter().any(|v| !v.is_normal() || *v <= 0.)
            || !(0. ..f64::INFINITY).contains(&allowance)
            || (0..3).any(|d| input.flux[d].len() != self.faces(d))
            || input.fractions.iter().any(|f| f.len() != cells)
            || !layers
        {
            return Err(Error::InvalidInput);
        }
        let flux = input.flux.map(<[f64]>::as_ptr);
        let fractions = input.fractions.map(<[f64]>::as_ptr);
        let layers = input.layers.map(|l| l.map(|l| l.map(<[f64]>::as_ptr)));
        let [widths, gaps] = layers.as_ref().map_or([std::ptr::null(); 2], |l| {
            l.each_ref().map(|pointers| pointers.as_ptr())
        });
        // SAFETY: All slices have the extents that native copies, checked
        // above, and outlive this call, which drains the stream.
        status("upload moving transport", unsafe {
            rheon_sweep_begin(
                self.native.as_ptr(),
                input.parameters.as_ptr(),
                i32::from(input.limited),
                flux.as_ptr(),
                fractions.as_ptr(),
                widths,
                gaps,
            )
        })?;
        self.ready = true;
        self.limited = input.limited;
        Ok(())
    }

    /// Move the momentum of one axis. A NaN in `weights` asks for the weight
    /// and the new speed of a control in open fluid. What is still NaN on
    /// return needs the general way, and so does every other control. `share`
    /// is the part of the mass of a control that moves. `initial` holds the
    /// speeds, and for the reconstruction their change over half of the step.
    /// Returns the largest error of a mass balance in kg.
    pub fn momentum(
        &mut self,
        axis: usize,
        share: f64,
        weights: &mut [f64],
        [initial, shift]: [&[f64]; 2],
        out: &mut [f64],
    ) -> Result<f64, Error> {
        if !self.ready
            || axis >= 3
            || !(share > 0. && share <= 1.)
            || [weights.len(), initial.len(), out.len()] != [self.faces(axis); 3]
            || (self.limited && shift.len() != self.faces(axis))
        {
            return Err(Error::InvalidInput);
        }
        let mut error = 0.;
        // SAFETY: The arrays have one element per face of the axis. Native
        // only reads `shift` in the limited mode, where its size is checked. The
        // kernels check the position of a control before they read around it.
        // Native drains its stream before the borrows end.
        status("move momentum", unsafe {
            rheon_sweep_momentum(
                self.native.as_ptr(),
                axis as i32,
                share,
                weights.as_mut_ptr(),
                initial.as_ptr(),
                shift.as_ptr(),
                out.as_mut_ptr(),
                &mut error,
            )
        })?;
        Ok(error)
    }
}

impl Drop for SweepWorkspace {
    fn drop(&mut self) {
        // SAFETY: This is the only owning handle and no call is under way.
        unsafe { rheon_sweep_destroy(self.native.as_ptr()) };
    }
}
