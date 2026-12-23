//! Compare two identical first steps, changing only the incoming k and ω.
//! The frozen sources and diffusion cancel, isolating the advective donor.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, NoSlipWalls, OpenBoundaries, OpenFace,
        OpenSstSimulation as Flow, SstBoundaries, SstInflow, SstProduction, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation,
        VoxelMaterialStage as Stage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: [usize; 3] = [4, 5, 6];
const CELLS: usize = N[0] * N[1] * N[2];
const H: [f64; 3] = [0.125, 0.0625, 0.25];
const DT: f64 = 0.002;
const LIMIT: usize = 8 << 20;
const BASE: SstInflow = SstInflow { k: 0.09, omega: 1. };

// With two pressure planes, the direction varies across each plane.
// With one velocity inlet all moving tiles point into the domain.
fn speed(entry: Option<bool>, j: usize, k: usize) -> f64 {
    let magnitude = (3 * j + 2 * k) as f64 / 32.;
    if entry.unwrap_or(j % 2 == 1) {
        -magnitude
    } else {
        magnitude
    }
}

fn data(high: bool, j: usize, k: usize) -> SstInflow {
    SstInflow {
        k: (usize::from(high) * 40 + j * 6 + k) as f64 * 0.001,
        omega: if high { 2. } else { 4. } + 0.05 * (j + k * k) as f64,
    }
}

fn flow(d: usize, entry: Option<bool>, limit: usize) -> Flow {
    let (a, b) = ((d + 1) % 3, (d + 2) % 3);
    // Choose ν so the molecular wall ω = 800ν/(Δy/2)² equals BASE.omega.
    // Thus grad ω and the cross term vanish. With this k and wall distance
    // sqrt(k)/(0.09 ω y) > 5 throughout, so F1 saturates to one.
    let fluid = MaterialProperties::new(1., (0.5 * H[a]).powi(2) / 800.).unwrap();
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[d] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    }); 2];
    if let Some(high) = entry {
        open.0[d][usize::from(high)] = Some(OpenFace::VelocityInlet {
            speed_m_s: 0.25,
            inflow,
        });
    }
    let mut walls = NoSlipWalls::default();
    walls.0[a] = [true; 2];
    let mut periodic = [false; 3];
    periodic[b] = true;
    let sim = VoxelMaterialSimulation::new_with_physics(
        GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap(),
        MaterialPair::new(fluid, fluid),
        &[0.; CELLS],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: limit,
            gravity: [0.; 3],
        },
        VoxelMaterialPhysics {
            open_boundaries: open,
            no_slip_walls: walls,
            periodic_axes: periodic,
            ..Default::default()
        },
    )
    .unwrap();
    let mut reservoirs = SstBoundaries::default();
    reservoirs.0[d] = [Some(BASE); 2];
    let mut sim = Flow::new(
        sim,
        &[BASE.k; CELLS],
        &[BASE.omega; CELLS],
        reservoirs,
        SstProduction::StrainWork,
    )
    .unwrap();
    let velocity = |axis, p: [usize; 3]| {
        if axis == AXES[d] {
            speed(entry, p[a], p[b])
        } else {
            0.
        }
    };
    if let Some(high) = entry {
        sim.initialize_profiled_inlet(AXES[d], high, velocity, |_, _| 0.)
            .unwrap();
    } else {
        sim.initialize_velocity(velocity).unwrap();
    }
    sim
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-14,
        "{actual:e} vs {expected:e}"
    );
}

#[test]
fn both_openings_select_by_tile_and_flow_direction_on_each_axis() {
    for (d, axis) in AXES.into_iter().enumerate() {
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        for entry in [Some(false), Some(true), None] {
            let mut uniform = flow(d, entry, LIMIT);
            let mut sim = flow(d, entry, LIMIT);
            for high in [false, true] {
                let mut seen = vec![false; N[a] * N[b]];
                sim.set_inflow_profile(axis, high, |p| {
                    assert_eq!(p[d], usize::from(high) * N[d]);
                    assert!(p[a] < N[a] && p[b] < N[b]);
                    let tile = &mut seen[p[a] * N[b] + p[b]];
                    assert!(!*tile);
                    *tile = true;
                    data(high, p[a], p[b])
                })
                .unwrap();
                assert!(seen.into_iter().all(|v| v));
            }
            for run in [&mut uniform, &mut sim] {
                assert_eq!(run.step(DT, |_| false).unwrap().dt, DT);
            }
            for component in AXES {
                assert_eq!(
                    sim.state().velocity(component),
                    uniform.state().velocity(component)
                );
            }
            let r = sim.report().unwrap();
            let mut imported = [0.; 2];
            let mut volume = 0.;
            for j in 0..N[a] {
                for k in 0..N[b] {
                    let u = speed(entry, j, k);
                    let donor = data(u < 0., j, k);
                    let sweep = DT * u.abs() / H[d];
                    volume += sweep;
                    imported[0] += sweep * donor.k;
                    imported[1] += sweep * donor.omega;
                    for x in 0..N[d] {
                        let mut p = [0; 3];
                        p[d] = x;
                        p[a] = j;
                        p[b] = k;
                        let i = sim.state().geometry().cell_index(p).unwrap();
                        let fraction = if x == usize::from(u < 0.) * (N[d] - 1) {
                            sweep
                        } else {
                            0.
                        };
                        // Only the entering cell sees the changed donor. The
                        // implicitly treated sinks divide the resulting change.
                        close(
                            sim.fields().0[i] - uniform.fields().0[i],
                            fraction * (donor.k - BASE.k) / (1. + DT * 0.09),
                        );
                        close(
                            sim.fields().1[i] - uniform.fields().1[i],
                            fraction * (donor.omega - BASE.omega) / (1. + DT * 0.075),
                        );
                    }
                }
            }
            for (budget, incoming, old) in [
                (r.k, imported[0], BASE.k),
                (r.omega, imported[1], BASE.omega),
            ] {
                close(budget.inflow, incoming / CELLS as f64);
                close(budget.outflow, volume * old / CELLS as f64);
                close(budget.defect, 0.);
            }
        }
    }
}

#[test]
fn invalid_profile_is_atomic_and_storage_is_charged_before_sampling() {
    let mut sim = flow(0, None, LIMIT);
    let initial = sim.allocated_bytes();
    let invalid = Err(Error::InvalidSettings);
    for axis in [Axis::Y, Axis::Z] {
        assert_eq!(sim.set_inflow_profile(axis, false, |_| BASE), invalid);
    }
    for bad in [
        SstInflow { k: -1., ..BASE },
        SstInflow {
            k: f64::from_bits(1),
            ..BASE
        },
        SstInflow {
            k: f64::NAN,
            ..BASE
        },
        SstInflow { omega: 0., ..BASE },
        SstInflow {
            omega: f64::INFINITY,
            ..BASE
        },
    ] {
        assert_eq!(
            sim.set_inflow_profile(Axis::X, true, |p| {
                if p[1] == N[1] - 1 && p[2] == N[2] - 1 {
                    bad
                } else {
                    BASE
                }
            }),
            invalid
        );
        assert_eq!(sim.allocated_bytes(), initial);
    }
    sim.set_inflow_profile(Axis::X, true, |_| BASE).unwrap();
    let required = sim.allocated_bytes();
    assert!(required >= initial + N[1] * N[2] * size_of::<SstInflow>());
    let mut short = flow(0, None, required - 1);
    assert_eq!(
        short.set_inflow_profile(Axis::X, true, |_| panic!("over budget")),
        Err(Error::BufferLimit {
            required,
            limit: required - 1
        })
    );
    assert_eq!(short.allocated_bytes(), initial);
    flow(0, None, required)
        .set_inflow_profile(Axis::X, true, |_| BASE)
        .unwrap();
    assert_eq!(
        sim.set_inflow_profile(Axis::X, true, |_| data(true, 1, 2)),
        invalid
    );
    assert_eq!(sim.allocated_bytes(), required);
    let mut uniform = flow(0, None, LIMIT);
    for _ in 0..3 {
        sim.step(DT, |_| false).unwrap();
        uniform.step(DT, |_| false).unwrap();
        assert_eq!(sim.report(), uniform.report());
        assert_eq!(sim.fields(), uniform.fields());
    }
    assert_eq!(sim.set_inflow_profile(Axis::X, false, |_| BASE), invalid);
}

#[test]
fn cancelled_step_preserves_nonuniform_reservoir_for_retry() {
    let start = || {
        let mut sim = flow(0, Some(false), LIMIT);
        sim.set_inflow_profile(Axis::X, false, |p| data(false, p[1], p[2]))
            .unwrap();
        sim.step(DT, |_| false).unwrap();
        sim
    };
    let mut sim = start();
    let mut control = start();
    assert!(matches!(
        sim.step(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(sim.report(), control.report());
    assert_eq!(sim.fields(), control.fields());
    let first = sim.report().unwrap();
    sim.step(DT, |_| false).unwrap();
    control.step(DT, |_| false).unwrap();
    assert_eq!(sim.report(), control.report());
    assert_eq!(sim.fields(), control.fields());
    let retry = sim.report().unwrap();
    close(retry.k.inflow, first.k.inflow);
    close(retry.omega.inflow, first.omega.inflow);
}
