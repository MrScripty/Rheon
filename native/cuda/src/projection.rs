//! A prepared interval pins both allocations through the solve and velocity
//! correction. No host reference is retained between the synchronous calls.
use super::{CutWorkspace, Error, Phase, Solve, Workspace, c_void, phase::periodic_mask, status};

unsafe extern "C" {
    fn rheon_prepare_cut_projection(
        pcg: *mut c_void,
        cut: *mut c_void,
        periodic: i32,
        cfg: *const f64,
        prescribed: *const f64,
        volumes: *const f64,
        fractions: *const f64,
        velocity: *const *const f64,
        areas: *const *const f64,
        density: *const *mut f64,
        rhs: *mut f64,
    ) -> i32;
    fn rheon_begin_cut_projection(pcg: *mut c_void, gauge: i32) -> i32;
    fn rheon_correct_cut_projection(
        pcg: *mut c_void,
        cut: *mut c_void,
        periodic: i32,
        cfg: *const f64,
        prescribed: *const f64,
        velocity: *const *mut f64,
    ) -> i32;
}

pub struct ProjectionInput<'a> {
    pub spacing: [f64; 3],
    pub periodic: [bool; 3],
    pub dt: f64,
    pub densities: [f64; 2],
    pub pressure: [[Option<f64>; 2]; 3],
    pub full_volume: f64,
    pub volumes: &'a [f64],
    pub fractions: &'a [f64],
    pub velocity: [&'a [f64]; 3],
    pub areas: [&'a [f64]; 3],
}

pub struct PreparedProjection<'a> {
    pcg: &'a mut Workspace,
    cut: &'a mut CutWorkspace,
    controls: [f64; 7],
    pressure: [[f64; 2]; 3],
    periodic: i32,
    started: bool,
}

impl Workspace {
    /// Assemble the multigrid fine graph on device. The host receives
    /// the unmodified RHS and face densities to check the full operator.
    pub fn prepare_cut<'a>(
        &'a mut self,
        cut: &'a mut CutWorkspace,
        input: ProjectionInput<'_>,
        density: [&mut [f64]; 3],
        rhs: &mut [f64],
    ) -> Result<PreparedProjection<'a>, Error> {
        let [x, y, z] = input.spacing;
        let [liquid, gas] = input.densities;
        let controls = [x, y, z, input.dt, liquid, gas, input.full_volume];
        if !self.multigrid
            || cut.cells != self.count
            || [rhs.len(), input.volumes.len(), input.fractions.len()]
                .iter()
                .any(|&n| n != self.count)
            || controls.iter().any(|v| !v.is_normal() || *v <= 0.)
            || input
                .pressure
                .iter()
                .flatten()
                .flatten()
                .any(|v| !v.is_finite())
            || (0..3).any(|d| {
                input.velocity[d].len() != cut.faces[d]
                    || input.areas[d].len() != cut.faces[d]
                    || density[d].len() != cut.faces[d]
                    || (input.periodic[d] && input.pressure[d].iter().any(Option::is_some))
            })
        {
            return Err(Error::InvalidInput);
        }
        let pressure = input
            .pressure
            .map(|pair| pair.map(|v| v.unwrap_or(f64::NAN)));
        let velocity = input.velocity.map(|field| field.as_ptr());
        let areas = input.areas.map(|field| field.as_ptr());
        let density = density.map(|field| field.as_mut_ptr());
        let periodic = periodic_mask(input.periodic);
        // SAFETY: All cells and three face sets have the allocated lengths.
        // Native code checks that both devices' shapes match before using
        // either buffer. The seven controls, six boundary values and three
        // tables remain live until the PCG stream drains, even on error.
        // Both workspaces and each host output are exclusively borrowed.
        status("assemble cut projection", unsafe {
            rheon_prepare_cut_projection(
                self.native.as_ptr(),
                cut.native.as_ptr(),
                periodic,
                controls.as_ptr(),
                pressure.as_flattened().as_ptr(),
                input.volumes.as_ptr(),
                input.fractions.as_ptr(),
                velocity.as_ptr(),
                areas.as_ptr(),
                density.as_ptr(),
                rhs.as_mut_ptr(),
            )
        })?;
        Ok(PreparedProjection {
            pcg: self,
            cut,
            controls,
            pressure,
            periodic,
            started: false,
        })
    }
}

impl PreparedProjection<'_> {
    /// Start one recurrence from the resident right-hand side.
    pub fn begin(&mut self, reference: Option<usize>) -> Result<Solve<'_>, Error> {
        if self.started || reference.is_some_and(|i| i >= self.pcg.count) {
            return Err(Error::InvalidInput);
        }
        self.started = true;
        let gauge = reference.map_or(-1, |i| i as i32);
        // SAFETY: Shape and reference were checked. The prepared graph
        // and residual are still exclusively owned by this token.
        status("begin cut projection", unsafe {
            rheon_begin_cut_projection(self.pcg.native.as_ptr(), gauge)
        })?;
        Ok(Solve {
            workspace: self.pcg,
            phase: Phase::Ready,
        })
    }

    /// Correct from the retained original velocities. A zero-iteration
    /// solution uses the zero pressure installed at preparation.
    pub fn correct(self, velocity: [&mut [f64]; 3]) -> Result<(), Error> {
        if (0..3).any(|d| velocity[d].len() != self.cut.faces[d]) {
            return Err(Error::InvalidInput);
        }
        let fields = velocity.map(|field| field.as_mut_ptr());
        // SAFETY: The token retains both owners and original controls.
        // No solver borrow is live. Each output has its checked face length
        // and remains uniquely borrowed through the synchronous download.
        status("correct cut velocities", unsafe {
            rheon_correct_cut_projection(
                self.pcg.native.as_ptr(),
                self.cut.native.as_ptr(),
                self.periodic,
                self.controls.as_ptr(),
                self.pressure.as_flattened().as_ptr(),
                fields.as_ptr(),
            )
        })
    }
}

#[test]
#[ignore = "requires CUDA and a supported NVIDIA device"]
fn equal_count_different_shape_and_repeated_begin_are_rejected() {
    let shape = [4, 5, 6];
    let faces = [150, 144, 140];
    let bytes = (120 + 4 * faces.iter().sum::<usize>() + 4) * size_of::<f64>();
    let mut cut = CutWorkspace::new(shape, bytes).unwrap();
    let mut velocity = faces.map(|n| vec![0.; n]);
    velocity[0][2] = 1.;
    let areas = faces.map(|n| vec![1.; n]);
    let mut density = areas.clone();
    let mut rhs = [0.; 120];
    for counts in [[6, 5, 4], shape] {
        let mut solver = Workspace::with_multigrid(counts).unwrap();
        let input = ProjectionInput {
            spacing: [1.; 3],
            periodic: [true; 3],
            dt: 0.5,
            densities: [4., 2.],
            pressure: [[None; 2]; 3],
            full_volume: 1.,
            volumes: &[1.; 120],
            fractions: &[0.5; 120],
            velocity: velocity.each_ref().map(Vec::as_slice),
            areas: areas.each_ref().map(Vec::as_slice),
        };
        let result = solver.prepare_cut(
            &mut cut,
            input,
            density.each_mut().map(Vec::as_mut_slice),
            &mut rhs,
        );
        if counts != shape {
            assert!(matches!(result, Err(Error::InvalidInput)));
            continue;
        }
        let mut prepared = result.unwrap();
        assert_eq!([rhs[1], rhs[2]], [-2., 2.]);
        assert!(density.iter().flatten().all(|&rho| rho == 3.));
        assert!(matches!(
            prepared.begin(Some(120)),
            Err(Error::InvalidInput)
        ));
        prepared.begin(Some(0)).unwrap();
        assert!(matches!(prepared.begin(Some(0)), Err(Error::InvalidInput)));
        velocity[1].pop();
        assert_eq!(
            prepared.correct(velocity.each_mut().map(Vec::as_mut_slice)),
            Err(Error::InvalidInput)
        );
    }
}
