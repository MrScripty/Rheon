//! Independent Cartesian manufacture on a partially wet box. X has
//! pressure reservoirs or walls, Y has walls, and Z is periodic.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, OperatorError,
    PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProjectionWorkspace as Workspace, MaterialProperties,
        OpenBoundaries, OpenFace, PressureBackend, ProjectedVelocity, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
    },
};

type Point = [usize; 3];
type Vector = [f64; 3];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: usize = 8;
const H: Vector = [0.125, 0.0625, 0.09375];
const ORIGIN: Vector = [2.75, -0.875, 1.625];
const LOW: Vector = [2.25, 2.5, 2.125];
const HIGH: Vector = [5.75, 5.5, 5.25];
const RHO: f64 = 4.;
const DT: f64 = 1. / 64.;
const LIMIT: usize = 32 << 20;
const SOLVE: PressureSettings = PressureSettings {
    relative_residual: 2e-13,
    absolute_residual: 1e-14,
    divergence_limit: 1e-8,
    max_iterations: 2000,
};

fn model(reservoirs: bool, fraction: f64) -> Simulation {
    let grid = GridGeometry::new([N as u64; 3], H, ORIGIN).unwrap();
    let corners = (0_usize..8)
        .map(|i| {
            std::array::from_fn(|d| {
                let q = if i & (1 << d) == 0 { LOW[d] } else { HIGH[d] };
                ORIGIN[d] + H[d] * q
            })
        })
        .collect();
    let mesh = CollisionMesh::new(
        corners,
        vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut open = OpenBoundaries::default();
    if reservoirs {
        open.0[0] = [0., 3.].map(|pressure_pa| {
            Some(OpenFace::Pressure {
                pressure_pa,
                inflow: Inflow {
                    liquid_fraction: 1.,
                    temperature_kelvin: 300.,
                },
            })
        });
    }
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let mut liquid = vec![1.; grid.cell_len()];
    liquid[grid.cell_index([2, 2, 3]).unwrap()] = fraction;
    Simulation::new_with_cut_cells(
        grid,
        MaterialPair::new(fluid, fluid),
        &liquid,
        VoxelMaterialConfig {
            pressure: SOLVE,
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            open_boundaries: open,
            ..Default::default()
        },
        PressureBackend::Cpu,
        &cut,
    )
    .unwrap()
}

fn point(i: usize, [nx, ny, _]: Point) -> Point {
    [i % nx, i / nx % ny, i / nx / ny]
}

// Intersect the prism with a full cell or a coordinate face independently
// of the cut geometry supplied to the projection.
fn wet(p: Point, normal: Option<usize>) -> f64 {
    let mut solid = 1.;
    for d in 0..3 {
        let x = p[d] as f64;
        if Some(d) == normal {
            if x < LOW[d] || x > HIGH[d] {
                return 1.;
            }
        } else {
            solid *= ((x + 1.).min(HIGH[d]) - x.max(LOW[d])).max(0.);
        }
    }
    1. - solid
}

#[derive(Clone, Copy)]
struct Field {
    gravity: Vector,
    curvature: f64,
    through: f64,
}

const REST: Field = Field {
    gravity: [0.75, 0., 0.],
    curvature: 0.,
    through: 0.,
};
const TILTED: Field = Field {
    gravity: [0.25, -1.25, 0.],
    curvature: 8.,
    through: 0.03125,
};

impl Field {
    // x and y are measured from the translated origin in metres. This
    // pressure equals 0 and 3 Pa over the entire respective reservoirs.
    fn pressure(self, q: Point) -> f64 {
        let x = (q[0] as f64 + 0.5) * H[0];
        let y = (q[1] as f64 + 0.5) * H[1];
        3. * x + self.curvature * x * (1. - x) * (y - 0.25)
    }

    // A complete uncut row carries the same flux through both ends.
    fn speed(self, d: usize, p: Point) -> f64 {
        if d == 0 && p[1] == 0 && p[2] == 1 {
            self.through
        } else {
            0.
        }
    }

    fn predictor(self, grid: &GridGeometry, reservoirs: bool) -> [Vec<f64>; 3] {
        std::array::from_fn(|d| {
            let axis = AXES[d];
            (0..grid.face_len(axis))
                .map(|i| {
                    let p = point(i, grid.face_counts(axis));
                    let aperture = wet(p, Some(d));
                    let end = p[d] == 0 || p[d] == N;
                    if aperture == 0. || end && (d == 1 || d == 0 && !reservoirs) {
                        return 0.;
                    }
                    let g = self.gravity[d];
                    if !reservoirs || d == 2 {
                        return DT * g;
                    }
                    // Exact pressure secants. A quadratic's centered secant
                    // equals its derivative at the midpoint. On an end face
                    // that midpoint is a quarter cell into the domain.
                    let y = (p[1] as f64 + 0.5) * H[1];
                    let acceleration = if end {
                        let sign = if p[0] == 0 { 1. } else { -1. };
                        (3. + self.curvature * sign * (1. - 0.5 * H[0]) * (y - 0.25)) / RHO
                    } else {
                        let slope = if d == 0 {
                            3. + self.curvature * (1. - 2. * p[0] as f64 * H[0]) * (y - 0.25)
                        } else {
                            let x = (p[0] as f64 + 0.5) * H[0];
                            self.curvature * x * (1. - x)
                        };
                        let mut low = p;
                        low[d] -= 1;
                        let volume = 0.5 * (wet(low, None) + wet(p, None));
                        g + (slope / RHO - g) * aperture / volume
                    };
                    self.speed(d, p) + DT * acceleration
                })
                .collect()
        })
    }

    fn check(self, grid: &GridGeometry, result: ProjectedVelocity<'_>) {
        assert!(result.report().actual_divergence_max <= SOLVE.divergence_limit);
        for (i, &p) in result.pressure().iter().enumerate() {
            let q = point(i, grid.counts());
            if wet(q, None) > 0. {
                assert!(
                    (p - self.pressure(q)).abs() < 1e-9,
                    "pressure at {q:?} was {p}"
                );
            }
        }
        for (d, axis) in AXES.into_iter().enumerate() {
            for (i, &speed) in result.velocity(axis).iter().enumerate() {
                let p = point(i, grid.face_counts(axis));
                assert!(
                    (speed - self.speed(d, p)).abs() < 1e-10,
                    "{axis:?} at {p:?} was {speed}"
                );
            }
        }
    }
}

fn check_reservoirs(backend: PressureBackend) {
    let sim = model(true, 1.);
    let state = sim.state();
    let mut ws = Workspace::new_with_backend(state, LIMIT, backend).unwrap();
    let bytes = ws.allocated_bytes();
    // Reducing gravity from 0.75 to 0.25 leaves a dynamic gradient
    // of 2 Pa/m on top of the hydrostatic head of 1 Pa/m.
    let affine = Field {
        gravity: [0.25, 0., 0.],
        curvature: 0.,
        through: 0.03125,
    };
    for field in [REST, affine, TILTED] {
        let input = field.predictor(state.geometry(), true);
        let result = ws
            .project_cut_hydrostatic(
                state,
                input.each_ref().map(Vec::as_slice),
                field.gravity,
                DT,
                SOLVE,
                || false,
            )
            .unwrap();
        field.check(state.geometry(), result);
        assert_eq!(ws.allocated_bytes(), bytes);
    }
    assert!(state.pressure().is_none());
    assert_eq!(state.generation(), 0);
}

#[test]
fn matching_heads_affine_drive_and_tangential_gravity_recover_physical_pressure() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        check_reservoirs(backend);
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_recovers_total_pressure_at_constant_reservoirs() {
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        check_reservoirs(backend);
    }
}

#[test]
fn sealed_rest_uses_a_single_gauge_and_periodic_driving_survives() {
    let sim = model(false, 1.);
    let state = sim.state();
    let grid = state.geometry();
    let mut ws = Workspace::new(state, LIMIT).unwrap();
    for drive in [0., 0.625] {
        let field = Field {
            gravity: [0.75, -1.25, drive],
            ..REST
        };
        let input = field.predictor(grid, false);
        let result = ws
            .project_cut_hydrostatic(
                state,
                input.each_ref().map(Vec::as_slice),
                field.gravity,
                DT,
                SOLVE,
                || false,
            )
            .unwrap();
        if drive == 0. {
            for axis in AXES {
                assert!(result.velocity(axis).iter().all(|u| u.abs() < 1e-10));
            }
            for (i, &p) in result.pressure().iter().enumerate() {
                let q = point(i, grid.counts());
                if wet(q, None) > 0. {
                    let head = RHO * (0.75 * H[0] * q[0] as f64 - 1.25 * H[1] * q[1] as f64);
                    assert!((p - result.pressure()[0] - head).abs() < 1e-9);
                }
            }
        }
        // On an uncut periodic line all pressure jumps telescope, even
        // when the obstruction diverts flow elsewhere in the domain.
        let u = result.velocity(Axis::Z);
        let speed = |k| u[grid.face_index(Axis::Z, [0, 0, k]).unwrap()];
        assert_eq!(speed(0), speed(N));
        let mean = (0..N).map(speed).sum::<f64>() / N as f64;
        assert!((mean - DT * drive).abs() < 1e-11);
    }
}

#[test]
fn invalid_gravity_and_cancelled_scratch_leave_zero_gravity_identical_to_mass_adjoint() {
    let sim = model(true, 1.);
    let state = sim.state();
    let mut ws = Workspace::new(state, LIMIT).unwrap();
    let bytes = ws.allocated_bytes();
    let input = TILTED.predictor(state.geometry(), true);
    let predictor = input.each_ref().map(Vec::as_slice);
    for g in [
        [f64::NAN, 0., 0.],
        [0., f64::INFINITY, 0.],
        [0., 0., f64::NEG_INFINITY],
    ] {
        assert!(matches!(
            ws.project_cut_hydrostatic(state, predictor, g, DT, SOLVE, || false),
            Err(Error::InvalidSettings)
        ));
    }
    let mut polls = 0;
    assert!(matches!(
        ws.project_cut_hydrostatic(state, predictor, TILTED.gravity, DT, SOLVE, || {
            polls += 1;
            polls > 1
        }),
        Err(Error::Cancelled)
    ));
    let result = ws
        .project_cut_hydrostatic(state, predictor, TILTED.gravity, DT, SOLVE, || false)
        .unwrap();
    TILTED.check(state.geometry(), result);
    let mut clean = Workspace::new(state, LIMIT).unwrap();
    let reference = clean
        .project_cut_mass_adjoint(state, predictor, DT, SOLVE, || false)
        .unwrap();
    let zero = ws
        .project_cut_hydrostatic(state, predictor, [0.; 3], DT, SOLVE, || false)
        .unwrap();
    assert_eq!(zero.pressure(), reference.pressure());
    for axis in AXES {
        assert_eq!(zero.velocity(axis), reference.velocity(axis));
        assert!(state.velocity(axis).iter().all(|&v| v == 0.));
    }
    assert!(state.pressure().is_none());
    assert_eq!(ws.allocated_bytes(), bytes);
}

#[test]
fn invalid_input_is_rejected_before_the_reservoir_lift() {
    let sim = model(true, 1.);
    let state = sim.state();
    let mut ws = Workspace::new(state, LIMIT).unwrap();
    let mut input = TILTED.predictor(state.geometry(), true);
    for dt in [0., -DT, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            ws.project_cut_hydrostatic(
                state,
                input.each_ref().map(Vec::as_slice),
                TILTED.gravity,
                dt,
                SOLVE,
                || false,
            ),
            Err(Error::Operator(OperatorError::InvalidTimeStep))
        ));
    }
    input[0][0] = f64::NAN;
    assert!(matches!(
        ws.project_cut_hydrostatic(
            state,
            input.each_ref().map(Vec::as_slice),
            TILTED.gravity,
            DT,
            SOLVE,
            || false,
        ),
        Err(Error::Operator(OperatorError::NonFiniteInput))
    ));
}

#[test]
fn mixed_wet_cell_is_rejected_even_with_equal_material_densities() {
    let sim = model(true, 0.5);
    let state = sim.state();
    let mut ws = Workspace::new(state, LIMIT).unwrap();
    let input = REST.predictor(state.geometry(), true);
    assert!(matches!(
        ws.project_cut_hydrostatic(
            state,
            input.each_ref().map(Vec::as_slice),
            REST.gravity,
            DT,
            SOLVE,
            || false,
        ),
        Err(Error::UnsupportedPressureBalance)
    ));
}

#[test]
fn reservoir_and_potential_work_recover_the_dynamic_impulse() {
    let sim = model(true, 1.);
    let state = sim.state();
    let mut solver = Workspace::new(state, LIMIT).unwrap();
    let star = TILTED.predictor(state.geometry(), true);
    let result = solver
        .project_cut_hydrostatic(
            state,
            star.each_ref().map(Vec::as_slice),
            TILTED.gravity,
            DT,
            SOLVE,
            || false,
        )
        .unwrap();
    let u = AXES.map(|axis| result.velocity(axis));
    let audit = state
        .cut_hydrostatic_work_for(result.pressure(), u, TILTED.gravity)
        .unwrap();
    let watts = |a: [f64; 3]| a.into_iter().sum::<f64>();
    let flow = TILTED.through * H[1] * H[2];
    // The only through-flow row is uncut. It traverses all interior
    // velocities and both free half masses. The end pressures differ by
    // 3 Pa, of which 1 Pa is the hydrostatic rise along the row.
    for (actual, expected) in [
        (audit.pressure.free_power_w, -3. * flow),
        (audit.pressure.boundary_power_w, -3. * flow),
        (audit.pressure.divergence_power_w, 0.),
        (audit.gravity_power_w, flow),
        (audit.potential_flux_power_w, flow),
        (audit.dynamic_power_w, -2. * flow),
    ] {
        assert!(
            (watts(actual) - expected).abs() < 1e-12,
            "{actual:?} vs {expected}"
        );
    }
    let load = state
        .cut_pressure_balance_for(result.pressure())
        .unwrap()
        .total;
    let outer = -3. * (H[1] * H[2]) * (N * N) as f64;
    let body = load.cell_n[0] + audit.reaction_correction_n[0];
    assert!((outer - body - audit.pressure.free_force_n[0]).abs() < 1e-12);
}

#[test]
fn work_on_a_single_partial_mass_exposes_the_potential_discrepancy() {
    let sim = model(false, 1.);
    let s = sim.state();
    let grid = s.geometry();
    let p = vec![0.; grid.cell_len()];
    let mut u = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    let speed = -0.375;
    u[0][grid.face_index(Axis::X, [2, 3, 3]).unwrap()] = speed;
    let gravity = [0.25, -1.25, 0.625];
    let work = s
        .cut_hydrostatic_work_for(&p, u.each_ref().map(Vec::as_slice), gravity)
        .unwrap();
    // The aperture is fully open but the cells are 1 and 1/4 wet.
    // The inertial volume is 5/8 of the volume swept by unit displacement h.
    let potential = H.iter().product::<f64>() * RHO * gravity[0] * speed;
    let difference = 3. * potential / 8.;
    assert_eq!(work.gravity_power_w, [5. * potential / 8., 0., 0.]);
    assert_eq!(work.potential_flux_power_w, [potential, 0., 0.]);
    assert_eq!(work.dynamic_power_w, [potential, 0., 0.]);
    assert_eq!(work.pressure.free_power_w, [difference, 0., 0.]);
    assert_eq!(work.pressure.defect_power_w, [difference, 0., 0.]);
    assert_eq!(work.pressure.abs_defect_power_w, [difference.abs(), 0., 0.]);
    assert_eq!(work.gravity_force_n[2], 0.);
    assert_eq!(work.reaction_correction_n[2], 0.);
}
