//! Embed one wall-resolved channel profile in a uniform three-dimensional duct.
use crate::{
    Axis, GridGeometry,
    voxel_material::{
        Inflow, MaterialPair, MomentumTransport, NoSlipWalls, OpenBoundaries, OpenFace,
        OpenSstSimulation, PressureBackend, SstBoundaries, SstInflow, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation, allocate,
        capacity, check_limit, divide, payload,
        sst_column::{SstColumn, SstLayer, remap::transfer},
        sum, supports_counts,
    },
};

impl OpenSstSimulation {
    /// Start a single-fluid channel from a full wall-normal [SstColumn].
    ///
    /// The column runs from the lower to the upper no-slip Y wall, relative
    /// to the grid origin. The span Z is periodic. The low X face prescribes
    /// the column velocity profile. The high X face imposes modified gauge
    /// pressure (including isotropic turbulent stress) and uses `outlet` for
    /// backflow. All interior X sections start with the same volume averages.
    /// Inlet k and omega use flow-weighted averages to preserve both incoming
    /// scalar fluxes, including where several fine layers share a panel.
    ///
    /// # Errors
    /// Rejects a mismatched depth, any reversed layer or zero total flow.
    /// Propagates grid, pressure, scalar and allocation errors. The configured
    /// host memory limit covers temporary arrays as well as retained state.
    /// The borrowed column remains the caller's allocation.
    pub fn new_with_channel_inlet(
        grid: GridGeometry,
        config: VoxelMaterialConfig,
        column: &SstColumn,
        outlet_pressure_pa: f64,
        outlet: SstInflow,
        momentum: MomentumTransport,
        pressure_backend: PressureBackend,
    ) -> Result<Self, Error> {
        if !supports_counts(&grid) {
            return Err(Error::UnsupportedCounts);
        }
        let [nx, ny, _] = grid.counts();
        let dy = grid.spacing()[1];
        let depth = *column.faces().last().ok_or(Error::InvalidSettings)?;
        // Computing dy as depth / ny can shift the final face by one ulp.
        if (dy * ny as f64 - depth).abs() > 2. * f64::EPSILON * depth {
            return Err(Error::GeometryMismatch);
        }
        let limit = config.memory_limit;
        let profile_bytes = ny * (size_of::<SstLayer>() + size_of::<SstInflow>());
        check_limit(profile_bytes + (ny + 1) * size_of::<f64>(), limit)?;
        let mut faces = allocate(ny + 1)?;
        for (j, y) in faces.iter_mut().enumerate() {
            *y = j as f64 * dy;
        }
        faces[ny] = depth;
        let mut incoming = Vec::new();
        incoming
            .try_reserve_exact(ny)
            .map_err(|_| Error::AllocationFailed)?;
        incoming.resize(ny, outlet);
        let layers = transfer(column.faces(), column.layers(), &faces, Some(&mut incoming))?;
        let profiles = layers.capacity() * size_of::<SstLayer>()
            + incoming.capacity() * size_of::<SstInflow>();
        check_limit(profiles + faces.capacity() * size_of::<f64>(), limit)?;
        drop(faces);
        let bulk = divide(sum(layers.iter().map(|q| q.u))?, ny as f64)?;
        if bulk <= 0. {
            return Err(Error::InvalidSettings);
        }

        let inflow = Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 300.,
        };
        let mut open = OpenBoundaries::default();
        open.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: bulk,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: outlet_pressure_pa,
                inflow,
            }),
        ];
        let physics = VoxelMaterialPhysics {
            open_boundaries: open,
            periodic_axes: [false, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: momentum,
            ..Default::default()
        };

        // Reuse the zero-filled k buffer as the liquid fraction input
        // until the simulation has made its own copy.
        check_limit(profiles + payload(2, 0, &grid)?, limit)?;
        let mut k = allocate(grid.cell_len())?;
        let mut omega = allocate(grid.cell_len())?;
        let temporary = profiles + capacity([&k, &omega].into_iter())?;
        check_limit(temporary, limit)?;
        let sim = VoxelMaterialSimulation::new_with_pressure_backend(
            grid,
            MaterialPair::new(column.fluid(), column.fluid()),
            &k,
            VoxelMaterialConfig {
                memory_limit: limit - temporary,
                ..config
            },
            physics,
            pressure_backend,
        )?;
        for (line, (ks, ws)) in k.chunks_mut(nx).zip(omega.chunks_mut(nx)).enumerate() {
            let layer = layers[line % ny];
            ks.fill(layer.k);
            ws.fill(layer.omega);
        }
        let mut boundaries = SstBoundaries::default();
        boundaries.0[0] = [Some(incoming[0]), Some(outlet)];
        let mut flow = Self::new(sim, &k, &omega, boundaries, column.production())?;
        drop((k, omega));
        flow.inner.config.memory_limit = limit - profiles;
        flow.initialize_profiled_inlet(
            Axis::X,
            false,
            |axis, p| if axis == Axis::X { layers[p[1]].u } else { 0. },
            |_, _| 0.,
        )?;
        flow.set_inflow_profile(Axis::X, false, |p| incoming[p[1]])?;
        drop((layers, incoming));
        flow.inner.config = config;
        Ok(flow)
    }
}
