//! Momentum on the union of the fine grid and the uncovered parent cells.

use super::*;
use rheon::voxel_material::RefinedOpenMomentum;

const CPU: PressureBackend = PressureBackend::Multigrid;
const DURATION: f64 = 4. * DT;

#[track_caller]
fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-11 * expected.abs().max(1.),
        "got {actual:e}, expected {expected:e}, difference {:e}",
        actual - expected
    );
}

#[derive(Default)]
struct Integral {
    momentum: [f64; 3],
    active_mass: [f64; 3],
    inlet_mass: f64,
    x_area: [f64; 2],
    x_pressure: [f64; 2],
    x_face_pressure: [f64; 2],
}

// Each wet cell supplies half its mass to each of its two normal velocities.
// Interior grid interfaces carry mass but contribute no exterior traction.
fn integrate(flow: &RefinedCutCells, density: f64) -> Integral {
    let lo = flow.block().lower();
    let hi = flow.block().upper();
    let mut total = Integral::default();
    for (state, parent) in [(flow.coarse(), true), (flow.fine(), false)] {
        let grid = state.geometry();
        let n = grid.counts();
        let spacing = grid.spacing();
        let cut = state.cut_cell_geometry().unwrap();
        let open = state.open_boundaries();
        for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
            let cell = [i % n[0], i / n[0] % n[1], i / (n[0] * n[1])];
            if volume == 0. || (parent && (0..3).all(|d| (lo[d]..hi[d]).contains(&cell[d]))) {
                continue;
            }
            let half = 0.5 * density * volume;
            for (d, axis) in AXES.into_iter().enumerate() {
                for side in 0..2 {
                    let mut face = cell;
                    face[d] += side;
                    let k = grid.face_index(axis, face).unwrap();
                    total.momentum[d] += half * state.velocity(axis)[k];
                    let physical = !state.refinement_axes()[d] && face[d] == side * n[d];
                    if physical {
                        if let Some(OpenFace::Pressure { .. }) = open.0[d][side] {
                            total.active_mass[d] += half;
                        }
                        if d == 0 {
                            let area = spacing[1] * spacing[2];
                            total.x_area[side] += area;
                            let (p, face_p) = match open.0[d][side].unwrap() {
                                OpenFace::VelocityInlet { .. } => {
                                    total.inlet_mass += half;
                                    // Both adjacent layers are fluid in this channel.
                                    let j = if side == 0 { i + 1 } else { i - 1 };
                                    state
                                        .pressure()
                                        .map_or((0., 0.), |p| (p[i], 1.5 * p[i] - 0.5 * p[j]))
                                }
                                OpenFace::Pressure { pressure_pa, .. } => {
                                    (pressure_pa, pressure_pa)
                                }
                            };
                            total.x_pressure[side] += area * p;
                            total.x_face_pressure[side] += area * face_p;
                        }
                    } else if cut.open_areas(axis)[k] > 0. {
                        total.active_mass[d] += half;
                    }
                }
            }
        }
    }
    total
}

fn check(
    flow: &RefinedCutCells,
    report: &RefinedStepReport,
    audit: &RefinedOpenMomentum,
    before: Integral,
    density: f64,
    gravity: [f64; 3],
    speed_change: f64,
) {
    let after = integrate(flow, density);
    let b = &audit.balance;
    let dt = report.fine.dt;
    let solid = report.fine.solid_load.unwrap();
    assert_eq!(
        audit.transfer_ns,
        report.transfer_momentum_change_ns.unwrap_or_default()
    );
    if report.interface_viscosity.is_some() {
        // The shared shear stencil gives equal and opposite impulses
        // except where an endpoint is physically constrained.
        assert_eq!(audit.interface_viscosity_ns, audit.perimeter_viscosity_ns);
    } else {
        assert_eq!(audit.perimeter_viscosity_ns, [0.; 3]);
    }
    for side in 0..2 {
        close(after.x_area[side], 1.);
        close(b.pressure_pa[0][side], after.x_pressure[side]);
        close(b.pressure_face_pa[0][side], after.x_face_pressure[side]);
        let sign = if side == 0 { 1. } else { -1. };
        close(b.pressure_ns[0][side], sign * dt * after.x_pressure[side]);
    }
    for (d, g) in gravity.into_iter().enumerate() {
        close(b.momentum_before_ns[d], before.momentum[d]);
        close(b.momentum_after_ns[d], after.momentum[d]);
        close(
            audit.momentum_after_transfer_ns[d],
            before.momentum[d] + audit.transfer_ns[d],
        );
        close(audit.transfer_closure_ns[d], 0.);
        close(b.gravity_ns[d], dt * g * after.active_mass[d]);
        let prescribed = if d == 0 {
            speed_change * after.inlet_mass
        } else {
            0.
        };
        close(b.prescribed_change_ns[d], prescribed);
        close(b.solid_pressure_ns[d], dt * solid.pressure.force_n[d]);
        close(b.solid_viscosity_ns[d], dt * solid.viscosity.force_n[d]);
        let transport: f64 = report
            .composite_open_exchange
            .iter()
            .flatten()
            .map(|f| f.momentum_in_kg_m_s[d] - f.momentum_out_kg_m_s[d])
            .sum();
        close(b.transport_ns[d], transport);
        let exterior = b.pressure_ns[d].into_iter().sum::<f64>()
            + b.viscosity_ns[d].into_iter().sum::<f64>()
            + b.wall_shear_ns[d];
        let impulse = transport
            + exterior
            + prescribed
            + dt * (g * after.active_mass[d]
                - solid.pressure.force_n[d]
                - solid.viscosity.force_n[d]);
        close(
            b.residual_ns[d],
            after.momentum[d] - before.momentum[d] - audit.transfer_ns[d] - impulse,
        );
        if let Some(missing) = report.pressure_impulse_residual_ns {
            close(audit.interface_pressure_ns[d], -missing[d]);
        }
        close(
            b.residual_ns[d],
            audit.transfer_closure_ns[d]
                + b.transport_residual_ns[d]
                + b.viscosity_residual_ns[d]
                + b.pressure_residual_ns[d],
        );
        // The physical transport is replaced by the staggered transfers
        // exactly once. Pressure already includes its interface defect.
        let measured = after.momentum[d] - before.momentum[d] - audit.transfer_ns[d];
        let staggered =
            b.dual_exterior_ns[d] + b.dual_blocked_ns[d] + audit.interface_advection_ns[d];
        close(b.transport_residual_ns[d], staggered - transport);
        close(
            b.viscosity_residual_ns[d],
            audit.interface_viscosity_ns[d] - b.constrained_shear_ns[d] - b.solid_normal_ns[d],
        );
        close(
            b.pressure_residual_ns[d],
            b.pressure_discretization_ns[d] + audit.trace_reset_ns[d],
        );
        close(b.operator_residual_ns[d], staggered - transport);
        let correction =
            b.pressure_discretization_ns[d] - b.solid_normal_ns[d] - b.constrained_shear_ns[d]
                + audit.interface_viscosity_ns[d]
                + audit.trace_reset_ns[d];
        close(measured, impulse - transport + staggered + correction);
        close(b.closure_ns[d], 0.);
    }
}

#[test]
fn one_way_interior_uses_only_parent_openings_and_fine_solid_load() {
    let mut flow = make([12; 3], 1., channel(1.), CPU);
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    for _ in 0..2 {
        let before = integrate(&flow, 2.);
        let (r, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        channel_budget(&r);
        assert_eq!(r.composite_open_exchange, r.coarse.transport.open_exchange);
        assert!(r.coarse.solid_load.is_some());
        assert!(r.pressure_impulse_residual_ns.is_none());
        assert_eq!(audit.perimeter_advection_ns, [0.; 3]);
        check(&flow, &r, &audit, before, 2., [0.; 3], 0.);
    }
}

#[test]
fn two_way_transport_replaces_only_fine_tiles_on_each_opening() {
    let mut flow = make([8, 12, 12], 1., channel(1.), CPU);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    assert_eq!(flow.fine().refinement_axes(), [false, true, true]);
    let before = integrate(&flow, 2.);
    let rate = outlet_momentum_rate(&flow);
    let (r, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    assert!(r.pressure_impulse_residual_ns.is_some());
    channel_budget(&r);
    for impulse in audit.interface_advection_ns {
        close(impulse, 0.);
    }
    let outlet = r.fine.dt * rate;
    close(
        r.composite_open_exchange[0][1].momentum_out_kg_m_s[0],
        outlet,
    );
    close(
        audit.balance.transport_ns[0],
        2. * r.fine.dt * SPEED * SPEED - outlet,
    );
    let parent = r.coarse.transport.open_exchange[0][1].momentum_out_kg_m_s[0];
    assert!((outlet - parent).abs() > 1e-11);
    check(&flow, &r, &audit, before, 2., [0.; 3], 0.);
}

#[test]
fn gas_pressure_openings_and_gravity_integrate_active_half_masses() {
    let mut faces = OpenBoundaries::default();
    faces.0[0] = [pressure(0., -0.25), pressure(0., 1.75)];
    let gravity = [0.15, -0.27, 0.36];
    let cut = octahedron([8, 12, 12], [0.5; 3]);
    let parent = simulation(&cut, 0., faces, CPU, false, gravity);
    let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
    flow.enable_two_way();
    flow.enable_viscous_coupling().unwrap();
    for _ in 0..2 {
        let before = integrate(&flow, 1.);
        let (r, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        assert!(r.interface_viscosity.is_some());
        close(audit.balance.pressure_ns[0][0], -0.25 * DT);
        close(audit.balance.pressure_ns[0][1], -1.75 * DT);
        check(&flow, &r, &audit, before, 1., gravity, 0.);
    }
}

#[test]
fn closed_and_subcycled_audits_are_rejected_without_advancing() {
    for (faces, local) in [(OpenBoundaries::default(), false), (channel(1.), true)] {
        let parent = setup_method([8, 12, 12], 1., faces, CPU, local);
        assert_eq!(parent.uses_local_transport(), local);
        let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
        assert!(matches!(
            flow.step_with_open_momentum(DT, |_| false),
            Err(Error::UnsupportedOpenMomentum)
        ));
        assert!(flow.last_report().is_none());
        assert_eq!(flow.fine().generation(), 0);
        assert_eq!(flow.coarse().generation(), 0);
        flow.step(DT, |_| false).unwrap();
    }
}

fn ramped(n: [u64; 3], backend: PressureBackend) -> Simulation {
    let mut sim = setup(n, 1., channel(1.), backend);
    sim.enable_integrated_inlet_ramp(DURATION).unwrap();
    sim
}

#[test]
fn full_coverage_matches_uniform_on_the_accepted_attempt_only() {
    let mut flow = RefinedCutCells::new(ramped([8; 3], CPU), 2, LIMIT).unwrap();
    let mut uniform = ramped([16; 3], CPU);
    flow.enable_two_way();
    flow.enable_viscous_coupling().unwrap();
    assert_eq!(flow.fine().refinement_axes(), [false; 3]);
    let mut previous_speed = 0.;
    for requested in [0.5, DT] {
        let before = integrate(&flow, 2.);
        let (step, audit) = flow.step_with_open_momentum(requested, |_| false).unwrap();
        if requested > DT {
            assert!(step.fine.attempts > 1);
            assert!(step.fine.dt < requested);
        }
        let (accepted, expected) = uniform
            .step_with_open_momentum(step.fine.dt, |_| false)
            .unwrap();
        let s = (accepted.time / DURATION).min(1.);
        let speed = SPEED * s * s * (3. - 2. * s);
        check(
            &flow,
            &step,
            &audit,
            before,
            2.,
            [0.; 3],
            speed - previous_speed,
        );
        previous_speed = speed;
        same(flow.fine(), uniform.state());
        assert_eq!(
            step.composite_open_exchange,
            accepted.transport.open_exchange
        );
        assert_eq!(audit.balance, expected);
        assert_eq!(audit.perimeter_advection_ns, [0.; 3]);
        assert_eq!(audit.interface_pressure_ns, [0.; 3]);
        assert_eq!(audit.interface_advection_ns, [0.; 3]);
        assert_eq!(audit.interface_viscosity_ns, [0.; 3]);
        assert_eq!(audit.trace_reset_ns, [0.; 3]);
    }
}

fn coupled(backend: PressureBackend) -> RefinedCutCells {
    let mut flow = RefinedCutCells::new(ramped([10, 8, 16], backend), 2, LIMIT).unwrap();
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_subface_pressure().unwrap();
    flow.enable_viscous_coupling().unwrap();
    flow.enable_subface_viscosity().unwrap();
    flow.initialize_balanced_inlet(|_| false).unwrap();
    flow.enable_adaptive_growth(6, 1e-12).unwrap();
    flow
}

fn growth(backend: PressureBackend) -> Vec<RefinedOpenMomentum> {
    let mut flow = coupled(backend);
    let mut ordinary = coupled(backend);
    let mut audits = Vec::new();
    let mut speed = 0.;
    // Fine fractions of the inlet are 0, 14/16, 1, 1. An inlet half-cell
    // carries half as much mass per area on the fine grid as on the coarse.
    for (i, (dt, area, next)) in [
        (DT, 0., SPEED * 5. / 32.),
        (DT, 14. / 16., SPEED * 0.5),
        (2.5 * DT, 1., SPEED),
        (0.5 * DT, 1., SPEED),
    ]
    .into_iter()
    .enumerate()
    {
        let before = integrate(&flow, 2.);
        if i == 1 {
            let old = flow.last_report().unwrap();
            for stage in [Stage::Viscosity, Stage::BeforeCommit] {
                assert!(matches!(
                    flow.step_with_open_momentum(DURATION, |s| s == stage),
                    Err(Error::Cancelled)
                ));
                same(flow.coarse(), ordinary.coarse());
                same(flow.fine(), ordinary.fine());
                assert_eq!(flow.block(), ordinary.block());
                assert_eq!(
                    flow.last_report().unwrap().composite_open_exchange,
                    old.composite_open_exchange
                );
            }
        }
        let expected = ordinary.step(dt, |_| false).unwrap();
        let (step, audit) = flow.step_with_open_momentum(dt, |_| false).unwrap();
        same(flow.coarse(), ordinary.coarse());
        same(flow.fine(), ordinary.fine());
        assert_eq!(step.fine.dt, dt);
        assert_eq!(
            step.composite_open_exchange,
            expected.composite_open_exchange
        );
        assert_eq!(
            step.transfer_momentum_change_ns,
            expected.transfer_momentum_change_ns
        );
        assert_eq!(step.transfer_momentum_change_ns.is_some(), i == 1 || i == 2);
        assert_eq!(step.interface_viscosity.is_some(), i < 2);
        assert_eq!(step.subface_pressure.is_some(), i < 2);
        assert_eq!(flow.fine().refinement_axes(), [i == 0, false, i < 2]);
        if i == 1 {
            // The slab intersects both X openings. Mixed shear stencils
            // terminate at the prescribed inlet along its perimeter.
            let stress = step.interface_viscosity.unwrap();
            assert!(stress.shear_dissipation_w > 0.);
            assert_ne!(audit.perimeter_viscosity_ns[0], 0.);
        }
        check(&flow, &step, &audit, before, 2., [0.; 3], next - speed);
        close(
            audit.balance.prescribed_change_ns[0],
            (next - speed) * (1. - 0.5 * area) / 10.,
        );
        let primitive = |t: f64| {
            let s = (t / DURATION).min(1.);
            SPEED * (DURATION * (s.powi(3) - 0.5 * s.powi(4)) + (t - DURATION).max(0.))
        };
        let volume = primitive(step.fine.time) - primitive(step.fine.interval_start);
        let inlet = step.composite_open_exchange[0][0];
        close(inlet.volume_in_m3[0], volume);
        close(inlet.momentum_in_kg_m_s[0], 2. * volume * volume / dt);
        speed = next;
        audits.push(audit);
    }
    audits
}

#[test]
fn abrupt_growth_to_full_coverage_separates_a_nonzero_shell_transfer() {
    let mut flow = make([10; 3], 1., channel(1.), CPU);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_subface_pressure().unwrap();
    flow.enable_viscous_coupling().unwrap();
    flow.enable_subface_viscosity().unwrap();
    flow.enable_adaptive_growth(4, 1e-12).unwrap();
    let before = integrate(&flow, 2.);
    let (r, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    check(&flow, &r, &audit, before, 2., [0.; 3], 0.);
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    assert!(r.interface_viscosity.unwrap().shear_dissipation_w > 0.);
    let before = integrate(&flow, 2.);
    let (r, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(flow.fine().refinement_axes(), [false; 3]);
    check(&flow, &r, &audit, before, 2., [0.; 3], 0.);
    assert!(
        audit.transfer_ns[0].abs() > 1e-11,
        "{:?}",
        audit.transfer_ns
    );
}

#[test]
fn integrated_growth_counts_transfer_once_and_rolls_back_cancelled_trials() {
    growth(CPU);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_composite_momentum_matches_cpu_across_growth() {
    for (cpu, gpu) in growth(CPU)
        .iter()
        .zip(growth(PressureBackend::CudaMultigrid))
    {
        for (a, b) in [
            (cpu.transfer_ns, gpu.transfer_ns),
            (cpu.interface_pressure_ns, gpu.interface_pressure_ns),
            (cpu.interface_advection_ns, gpu.interface_advection_ns),
            (cpu.interface_viscosity_ns, gpu.interface_viscosity_ns),
            (cpu.balance.momentum_after_ns, gpu.balance.momentum_after_ns),
            (cpu.balance.solid_pressure_ns, gpu.balance.solid_pressure_ns),
            (
                cpu.balance.solid_viscosity_ns,
                gpu.balance.solid_viscosity_ns,
            ),
            (cpu.balance.residual_ns, gpu.balance.residual_ns),
        ] {
            for (x, y) in a.into_iter().zip(b) {
                assert!((x - y).abs() < 1e-9, "CPU {x:e}, CUDA {y:e}");
            }
        }
    }
}

#[test]
fn moment_pressure_closes_with_coupled_and_constrained_inlets() {
    let cut = octahedron([8, 12, 12], [0.5, 5. / 12., 0.5]);
    for balanced in [false, true] {
        let g = [1., 0., 0.];
        let parent = simulation(&cut, 1., channel(1.), CPU, false, g);
        let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
        assert!(flow.enable_moment_subface_pressure().is_err());
        flow.enable_two_way_with_pressure_passes(2, 2, 0);
        assert!(flow.enable_moment_subface_pressure().is_err());
        flow.enable_two_way_with_pressure_passes(2, 2, 4);
        flow.enable_moment_subface_pressure().unwrap();
        flow.enable_viscous_coupling().unwrap();
        if balanced {
            flow.enable_subface_viscosity().unwrap();
            flow.initialize_balanced_inlet(|_| false).unwrap();
        } else {
            flow.initialize_coupled_inlet(|_| false).unwrap();
        }
        for dt in [DT / 2., DT / 4.] {
            let before = integrate(&flow, 2.);
            let (r, audit) = flow.step_with_open_momentum(dt, |_| false).unwrap();
            check(&flow, &r, &audit, before, 2., g, 0.);
            let sub = r.subface_pressure.unwrap();
            assert_eq!(sub.free_rms_m_s.is_some(), balanced);
            let transfer = sub.moment_transfer.unwrap();
            assert!(transfer.change_max_m_s > 1e-12);
            assert_eq!(transfer.impulse_ns, audit.moment_transfer_ns);
            if !balanced {
                assert!(transfer.impulse_ns[0].abs() > 1e-14);
            }
            assert!((sub.trace_work_j - transfer.returned_work_j).abs() < 1e-16);
        }
    }
}
