mod adjoint;
pub(super) mod channel;
mod fragments;
mod head;
mod metric;
mod rigid;
mod swept;
mod wet;
use super::{
    VoxelMaterialError, VoxelMaterialState, allocate, capacity, check_limit, faces, payload,
};
use crate::operator::OpenPressureBoundary;
use crate::{
    Axis, GridGeometry, PressureError, PressureOperator, PressureReport, PressureSettings,
    PressureWorkspace,
};
pub(super) use fragments::{FragmentFlow, FragmentInput, FragmentProjection, coupling};
pub(super) use head::HydrostaticHead;
pub use rigid::RigidWallVelocity;
pub use wet::CutPressureWeights;

#[derive(Clone, Copy)]
enum PressureData<'a> {
    Physical,
    Homogeneous,
    Reduced(HydrostaticHead),
    Rigid {
        wall: super::moving::Walls<'a>,
        homogeneous: bool,
    },
}

/// Selects the pressure preconditioner and execution device. Optional
/// cut-cell transport and viscosity acceleration are selected separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "desktop",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum PressureBackend {
    #[default]
    Cpu,
    Cuda,
    /// CPU PCG with a symmetric aggregation multigrid cycle.
    Multigrid,
    /// CUDA PCG with a device-resident symmetric aggregation multigrid cycle.
    CudaMultigrid,
}

impl PressureBackend {
    pub const fn is_cuda(self) -> bool {
        matches!(self, Self::Cuda | Self::CudaMultigrid)
    }

    pub const fn is_multigrid(self) -> bool {
        matches!(self, Self::Multigrid | Self::CudaMultigrid)
    }

    /// Persistent numerical device arrays only. Excludes driver, CUDA and
    /// cuBLAS overhead, and the sparse correction for split voxels. Available for planning on a CPU-only host.
    pub fn device_array_bytes(self, grid: &GridGeometry) -> Result<usize, VoxelMaterialError> {
        if !self.is_cuda() {
            return Ok(0);
        }
        if !super::supports_counts(grid) {
            return Err(VoxelMaterialError::UnsupportedCounts);
        }
        // native/cuda reserves five stencil and five Krylov fields, then
        // five stencil and three V-cycle fields per coarse cell.
        let mut bytes = payload(10, 0, grid)?;
        if self.is_multigrid() {
            let mut shape = grid.counts();
            while shape.iter().any(|&n| n > 2) {
                shape = shape.map(|n| n.div_ceil(2));
                bytes += shape.iter().product::<usize>() * 8 * size_of::<f64>();
            }
        }
        Ok(bytes)
    }

    pub const fn is_compiled(self) -> bool {
        match self {
            Self::Cpu | Self::Multigrid => true,
            Self::Cuda | Self::CudaMultigrid => cfg!(all(
                feature = "cuda",
                target_os = "linux",
                target_arch = "x86_64"
            )),
        }
    }

    pub(super) fn hierarchy_bytes(self, grid: &GridGeometry) -> Result<usize, VoxelMaterialError> {
        if self == Self::Multigrid {
            PressureWorkspace::hierarchy_bytes(grid).ok_or(VoxelMaterialError::CapacityOverflow)
        } else {
            Ok(0)
        }
    }

    pub(super) fn host_pressure_cell_arrays(self) -> usize {
        match self {
            Self::Cpu | Self::Multigrid => 6,
            // Three lower-face arrays, Dirichlet terms, pressure and residual.
            // CUDA borrows the prepared diagonal while uploading the stencil.
            Self::Cuda | Self::CudaMultigrid => 6,
        }
    }
}

/// For a sealed box, keep small differences in the low-density phase
/// resolvable. Choose the first lightest fluid cell in storage order.
/// Both solve and recording use the same accepted fraction field.
pub(crate) fn multigrid_reference(
    grid: &GridGeometry,
    materials: super::MaterialPair,
    fraction: &[f64],
    solid: Option<crate::solid_mask::SolidView<'_>>,
) -> usize {
    let mut minimum = f64::INFINITY;
    let mut reference = 0;
    for (i, &f) in fraction.iter().enumerate() {
        let density = materials.density(f);
        if density < minimum && !solid.is_some_and(|s| s.contains_index(grid, i)) {
            minimum = density;
            reference = i;
        }
    }
    reference
}

pub(super) fn open_boundary(
    state: &VoxelMaterialState,
    homogeneous: bool,
) -> Option<OpenPressureBoundary<'_>> {
    (!state.open.is_empty()).then(|| OpenPressureBoundary {
        profile: state.inlet.as_ref().map(|inlet| inlet.normal_plane()),
        pressure: state.open.0.map(|pair| {
            pair.map(|face| {
                face.and_then(|face| face.pressure())
                    .map(|p| if homogeneous { 0.0 } else { p })
            })
        }),
        normal_velocity: state.open.0.map(|[lo, hi]| {
            [
                lo.and_then(|face| face.prescribed_speed(0)).unwrap_or(0.0),
                hi.and_then(|face| face.prescribed_speed(1)).unwrap_or(0.0),
            ]
        }),
    })
}

enum PressureSolver {
    Cpu(PressureWorkspace),
    Channel(channel::ChannelPressure),
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    Cuda(super::cuda_pressure::CudaPressure, PressureBackend),
}

impl PressureSolver {
    fn new(
        grid: &GridGeometry,
        limit: usize,
        backend: PressureBackend,
    ) -> Result<Self, VoxelMaterialError> {
        match backend {
            PressureBackend::Cpu => Ok(Self::Cpu(PressureWorkspace::new(grid, limit)?)),
            PressureBackend::Multigrid => {
                Ok(Self::Cpu(PressureWorkspace::with_multigrid(grid, limit)?))
            }
            PressureBackend::Cuda | PressureBackend::CudaMultigrid => {
                #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                {
                    Ok(Self::Cuda(
                        super::cuda_pressure::CudaPressure::new(grid, limit, backend)?,
                        backend,
                    ))
                }
                #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
                {
                    Err(VoxelMaterialError::CudaPressureUnavailable(
                        "build with the cuda feature on x86-64 Linux".into(),
                    ))
                }
            }
        }
    }

    /// Whether the solver can add a sparse correction to the MAC graph.
    fn supports_elimination(&self) -> bool {
        match self {
            Self::Cpu(_) => true,
            Self::Channel(_) => false,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(_, backend) => backend.is_multigrid(),
        }
    }

    fn allocated_bytes(&self) -> usize {
        match self {
            Self::Cpu(workspace) => workspace.allocated_bytes(),
            Self::Channel(workspace) => workspace.allocated_bytes(),
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(workspace, _) => workspace.allocated_bytes(),
        }
    }

    /// Let the next solve start from an earlier solution, if supported.
    fn start_from(&mut self, earlier: &[f64]) {
        match self {
            Self::Cpu(workspace) => workspace.start_from(earlier),
            Self::Channel(_) => {}
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(workspace, _) => workspace.start_from(earlier),
        }
    }

    fn accepts_projected(&self) -> bool {
        match self {
            Self::Cpu(workspace) => workspace.accepts_projected(),
            Self::Channel(_) => false,
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(_, backend) => backend.is_multigrid(),
        }
    }

    fn start_projected(&mut self) {
        match self {
            Self::Cpu(workspace) => workspace.start_projected(),
            Self::Channel(_) => {}
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(workspace, _) => workspace.start_projected(),
        }
    }

    fn pressure(&self) -> &[f64] {
        match self {
            Self::Cpu(workspace) => workspace.pressure(),
            Self::Channel(workspace) => workspace.pressure(),
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(workspace, _) => workspace.pressure(),
        }
    }

    fn solve_rhs(
        &mut self,
        operator: &PressureOperator<'_>,
        state: &VoxelMaterialState,
        rhs: &[f64],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PressureReport, VoxelMaterialError> {
        let reference = || {
            if operator.has_gauge() {
                super::multigrid_reference(
                    state.geometry(),
                    state.materials(),
                    state.liquid_fraction(),
                    state.solid(),
                )
            } else {
                0
            }
        };
        match self {
            Self::Channel(workspace) => {
                workspace.check_state(state)?;
                workspace.solve(operator, rhs, dt, settings, cancelled)
            }
            Self::Cpu(workspace) => {
                workspace.set_multigrid_reference(reference);
                Ok(workspace.solve_rhs(operator, rhs, dt, settings, cancelled)?)
            }
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Cuda(workspace, backend) => {
                let gauge = if backend.is_multigrid() {
                    reference()
                } else {
                    0
                };
                workspace.solve(operator, rhs, dt, settings, gauge, cancelled)
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ProjectionReport {
    pub pressure: PressureReport,
    pub actual_divergence_max: f64,
}

/// Interval transport uses the rates directly. Velocities are the associated
/// normal speeds, including links that open or close during the sweep.
pub(super) struct SweepProjection<'a> {
    pub rates: &'a mut [Vec<f64>; 3],
    pub velocity: &'a mut [Vec<f64>; 3],
    pub report: ProjectionReport,
    pub pressure: &'a [f64],
    /// Signed sum of old minus new fluid volumes over the entire grid.
    pub geometry_residual_m3: f64,
}

/// Success-only borrowed projection candidate. It is not an accepted timestep.
pub struct ProjectedVelocity<'a> {
    velocity: &'a [Vec<f64>; 3],
    pressure: &'a [f64],
    report: ProjectionReport,
}
impl ProjectedVelocity<'_> {
    pub fn velocity(&self, axis: Axis) -> &[f64] {
        &self.velocity[axis.index()]
    }
    pub fn pressure(&self) -> &[f64] {
        self.pressure
    }
    pub fn report(&self) -> ProjectionReport {
        self.report
    }
}

/// Pressure projection scratch for a filled box. Payload admission includes the supplied
/// authoritative state and all owned actual Vec capacities, including PCG.
///
/// Standalone projections reject states with disconnected fluid pockets
/// inside a single cell. Their cell averages omit the separate pressures
/// and velocities carried by [super::MovingCutTank].
pub struct MaterialProjectionWorkspace {
    grid: GridGeometry,
    velocity: [Vec<f64>; 3],
    face_density: [Vec<f64>; 3],
    rhs: Vec<f64>,
    divergence: Vec<f64>,
    pressure: PressureSolver,
    /// The flow of the next projection is already projected.
    projected: bool,
    /// Solves left out at rest. None solves them all the same.
    #[cfg(test)]
    pub(super) left_out: Option<usize>,
    pub(super) geometric_tank: bool,
    allocated_bytes: usize,
}
impl MaterialProjectionWorkspace {
    /// Start the next projection from the accepted pressure of `state`. This
    /// saves iterations if neither the solids nor the openings change much.
    pub(super) fn start_from(&mut self, state: &VoxelMaterialState) {
        if let Some(pressure) = state.pressure() {
            self.pressure.start_from(pressure);
        }
    }

    /// The next projection starts from a flow that is already projected.
    pub(super) fn start_projected(&mut self) {
        self.projected = self.pressure.accepts_projected();
    }

    /// Mean face velocity of the last sweep, until the next projection.
    pub(super) fn swept_velocity(&self) -> &[Vec<f64>; 3] {
        &self.face_density
    }

    pub(super) fn use_channel_modes(
        &mut self,
        state: &VoxelMaterialState,
        used: usize,
        limit: usize,
    ) -> Result<usize, VoxelMaterialError> {
        if !state.open.is_empty() || state.periodic_axes().iter().filter(|&&p| p).count() != 2 {
            return Err(VoxelMaterialError::InvalidSettings);
        }
        self.use_box_modes(state, used, limit)
    }

    pub(super) fn use_open_modes(
        &mut self,
        state: &VoxelMaterialState,
        used: usize,
        limit: usize,
    ) -> Result<usize, VoxelMaterialError> {
        if !state.open.has_pressure() {
            return Err(VoxelMaterialError::OpenPressureRequired);
        }
        self.use_box_modes(state, used, limit)
    }

    // Both workspaces must fit until the replacement succeeds. The
    // returned count reflects the released Krylov arrays.
    fn use_box_modes(
        &mut self,
        state: &VoxelMaterialState,
        used: usize,
        limit: usize,
    ) -> Result<usize, VoxelMaterialError> {
        if state.geometry() != &self.grid {
            return Err(VoxelMaterialError::GeometryMismatch);
        }
        if !matches!(self.pressure, PressureSolver::Cpu(_))
            || state.generation() != 0
            || used < self.allocated_bytes
        {
            return Err(VoxelMaterialError::InvalidSettings);
        }
        check_limit(used, limit)?;
        let new = channel::ChannelPressure::from_state(state, limit - used)?;
        let released = self.pressure.allocated_bytes();
        let bytes = new.allocated_bytes();
        self.allocated_bytes = self.allocated_bytes - released + bytes;
        self.pressure = PressureSolver::Channel(new);
        Ok(used - released + bytes)
    }

    pub fn new(state: &VoxelMaterialState, limit: usize) -> Result<Self, VoxelMaterialError> {
        Self::new_with_backend(state, limit, PressureBackend::Cpu)
    }

    pub fn new_with_backend(
        state: &VoxelMaterialState,
        limit: usize,
        backend: PressureBackend,
    ) -> Result<Self, VoxelMaterialError> {
        let grid = state.geometry();
        let own_minimum = payload(2 + backend.host_pressure_cell_arrays(), 2, grid)?
            .checked_add(backend.hierarchy_bytes(grid)?)
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        let aggregate = own_minimum
            .checked_add(state.allocated_bytes())
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        check_limit(aggregate, limit)?;
        let velocity = faces(grid)?;
        let face_density = faces(grid)?;
        let rhs = allocate(grid.cell_len())?;
        let divergence = allocate(grid.cell_len())?;
        let own = capacity(
            velocity
                .iter()
                .chain(face_density.iter())
                .chain([&rhs, &divergence]),
        )?;
        let remaining = limit
            .checked_sub(state.allocated_bytes())
            .and_then(|n| n.checked_sub(own))
            .ok_or(VoxelMaterialError::BufferLimit {
                required: aggregate,
                limit,
            })?;
        let pressure = PressureSolver::new(grid, remaining, backend)?;
        let allocated_bytes = own
            .checked_add(pressure.allocated_bytes())
            .ok_or(VoxelMaterialError::CapacityOverflow)?;
        check_limit(
            state
                .allocated_bytes()
                .checked_add(allocated_bytes)
                .ok_or(VoxelMaterialError::CapacityOverflow)?,
            limit,
        )?;
        Ok(Self {
            grid: grid.clone(),
            velocity,
            face_density,
            rhs,
            divergence,
            pressure,
            projected: false,
            #[cfg(test)]
            left_out: Some(0),
            geometric_tank: false,
            allocated_bytes,
        })
    }
    /// Adapt the coarser levels of multigrid to layers of different widths.
    pub(super) fn set_layer_widths(
        &mut self,
        widths: [&[f64]; 3],
        limit: usize,
    ) -> Result<(), VoxelMaterialError> {
        let others = self.allocated_bytes - self.pressure.allocated_bytes();
        let limit = limit.saturating_sub(others);
        match &mut self.pressure {
            PressureSolver::Cpu(workspace) => workspace.set_layer_widths(widths, limit)?,
            PressureSolver::Channel(_) => {}
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            PressureSolver::Cuda(workspace, _) => workspace.set_layer_widths(widths)?,
        }
        self.allocated_bytes = others + self.pressure.allocated_bytes();
        Ok(())
    }

    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }
    /// Does not mutate the authoritative state. Failed/cancelled scratch is not
    /// returned as a success value; pressure and actual divergence both gate it.
    pub fn project<'a>(
        &'a mut self,
        state: &VoxelMaterialState,
        predictor: [&[f64]; 3],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, VoxelMaterialError> {
        self.project_with_face_pressure(state, predictor, dt, settings, false, cancelled)
    }

    pub(super) fn project_for_step<'a>(
        &'a mut self,
        state: &VoxelMaterialState,
        predictor: [&[f64]; 3],
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))] device: Option<
            &mut rheon_cuda::CutWorkspace,
        >,
    ) -> Result<ProjectedVelocity<'a>, VoxelMaterialError> {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        let mut cancelled = cancelled;
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        // The fused cut projection only encodes uniform exterior data.
        // A nested interface uses host assembly and the same GPU PCG.
        if !state.refinement_axes().contains(&true)
            && state.pressure_layer.is_none()
            && let Some(bulk) = device
            && let PressureSolver::Cuda(pcg, PressureBackend::CudaMultigrid) = &mut self.pressure
        {
            if state.geometry() != &self.grid {
                return Err(VoxelMaterialError::GeometryMismatch);
            }
            let scratch = super::cuda_pressure::CutScratch {
                density: self.face_density.each_mut().map(Vec::as_mut_slice),
                rhs: &mut self.rhs,
                velocity: &mut self.velocity,
                divergence: &mut self.divergence,
            };
            let report = match pcg.project_cut(
                state,
                predictor,
                (dt, settings),
                bulk,
                scratch,
                &mut cancelled,
            ) {
                // Reassemble near-solenoidal predictors with shared,
                // compensated face fluxes. Keep the same CUDA PCG solver.
                Err(VoxelMaterialError::Pressure(PressureError::IncompatibleRhs { .. }))
                    if state.open.is_empty() =>
                {
                    return self.project(state, predictor, dt, settings, cancelled);
                }
                result => result.map_err(projection_error)?,
            };
            return Ok(ProjectedVelocity {
                velocity: &self.velocity,
                pressure: self.pressure.pressure(),
                report,
            });
        }
        self.project(state, predictor, dt, settings, cancelled)
    }

    fn check_projection(
        &self,
        state: &VoxelMaterialState,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        self.check_workspace(state, cancelled)?;
        if state
            .cut_cell_geometry()
            .is_some_and(|cut| cut.has_split_cells())
        {
            return Err(VoxelMaterialError::UnsupportedCutCellPhysics);
        }
        Ok(())
    }

    fn check_workspace(
        &self,
        state: &VoxelMaterialState,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        if state.geometry() != &self.grid {
            return Err(VoxelMaterialError::GeometryMismatch);
        }
        if cancelled() {
            return Err(VoxelMaterialError::Cancelled);
        }
        Ok(())
    }

    pub(crate) fn project_with_face_pressure<'a>(
        &'a mut self,
        state: &VoxelMaterialState,
        predictor: [&[f64]; 3],
        dt: f64,
        settings: PressureSettings,
        homogeneous: bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, VoxelMaterialError> {
        self.check_projection(state, &mut cancelled)?;
        self.assemble_face_densities(state)?;
        let data = if homogeneous {
            PressureData::Homogeneous
        } else {
            PressureData::Physical
        };
        self.project_with_densities(state, predictor, dt, settings, data, cancelled)
    }

    fn assemble_face_densities(
        &mut self,
        state: &VoxelMaterialState,
    ) -> Result<(), VoxelMaterialError> {
        let counts = self.grid.counts();
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, nz] = self.grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        let mut lo = p;
                        let mut hi = p;
                        if state.periodic.0[d] {
                            hi[d] = state.periodic.canonical_face(d, p[d], counts[d]);
                            lo[d] = state.periodic.previous(d, hi[d], counts[d]);
                        } else {
                            lo[d] = p[d].saturating_sub(1);
                            hi[d] = p[d].min(counts[d] - 1);
                        }
                        let a = state
                            .materials
                            .density(state.liquid_fraction[self.grid.cell_unchecked(lo)]);
                        let b = state
                            .materials
                            .density(state.liquid_fraction[self.grid.cell_unchecked(hi)]);
                        let mut rho = 0.5 * a + 0.5 * b;
                        if let Some(layer) = state.pressure_layer {
                            rho = layer.density(state, axis, p, rho)?;
                        }
                        let high = p[d] != 0;
                        if (lo == hi && !state.periodic.0[d])
                            && state.open.0[d][usize::from(high)]
                                .is_some_and(|face| face.pressure().is_some())
                        {
                            rho += state.inertia_outside(d, high, p);
                        }
                        if !rho.is_normal() || !(rho * self.grid.cell_volume()).is_normal() {
                            return Err(VoxelMaterialError::ArithmeticFailure);
                        }
                        self.face_density[d][self.grid.face_unchecked(axis, p)] = rho;
                    }
                }
            }
        }
        Ok(())
    }

    // Matrix assembly and velocity correction must use the same face densities.
    fn project_with_densities<'a>(
        &'a mut self,
        state: &VoxelMaterialState,
        predictor: [&[f64]; 3],
        dt: f64,
        settings: PressureSettings,
        data: PressureData<'_>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, VoxelMaterialError> {
        let open = open_boundary(
            state,
            matches!(
                data,
                PressureData::Homogeneous
                    | PressureData::Reduced(_)
                    | PressureData::Rigid {
                        homogeneous: true,
                        ..
                    }
            ),
        );
        let operator = PressureOperator::with_periodic_face_densities(
            &self.grid,
            self.face_density.each_ref().map(|v| v.as_slice()),
            state.periodic,
        )?
        .with_solid(state.solid())
        .with_open_faces(open)
        .with_interface_normals(std::array::from_fn(|d| {
            state.interface_phase[d].map(|_| state.velocity[d].as_slice())
        }));
        if let PressureData::Reduced(head) = data {
            operator.validate_velocity_f64(predictor)?;
            head.reduce(state, predictor, dt, &mut self.velocity)?;
            let reduced = self.velocity.each_ref().map(Vec::as_slice);
            // A small dynamic signal is particularly prone to cancellation
            // after removing a large uniform acceleration.
            if state.open.is_empty() {
                compensated_closed_rhs(
                    &self.grid,
                    state.cut_cell_geometry(),
                    reduced,
                    None,
                    dt,
                    &mut self.rhs,
                )?;
            } else {
                operator.build_rhs_f64(reduced, dt, &mut self.rhs)?;
            }
        } else if let PressureData::Rigid { wall, .. } = data
            && state.open.is_empty()
        {
            operator.validate_velocity_f64(predictor)?;
            let cut = state
                .cut_cell_geometry()
                .ok_or(VoxelMaterialError::GeometryMismatch)?;
            let ends = wall.blocked_flux(cut, &mut self.velocity, &mut cancelled)?;
            compensated_closed_rhs(
                &self.grid,
                Some(cut),
                predictor,
                Some(&self.velocity),
                dt,
                &mut self.rhs,
            )?;
            rigid::balance_ends(cut, ends, dt, &mut self.rhs)?;
        } else {
            operator.build_rhs_f64(predictor, dt, &mut self.rhs)?;
            if let PressureData::Rigid { wall, .. } = data {
                wall.add_displacement(
                    state,
                    &mut self.rhs,
                    rigid::WallTerm::PressureRhs { dt },
                    &mut cancelled,
                )?;
            }
        }
        // These buffers hold velocity and divergence only after the solve.
        // Borrow them for the fixed face weights and Jacobi diagonal first.
        let prepared = operator.prepare_box(
            self.velocity.each_mut().map(Vec::as_mut_slice),
            &mut self.divergence,
        )?;
        let target = if matches!(data, PressureData::Rigid { .. }) {
            settings.with_margin()
        } else {
            settings
        };
        let mut result =
            self.pressure
                .solve_rhs(&prepared, state, &self.rhs, dt, target, &mut cancelled);
        if matches!(
            result,
            Err(VoxelMaterialError::Pressure(
                PressureError::IncompatibleRhs { .. }
            ))
        ) && state.open.is_empty()
            && matches!(data, PressureData::Physical | PressureData::Homogeneous)
        {
            // The predictor may be almost solenoidal. Differencing speeds
            // before multiplying by area then loses bits on the scale of
            // velocity, while compatibility is tested on the much smaller
            // flux residual. Reassemble shared face fluxes once. The same
            // strict compatibility and divergence gates still apply.
            compensated_closed_rhs(
                &self.grid,
                state.cut_cell_geometry(),
                predictor,
                None,
                dt,
                &mut self.rhs,
            )?;
            result =
                self.pressure
                    .solve_rhs(&prepared, state, &self.rhs, dt, settings, &mut cancelled);
        }
        let mut pressure = result.map_err(projection_error)?;
        let solved = self.pressure.pressure();
        let mut averaged = false;
        let shape = self.grid.counts();
        // The pressure iteration can leave a small span-dependent residual
        // even for exactly 2D data. Reuse the idle velocity and divergence
        // buffers to check a plane average before replacing the RHS.
        let spans = if matches!(data, PressureData::Reduced(_)) {
            [false; 3]
        } else if self.geometric_tank {
            state.tank_spans(predictor)
        } else {
            let span = state.planar_span(predictor);
            std::array::from_fn(|d| span == Some(d))
        };
        let mut planes = (0..3)
            .filter(|&d| {
                spans[d]
                    && super::span::repeated(&self.rhs, shape, d)
                    && Axis::ALL.into_iter().all(|a| {
                        super::span::repeated(
                            &self.face_density[a.index()],
                            self.grid.face_counts(a),
                            d,
                        )
                    })
                    && !super::span::repeated(solved, shape, d)
            })
            .peekable();
        if planes.peek().is_some() {
            let trial = &mut self.velocity[0][..solved.len()];
            trial.copy_from_slice(solved);
            for d in planes {
                super::span::average(trial, shape, d);
            }
            // A sealed tank has a pressure gauge. Restore it before
            // checking every equation, including the reference cell.
            if self.geometric_tank {
                let reference = match &self.pressure {
                    PressureSolver::Cpu(workspace) => workspace.sealed_reference(),
                    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                    PressureSolver::Cuda(_, PressureBackend::CudaMultigrid) => multigrid_reference(
                        &self.grid,
                        state.materials,
                        state.liquid_fraction(),
                        state.solid(),
                    ),
                    _ => 0,
                };
                let offset = trial[reference];
                for p in trial.iter_mut() {
                    *p -= offset;
                }
            }
            if let Ok(report) = crate::pressure::full_pressure_report(
                &operator,
                &self.rhs,
                trial,
                &mut self.divergence,
                dt,
                pressure.iterations,
            ) && report.true_residual_l2
                <= crate::pressure::pressure_threshold(&self.rhs, settings, false)?
                && report.predicted_divergence_max <= settings.divergence_limit
            {
                pressure = report;
                self.rhs.copy_from_slice(trial);
                averaged = true;
            }
        }
        if let PressureData::Reduced(head) = data {
            // Matrix preparation borrowed the velocity arrays. Recover
            // exactly the predictor used to form the reduced RHS.
            head.reduce(state, predictor, dt, &mut self.velocity)?;
        } else {
            for (out, input) in self.velocity.iter_mut().zip(predictor) {
                out.copy_from_slice(input);
            }
        }
        let [x, y, z] = &mut self.velocity;
        let projected = if averaged {
            self.rhs.as_slice()
        } else {
            solved
        };
        operator.correct_candidate_f64(projected, dt, [x, y, z])?;
        operator.divergence_f64(
            self.velocity.each_ref().map(|v| v.as_slice()),
            &mut self.divergence,
        )?;
        if let PressureData::Rigid { wall, .. } = data {
            wall.add_displacement(
                state,
                &mut self.divergence,
                rigid::WallTerm::Divergence,
                &mut cancelled,
            )?;
        }
        let actual_divergence_max = self.divergence.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
        if actual_divergence_max > settings.divergence_limit {
            return Err(VoxelMaterialError::Divergence {
                actual: actual_divergence_max,
                limit: settings.divergence_limit,
            });
        }
        if let PressureData::Reduced(head) = data {
            head.restore(state, solved, &mut self.rhs)?;
        }
        let total = if averaged || matches!(data, PressureData::Reduced(_)) {
            self.rhs.as_slice()
        } else {
            solved
        };
        if cancelled() {
            return Err(VoxelMaterialError::Cancelled);
        }
        Ok(ProjectedVelocity {
            velocity: &self.velocity,
            pressure: total,
            report: ProjectionReport {
                pressure,
                actual_divergence_max,
            },
        })
    }
}

// Used only after the operator has validated face lengths, seams and walls.
// Each interior face contributes the same binary64 value with opposite
// signs to its two cells. No mean subtraction or gauge-cell repair.
fn compensated_closed_rhs(
    grid: &GridGeometry,
    cut: Option<&crate::CutCellGeometry>,
    velocity: [&[f64]; 3],
    blocked_flux: Option<&[Vec<f64>; 3]>,
    dt: f64,
    rhs: &mut [f64],
) -> Result<(), VoxelMaterialError> {
    let [x, y, z] = grid.spacing();
    let area = [y * z, x * z, x * y];
    for (i, value) in rhs.iter_mut().enumerate() {
        let p = super::coordinate(grid, i);
        let flux = super::sum(Axis::ALL.into_iter().flat_map(|axis| {
            let d = axis.index();
            let mut hi = p;
            hi[d] += 1;
            let rate = |q| {
                let face = grid.face_unchecked(axis, q);
                let fluid = cut.map_or(area[d], |c| c.open_areas(axis)[face]) * velocity[d][face];
                blocked_flux.map_or(fluid, |solid| fluid + solid[d][face])
            };
            [rate(p), -rate(hi)]
        }))?;
        *value = super::divide(flux, dt)?;
    }
    Ok(())
}

fn projection_error(error: VoxelMaterialError) -> VoxelMaterialError {
    match error {
        VoxelMaterialError::Pressure(PressureError::Cancelled { .. }) => {
            VoxelMaterialError::Cancelled
        }
        error => error,
    }
}
