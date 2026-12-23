//! Checked host buffers for the native cut-cell operators.
use super::{Error, MAX_GRID_AXIS, NonNull, c_void, status};

unsafe extern "C" {
    fn rheon_cut_create(x: i32, y: i32, z: i32, bytes: usize, output: *mut *mut c_void) -> i32;
    fn rheon_cut_destroy(owner: *mut c_void);
    fn rheon_cut_momentum(
        owner: *mut c_void,
        stage: i32,
        original: *const *const f64,
        parameters: *const f64,
        cells: *const *const f64,
        donors: *const *const f64,
        flux: *const *const f64,
        out: *const *mut f64,
        audit: *mut f64,
    ) -> i32;
    fn rheon_cut_strain(
        owner: *mut c_void,
        periodic: i32,
        moving: i32,
        h: *const f64,
        u: *const *const f64,
        ku: *const *mut f64,
        bounds: *const *mut f64,
        totals: *mut f64,
    ) -> i32;
}

/// The stage determines the input mass, velocity and conservative blend.
/// Earlier velocities remain borrowed only for this synchronous call.
pub enum MomentumInput<'a> {
    Donor([&'a [f64]; 3]),
    CenteredFirst([&'a [f64]; 3]),
    CenteredSecond {
        original: [&'a [f64]; 3],
        current: [&'a [f64]; 3],
    },
    CenteredFinal {
        original: [&'a [f64]; 3],
        current: [&'a [f64]; 3],
    },
}

/// Device 0 allocation, reused for every attempted interval.
pub struct CutWorkspace {
    pub(super) native: NonNull<c_void>,
    pub(super) faces: [usize; 3],
    pub(super) cells: usize,
}

// SAFETY: The exclusive owner selects device 0 and drains its private stream
// on every call. It holds no thread-local resources or host references.
unsafe impl Send for CutWorkspace {}

impl CutWorkspace {
    /// The native owner independently verifies the exact device byte charge.
    pub fn new(counts: [usize; 3], bytes: usize) -> Result<Self, Error> {
        if counts.iter().any(|n| !(4..=MAX_GRID_AXIS).contains(n)) {
            return Err(Error::InvalidInput);
        }
        let cells = counts.iter().product::<usize>();
        let faces = counts.map(|n| cells + cells / n);
        let [x, y, z] = counts.map(|n| n as i32);
        let mut output = std::ptr::null_mut();
        // SAFETY: All products fit i32 by the axis cap. The output slot is
        // live and unaliased. Native creation transfers ownership on success.
        status("allocate cut strain", unsafe {
            rheon_cut_create(x, y, z, bytes, &mut output)
        })?;
        Ok(Self {
            native: NonNull::new(output).ok_or(Error::InvalidInput)?,
            faces,
            cells,
        })
    }

    /// Interior donor transport uses the same allocation before strain.
    /// Parameters are full volume, dt, two densities and the roundoff factor.
    /// Cell fields are volume, both endpoint fractions and mass defect.
    /// Entries outside the full-cell interior are poisoned with NaNs.
    /// Returns peak Courant, peak mass defect, failing mismatch and its budget.
    pub fn momentum(
        &mut self,
        parameters: [f64; 5],
        cells: [&[f64]; 4],
        donors: [&[f64]; 3],
        flux: [&[f64]; 3],
        out: [&mut [f64]; 3],
    ) -> Result<[f64; 4], Error> {
        self.momentum_stage(parameters, cells, MomentumInput::Donor(donors), flux, out)
    }

    /// Apply one stage to the full-cell interior and poison the remaining
    /// entries with NaN. Centered stages also exclude a one-cell halo.
    pub fn momentum_stage(
        &mut self,
        parameters: [f64; 5],
        cells: [&[f64]; 4],
        stage: MomentumInput<'_>,
        flux: [&[f64]; 3],
        out: [&mut [f64]; 3],
    ) -> Result<[f64; 4], Error> {
        self.momentum_stage_with_pressure(parameters, cells, stage, flux, out, None)
    }

    /// With face areas supplied, the first cell array holds previous
    /// pressures on full cells and NaN on every other cell. The same
    /// halo test then selects the full-cell pressure stencil.
    pub fn momentum_stage_with_pressure(
        &mut self,
        parameters: [f64; 5],
        cells: [&[f64]; 4],
        stage: MomentumInput<'_>,
        flux: [&[f64]; 3],
        out: [&mut [f64]; 3],
        face_areas: Option<[f64; 3]>,
    ) -> Result<[f64; 4], Error> {
        let (stage, original, donors) = match stage {
            MomentumInput::Donor(v) => (0, v, v),
            MomentumInput::CenteredFirst(v) => (1, v, v),
            MomentumInput::CenteredSecond { original, current } => (2, original, current),
            MomentumInput::CenteredFinal { original, current } => (3, original, current),
        };
        if parameters.iter().any(|v| !v.is_normal() || *v <= 0.)
            || cells.iter().any(|c| c.len() != self.cells)
            || (0..3).any(|d| {
                original[d].len() != self.faces[d]
                    || donors[d].len() != self.faces[d]
                    || flux[d].len() != self.faces[d]
                    || out[d].len() != self.faces[d]
            })
        {
            return Err(Error::InvalidInput);
        }
        let [volume, dt, liquid, gas, gamma] = parameters;
        if let Some(areas) = face_areas
            && (stage == 0 || areas.iter().any(|a| !a.is_normal() || *a <= 0.))
        {
            return Err(Error::InvalidInput);
        }
        let [x, y, z] = face_areas.unwrap_or([0.; 3]);
        let parameters = [volume, dt, liquid, gas, gamma, x, y, z];
        let cells = cells.map(|v| v.as_ptr());
        let original = original.map(|v| v.as_ptr());
        let donors = donors.map(|v| v.as_ptr());
        let flux = flux.map(|v| v.as_ptr());
        let out = out.map(|v| v.as_mut_ptr());
        let mut audit = [0.; 4];
        // SAFETY: The four cell slices and all four face sets were checked
        // against the allocation's shape. The enum fixes the valid stage tag.
        // Only read-only sources can alias. Fixed-size tables, eight controls,
        // four outputs and the disjoint buffers live through the exclusive
        // call. The private stream is synchronized on success and error.
        status("transport cut momentum", unsafe {
            rheon_cut_momentum(
                self.native.as_ptr(),
                stage,
                original.as_ptr(),
                parameters.as_ptr(),
                cells.as_ptr(),
                donors.as_ptr(),
                flux.as_ptr(),
                out.as_ptr(),
                audit.as_mut_ptr(),
            )
        })?;
        Ok(audit)
    }

    /// On entry the first cell_count elements of force[0] contain integrated
    /// viscosity and bounds contain MAC masses. Both buffers are overwritten.
    /// Returns dissipation, work scale, prescribed power and underflow budget.
    pub fn assemble(
        &mut self,
        h: [f64; 3],
        periodic: [bool; 3],
        moving: bool,
        u: [&[f64]; 3],
        force: [&mut [f64]; 3],
        bounds: [&mut [f64]; 3],
    ) -> Result<[f64; 4], Error> {
        if h.iter().any(|v| !v.is_normal() || *v <= 0.)
            || (0..3).any(|d| {
                u[d].len() != self.faces[d]
                    || force[d].len() != self.faces[d]
                    || bounds[d].len() != self.faces[d]
            })
        {
            return Err(Error::InvalidInput);
        }
        let wrap = periodic
            .iter()
            .enumerate()
            .fold(0, |bits, (d, &b)| bits | (i32::from(b) << d));
        let velocity = u.map(|v| v.as_ptr());
        let ku = force.map(|v| v.as_mut_ptr());
        let rows = bounds.map(|v| v.as_mut_ptr());
        let mut totals = [0.; 4];
        // SAFETY: Each face length equals cells + cells/counts[d], hence the
        // first force buffer also fits the cell array. The three pointer
        // tables, spacing and four outputs remain live throughout the call.
        // Exclusive mutable slices prevent aliasing. Native code synchronizes
        // all operations using these buffers before returning, including errors.
        status("assemble cut strain", unsafe {
            rheon_cut_strain(
                self.native.as_ptr(),
                wrap,
                i32::from(moving),
                h.as_ptr(),
                velocity.as_ptr(),
                ku.as_ptr(),
                rows.as_ptr(),
                totals.as_mut_ptr(),
            )
        })?;
        Ok(totals)
    }
}
impl Drop for CutWorkspace {
    fn drop(&mut self) {
        // SAFETY: Only this owner holds the native allocation. No operation
        // can still be using it because every call is exclusive and synchronous.
        unsafe { rheon_cut_destroy(self.native.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_dimensions_cannot_reach_cuda() {
        for counts in [
            [0, 8, 8],
            [8, 3, 8],
            [8, 8, MAX_GRID_AXIS + 1],
            [usize::MAX; 3],
        ] {
            assert!(matches!(
                CutWorkspace::new(counts, 0),
                Err(Error::InvalidInput)
            ));
        }
    }

    #[test]
    #[ignore = "requires CUDA and a supported NVIDIA device"]
    fn reject_bad_byte_charge_and_truncated_transfers_before_launch() {
        let shape = [4, 5, 6];
        let n = 120;
        let faces = [150, 144, 140];
        let bytes = (n + 4 * faces.iter().sum::<usize>() + 4) * size_of::<f64>();
        assert!(matches!(
            CutWorkspace::new(shape, bytes - 1),
            Err(Error::InvalidInput)
        ));
        let mut w = CutWorkspace::new(shape, bytes).unwrap();
        let u = faces.map(|m| vec![0.; m]);
        let mut ku = u.clone();
        let mut rows = u.clone();
        let refs = u.each_ref().map(Vec::as_slice);
        let cells = vec![0.; n];
        let mut short = [cells.as_slice(); 4];
        short[3] = &cells[1..];
        assert_eq!(
            w.momentum(
                [1.; 5],
                short,
                refs,
                refs,
                ku.each_mut().map(Vec::as_mut_slice)
            ),
            Err(Error::InvalidInput)
        );
        rows[1].pop();
        assert_eq!(
            w.assemble(
                [1.; 3],
                [false; 3],
                false,
                refs,
                ku.each_mut().map(Vec::as_mut_slice),
                rows.each_mut().map(Vec::as_mut_slice)
            ),
            Err(Error::InvalidInput)
        );
        // A rejected request must leave the stream reusable on another thread.
        std::thread::spawn(move || {
            let mut rows = u.clone();
            let totals = w
                .assemble(
                    [1.; 3],
                    [false; 3],
                    false,
                    u.each_ref().map(Vec::as_slice),
                    ku.each_mut().map(Vec::as_mut_slice),
                    rows.each_mut().map(Vec::as_mut_slice),
                )
                .unwrap();
            assert_eq!(totals, [0.; 4]);
        })
        .join()
        .unwrap();
    }

    #[test]
    #[ignore = "requires CUDA and a supported NVIDIA device"]
    fn uniform_mass_flux_moves_one_eighth_of_the_upstream_velocity_jump() {
        let bytes = (125 + 4 * 3 * 150 + 4) * size_of::<f64>();
        let mut workspace = CutWorkspace::new([5; 3], bytes).unwrap();
        let volume = [1.; 125];
        let fraction = [0.; 125];
        let speed = std::array::from_fn::<_, 150, _>(|i| (i % 6) as f64);
        let rate = [0.125; 150];
        let zero = [0.; 150];
        let mut out = [[0.; 150]; 3];
        for inconsistent in [false, true] {
            let mut defect = [0.; 125];
            if inconsistent {
                defect[2 + 5 * (2 + 5 * 2)] = 1.;
            }
            let [courant, continuity, error, budget] = workspace
                .momentum(
                    [1., 1., 4., 1., 1e-14],
                    [&volume, &fraction, &fraction, &defect],
                    [&speed, &zero, &zero],
                    [&rate, &zero, &zero],
                    out.each_mut().map(|v| v.as_mut_slice()),
                )
                .unwrap();
            assert_eq!(out[0][2 + 6 * (2 + 5 * 2)], 1.875);
            assert!(out[0][0].is_nan());
            assert_eq!(courant, 0.125);
            assert_eq!(continuity, 0.);
            assert_eq!(error > budget, inconsistent);
            if inconsistent {
                assert_eq!(error, 0.5);
            }
        }
    }
    #[test]
    #[ignore = "requires CUDA and a supported NVIDIA device"]
    fn centered_stages_reuse_output_for_original_speed_and_reject_short_inputs() {
        let bytes = (125 + 4 * 3 * 150 + 4) * size_of::<f64>();
        let mut w = CutWorkspace::new([5; 3], bytes).unwrap();
        let mut volume = [1.; 125];
        let zero = [0.; 150];
        let fraction = [0.; 125];
        let original = [4.; 150];
        let speed = std::array::from_fn::<_, 150, _>(|i| (i % 6) as f64);
        let flux = [0.125; 150];
        let mut out = [[0.; 150]; 3];
        let v: [&[f64]; 3] = [&speed, &zero, &zero];
        let old: [&[f64]; 3] = [&original, &zero, &zero];
        let center = 2 + 6 * (2 + 5 * 2);
        let mut solve = |volume: &[f64], stage: MomentumInput<'_>| {
            let audit = w.momentum_stage(
                [1., 1., 4., 1., 1e-14],
                [volume, &fraction, &fraction, &fraction],
                stage,
                [&flux, &zero, &zero],
                out.each_mut().map(|v| v.as_mut_slice()),
            )?;
            assert_eq!(audit[0], 0.125);
            assert_eq!(audit[1], 0.);
            assert!(out[0][0].is_nan() && out[0][center - 1].is_nan());
            Ok::<_, Error>(out[0][center])
        };
        use MomentumInput::*;
        assert_eq!(solve(&volume, CenteredFirst(v)).unwrap(), 1.875);
        assert_eq!(
            solve(
                &volume,
                CenteredSecond {
                    original: old,
                    current: v
                }
            )
            .unwrap(),
            3. + 0.25 * 1.875
        );
        assert_eq!(
            solve(
                &volume,
                CenteredFinal {
                    original: old,
                    current: v
                }
            )
            .unwrap(),
            4. / 3. + 2. / 3. * 1.875
        );
        let mut short = old;
        short[0] = &original[..149];
        assert_eq!(
            solve(
                &volume,
                CenteredSecond {
                    original: short,
                    current: v
                }
            ),
            Err(Error::InvalidInput)
        );
        volume[5 * (2 + 5 * 2)] = 0.5;
        assert!(solve(&volume, CenteredFirst(v)).unwrap().is_nan());
    }
    #[test]
    #[ignore = "requires CUDA and a supported NVIDIA device"]
    fn pressure_stages_preserve_the_cut_halo_and_scale_impulse_by_area() {
        let bytes = (125 + 4 * 3 * 150 + 4) * size_of::<f64>();
        let mut w = CutWorkspace::new([5; 3], bytes).unwrap();
        let mut p = std::array::from_fn::<_, 125, _>(|i| (i % 5) as f64);
        let zero = [0.; 150];
        let cells = [0.; 125];
        let v: [&[f64]; 3] = [&zero; 3];
        let mut out = [[0.; 150]; 3];
        let mut evaluate = |pressure: &[f64], stage: MomentumInput<'_>, area| {
            w.momentum_stage_with_pressure(
                [1., 0.5, 4., 2., 1e-14],
                [pressure, &cells, &cells, &cells],
                stage,
                v,
                out.each_mut().map(|v| v.as_mut_slice()),
                Some([area, 1., 1.]),
            )?;
            Ok::<_, Error>(out[0][2 + 6 * (2 + 5 * 2)])
        };
        use MomentumInput::*;
        // Each Euler increment is -dt A delta-p / mass = -0.5.
        assert_eq!(evaluate(&p, CenteredFirst(v), 2.).unwrap(), -0.5);
        assert_eq!(
            evaluate(
                &p,
                CenteredSecond {
                    original: v,
                    current: v
                },
                2.
            )
            .unwrap(),
            -0.125
        );
        assert_eq!(
            evaluate(
                &p,
                CenteredFinal {
                    original: v,
                    current: v
                },
                2.
            )
            .unwrap(),
            -1. / 3.
        );
        assert_eq!(evaluate(&p, Donor(v), 2.), Err(Error::InvalidInput));
        assert_eq!(
            evaluate(&p, CenteredFirst(v), -1.),
            Err(Error::InvalidInput)
        );
        assert_eq!(
            evaluate(&p[..124], CenteredFirst(v), 2.),
            Err(Error::InvalidInput)
        );
        p[3 + 5 * (2 + 5 * 2)] = f64::NAN;
        assert!(evaluate(&p, CenteredFirst(v), 2.).unwrap().is_nan());
    }
}
