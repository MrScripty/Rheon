//! Pressure work on an anisotropic grid with independently known cut volumes.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, OperatorError,
    PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, OpenBoundaries, OpenFace, PressureBackend,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics as Physics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState as State,
    },
};

const LIMIT: usize = 32 << 20;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: [f64; 3] = [0.125, 0.0625, 0.09375];
const N: usize = 8;
const PLANE: f64 = (N * N) as f64;
const EDGE: f64 = 3.25;
const INLET: f64 = 0.125;
const OUTLET: f64 = 0.25;
const EXTERNAL: f64 = 1.25;
const SEAM: f64 = -0.375;
const JUMP: [f64; 3] = [1., -0.5, 0.25];

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-12 * expected.abs().max(1.),
        "{actual:e} != {expected:e}"
    );
}

// In lattice units the prism spans [2.25, 5.5] in each direction.
fn prism(grid: &GridGeometry) -> CutCellGeometry {
    let corners = (0..8)
        .map(|i| std::array::from_fn(|d| H[d] * if i & (1 << d) == 0 { 2.25 } else { 5.5 }))
        .collect();
    let triangles = vec![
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
    ];
    let mesh = CollisionMesh::new(corners, triangles, MeshPolicy::ConvexSolid).unwrap();
    CutCellGeometry::from_convex_mesh(grid, &mesh, LIMIT).unwrap()
}

// Optional X inlet on the indicated side, pressure on the opposite end.
// Y is sealed and Z is periodic. A nonunit density catches mass/volume swaps.
fn model(inlet_side: Option<usize>, fraction: f64) -> Simulation {
    let grid = GridGeometry::new([N as u64; 3], H, [0.; 3]).unwrap();
    let cut = prism(&grid);
    let fluid = MaterialProperties::new(2., 0.001).unwrap();
    let mut open = OpenBoundaries::default();
    if let Some(side) = inlet_side {
        let inflow = Inflow {
            temperature_kelvin: 300.,
            liquid_fraction: fraction,
        };
        open.0[0][side] = Some(OpenFace::VelocityInlet {
            speed_m_s: INLET,
            inflow,
        });
        open.0[0][1 - side] = Some(OpenFace::Pressure {
            pressure_pa: EXTERNAL,
            inflow,
        });
    }
    Simulation::new_with_cut_cells(
        grid,
        MaterialPair::new(fluid, fluid),
        &vec![fraction; N.pow(3)],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        Physics {
            periodic_axes: [false, false, true],
            open_boundaries: open,
            ..Default::default()
        },
        PressureBackend::Cpu,
        &cut,
    )
    .unwrap()
}

fn pressure() -> Vec<f64> {
    (0..N.pow(3))
        .map(|i| {
            let [x, y, z] = [i % N, i / N % N, i / N / N];
            if [x, y, z].iter().all(|q| (3..=4).contains(q)) {
                return f64::NAN;
            }
            3.5 + x as f64 - 0.5 * y as f64 + 0.25 * z as f64
        })
        .collect()
}

fn velocity(grid: &GridGeometry, inlet: Option<usize>) -> [Vec<f64>; 3] {
    std::array::from_fn(|d| {
        let axis = AXES[d];
        let mut u = vec![0.; grid.face_len(axis)];
        let mut full = [3; 3];
        full[d] = 2;
        u[grid.face_index(axis, full).unwrap()] = 0.5;
        let mut partial = [3; 3];
        partial[(d + 1) % 3] = 2;
        u[grid.face_index(axis, partial).unwrap()] = 1.;
        for side in 0..2 {
            let value = match (axis, inlet) {
                (Axis::X, Some(k)) if side == k => {
                    if side == 0 {
                        INLET
                    } else {
                        -INLET
                    }
                }
                (Axis::X, Some(_)) => OUTLET,
                (Axis::Z, _) => SEAM,
                _ => continue,
            };
            for i in 0..N {
                for j in 0..N {
                    let mut q = [0; 3];
                    q[d] = side * N;
                    q[(d + 1) % 3] = i;
                    q[(d + 2) % 3] = j;
                    u[grid.face_index(axis, q).unwrap()] = value;
                }
            }
        }
        u
    })
}

// Cellwise outward volume flux, using both stored seam copies.
fn divergence_work(s: &State, p: &[f64], u: [&[f64]; 3]) -> [f64; 3] {
    let cut = s.cut_cell_geometry().unwrap();
    let grid = s.geometry();
    std::array::from_fn(|d| {
        let axis = AXES[d];
        let flux = |q| {
            let f = grid.face_index(axis, q).unwrap();
            cut.open_areas(axis)[f] * u[d][f]
        };
        let mut work = 0.;
        for (i, &value) in p.iter().enumerate() {
            if cut.fluid_volumes()[i] == 0. {
                continue;
            }
            let low = [i % N, i / N % N, i / N / N];
            let mut high = low;
            high[d] += 1;
            work += value * (flux(high) - flux(low));
        }
        work
    })
}

#[test]
fn prism_separates_blocked_wet_halves_flux_and_constrained_work() {
    let p = pressure();
    let volume = H.iter().product::<f64>();
    let wet = N.pow(3) as f64 - EDGE.powi(3);
    // Four through rows have blocked wet halves adjacent to dry cells.
    // Three interior face planes each lose the full prism cross section.
    let blocked = 4. * (0.25 + 0.5) / 2.;
    let inner = wet - blocked - PLANE;
    let flux = (N - 1) as f64 * PLANE - 3. * EDGE.powi(2);
    for inlet in [None, Some(0), Some(1)] {
        let sim = model(inlet, 1.);
        let s = sim.state();
        let field = velocity(s.geometry(), inlet);
        let u = field.each_ref().map(Vec::as_slice);
        let divergence = divergence_work(s, &p, u);
        let current = s.cut_pressure_work_for(&p, u).unwrap();
        let adjoint = s.cut_mass_adjoint_work_for(&p, u).unwrap();
        for (d, axis) in AXES.into_iter().enumerate() {
            let area = volume / H[d];
            let g = JUMP[d];
            // The seam is one active dual volume per row. A pressure
            // end has half a volume and half the usual gradient distance.
            let (end_cells, end_force, end_speed, boundary) = match (axis, inlet) {
                (Axis::Z, _) => (PLANE, PLANE * area * g * 7., SEAM, 0.),
                (Axis::X, Some(side)) => {
                    let sign = if side == 0 { 1. } else { -1. };
                    let mean = |k| 3.5 - 0.5 * 3.5 + 0.25 * 3.5 + 7. * k as f64;
                    let force = sign * area * PLANE * (mean(1 - side) - EXTERNAL);
                    let work = area * PLANE * (mean(side) * INLET - sign * EXTERNAL * OUTLET);
                    (0.5 * PLANE, force, OUTLET, work)
                }
                _ => (0., 0., 0., 0.),
            };
            for r in [&current, &adjoint] {
                close(r.free_volume_m3[d], (inner + end_cells) * volume);
                close(r.flux_volume_m3[d], (flux + end_cells) * volume);
                close(r.blocked_volume_m3[d], blocked * volume);
                close(r.constrained_volume_m3[d], (PLANE - end_cells) * volume);
                close(r.divergence_power_w[d], divergence[d]);
                close(r.boundary_power_w[d], boundary);
                close(
                    r.free_power_w[d],
                    divergence[d] + boundary + r.defect_power_w[d],
                );
            }
            close(current.free_force_n[d], end_force - g * area * inner);
            close(adjoint.free_force_n[d], end_force - g * area * flux);
            // The two moving interior faces have open fractions 1 and
            // 1/4 but wet dual fractions 5/8 and (7/16 + 1/4)/2.
            // Their defects have opposite signs, testing both reductions.
            let ends = end_force * end_speed;
            close(
                current.free_power_w[d],
                ends - g * area * (0.5 * 5. / 8. + 11. / 32.),
            );
            close(adjoint.free_power_w[d], ends - g * area * (0.5 + 0.25));
            close(current.defect_power_w[d], g * area * 3. / 32.);
            close(current.abs_defect_power_w[d], g.abs() * area * 9. / 32.);
            close(adjoint.defect_power_w[d], 0.);
            close(adjoint.abs_defect_power_w[d], 0.);
        }
    }
}

#[test]
fn opposing_face_defects_survive_large_external_power() {
    let flow = model(Some(0), 1.);
    let s = flow.state();
    let mut p = pressure();
    let field = velocity(s.geometry(), Some(0));
    let u = field.each_ref().map(Vec::as_slice);
    // All pressure differences remain exactly representable. Leave the
    // outlet reservoir fixed so that the total X power loses small terms.
    for value in &mut p {
        *value += 2_f64.powi(46);
    }
    let w = s.cut_pressure_work_for(&p, u).unwrap();
    let area = H[1] * H[2];
    let defect = area * 3. / 32.;
    assert!(w.free_power_w[0].next_up() - w.free_power_w[0] > defect);
    close(w.defect_power_w[0], defect);
    close(w.abs_defect_power_w[0], area * 9. / 32.);
}

#[test]
fn accepted_pressure_force_matches_the_fluid_impulse_without_changing_the_state() {
    let mut sim = model(Some(1), 0.);
    let (step, audit) = sim.step_with_open_momentum(0.0005, |_| false).unwrap();
    let s = sim.state();
    let bytes = sim.allocated_bytes();
    let p = s.pressure().unwrap().to_vec();
    let saved = AXES.map(|axis| s.velocity(axis).to_vec());
    let u = saved.each_ref().map(Vec::as_slice);
    let current = s.cut_pressure_work_for(&p, u).unwrap();
    let adjoint = s.cut_mass_adjoint_work_for(&p, u).unwrap();
    for (d, axis) in AXES.into_iter().enumerate() {
        let exterior = audit.pressure_ns[d].iter().sum::<f64>();
        let fluid = exterior - audit.solid_pressure_ns[d] + audit.pressure_discretization_ns[d];
        close(step.dt * current.free_force_n[d], fluid);
        close(
            current.free_power_w[d],
            adjoint.free_power_w[d] + current.defect_power_w[d],
        );
        close(
            adjoint.free_power_w[d],
            current.divergence_power_w[d] + current.boundary_power_w[d],
        );
        assert_eq!(s.velocity(axis), saved[d]);
    }
    assert_eq!(s.pressure().unwrap(), p);
    assert_eq!(s.generation(), step.generation);
    assert_eq!(s.time(), step.time);
    assert_eq!(sim.allocated_bytes(), bytes);
}

fn rejects(s: &State, p: &[f64], u: [&[f64]; 3], expected: Error) {
    assert_eq!(s.cut_pressure_work_for(p, u).unwrap_err(), expected);
    assert_eq!(s.cut_mass_adjoint_work_for(p, u).unwrap_err(), expected);
}

#[test]
fn pressure_and_velocity_validation_reports_the_violated_constraint() {
    let flow = model(Some(1), 1.);
    let s = flow.state();
    let grid = s.geometry();
    let p = pressure();
    let velocity = velocity(grid, Some(1));
    let u = velocity.each_ref().map(Vec::as_slice);
    let reference = s.cut_pressure_work_for(&p, u).unwrap();
    let mut changed = p.clone();
    assert!(changed.iter().any(|value| value.is_nan()));
    for value in changed.iter_mut().filter(|v| v.is_nan()) {
        *value = 123.;
    }
    assert_eq!(reference, s.cut_pressure_work_for(&changed, u).unwrap());
    rejects(s, &p[1..], u, Error::GeometryMismatch);
    changed[0] = f64::INFINITY;
    rejects(s, &changed, u, Error::ArithmeticFailure);
    let mut short = u;
    short[1] = &u[1][1..];
    rejects(s, &p, short, Error::Operator(OperatorError::LengthMismatch));

    let altered = |d: usize, index, value, expected| {
        let mut field = velocity.clone();
        field[d][index] = value;
        rejects(
            s,
            &p,
            field.each_ref().map(Vec::as_slice),
            Error::Operator(expected),
        );
    };
    let outlet = grid.face_index(Axis::X, [0, 1, 2]).unwrap();
    altered(0, outlet, f64::NAN, OperatorError::NonFiniteInput);
    let index = grid.face_index(Axis::X, [N, 3, 2]).unwrap();
    altered(
        0,
        index,
        INLET,
        OperatorError::InvalidPrescribedFaceVelocity {
            axis: Axis::X,
            index,
        },
    );
    let index = grid.face_index(Axis::Z, [1, 2, N]).unwrap();
    altered(
        2,
        index,
        0.,
        OperatorError::MismatchedPeriodicVelocity {
            axis: Axis::Z,
            index,
        },
    );
    // The interior face lies between a partially wet and a dry cell.
    for q in [[3, 3, 3], [3, 0, 3]] {
        let index = grid.face_index(Axis::Y, q).unwrap();
        altered(
            1,
            index,
            0.25,
            OperatorError::NonZeroWallVelocity {
                axis: Axis::Y,
                index,
            },
        );
    }
    assert_eq!(reference, s.cut_pressure_work_for(&p, u).unwrap());
}

#[test]
fn pressure_work_requires_a_pure_cut_domain() {
    let mixed = model(None, 0.5);
    let s = mixed.state();
    let grid = s.geometry();
    let p = vec![1.; grid.cell_len()];
    let u = AXES.map(|a| s.velocity(a));
    rejects(s, &p, u, Error::UnsupportedPressureBalance);
    let plain = State::new(grid.clone(), s.materials(), &p, LIMIT).unwrap();
    rejects(&plain, &p, u, Error::GeometryMismatch);
}
