//! Scalar transport uses the same allocation as momentum and strain.
use super::{CutWorkspace, Error, c_void, status};

unsafe extern "C" {
    fn rheon_cut_phase(
        owner: *mut c_void,
        periodic: i32,
        steps: i32,
        params: *const f64,
        reservoir: *const f64,
        cells: *const *const f64,
        q: *const *const f64,
        h: *const *mut f64,
        j: *const *mut f64,
        outputs: *const *mut f64,
        audit: *mut f64,
    ) -> i32;
}

pub struct PhaseInput<'a> {
    pub periodic: [bool; 3],
    pub steps: usize,
    /// Full volume, dt, both phase densities and the 64/128 operation bounds.
    pub parameters: [f64; 6],
    pub reservoir: [[Option<f64>; 2]; 3],
    pub volumes: &'a [f64],
    pub old: &'a [f64],
    pub trace: &'a [f64],
    pub rates: [&'a [f64]; 3],
}
pub struct PhaseOutput<'a> {
    /// If subdivided, initially contains the small-cell endpoints.
    pub fraction: &'a mut [f64],
    pub defect: &'a mut [f64],
    pub scale: &'a mut [f64],
    pub mass: [&'a mut [f64]; 3],
    /// The host needs phase fluxes only for the open exchange ledger.
    pub liquid: Option<[&'a mut [f64]; 3]>,
}

pub(super) fn periodic_mask(periodic: [bool; 3]) -> i32 {
    periodic
        .iter()
        .enumerate()
        .fold(0, |bits, (d, &b)| bits | (i32::from(b) << d))
}

impl CutWorkspace {
    /// Returns the maximum Courant number, peak absolute mass defect and
    /// largest failing phase or mass imbalance with its paired error bound.
    pub fn phase(&mut self, data: PhaseInput<'_>, out: PhaseOutput<'_>) -> Result<[f64; 4], Error> {
        let cells = [data.volumes, data.old, data.trace];
        let outputs = [out.fraction, out.defect, out.scale];
        if !(1..=8).contains(&data.steps)
            || data.parameters.iter().any(|v| !v.is_normal() || *v <= 0.)
            || data
                .reservoir
                .iter()
                .flatten()
                .flatten()
                .any(|v| !(0.0..=1.0).contains(v))
            || cells.iter().any(|c| c.len() != self.cells)
            || outputs.iter().any(|c| c.len() != self.cells)
            || (0..3).any(|d| {
                data.rates[d].len() != self.faces[d]
                    || out.mass[d].len() != self.faces[d]
                    || out
                        .liquid
                        .as_ref()
                        .is_some_and(|liquid| liquid[d].len() != self.faces[d])
            })
        {
            return Err(Error::InvalidInput);
        }
        let reservoir = data
            .reservoir
            .map(|pair| pair.map(|v| v.unwrap_or(f64::NAN)));
        let cells = cells.map(|v| v.as_ptr());
        let q = data.rates.map(|v| v.as_ptr());
        let j = out.mass.map(|v| v.as_mut_ptr());
        let h = out.liquid.map(|a| a.map(|v| v.as_mut_ptr()));
        let outputs = outputs.map(|v| v.as_mut_ptr());
        let mut audit = [0.; 4];
        // SAFETY: Both cell tables and every active face table contain
        // three shape-checked slices. Output borrows are exclusive. The
        // optional null table suppresses the phase download. Six control
        // values, six reservoir values and four results are live throughout
        // the call, which drains its private stream even on an error.
        status("advance cut phase", unsafe {
            rheon_cut_phase(
                self.native.as_ptr(),
                periodic_mask(data.periodic),
                data.steps as i32,
                data.parameters.as_ptr(),
                reservoir.as_flattened().as_ptr(),
                cells.as_ptr(),
                q.as_ptr(),
                h.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
                j.as_ptr(),
                outputs.as_ptr(),
                audit.as_mut_ptr(),
            )
        })?;
        Ok(audit)
    }
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn rejects_bad_length_and_reports_inconsistent_subcycled_endpoint() {
    let bytes = (125 + 4 * 3 * 150 + 4) * size_of::<f64>();
    let mut workspace = CutWorkspace::new([5; 3], bytes).unwrap();
    let mut volumes = [1.; 125];
    volumes[7] = 0.25;
    let mut mass = [[0.; 150]; 3];
    let mut fraction = [0.5; 125];
    let mut defect = [0.; 125];
    let mut scale = [0.; 125];
    for truncated in [true, false] {
        // With no flow and equal phase densities, only the endpoint
        // consistency check can detect this error in the local cell.
        fraction[7] = 0.375;
        let input = PhaseInput {
            periodic: [true; 3],
            steps: 2,
            parameters: [1., 1., 1., 1., 1e-14, 2e-14],
            reservoir: [[None; 2]; 3],
            volumes: &volumes,
            old: &[0.5; 125],
            trace: &[0.5; 125],
            rates: [&[0.; 150]; 3],
        };
        let [x, y, z] = &mut mass;
        let out = PhaseOutput {
            fraction: &mut fraction,
            defect: &mut defect,
            scale: &mut scale,
            mass: [x, y, &mut z[usize::from(truncated)..]],
            liquid: None,
        };
        if truncated {
            assert_eq!(workspace.phase(input, out), Err(Error::InvalidInput));
        } else {
            let [courant, continuity, error, budget] = workspace.phase(input, out).unwrap();
            assert_eq!([courant, continuity, error], [0., 0., 0.125]);
            assert!(budget > 0. && budget < error);
        }
    }
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn one_and_eight_subnormal_units_move_across_a_periodic_face() {
    let bytes = (125 + 4 * 3 * 150 + 4) * size_of::<f64>();
    let mut workspace = CutWorkspace::new([5; 3], bytes).unwrap();
    for units in [1_u64, 8_u64] {
        let mut old = [0.; 125];
        old[4] = f64::from_bits(units);
        let mut mass = [[0.; 150]; 3];
        let mut liquid = [[0.; 150]; 3];
        let mut fraction = [0.; 125];
        let mut defect = [0.; 125];
        let mut scale = [0.; 125];
        let input = PhaseInput {
            periodic: [true; 3],
            steps: 1,
            parameters: [1., 1., 4., 1., 1e-14, 2e-14],
            reservoir: [[None; 2]; 3],
            volumes: &[1.; 125],
            old: &old,
            trace: &old,
            rates: [&[0.125; 150], &[0.; 150], &[0.; 150]],
        };
        let out = PhaseOutput {
            fraction: &mut fraction,
            defect: &mut defect,
            scale: &mut scale,
            mass: mass.each_mut().map(|v| v.as_mut_slice()),
            liquid: Some(liquid.each_mut().map(|v| v.as_mut_slice())),
        };
        let audit = workspace.phase(input, out).unwrap();
        assert_eq!(audit, [0.125, 0., 0., 0.]);
        // The first input rounds its transfer to zero. The second
        // transfers one unit exactly. Each nonzero product contributes
        // an outward-rounded scale, even when the transfer rounded away.
        assert_eq!(liquid[0][0].to_bits(), units / 8);
        assert_eq!(liquid[0][5].to_bits(), units / 8);
        assert_eq!(fraction[4].to_bits(), units - units / 8);
        assert_eq!(fraction[0].to_bits(), units / 8);
        assert_eq!(scale[0].to_bits(), 1 + units / 8);
        assert_eq!(scale[2], 0.);
    }
}
