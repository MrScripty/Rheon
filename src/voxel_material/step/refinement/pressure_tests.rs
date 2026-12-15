//! Check the interface pressure impulse directly from the accepted fields.
mod subface;
use super::{
    Axis, CutCellGeometry, Error, GridGeometry, RefinedCutCells, RefinedStepReport, Simulation,
    Stage, State,
};
use crate::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};

const LIMIT: usize = 64 << 20;
const RHO: f64 = 2.75;
const DT: f64 = 1. / 512.;
const G: [f64; 3] = [1., -0.5, 0.25];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    Periodic,
    ViscousPeriodic,
    PressureChannel,
    Hydrostatic,
    Rest,
    Full,
}

// Unequal spacings and an asymmetric body distinguish the different
// weights of the gauge constraint and the physical RMS.
fn scene(case: Setup, backend: PressureBackend) -> RefinedCutCells {
    scaled_scene(case, backend, [1.; 3])
}

fn scaled_scene(case: Setup, backend: PressureBackend, lengths: [f64; 3]) -> RefinedCutCells {
    let n = match case {
        Setup::PressureChannel | Setup::ViscousPeriodic => [8, 12, 16],
        Setup::Full => [8; 3],
        _ => [10, 12, 16],
    };
    let grid = GridGeometry::new(
        n,
        std::array::from_fn(|d| lengths[d] / n[d] as f64),
        [0.; 3],
    )
    .unwrap();
    let mut vertices = Vec::new();
    for axis in 0..3 {
        for side in [-1., 1.] {
            let mut p = [0.5; 3];
            p[axis] += side * if axis == 2 && side > 0. { 0.17 } else { 0.145 };
            vertices.push(std::array::from_fn(|d| p[d] * lengths[d]));
        }
    }
    let triangles = vec![
        [0, 4, 2],
        [0, 2, 5],
        [0, 3, 4],
        [0, 5, 3],
        [1, 2, 4],
        [1, 5, 2],
        [1, 4, 3],
        [1, 3, 5],
    ];
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let mu = if case == Setup::ViscousPeriodic {
        0.001
    } else {
        0.
    };
    let fluid = MaterialProperties::new(RHO, mu).unwrap();
    let mut faces = OpenBoundaries::default();
    let mut periodic = [case != Setup::Hydrostatic; 3];
    let mut scheme = MomentumTransport::Incremental;
    if case == Setup::PressureChannel {
        periodic[0] = false;
        scheme = MomentumTransport::Centered;
        faces.0[0] = [1.25, -0.75].map(|pressure_pa| {
            Some(OpenFace::Pressure {
                pressure_pa,
                inflow: Inflow {
                    liquid_fraction: 1.,
                    temperature_kelvin: 300.,
                },
            })
        });
    }
    let mut parent = Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: if case == Setup::Rest { [0.; 3] } else { G },
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: periodic,
            open_boundaries: faces,
            momentum_transport: scheme,
            ..Default::default()
        },
        backend,
        &cut,
    )
    .unwrap();
    if backend.is_cuda() {
        parent.enable_cuda_bulk(LIMIT).unwrap();
    }
    let flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
    let expected = match case {
        Setup::PressureChannel | Setup::ViscousPeriodic => [false, true, true],
        Setup::Full => [false; 3],
        _ => [true; 3],
    };
    assert_eq!(flow.fine().refinement_axes(), expected);
    flow
}

struct Tile {
    normal: usize,
    area: f64,
    width: f64,
    sign: f64,
    covered: f64,
    exterior: f64,
    exterior_cell: [usize; 3],
    fine_faces: [usize; 4],
    fine_pressures: [f64; 4],
    fine: f64,
    fine_speed: f64,
    fine_power_per_area: f64,
    u: f64,
    gravity: f64,
}

fn pressure(state: &State, cell: [usize; 3]) -> f64 {
    state.pressure().unwrap()[state.geometry().cell_index(cell).unwrap()]
}

// Walk planes using the published region and the two grid geometries.
fn tiles(flow: &RefinedCutCells) -> Vec<Tile> {
    let outer = flow.coarse();
    let inner = flow.fine();
    let low = flow.block().lower();
    let high = flow.block().upper();
    let h = outer.geometry().spacing();
    let mut result = Vec::new();
    for axis in Axis::ALL {
        let d = axis.index();
        if low[d] == 0 {
            continue;
        }
        let t = (d + 1) % 3;
        let b = (d + 2) % 3;
        for upper in [false, true] {
            for j in low[b]..high[b] {
                for i in low[t]..high[t] {
                    let mut p = [0; 3];
                    p[t] = i;
                    p[b] = j;
                    p[d] = if upper { high[d] } else { low[d] };
                    let index = outer.geometry().face_index(axis, p).unwrap();
                    let mut covered = p;
                    let mut exterior = p;
                    if upper {
                        covered[d] -= 1;
                    } else {
                        exterior[d] -= 1;
                    }
                    let mut mean = 0.;
                    let mut fine_speed = 0.;
                    let mut fine_power_per_area = 0.;
                    let mut fine_faces = [0; 4];
                    let mut fine_pressures = [0.; 4];
                    for row in 0..2 {
                        for column in 0..2 {
                            let mut q = [0; 3];
                            q[d] = if upper {
                                inner.geometry().counts()[d] - 1
                            } else {
                                0
                            };
                            q[t] = 2 * (i - low[t]) + column;
                            q[b] = 2 * (j - low[b]) + row;
                            let sample = pressure(inner, q);
                            q[d] += usize::from(upper);
                            let index = inner.geometry().face_index(axis, q).unwrap();
                            fine_faces[2 * row + column] = index;
                            fine_pressures[2 * row + column] = sample;
                            let normal = inner.velocity(axis)[index];
                            mean += 0.25 * sample;
                            fine_speed += 0.25 * normal;
                            fine_power_per_area += 0.25 * sample * normal;
                        }
                    }
                    result.push(Tile {
                        normal: d,
                        area: h[t] * h[b],
                        width: h[d],
                        sign: if upper { 1. } else { -1. },
                        covered: pressure(outer, covered),
                        exterior: pressure(outer, exterior),
                        exterior_cell: exterior,
                        fine_faces,
                        fine_pressures,
                        fine: mean,
                        fine_speed,
                        fine_power_per_area,
                        u: outer.velocity(axis)[index],
                        gravity: flow.parent.config.gravity[d],
                    });
                }
            }
        }
    }
    result
}

fn audit(flow: &RefinedCutCells, r: &RefinedStepReport, control: Option<&RefinedCutCells>) -> f64 {
    let samples = tiles(flow);
    let reference = control.map(tiles);
    let dt = r.fine.dt;
    let mismatch = |t: &Tile| t.fine - (0.75 * t.covered + 0.25 * t.exterior);
    let gauge = if flow.fine().open_boundaries().is_empty() {
        let weight = |t: &Tile| t.area / t.width;
        -samples.iter().map(|t| weight(t) * mismatch(t)).sum::<f64>()
            / samples.iter().map(weight).sum::<f64>()
    } else {
        0.
    };
    let mut maximum = 0_f64;
    let mut applied = 0_f64;
    let mut square = 0.;
    let mut area = 0.;
    let mut impulse = [0.; 3];
    let mut desired = [0.; 3];
    let mut received = [0.; 3];
    let mut work = 0.;
    let mut uniform_work = 0.;
    for (i, t) in samples.into_iter().enumerate() {
        let scale = t.sign * dt / (RHO * t.width);
        // Remove the coarse pressure impulse using the total interval
        // pressure. At rest the only other impulse comes from gravity.
        // Later, an uncorrected twin isolates the same transport history.
        let without_pressure = |a: &Tile| a.u - scale * (a.covered - a.exterior);
        let predictor = if r.fine.generation == 1 {
            dt * t.gravity
        } else if let Some(base) = &reference {
            without_pressure(&base[i])
        } else {
            assert_eq!(r.pressure_passes, 0);
            without_pressure(&t)
        };
        applied = applied.max((without_pressure(&t) - predictor).abs());
        // The four fine half cells and the coarse exterior half cell
        // together have 3/4 of a full coarse dual mass.
        let residual = predictor + scale * (t.fine + gauge - t.exterior) / 0.75 - t.u;
        // Integrate the pressure jump on the four actual fine faces
        // before subtracting the pressure impulse already delivered.
        let scale = t.sign * dt * t.area;
        let delivered = 0.75 * RHO * t.width * t.area * (t.u - predictor);
        desired[t.normal] += scale * (t.fine + gauge - t.exterior);
        received[t.normal] += delivered;
        let delta = scale * (t.fine + gauge - t.exterior) - delivered;
        impulse[t.normal] += delta;
        work += scale * (t.fine_power_per_area + (gauge - t.exterior) * t.fine_speed)
            - delivered * t.fine_speed;
        uniform_work += delta * t.fine_speed;
        maximum = maximum.max(residual.abs());
        square += residual * residual * t.area;
        area += t.area;
    }
    let rms = (square / area).sqrt();
    let actual = r.pressure_residual_rms_m_s.unwrap();
    let peak = r.pressure_residual_max_m_s.unwrap();
    let measured = r.pressure_impulse_residual_ns.unwrap();
    let normal = r.normal_pressure.unwrap();
    for d in 0..3 {
        assert!((normal.target_ns[d] - desired[d]).abs() < 2e-15);
        assert!((normal.applied_ns[d] - received[d]).abs() < 2e-15);
    }
    assert!((normal.residual_work_j - uniform_work).abs() < 2e-17);
    for (actual, expected) in measured.into_iter().zip(impulse) {
        assert!(
            (actual - expected).abs() < 2e-15,
            "{measured:?} vs {impulse:?}"
        );
    }
    let reported_work = r.pressure_work_residual_j.unwrap();
    // The subface audit independently checks this delivered portion.
    if let Some(s) = &r.subface_pressure {
        work -= s.applied_work_j;
    }
    assert!(
        (reported_work - work).abs() < 2e-17,
        "{reported_work} vs {work}"
    );
    // This flow distinguishes the integral of p u from the product
    // of the two face means.
    assert!(
        (work - uniform_work).abs() > 1e-16,
        "{work} vs {uniform_work}"
    );
    assert!((actual - rms).abs() < 2e-14, "rms {actual} expected {rms}");
    assert!(
        (peak - maximum).abs() < 2e-14,
        "peak {peak} expected {maximum}"
    );
    if r.pressure_passes == 0 {
        assert!(applied < 2e-14, "{applied}");
    } else {
        assert!(applied > 1e-10, "{applied}");
    }
    rms
}

#[test]
fn reported_residual_matches_the_pressure_impulse_and_decreases_with_passes() {
    for case in [Setup::Periodic, Setup::PressureChannel] {
        let mut baseline = scene(case, PressureBackend::Multigrid);
        baseline.enable_two_way();
        let a = baseline.step(DT, |_| false).unwrap();
        assert_eq!(a.pressure_passes, 0);
        let before = audit(&baseline, &a, None);
        assert!(before > 1e-8);
        let mut corrected = scene(case, PressureBackend::Multigrid);
        corrected.enable_two_way_with_pressure_passes(2, 2, 2);
        let b = corrected.step(DT, |_| false).unwrap();
        assert_eq!((b.startup_passes, b.pressure_passes), (2, 2));
        assert_eq!(b.fine.dt, a.fine.dt);
        let after = audit(&corrected, &b, None);
        assert!(after < 0.05 * before, "{before} -> {after}");
    }
}

#[test]
fn incremental_pressure_uses_the_same_interval_history_with_or_without_passes() {
    let mut control = scene(Setup::Periodic, PressureBackend::Multigrid);
    let mut corrected = scene(Setup::Periodic, PressureBackend::Multigrid);
    for f in [&mut control, &mut corrected] {
        f.enable_two_way();
        f.step(DT, |_| false).unwrap();
    }
    compare(&control, &corrected, 0.);
    let a = control.step(DT, |_| false).unwrap();
    let before = audit(&control, &a, None);
    assert!(before > 1e-9);
    corrected.enable_two_way_with_pressure_passes(2, 2, 2);
    let b = corrected.step(DT, |_| false).unwrap();
    assert_eq!(
        (b.startup_passes, b.refresh_passes, b.pressure_passes),
        (0, 0, 2)
    );
    assert_eq!(a.fine.dt, b.fine.dt);
    let after = audit(&corrected, &b, Some(&control));
    assert!(after < 0.05 * before, "{before} -> {after}");
}

#[test]
fn hydrostatic_head_has_no_interface_correction() {
    let mut flow = scene(Setup::Hydrostatic, PressureBackend::Multigrid);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    for dt in [DT, DT / 2.] {
        let r = flow.step(dt, |_| false).unwrap();
        assert_eq!(r.pressure_passes, 2);
        assert!(r.pressure_residual_max_m_s.unwrap() < 1e-10);
        assert!(
            r.pressure_impulse_residual_ns
                .unwrap()
                .into_iter()
                .all(|v| v.abs() < 1e-10)
        );
        assert!(r.pressure_work_residual_j.unwrap().abs() < 1e-18);
        for state in [flow.coarse(), flow.fine()] {
            for axis in Axis::ALL {
                assert!(state.velocity(axis).iter().all(|u| u.abs() < 1e-10));
            }
            let grid = state.geometry();
            let [nx, ny, _] = grid.counts();
            let p = state.pressure().unwrap();
            for (i, &value) in p.iter().enumerate() {
                if state.cut_cell_geometry().unwrap().fluid_volumes()[i] == 0. {
                    continue;
                }
                let xyz = [i % nx, (i / nx) % ny, i / (nx * ny)];
                let head = (0..3)
                    .map(|d| RHO * G[d] * grid.spacing()[d] * xyz[d] as f64)
                    .sum::<f64>();
                assert!((value - p[0] - head).abs() < 1e-8, "{xyz:?} {value} {head}");
            }
        }
    }
}

#[test]
fn pressure_passes_run_at_rest_and_skip_full_domain_coverage() {
    let mut flow = scene(Setup::Rest, PressureBackend::Multigrid);
    flow.enable_two_way_with_pressure_passes(2, 2, 3);
    let r = flow.step(DT, |_| false).unwrap();
    assert_eq!(
        (r.startup_passes, r.refresh_passes, r.pressure_passes),
        (0, 0, 3)
    );
    assert_eq!(r.pressure_residual_max_m_s, Some(0.));
    assert_eq!(r.pressure_residual_rms_m_s, Some(0.));
    assert_eq!(r.pressure_impulse_residual_ns, Some([0.; 3]));
    let mean = r.normal_pressure.unwrap();
    assert_eq!(mean.target_ns, [0.; 3]);
    assert_eq!(mean.applied_ns, [0.; 3]);
    assert_eq!(mean.residual_work_j, 0.);
    assert_eq!(r.pressure_work_residual_j, Some(0.));
    let mut full = scene(Setup::Full, PressureBackend::Multigrid);
    full.enable_two_way_with_pressure_passes(2, 2, 3);
    let r = full.step(DT, |_| false).unwrap();
    assert_eq!(r.pressure_passes, 0);
    assert_eq!(r.pressure_residual_max_m_s, None);
    assert_eq!(r.pressure_residual_rms_m_s, None);
    assert_eq!(r.pressure_impulse_residual_ns, None);
    assert!(r.normal_pressure.is_none());
    assert_eq!(r.pressure_work_residual_j, None);
}

fn compare(a: &RefinedCutCells, b: &RefinedCutCells, tolerance: f64) {
    let close = |x: &[f64], y: &[f64]| {
        assert_eq!(x.len(), y.len());
        assert!(x.iter().zip(y).all(|(a, b)| (a - b).abs() <= tolerance));
    };
    for (x, y) in [(a.coarse(), b.coarse()), (a.fine(), b.fine())] {
        assert_eq!(x.generation(), y.generation());
        assert_eq!(x.time(), y.time());
        close(x.pressure().unwrap(), y.pressure().unwrap());
        for axis in Axis::ALL {
            close(x.velocity(axis), y.velocity(axis));
        }
    }
    let x = a.last_report().unwrap();
    let y = b.last_report().unwrap();
    close(
        &x.pressure_impulse_residual_ns.unwrap(),
        &y.pressure_impulse_residual_ns.unwrap(),
    );
    close(
        &[x.pressure_work_residual_j.unwrap()],
        &[y.pressure_work_residual_j.unwrap()],
    );
    close(
        &[
            x.pressure_residual_max_m_s.unwrap(),
            x.pressure_residual_rms_m_s.unwrap(),
        ],
        &[
            y.pressure_residual_max_m_s.unwrap(),
            y.pressure_residual_rms_m_s.unwrap(),
        ],
    );
}

#[test]
fn cancelled_pressure_passes_leave_the_previous_solution_and_report_intact() {
    let mut a = scene(Setup::Periodic, PressureBackend::Multigrid);
    let mut b = scene(Setup::Periodic, PressureBackend::Multigrid);
    for f in [&mut a, &mut b] {
        f.enable_two_way_with_pressure_passes(1, 1, 2);
        f.step(DT, |_| false).unwrap();
    }
    assert!(matches!(
        a.step(0.75 * DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    compare(&a, &b, 0.);
    for f in [&mut a, &mut b] {
        let r = f.step(DT / 2., |_| false).unwrap();
        assert_eq!(
            (r.startup_passes, r.refresh_passes, r.pressure_passes),
            (0, 1, 2)
        );
    }
    compare(&a, &b, 0.);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn corrected_pressure_matches_cuda() {
    let mut cpu = scene(Setup::Periodic, PressureBackend::Multigrid);
    let mut gpu = scene(Setup::Periodic, PressureBackend::CudaMultigrid);
    for f in [&mut cpu, &mut gpu] {
        f.enable_two_way_with_pressure_passes(2, 2, 2);
        let r = f.step(DT, |_| false).unwrap();
        audit(f, &r, None);
    }
    compare(&cpu, &gpu, 1e-8);
    for f in [&mut cpu, &mut gpu] {
        f.step(DT / 2., |_| false).unwrap();
    }
    compare(&cpu, &gpu, 1e-8);
}
