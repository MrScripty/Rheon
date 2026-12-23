//! Transfer a wall-normal profile with nonzero velocity-scalar covariance
//! into an open 3D duct. Measure scalar inflow through the transport ledger.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        AlignedWallLoad, MaterialProperties, MomentumTransport, OpenFace, OpenSstSimulation,
        PressureBackend, SstInflow, SstProduction, VoxelMaterialConfig,
        VoxelMaterialError as Error,
        sst_column::{SstColumn, SstLayer},
    },
};

const LIMIT: usize = 16 << 20;
const OUTLET: SstInflow = SstInflow { k: 0.01, omega: 7. };
const FACES: [f64; 7] = [0., 0.25, 0.3125, 0.5, 0.75, 0.875, 1.];

fn layer(u: f64, k: f64, omega: f64) -> SstLayer {
    SstLayer { u, k, omega }
}

fn layers() -> [SstLayer; 6] {
    [
        layer(0., 0.012, 9.),
        layer(0.5, 0.02, 6.),
        layer(1.5, 0.08, 2.),
        layer(0.75, 0.03, 5.),
        layer(1.5, 0.04, 10.),
        layer(0.25, 0.01, 50.),
    ]
}

fn column(values: &[SstLayer]) -> SstColumn {
    SstColumn::new(
        &FACES,
        values,
        MaterialProperties::new(1.8, 0.001).unwrap(),
        SstProduction::StrainWork,
        LIMIT,
    )
    .unwrap()
}

fn duct(column: &SstColumn, dy: f64, memory_limit: usize) -> Result<OpenSstSimulation, Error> {
    let grid = GridGeometry::new([6, 4, 4], [0.2, dy, 0.125], [1., -3., 2.]).unwrap();
    OpenSstSimulation::new_with_channel_inlet(
        grid,
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit,
        },
        column,
        1.25,
        OUTLET,
        MomentumTransport::LimitedLinear,
        PressureBackend::Multigrid,
    )
}

fn close(value: f64, expected: f64) {
    assert!(
        (value - expected).abs() <= 1e-13 * expected.abs().max(1e-6),
        "got {value}, expected {expected}"
    );
}

#[test]
fn interior_uses_volume_means_and_incoming_fluxes_preserve_fine_layer_covariance() {
    let input = layers();
    let column = column(&input);
    let mut flow = duct(&column, 0.25, LIMIT).unwrap();
    let state = flow.state();
    let grid = state.geometry();
    assert_eq!(state.periodic_axes(), [false, false, true]);
    assert_eq!(state.no_slip_walls().0, [[false; 2], [true; 2], [false; 2]]);
    assert_eq!(state.profiled_inlet(), Some((Axis::X, false)));
    assert_eq!(state.materials().gas(), column.fluid());
    assert!(matches!(
        state.open_boundaries().0[0][1],
        Some(OpenFace::Pressure {
            pressure_pa: 1.25,
            ..
        })
    ));
    let (k, omega) = flow.fields();
    let expected = [
        input[0],
        layer(1.25, 0.065, 3.),
        input[3],
        layer(0.875, 0.025, 30.),
    ];
    for (j, row) in expected.iter().enumerate() {
        for z in 0..4 {
            for i in 0..=6 {
                let p = [i, j, z];
                let face = grid.face_index(Axis::X, p).unwrap();
                close(state.velocity(Axis::X)[face], row.u);
                if i < 6 {
                    let index = grid.cell_index(p).unwrap();
                    close(k[index], row.k);
                    close(omega[index], row.omega);
                }
            }
        }
    }
    for axis in [Axis::Y, Axis::Z] {
        assert!(state.velocity(axis).iter().all(|v| *v == 0.));
    }

    let (step, audit) = flow.step_with_open_momentum(0.0005, |_| false).unwrap();
    let report = flow.report().unwrap();
    let [low, high] = step.transport.open_exchange[0];
    let span = 0.5;
    let volume = 1.2 * span;
    let flux = |field: fn(&SstLayer) -> f64| {
        let rate: f64 = FACES
            .windows(2)
            .zip(&input)
            .map(|(p, q)| (p[1] - p[0]) * q.u * field(q))
            .sum();
        rate * span * step.dt
    };
    close(low.volume_in_m3[1], flux(|_| 1.));
    let backflow = high.volume_in_m3[1];
    close(
        report.k.inflow,
        (flux(|q| q.k) + backflow * OUTLET.k) / volume,
    );
    close(
        report.omega.inflow,
        (flux(|q| q.omega) + backflow * OUTLET.omega) / volume,
    );
    assert!(audit.closure_ns.iter().all(|x| x.abs() < 1e-11));
    assert_eq!(column.layers(), input);
}

#[test]
fn rejects_incompatible_depth_stagnation_and_reversal_hidden_by_coarsening() {
    let mut input = layers();
    assert!(matches!(
        duct(&column(&input), 0.26, LIMIT),
        Err(Error::GeometryMismatch)
    ));
    // The second coarse panel still has a positive net discharge.
    input[1].u = -0.5;
    assert!(matches!(
        duct(&column(&input), 0.25, LIMIT),
        Err(Error::InvalidSettings)
    ));
    input.iter_mut().for_each(|q| q.u = 0.);
    assert!(matches!(
        duct(&column(&input), 0.25, LIMIT),
        Err(Error::InvalidSettings)
    ));
}

#[test]
fn setup_budget_includes_temporary_fields() {
    let column = column(&layers());
    let retained = duct(&column, 0.25, LIMIT).unwrap().allocated_bytes();
    // Two temporary full fields are live when the SST workspace is built.
    // They exceed the storage for the prescribed traces installed later.
    for limit in [0, retained] {
        assert!(matches!(
            duct(&column, 0.25, limit),
            Err(Error::BufferLimit { .. })
        ));
    }
    // Once the temporary fields are gone, the wall loads can use the full
    // remaining budget down to the last panel.
    let panels = 2 * 6 * 4;
    let limit = retained + panels * size_of::<AlignedWallLoad>();
    let mut bounded = duct(&column, 0.25, limit).unwrap();
    assert_eq!(bounded.allocated_bytes(), retained);
    let (_, _, loads) = bounded.step_with_wall_loads(0.0005, |_| false).unwrap();
    assert_eq!(loads.len(), panels);
}
