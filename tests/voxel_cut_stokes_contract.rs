//! Sealed Stokes evolution on an anisotropic grid. The rectangular part has
//! both partial cuts and aligned walls. Integrate its sections directly so
//! the inertia and conservation checks do not use solver-generated weights.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureError,
    PressureSettings,
    voxel_material::{
        CutStokesReport, CutStokesSimulation as Stokes, MaterialPair, MaterialProperties,
        NoSlipWalls, PressureBackend as Backend, VoxelMaterialConfig as Config,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use std::array;

type Point = [usize; 3];
type Fields = [Vec<f64>; 3];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: Point = [12, 13, 14];
const H: [f64; 3] = [0.125, 0.0625, 0.09375];
const LOW: [f64; 3] = [4.25, 5., 5.5];
const HIGH: [f64; 3] = [7., 8.375, 9.];
const RHO: f64 = 2.5;
const MU: f64 = 0.002;
const DT: f64 = 1. / 128.;
const CONFIG: Config = Config {
    pressure: PressureSettings {
        relative_residual: 2e-13,
        absolute_residual: 1e-14,
        divergence_limit: 1e-8,
        max_iterations: 2000,
    },
    gravity: [0.25, -0.75, 0.125],
    memory_limit: 32 << 20,
};

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-12 * expected.abs().max(1.),
        "{actual:e} vs {expected:e}"
    );
}

fn fluid() -> MaterialProperties {
    MaterialProperties::new(RHO, MU).unwrap()
}

fn geometry() -> CutCellGeometry {
    let origin = [-0.5, 0.75, -1.75];
    let grid = GridGeometry::new(N.map(|n| n as u64), H, origin).unwrap();
    let vertices = (0..8)
        .map(|i| {
            array::from_fn(|d| {
                let wall = if i & (1 << d) == 0 { LOW[d] } else { HIGH[d] };
                origin[d] + H[d] * wall
            })
        })
        .collect();
    let mesh = CollisionMesh::new(
        vertices,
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
    CutCellGeometry::from_convex_mesh(&grid, &mesh, CONFIG.memory_limit).unwrap()
}

fn point(i: usize, [nx, ny, _]: Point) -> Point {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

fn overlap(q: Point, d: usize) -> f64 {
    let lo = q[d] as f64;
    ((lo + 1.).min(HIGH[d]) - lo.max(LOW[d])).max(0.)
}

fn volume(q: Point) -> f64 {
    H.iter().product::<f64>() * (1. - (0..3).map(|d| overlap(q, d)).product::<f64>())
}

// For three consecutive faces the correction is affine about the middle.
// Its sum D fixes its mean, and g1 + 2 g2 = -w²/2 fixes its slope.
fn link(q: Point, d: usize, weighted: bool) -> (f64, f64, f64) {
    let b = (d + 1) % 3;
    let c = (d + 2) % 3;
    let cover = overlap(q, b) * overlap(q, c);
    let x = q[d] as f64;
    let area = H[b]
        * H[c]
        * if (LOW[d]..=HIGH[d]).contains(&x) {
            1. - cover
        } else {
            1.
        };
    if q[d] == 0 || q[d] == N[d] || area == 0. {
        return (area, 1., 0.);
    }
    if !weighted {
        let mut left = q;
        left[d] -= 1;
        return (area, 1., RHO * (volume(left) + volume(q)) / 2.);
    }
    let distance = (LOW[d] - x).max(x - HIGH[d]);
    let mut scale = 1.;
    if distance > 0. && distance <= 3. {
        let i = distance.ceil() - 1.;
        let w = distance - i;
        let deficit = w - 0.5;
        let slope = -0.25 * w * w - 0.5 * deficit;
        scale += cover * (deficit / 3. + (i - 1.) * slope);
    }
    (area, scale, RHO * H[d] * area * scale)
}

fn acceleration(grid: &GridGeometry, turn: usize) -> Fields {
    array::from_fn(|d| {
        let axis = AXES[d];
        (0..grid.face_len(axis))
            .map(|i| {
                let q = point(i, grid.face_counts(axis));
                if turn == 0 || link(q, d, false).2 == 0. {
                    return 0.;
                }
                // Changing signs and spatial phases expose stale predictors.
                let n = (i * (2 * turn + 1) + d * 7 + 3 * turn) % 29;
                (n as f64 - 14.) / 16.
            })
            .collect()
    })
}

fn hydrostatic(backend: Backend) {
    let cut = geometry();
    let zero = acceleration(cut.geometry(), 0);
    let solid = (0..3).map(|d| H[d] * (HIGH[d] - LOW[d])).product::<f64>();
    let mut flow = Stokes::new(&cut, fluid(), CONFIG, backend, Some(3)).unwrap();
    assert!(flow.pressure().is_none());
    for dt in [DT, DT / 2., DT] {
        let report = flow
            .step(dt, zero.each_ref().map(Vec::as_slice), || false)
            .unwrap();
        let p = flow.pressure().unwrap();
        for (i, &value) in p.iter().enumerate() {
            let q = point(i, N);
            if volume(q) > 0. {
                let head = (0..3)
                    .map(|d| RHO * H[d] * q[d] as f64 * CONFIG.gravity[d])
                    .sum::<f64>();
                assert!((value - p[0] - head).abs() < 2e-10, "{q:?}");
            }
        }
        for (d, axis) in AXES.into_iter().enumerate() {
            assert!(flow.velocity(axis).iter().all(|u| u.abs() < 1e-11));
            close(report.pressure_force_n[d], -solid * RHO * CONFIG.gravity[d]);
            close(
                report.quadratic_force_n[d],
                -solid * RHO * CONFIG.gravity[d],
            );
        }
    }
}

#[test]
fn linear_pressure_balances_gravity_and_recovers_buoyancy() {
    hydrostatic(Backend::Cpu);
    hydrostatic(Backend::Multigrid);
}

#[test]
fn standard_stokes_matches_the_material_integrator_at_rest() {
    let cut = geometry();
    let grid = cut.geometry();
    let zero = acceleration(grid, 0);
    let mut original = VoxelMaterialSimulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid(), fluid()),
        &vec![1.; grid.cell_len()],
        CONFIG,
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[true; 2]; 3]),
            ..Default::default()
        },
        Backend::Multigrid,
        &cut,
    )
    .unwrap();
    let mut flow = Stokes::new(&cut, fluid(), CONFIG, Backend::Multigrid, None).unwrap();
    let step = original.step(DT, |_| false).unwrap();
    let report = flow
        .step(DT, zero.each_ref().map(Vec::as_slice), || false)
        .unwrap();
    close(step.dt, DT);
    let state = original.state();
    let p = state.pressure().unwrap();
    let applied = state.cut_pressure_balance_for(p).unwrap().total.applied_n;
    for (d, axis) in AXES.into_iter().enumerate() {
        close(report.pressure_force_n[d], applied[d]);
        for (&u, &v) in flow.velocity(axis).iter().zip(state.velocity(axis)) {
            close(u, v);
        }
    }
    for (&a, &b) in flow.pressure().unwrap().iter().zip(p) {
        assert!((a - b).abs() < 2e-10);
    }
}

// Invert pressure and acceleration to recover the viscous endpoint. This
// tests the inertia of the actual update, including the work of each stage.
fn check_step(
    sim: &Stokes<'_>,
    grid: &GridGeometry,
    old: &Fields,
    acc: &Fields,
    dt: f64,
    weighted: bool,
    report: CutStokesReport,
) {
    let p = sim.pressure().unwrap();
    let mut k0 = 0.;
    let mut kd = 0.;
    let mut k1 = 0.;
    let mut dissipated = 0.;
    let mut correction = 0.;
    let mut body_work = 0.;
    let mut loss = 0.;
    let mut pressure_work = 0.;
    let mut flux_work = 0.;
    let mut net = vec![0.; p.len()];
    let visc = report.viscosity;
    for (d, axis) in AXES.into_iter().enumerate() {
        let mut momentum = [0.; 2];
        let mut body = 0.;
        let mut pressure_force = 0.;
        let mut box_force = 0.;
        let mut normal = [0.; 2];
        let dims = grid.face_counts(axis);
        for (i, &u) in sim.velocity(axis).iter().enumerate() {
            let q = point(i, dims);
            let (area, scale, m) = link(q, d, weighted);
            let v = sim.stored_velocity(axis)[i];
            close(u, scale * v);
            if m == 0. {
                assert_eq!(v, 0.);
                continue;
            }
            let mut left = q;
            left[d] -= 1;
            let lo = grid.cell_index(left).unwrap();
            let hi = grid.cell_index(q).unwrap();
            net[lo] += area * u;
            net[hi] -= area * u;
            let grad = (p[hi] - p[lo]) / H[d];
            let star = v + dt * grad / RHO;
            let dv = dt * (acc[d][i] + CONFIG.gravity[d]);
            let diffused = star - dv;
            let start = old[d][i];
            let delta = diffused - start;
            k0 += 0.5 * m * start * start;
            kd += 0.5 * m * diffused * diffused;
            k1 += 0.5 * m * v * v;
            dissipated -= m * start * delta;
            correction += 0.5 * m * delta * delta;
            body_work += m * dv * (diffused + 0.5 * dv);
            loss += 0.5 * m * (v - star).powi(2);
            pressure_work -= m * dt * grad / RHO * v;
            momentum[0] += m * start;
            momentum[1] += m * v;
            body += m * dv;
            pressure_force -= m * grad / RHO;

            // Normal strain against an immobile neighbour contributes
            // 2µV v/h² to that constraint. Separate box and solid faces.
            let mut right = q;
            right[d] += 1;
            for (face, cell) in [(left, left), (right, q)] {
                if link(face, d, weighted).2 == 0. {
                    let exterior = face[d] == 0 || face[d] == N[d];
                    normal[usize::from(exterior)] += 2. * MU * volume(cell) * start / H[d].powi(2);
                }
            }
            if left[d] == 0 {
                box_force += area * p[lo];
            }
            if right[d] == N[d] {
                box_force -= area * p[hi];
            }
        }
        close(report.momentum_before_ns[d], momentum[0]);
        close(report.momentum_after_ns[d], momentum[1]);
        close(report.body_impulse_ns[d], body);
        close(report.pressure_force_n[d], box_force - pressure_force);
        close(report.box_pressure_n[d], box_force);
        close(report.solid_normal_n[d], normal[0]);
        close(report.box_normal_n[d], normal[1]);
        let box_shear: f64 = visc
            .domain_wall_force_n
            .iter()
            .flatten()
            .map(|f| f[d])
            .sum();
        let shear = visc.wall_reaction.force_n[d] - visc.constrained_solid_shear_n[d] + box_shear;
        let force = pressure_force - normal[0] - normal[1] - shear;
        close(momentum[1] - momentum[0], body + dt * force);
        close(report.impulse_error_ns[d], 0.);
    }
    for (i, flux) in net.into_iter().enumerate() {
        assert!(flux.abs() <= CONFIG.pressure.divergence_limit * volume(point(i, N)));
        flux_work += p[i] * flux * dt;
    }
    close(visc.kinetic_before, k0);
    close(visc.kinetic_after, kd);
    close(visc.dissipation * dt, dissipated);
    close(visc.explicit_correction_j, correction);
    close(report.kinetic_after_j, k1);
    close(report.body_work_j, body_work);
    close(report.pressure_work_j, pressure_work);
    close(report.projection_loss_j, loss);
    close(report.flux_work_j, flux_work);
    if weighted {
        close(pressure_work, flux_work);
    }
    close(
        k1 - k0,
        body_work + pressure_work - loss - dissipated + correction,
    );
    close(report.energy_error_j, 0.);
}

fn history(backend: Backend) {
    let cut = geometry();
    let grid = cut.geometry();
    for links in [None, Some(3)] {
        let mut flow = Stokes::new(&cut, fluid(), CONFIG, backend, links).unwrap();
        let bytes = flow.allocated_bytes();
        let mut time = 0.;
        for (i, dt) in [DT, DT / 2., DT * 1.25, DT].into_iter().enumerate() {
            let acc = acceleration(grid, i + 1);
            let old = AXES.map(|axis| flow.stored_velocity(axis).to_vec());
            let step = flow
                .step(dt, acc.each_ref().map(Vec::as_slice), || false)
                .unwrap();
            time += dt;
            assert_eq!(flow.time(), time);
            assert_eq!(flow.generation(), i as u64 + 1);
            assert_eq!(flow.allocated_bytes(), bytes);
            assert!(step.projection.actual_divergence_max <= CONFIG.pressure.divergence_limit);
            assert!(step.kinetic_after_j > 1e-7 && step.projection_loss_j > 1e-8);
            if i != 0 {
                assert!(step.viscosity.dissipation > 1e-8);
                assert!(step.viscosity.cut_wall_shear.unwrap().peak_magnitude_pa > 1e-6);
            }
            check_step(&flow, grid, &old, &acc, dt, links.is_some(), step);
        }
    }
}

#[test]
fn changing_force_closes_impulse_and_each_energy_stage() {
    history(Backend::Multigrid);
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_recovers_a_linear_head_and_balances_moving_histories() {
    hydrostatic(Backend::Cuda);
    history(Backend::CudaMultigrid);
}

fn unforced(cut: &CutCellGeometry) -> Stokes<'_> {
    Stokes::new(
        cut,
        fluid(),
        Config {
            gravity: [0.; 3],
            ..CONFIG
        },
        Backend::Multigrid,
        Some(3),
    )
    .unwrap()
}

#[test]
fn viscous_strain_and_inertia_use_the_same_stored_speed_on_a_weighted_link() {
    let cut = geometry();
    let grid = cut.geometry();
    let mut flow = unforced(&cut);
    // Unit circulation scaled to a small velocity. The two X faces are
    // middle links on fully covered rays whose first distance is 1/4 h.
    let scale = 1. - 0.25 / 3.;
    let vx = 1. / 64.;
    let vy = scale * vx * H[1] / H[0];
    let mut pulse = acceleration(grid, 0);
    for (d, q, speed) in [
        (0, [3, 6, 6], vx),
        (0, [3, 7, 6], -vx),
        (1, [2, 7, 6], -vy),
        (1, [3, 7, 6], vy),
    ] {
        pulse[d][grid.face_index(AXES[d], q).unwrap()] = speed / DT;
    }
    flow.step(DT, pulse.each_ref().map(Vec::as_slice), || false)
        .unwrap();
    let f = grid.face_index(Axis::X, [3, 6, 6]).unwrap();
    close(flow.velocity(Axis::X)[f], scale * vx);
    close(flow.stored_velocity(Axis::X)[f], vx);
    let zero = acceleration(grid, 0);
    flow.step(DT, zero.each_ref().map(Vec::as_slice), || false)
        .unwrap();
    // The surrounding cells are full. Evaluate the X component of
    // div(grad v + grad vᵀ) directly, including the XY cross term.
    let stencil = -4. * vx / H[0].powi(2) - 3. * vx / H[1].powi(2) - 2. * vx / H[2].powi(2)
        + 2. * vy / (H[0] * H[1]);
    let expected = vx + DT * MU * stencil / (RHO * scale);
    let p = flow.pressure().unwrap();
    let jump = p[grid.cell_index([3, 6, 6]).unwrap()] - p[grid.cell_index([2, 6, 6]).unwrap()];
    close(
        flow.stored_velocity(Axis::X)[f] + DT * jump / (RHO * H[0]),
        expected,
    );
}

#[test]
fn tangential_wall_impulse_uses_the_correct_start_of_interval_stress() {
    let cut = geometry();
    let grid = cut.geometry();
    let mut flow = unforced(&cut);
    // A loop on the layer directly under the low Y wall, crossing the
    // high X edge of the part. Only the left half contacts the part.
    let rate = 1. / 16384.;
    let vx = rate / (H[1] * H[2]);
    let vz = rate / (H[0] * H[1]);
    let mut pulse = acceleration(grid, 0);
    for (d, q, speed) in [
        (0, [7, 4, 6], vx),
        (0, [7, 4, 7], -vx),
        (2, [6, 4, 7], -vz),
        (2, [7, 4, 7], vz),
    ] {
        pulse[d][grid.face_index(AXES[d], q).unwrap()] = speed / DT;
    }
    let start = flow
        .step(DT, pulse.each_ref().map(Vec::as_slice), || false)
        .unwrap();
    assert_eq!(start.viscosity.wall_reaction.force_n, [0.; 3]);
    // A half-speed interpolation at half a cell gives µv/h per patch.
    let shear = MU * vx.hypot(vz) / H[1];
    let drag = -2. * H[0] * H[2] * MU * vz / H[1];
    let mut integrated = 0.;
    for s in flow.cut_wall_shear_pa() {
        let (patch, traction) = s.unwrap();
        integrated += patch.area_vector_m2[1].abs() * traction[2];
    }
    close(integrated, drag);
    let zero = acceleration(grid, 0);
    let end = flow
        .step(DT, zero.each_ref().map(Vec::as_slice), || false)
        .unwrap();
    let visc = end.viscosity;
    close(visc.cut_wall_shear.unwrap().peak_magnitude_pa, shear);
    close(visc.wall_reaction.force_n[0], 0.);
    close(visc.wall_reaction.force_n[2], drag);
    assert!(end.kinetic_after_j < start.kinetic_after_j);
}

fn assert_same(a: &Stokes<'_>, b: &Stokes<'_>) {
    assert_eq!(a.time(), b.time());
    assert_eq!(a.generation(), b.generation());
    assert_eq!(a.pressure(), b.pressure());
    for axis in AXES {
        assert_eq!(a.velocity(axis), b.velocity(axis));
        assert_eq!(a.stored_velocity(axis), b.stored_velocity(axis));
    }
}

#[test]
fn invalid_forcing_stability_and_late_cancellation_preserve_accepted_fields() {
    let cut = geometry();
    let grid = cut.geometry();
    let new = || Stokes::new(&cut, fluid(), CONFIG, Backend::Multigrid, Some(3)).unwrap();
    let mut actual = new();
    let mut control = new();
    let mut untouched = new();
    let init = acceleration(grid, 1);
    for flow in [&mut actual, &mut control, &mut untouched] {
        flow.step(DT, init.each_ref().map(Vec::as_slice), || false)
            .unwrap();
    }

    let acc = acceleration(grid, 2);
    let input = acc.each_ref().map(Vec::as_slice);
    let mut shortened = input;
    shortened[1] = &shortened[1][1..];
    assert_eq!(
        actual.step(DT, shortened, || false).unwrap_err(),
        Error::LengthMismatch
    );
    // Exterior, blocked and nonfinite active face respectively.
    for (q, value, error) in [
        ([0, 1, 2], 1., Error::InvalidSettings),
        ([6, 6, 6], 1., Error::InvalidSettings),
        ([1, 1, 1], f64::NAN, Error::ArithmeticFailure),
    ] {
        let mut malformed = acc.clone();
        malformed[0][grid.face_index(Axis::X, q).unwrap()] = value;
        assert_eq!(
            actual
                .step(DT, malformed.each_ref().map(Vec::as_slice), || false)
                .unwrap_err(),
            error
        );
        assert_same(&actual, &untouched);
    }
    for dt in [0., -DT, f64::NAN] {
        assert_eq!(
            actual.step(dt, input, || false).unwrap_err(),
            Error::InvalidTimeStep
        );
    }
    assert!(matches!(
        actual.step(100., input, || false),
        Err(Error::ViscousStability { .. })
    ));
    assert_eq!(
        actual.step(DT, input, || true).unwrap_err(),
        Error::Cancelled
    );
    assert_same(&actual, &untouched);

    // Count a successful traversal to target the final cancellation check,
    // after the candidate passed its pressure and energy checks.
    let mut callbacks = 0;
    control
        .step(DT, input, || {
            callbacks += 1;
            false
        })
        .unwrap();
    assert!(callbacks > 1);
    let mut seen = 0;
    let failed = actual.step(DT, input, || {
        seen += 1;
        seen == callbacks
    });
    assert_eq!(failed.unwrap_err(), Error::Cancelled);
    assert_same(&actual, &untouched);
    actual.step(DT, input, || false).unwrap();
    assert_same(&actual, &control);
}

#[test]
fn pressure_iteration_failure_leaves_rest_unchanged() {
    let cut = geometry();
    let mut config = CONFIG;
    config.pressure.max_iterations = 1;
    let mut sim = Stokes::new(&cut, fluid(), config, Backend::Cpu, Some(3)).unwrap();
    let acc = acceleration(cut.geometry(), 1);
    assert!(matches!(
        sim.step(DT, acc.each_ref().map(Vec::as_slice), || false),
        Err(Error::Pressure(PressureError::IterationLimit { .. }))
    ));
    assert!(sim.pressure().is_none());
    assert_eq!(sim.generation(), 0);
    assert_eq!(sim.time(), 0.);
    for axis in AXES {
        assert!(sim.velocity(axis).iter().all(|&u| u == 0.));
        assert!(sim.stored_velocity(axis).iter().all(|&v| v == 0.));
    }
}

#[test]
fn memory_budget_includes_weights_and_accepts_the_exact_reported_limit() {
    let cut = geometry();
    let build = |config, links| Stokes::new(&cut, fluid(), config, Backend::Multigrid, links);
    let plain = build(CONFIG, None).unwrap().allocated_bytes();
    let wet = build(CONFIG, Some(3)).unwrap().allocated_bytes();
    let scales = AXES
        .iter()
        .map(|&a| cut.geometry().face_len(a) * size_of::<f64>())
        .sum::<usize>();
    assert_eq!(wet, plain + scales);
    for (links, bytes) in [(None, plain), (Some(3), wet)] {
        let config = Config {
            memory_limit: bytes,
            ..CONFIG
        };
        assert_eq!(build(config, links).unwrap().allocated_bytes(), bytes);
        let smaller = Config {
            memory_limit: bytes - 1,
            ..config
        };
        assert!(matches!(
            build(smaller, links),
            Err(Error::BufferLimit { .. })
        ));
    }
    assert!(matches!(
        build(CONFIG, Some(2)),
        Err(Error::InvalidSettings)
    ));
    let bad = Config {
        gravity: [f64::NAN; 3],
        ..CONFIG
    };
    assert!(matches!(build(bad, None), Err(Error::InvalidSettings)));
}
