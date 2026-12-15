//! Checked boundary for a unit-density periodic channel on device 0.
//! The caller owns acceptance. A failed or discarded trial never swaps slots.
use super::{Error, MAX_GRID_AXIS, NonNull, c_void, status};

/// One contiguous record per wall-normal height, in channel_measure.cuh order.
pub type ChannelRows = [f64; 28];

unsafe extern "C" {
    fn rheon_channel_create(
        nx: i32,
        ny: i32,
        nz: i32,
        h: *const f64,
        seed: *const f64,
        limit: usize,
        used: *mut usize,
        rows: *mut f64,
        owner: *mut *mut c_void,
    ) -> i32;
    fn rheon_channel_predict(
        owner: *mut c_void,
        slot: i32,
        dt: f64,
        nu: f64,
        cw: f64,
        result: *mut f64,
    ) -> i32;
    fn rheon_channel_project(
        owner: *mut c_void,
        slot: i32,
        dt: f64,
        change: f64,
        remainder: f64,
        rows: *mut f64,
    ) -> i32;
    fn rheon_channel_filtered_moments(
        owner: *mut c_void,
        slot: i32,
        fx: i32,
        fy: i32,
        fz: i32,
        count: usize,
        rows: *mut f64,
    ) -> i32;
    fn rheon_channel_read(owner: *mut c_void, slot: i32, u: *mut f64, p: *mut f64) -> i32;
    fn rheon_channel_destroy(owner: *mut c_void);
}

#[derive(Clone, Copy)]
enum Trial {
    Empty,
    Predicted(f64),
    Projected,
}

/// Unique owner of a pair of field slots, scratch and a shared FFT work area.
pub struct ChannelDevice {
    native: NonNull<c_void>,
    slot: i32,
    cells: usize,
    counts: [usize; 3],
    bytes: usize,
    trial: Trial,
}

impl ChannelDevice {
    /// The packed velocity has one lower face per cell for each component.
    pub fn new(
        n: [usize; 3],
        h: [f64; 3],
        seed: &[f64],
        limit: usize,
        rows: &mut [ChannelRows],
    ) -> Result<Self, Error> {
        if n.iter().any(|v| !(4..=MAX_GRID_AXIS).contains(v))
            || h.iter().any(|v| !v.is_normal() || *v <= 0.)
            || rows.len() != n[1]
        {
            return Err(Error::InvalidInput);
        }
        let cells = n.iter().product::<usize>();
        if seed.len() != 3 * cells
            || seed.iter().any(|v| !v.is_finite())
            || seed[cells..2 * cells]
                .chunks_exact(n[0] * n[1])
                .any(|slab| slab[..n[0]].iter().any(|&v| v != 0.))
        {
            return Err(Error::InvalidInput);
        }
        let [x, y, z] = n.map(|v| v as i32);
        let mut out = std::ptr::null_mut();
        let mut bytes = 0;
        // SAFETY: axis caps bound all products, arrays have the checked lengths,
        // and the private stream is drained before borrowed slices expire.
        status("create channel", unsafe {
            rheon_channel_create(
                x,
                y,
                z,
                h.as_ptr(),
                seed.as_ptr(),
                limit,
                &mut bytes,
                rows.as_mut_ptr().cast(),
                &mut out,
            )
        })?;
        Ok(Self {
            native: NonNull::new(out).ok_or(Error::InvalidInput)?,
            slot: 0,
            cells,
            counts: n,
            bytes,
            trial: Trial::Empty,
        })
    }

    pub fn device_bytes(&self) -> usize {
        self.bytes
    }

    /// Return the sum of X face velocities after viscosity and the stress bound.
    pub fn predict(&mut self, dt: f64, nu: f64, cw: f64) -> Result<[f64; 2], Error> {
        self.trial = Trial::Empty;
        if !dt.is_normal() || dt <= 0. || !nu.is_normal() || nu <= 0. || !cw.is_finite() || cw < 0.
        {
            return Err(Error::InvalidInput);
        }
        let mut values = [0.; 2];
        // SAFETY: exclusive live handle and a synchronous two-double output.
        status("predict channel", unsafe {
            rheon_channel_predict(
                self.native.as_ptr(),
                self.slot,
                dt,
                nu,
                cw,
                values.as_mut_ptr(),
            )
        })?;
        self.trial = Trial::Predicted(dt);
        Ok(values)
    }

    /// Add a uniform acceleration impulse, then project the predicted slot.
    pub fn project(
        &mut self,
        change: f64,
        remainder: f64,
        rows: &mut [ChannelRows],
    ) -> Result<(), Error> {
        let Trial::Predicted(dt) = self.trial else {
            return Err(Error::InvalidInput);
        };
        self.trial = Trial::Empty;
        if !change.is_finite() || !remainder.is_finite() || rows.len() != self.counts[1] {
            return Err(Error::InvalidInput);
        }
        // SAFETY: prediction initialized the other slot. Output capacity is
        // exactly ny records and the stream completes before returning.
        status("project channel", unsafe {
            rheon_channel_project(
                self.native.as_ptr(),
                1 - self.slot,
                dt,
                change,
                remainder,
                rows.as_mut_ptr().cast(),
            )
        })?;
        self.trial = Trial::Projected;
        Ok(())
    }

    pub fn commit(&mut self) -> Result<(), Error> {
        if !matches!(self.trial, Trial::Projected) {
            return Err(Error::InvalidInput);
        }
        self.slot = 1 - self.slot;
        self.trial = Trial::Empty;
        Ok(())
    }

    /// Return XZ plane means of `[u, v, w, u², v², w², uv]` for the accepted field.
    /// Each velocity is the average of centred MAC samples in a disjoint box
    /// of the given cell counts. Boxes start at the origin and must tile the
    /// grid exactly. The output has `ny / factors[1]` rows, from low to high Y.
    pub fn filtered_moments(
        &mut self,
        factors: [usize; 3],
        rows: &mut [[f64; 7]],
    ) -> Result<(), Error> {
        if self
            .counts
            .into_iter()
            .zip(factors)
            .any(|(n, f)| f == 0 || !n.is_multiple_of(f))
            || rows.len() != self.counts[1] / factors[1]
        {
            return Err(Error::InvalidInput);
        }
        let [fx, fy, fz] = factors.map(|f| f as i32);
        // SAFETY: positive divisors fit the bounded axes. The current slot is
        // initialized, and the stream finishes writing these contiguous rows
        // before the exclusive borrow ends. No trial data is used or changed.
        status("filter channel", unsafe {
            rheon_channel_filtered_moments(
                self.native.as_ptr(),
                self.slot,
                fx,
                fy,
                fz,
                rows.len(),
                rows.as_mut_ptr().cast(),
            )
        })
    }

    pub fn read(&mut self, velocity: &mut [f64], pressure: &mut [f64]) -> Result<(), Error> {
        if velocity.len() != 3 * self.cells || pressure.len() != self.cells {
            return Err(Error::InvalidInput);
        }
        // SAFETY: exclusive disjoint slices cover all four cell-sized fields.
        // The owner and buffers outlive the synchronous transfer.
        status("download channel", unsafe {
            rheon_channel_read(
                self.native.as_ptr(),
                self.slot,
                velocity.as_mut_ptr(),
                pressure.as_mut_ptr(),
            )
        })
    }
}

impl Drop for ChannelDevice {
    fn drop(&mut self) {
        // SAFETY: ownership transfers only on successful creation. No other
        // operation can use the native handle after this unique owner's drop.
        unsafe { rheon_channel_destroy(self.native.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: [usize; 3] = [15, 8, 12];
    const CELLS: usize = N[0] * N[1] * N[2];

    // Scatter fine cell samples into coarse cells on the host. The device
    // instead gathers the samples for a particular box in each lane or warp.
    fn reference(u: &[f64], [fx, fy, fz]: [usize; 3]) -> Vec<[f64; 7]> {
        let [nx, ny, nz] = N;
        let index = |x, y, z| x % nx + nx * (y % ny + ny * (z % nz));
        let area = (nx / fx) * (nz / fz);
        let mut boxes = vec![[0.; 3]; area * (ny / fy)];
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let i = index(x, y, z);
                    let high = [index(x + 1, y, z), index(x, y + 1, z), index(x, y, z + 1)];
                    let q = (y / fy) * area + (z / fz) * (nx / fx) + x / fx;
                    for (a, next) in high.into_iter().enumerate() {
                        boxes[q][a] += 0.5 * (u[a * CELLS + i] + u[a * CELLS + next]);
                    }
                }
            }
        }
        let mut rows = vec![[0.; 7]; ny / fy];
        for (q, value) in boxes.into_iter().enumerate() {
            let [x, y, z] = value.map(|v| v / (fx * fy * fz) as f64);
            let moments = [x, y, z, x * x, y * y, z * z, x * y];
            for (out, sample) in rows[q / area].iter_mut().zip(moments) {
                *out += sample / area as f64;
            }
        }
        rows
    }

    #[test]
    #[ignore = "requires CUDA and a supported NVIDIA device"]
    fn filtered_moments_use_only_the_accepted_velocity() {
        let mut seed: Vec<_> = (0..3 * CELLS)
            .map(|i| ((i * 17 + i / 13) % 31) as f64 / 16. - 1.)
            .collect();
        for slab in seed[CELLS..2 * CELLS].chunks_mut(N[0] * N[1]) {
            slab[..N[0]].fill(0.);
        }
        let mut diagnostics = [[0.; 28]; N[1]];
        let mut device =
            ChannelDevice::new(N, [0.1, 0.2, 0.3], &seed, usize::MAX, &mut diagnostics).unwrap();
        let mut rows = [[0.; 7]; N[1]];
        device.filtered_moments([1; 3], &mut rows).unwrap();
        for (row, full) in rows.iter().zip(diagnostics) {
            assert_eq!(row, &full[..7]);
        }
        for factors in [[3, 2, 2], [1, 8, 4], [3, 4, 4], N] {
            let expected = reference(&seed, factors);
            let mut actual = vec![[0.; 7]; expected.len()];
            device.filtered_moments(factors, &mut actual).unwrap();
            for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
                assert!(
                    (a - b).abs() < 1e-13,
                    "{factors:?} produced {a} instead of {b}"
                );
            }
        }
        device.predict(1e-4, 0.01, 0.).unwrap();
        let initial = rows;
        for factors in [
            [0, 1, 1],
            [1, 0, 1],
            [1, 1, usize::MAX],
            [2, 1, 1],
            [1, 2, 1],
        ] {
            assert_eq!(
                device.filtered_moments(factors, &mut rows),
                Err(Error::InvalidInput)
            );
        }
        assert_eq!(rows, initial);
        device.filtered_moments([1; 3], &mut rows).unwrap();
        assert_eq!(rows, initial);
        device.project(0.1, 0., &mut diagnostics).unwrap();
        device.filtered_moments([1; 3], &mut rows).unwrap();
        assert_eq!(rows, initial);
        device.commit().unwrap();
        device.filtered_moments([1; 3], &mut rows).unwrap();
        assert_ne!(rows, initial);
        for (row, full) in rows.iter().zip(diagnostics) {
            assert_eq!(row, &full[..7]);
        }
    }
}
