//! Independent analytical momentum and stress checks on physical openings.
use rheon::{
    GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls, OpenBoundaries,
        OpenFace, OpenMomentum, VoxelMaterialConfig, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};

const INFLOW: Inflow = Inflow {
    temperature_kelvin: 300.,
    liquid_fraction: 1.,
};
const RHO: f64 = 2.;
const MU: f64 = 0.02;
const LIMIT: usize = 64 << 20;
const H: [f64; 3] = [0.25, 0.125, 0.375];
const LENGTH: [f64; 3] = [2., 0.75, 1.5];
const VOLUME: f64 = 2.25;
const DT: f64 = 0.01;

#[path = "voxel_open_momentum_contract/patches.rs"]
mod patches;

fn pressure(value: f64) -> Option<OpenFace> {
    Some(OpenFace::Pressure {
        pressure_pa: value,
        inflow: INFLOW,
    })
}

fn inlet(speed: f64) -> Option<OpenFace> {
    Some(OpenFace::VelocityInlet {
        speed_m_s: speed,
        inflow: INFLOW,
    })
}

fn config(gravity: [f64; 3]) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        memory_limit: LIMIT,
        gravity,
    }
}

fn materials() -> MaterialPair {
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    MaterialPair::new(fluid, fluid)
}

fn model(physics: Physics<'_>, gravity: [f64; 3], fraction: f64) -> Simulation {
    let grid = GridGeometry::new([8, 6, 4], H, [-1., 0., -0.5]).unwrap();
    Simulation::new_with_physics(
        grid.clone(),
        materials(),
        &vec![fraction; grid.cell_len()],
        config(gravity),
        physics,
    )
    .unwrap()
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a:e} vs {b:e}");
}

fn check_stages(balance: OpenMomentum) {
    for d in 0..3 {
        close(
            balance.pressure_residual_ns[d],
            balance.pressure_discretization_ns[d],
        );
        close(
            balance.viscosity_residual_ns[d],
            -balance.solid_normal_ns[d] - balance.constrained_shear_ns[d],
        );
        close(
            balance.operator_residual_ns[d],
            balance.transport_residual_ns[d],
        );
        assert!(
            balance.closure_ns[d].abs() < 1e-11,
            "momentum closure on axis {d}: {balance:?}"
        );
        close(
            balance.residual_ns[d],
            balance.transport_residual_ns[d]
                + balance.pressure_residual_ns[d]
                + balance.viscosity_residual_ns[d],
        );
    }
}

#[test]
fn developed_sections_account_for_transverse_gradients_at_fixed_walls() {
    // A transverse body force and constant pressures across both end
    // planes induce cross-flow. This deliberately breaks axial invariance
    // so the developed operator's wall reaction differs from 2 μ ∂ₙuₙ.
    let mut open = OpenBoundaries::default();
    open.0[0] = [pressure(2.), pressure(0.)];
    let mut flow = model(
        Physics {
            open_boundaries: open,
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            periodic_axes: [false, false, true],
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        [0., -1., 0.],
        1.,
    );
    flow.enable_developed_pressure_ends().unwrap();
    let mut difference = 0_f64;
    for _ in 0..4 {
        let (_, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        check_stages(audit);
        for side in 0..2 {
            let applied = audit.viscosity_ns[1][side];
            let estimate = audit.viscosity_trace_ns[1][side];
            difference = difference.max((applied - estimate).abs());
        }
    }
    assert!(difference > 1e-8, "{difference:e}");
}

#[test]
fn accelerating_plug_includes_the_prescribed_half_cell_on_every_side() {
    for d in 0..3 {
        let area = VOLUME / LENGTH[d];
        let half = 0.5 * H[d];
        for side in [0, 1] {
            let sign = if side == 0 { 1. } else { -1. };
            let mut open = OpenBoundaries::default();
            open.0[d][side] = inlet(0.1);
            open.0[d][1 - side] = pressure(7.);
            let mut gravity = [0.; 3];
            gravity[d] = 0.35;
            let mut flow = model(
                Physics {
                    open_boundaries: open,
                    momentum_transport: MomentumTransport::Centered,
                    ..Default::default()
                },
                gravity,
                1.,
            );
            flow.enable_inlet_ramp(4. * DT).unwrap();
            // The four endpoints of the cubic ease in units of 1/32.
            let mut previous = 0.;
            for numerator in [5., 16., 27., 32., 32.] {
                let (_, a) = flow.step_with_open_momentum(DT, |_| false).unwrap();
                let speed = sign * 0.1 * numerator / 32.;
                let change = speed - previous;
                let gradient = sign * RHO * (change / DT - gravity[d]);
                close(a.momentum_before_ns[d], RHO * VOLUME * previous);
                close(a.momentum_after_ns[d], RHO * VOLUME * speed);
                close(a.pressure_pa[d][side], 7. + gradient * (LENGTH[d] - half));
                close(a.pressure_face_pa[d][side], 7. + gradient * LENGTH[d]);
                close(a.pressure_ns[d][1 - side], -sign * 7. * area * DT);
                close(a.prescribed_change_ns[d], RHO * half * area * change);
                close(
                    a.gravity_ns[d],
                    RHO * (LENGTH[d] - half) * area * gravity[d] * DT,
                );
                close(a.viscosity_ns[d][side], 0.);
                close(a.viscosity_ns[d][1 - side], 0.);
                close(a.viscosity_trace_ns[d][side], 0.);
                close(a.viscosity_trace_ns[d][1 - side], 0.);
                close(a.residual_ns[d], 0.);
                check_stages(a);
                previous = speed;
            }
        }
    }
}

#[test]
fn pressure_driven_channel_matches_first_wall_impulse() {
    for d in 0..3 {
        let normal = (d + 1) % 3;
        let mut walls = NoSlipWalls::default();
        walls.0[normal] = [true; 2];
        let mut open = OpenBoundaries::default();
        open.0[d] = [pressure(2.), pressure(5.)];
        let mut periodic = [false; 3];
        periodic[(d + 2) % 3] = true;
        let mut flow = model(
            Physics {
                open_boundaries: open,
                periodic_axes: periodic,
                no_slip_walls: walls,
                ..Default::default()
            },
            [0.; 3],
            1.,
        );
        let area = VOLUME / LENGTH[d];
        let speed = -3. * DT / (RHO * LENGTH[d]);
        let (_, first) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        close(first.pressure_ns[d][0], 2. * DT * area);
        close(first.pressure_ns[d][1], -5. * DT * area);
        close(first.momentum_after_ns[d], RHO * VOLUME * speed);
        close(first.wall_shear_ns[d], 0.);
        check_stages(first);
        let (_, second) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        // Both tangential wall rows have speed U at half-cell distance.
        let shear = -4. * MU * speed / H[normal] * (VOLUME / LENGTH[normal]) * DT;
        close(second.wall_shear_ns[d], shear);
        close(
            second.momentum_after_ns[d],
            2. * RHO * VOLUME * speed + shear,
        );
        close(second.residual_ns[d], 0.);
        check_stages(second);
    }
}

#[test]
fn hydrostatic_gas_load_equals_displaced_weight_at_two_pressure_offsets() {
    let grid = GridGeometry::new([8, 6, 4], H, [-1., 0., -0.5]).unwrap();
    let solid = rheon::SolidBox::new(&grid, [3, 2, 1], [5, 4, 3]).unwrap();
    let displaced = 8. * grid.cell_volume();
    let g = 0.4;
    let pair = MaterialPair::new(
        MaterialProperties::new(980., 0.5).unwrap(),
        MaterialProperties::new(RHO, MU).unwrap(),
    );
    let gas = |pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 0.,
                ..INFLOW
            },
        })
    };
    for offset in [0., 12.] {
        let mut open = OpenBoundaries::default();
        open.0[0] = [gas(offset), gas(offset + RHO * g * LENGTH[0])];
        let mut flow = Simulation::new_with_physics(
            grid.clone(),
            pair,
            &vec![0.; grid.cell_len()],
            config([g, 0., 0.]),
            Physics {
                open_boundaries: open,
                solid_box: Some(solid),
                ..Default::default()
            },
        )
        .unwrap();
        let (_, a) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        let weight_per_volume = RHO * g * DT;
        close(a.momentum_after_ns[0], 0.);
        close(a.solid_pressure_ns[0], -weight_per_volume * displaced);
        // Gravity and the normal pressure update skip both constrained
        // half cells at each of the four pairs of solid faces.
        let fixed = 4. * grid.cell_volume();
        close(
            a.gravity_ns[0],
            weight_per_volume * (VOLUME - displaced - fixed),
        );
        close(a.pressure_discretization_ns[0], weight_per_volume * fixed);
        check_stages(a);
    }
}

#[test]
fn inlet_edge_wall_shear_does_not_accelerate_a_prescribed_velocity() {
    for side in [0, 1] {
        let mut open = OpenBoundaries::default();
        open.0[0][side] = inlet(0.25);
        open.0[0][1 - side] = pressure(0.);
        let mut walls = NoSlipWalls::default();
        walls.0[1] = [true; 2];
        let mut flow = model(
            Physics {
                open_boundaries: open,
                no_slip_walls: walls,
                ..Default::default()
            },
            [0.; 3],
            1.,
        );
        let (_, a) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        let speed = if side == 0 { 0.25 } else { -0.25 };
        let shear = -4. * MU * speed / H[1] * (VOLUME / LENGTH[1]) * DT;
        close(a.wall_shear_ns[0], shear);
        close(a.constrained_shear_ns[0], shear * 0.5 * H[0] / LENGTH[0]);
        check_stages(a);
    }
}

#[test]
fn inlet_viscous_traction_matches_prescribed_work_on_both_sides() {
    for side in [0, 1] {
        let mut open = OpenBoundaries::default();
        open.0[0][side] = inlet(0.25);
        open.0[1][0] = pressure(0.);
        for momentum_transport in [
            MomentumTransport::DonorCell,
            MomentumTransport::LimitedLinear,
            MomentumTransport::Centered,
        ] {
            let mut flow = model(
                Physics {
                    open_boundaries: open,
                    momentum_transport,
                    ..Default::default()
                },
                [0.; 3],
                1.,
            );
            let (r, a) = flow.step_with_open_momentum(DT, |_| false).unwrap();
            let speed = if side == 0 { 0.25 } else { -0.25 };
            assert!(a.viscosity_ns[0][side].abs() > 1e-6);
            close(
                r.viscosity.prescribed_work_j,
                speed * a.viscosity_ns[0][side],
            );
            assert_eq!(a.viscosity_ns[1][0], 0.);
            close(a.viscosity_trace_ns[0][side], a.viscosity_ns[0][side]);
            assert!(a.viscosity_trace_ns[1][0].abs() > 1e-6);
            check_stages(a);
        }
    }
}

#[test]
fn rejected_trials_leave_no_impulse_in_the_accepted_interval() {
    let mut open = OpenBoundaries::default();
    open.0[0] = [inlet(0.1), pressure(0.)];
    let mut walls = NoSlipWalls::default();
    walls.0[1] = [true; 2];
    let new = || {
        model(
            Physics {
                open_boundaries: open,
                no_slip_walls: walls,
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            [0.; 3],
            1.,
        )
    };
    let (report, accepted) = new().step_with_open_momentum(1., |_| false).unwrap();
    assert!(report.attempts > 1);
    let (replay, expected) = new().step_with_open_momentum(report.dt, |_| false).unwrap();
    assert_eq!(replay.attempts, 1);
    assert_eq!(accepted, expected);
    check_stages(accepted);
}

fn starting_channel(duration: f64) -> Simulation {
    let mut open = OpenBoundaries::default();
    open.0[0] = [inlet(0.1), pressure(0.)];
    let mut flow = model(
        Physics {
            open_boundaries: open,
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        [0.; 3],
        1.,
    );
    flow.enable_integrated_inlet_ramp(duration).unwrap();
    flow
}

// A liquid front entering a gas-filled domain allows an independent
// mass check even though the open momentum audit requires a pure phase.
fn displacement_flow(memory_limit: usize) -> Simulation {
    let grid = GridGeometry::new([8, 6, 4], H, [0.; 3]).unwrap();
    let mut open = OpenBoundaries::default();
    open.0[0] = [inlet(0.1), pressure(0.)];
    Simulation::new_with_physics(
        grid.clone(),
        MaterialPair::new(
            MaterialProperties::new(RHO, MU).unwrap(),
            MaterialProperties::new(1., MU).unwrap(),
        ),
        &vec![0.; grid.cell_len()],
        VoxelMaterialConfig {
            memory_limit,
            ..config([0.; 3])
        },
        Physics {
            open_boundaries: open,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn integrated_displacement_pressure_removes_only_the_initial_gas_impulse() {
    let mut flow = displacement_flow(LIMIT);
    flow.enable_integrated_inlet_ramp(2. * DT).unwrap();
    let step = flow.step(DT, |_| false).unwrap();
    assert_eq!(step.dt, DT);
    // Gas density is 1 kg/m³. Only the first cell acquires liquid, so
    // its first interior face picks up half the additional cell mass.
    // The incoming mass retains the momentum it carried at the mean speed.
    let mean = 0.1 * 3. / 16.;
    let end = 0.05;
    let area = H[1] * H[2];
    let initial_mass = area * H[0];
    let added_mass = 0.5 * (RHO - 1.) * area * mean * DT;
    for row in flow.state().pressure().unwrap().as_chunks::<8>().0 {
        for (i, cells) in row.windows(2).enumerate() {
            let added = if i == 0 { added_mass } else { 0. };
            let expected = (initial_mass + added) * end - added * mean;
            let impulse = (cells[0] - cells[1]) * area * DT;
            assert!(
                (impulse - expected).abs() < 1e-12,
                "gap {i}: {impulse:e} vs {expected:e}"
            );
        }
    }
}

#[test]
fn integrated_startup_transports_incoming_liquid_and_displaced_gas_masses() {
    let mut flow = displacement_flow(LIMIT);
    flow.enable_integrated_inlet_ramp(2. * DT).unwrap();
    let area = VOLUME / LENGTH[0];
    let mut liquid = 0.;
    // Successive half-ramp means follow by symmetry. The front is still
    // several cells upstream of the outlet at the end of the third step.
    for fraction in [3. / 16., 13. / 16., 1.] {
        let step = flow.step(DT, |_| false).unwrap();
        let mean = 0.1 * fraction;
        let swept = area * mean * DT;
        liquid += swept;
        let [input, output] = step.transport.open_exchange[0];
        assert!((input.volume_in_m3[0] - swept).abs() < 1e-12);
        assert!((output.volume_out_m3[1] - swept).abs() < 1e-12);
        assert!((input.momentum_in_kg_m_s[0] - RHO * swept * mean).abs() < 1e-12);
        assert!((output.momentum_out_kg_m_s[0] - swept * mean).abs() < 1e-12);
        assert!((step.phase_masses[0] - RHO * liquid).abs() < 1e-12);
        assert!((step.phase_masses[1] - (VOLUME - liquid)).abs() < 1e-12);
    }
}

#[test]
fn integrated_sample_respects_the_host_payload_limit_before_resetting_velocity() {
    let measured = displacement_flow(LIMIT);
    let bytes = measured.allocated_bytes();
    let required =
        bytes + Simulation::integrated_inlet_payload(measured.state().geometry()).unwrap();
    let limit = required - 1;
    let mut tight = displacement_flow(limit);
    assert_eq!(
        tight.enable_integrated_inlet_ramp(DT),
        Err(Error::BufferLimit { required, limit })
    );
    assert_eq!(tight.allocated_bytes(), bytes);
    assert_eq!(tight.inlet_ramp_duration_s(), None);
    assert_eq!(
        tight.state().velocity(rheon::Axis::X),
        measured.state().velocity(rheon::Axis::X)
    );
    let mut exact = displacement_flow(required);
    exact.enable_integrated_inlet_ramp(DT).unwrap();
    assert_eq!(exact.allocated_bytes(), required);
}

#[test]
fn integrated_startup_wall_shear_samples_mean_speed_before_projection() {
    let mut flow = starting_channel(2. * DT);
    let (step, a) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    // From rest to half speed, the cubic has mean 3/16 of the target.
    // Before diffusion the channel has a uniform advecting velocity.
    let mean = 0.1 * 3. / 16.;
    let shear = -4. * MU * mean / H[1] * (VOLUME / LENGTH[1]) * DT;
    let fixed = shear * 0.5 * H[0] / LENGTH[0];
    close(a.wall_shear_ns[0], shear);
    close(a.constrained_shear_ns[0], fixed);
    close(step.viscosity.prescribed_work_j, -fixed * mean);
    close(
        a.prescribed_change_ns[0],
        RHO * 0.5 * H[0] * (VOLUME / LENGTH[0]) * 0.05,
    );
    close(a.momentum_before_ns[0], 0.);
    close(a.momentum_after_ns[0], RHO * VOLUME * 0.05);
    check_stages(a);
}

#[test]
fn cancelled_and_shortened_intervals_recompute_the_integrated_stage() {
    let duration = 0.5;
    let mut flow = starting_channel(duration);
    let mut control = starting_channel(duration);
    flow.step(DT, |_| false).unwrap();
    control.step(DT, |_| false).unwrap();
    let bytes = flow.allocated_bytes();
    for point in [
        Stage::Transport,
        Stage::Viscosity,
        Stage::Projection,
        Stage::BeforeCommit,
    ] {
        assert!(matches!(
            flow.step_with_open_momentum(DT, |stage| stage == point),
            Err(Error::Cancelled)
        ));
        assert_eq!(
            flow.state().open_boundaries(),
            control.state().open_boundaries()
        );
        assert_eq!(flow.state().pressure(), control.state().pressure());
        for axis in [rheon::Axis::X, rheon::Axis::Y, rheon::Axis::Z] {
            assert_eq!(flow.state().velocity(axis), control.state().velocity(axis));
        }
        assert_eq!(flow.last_report().unwrap().generation, 1);
        assert_eq!(flow.state().time(), DT);
    }
    // The requested interval extends past the ramp. Viscous stability
    // shortens it, so replaying just the accepted interval must agree.
    let (step, accepted) = flow.step_with_open_momentum(1., |_| false).unwrap();
    assert!(step.attempts > 1 && step.time < duration);
    let (replay, expected) = control.step_with_open_momentum(step.dt, |_| false).unwrap();
    assert_eq!(replay.attempts, 1);
    assert_eq!(accepted, expected);
    assert_eq!(step.transport.open_exchange, replay.transport.open_exchange);
    assert_eq!(flow.allocated_bytes(), bytes);
    let distance = |time: f64| {
        let s = time / duration;
        0.1 * duration * (s.powi(3) - 0.5 * s.powi(4))
    };
    let volume = VOLUME / LENGTH[0] * (distance(step.time) - distance(DT));
    close(step.transport.open_exchange[0][0].volume_in_m3[0], volume);
    check_stages(accepted);
}

#[test]
fn unsupported_models_leave_the_state_untouched() {
    let mut open = OpenBoundaries::default();
    open.0[0] = [inlet(0.1), pressure(0.)];
    let mut mixed_inflow = open;
    mixed_inflow.0[0][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            ..INFLOW
        },
    });
    for (boundaries, phase) in [
        (OpenBoundaries::default(), 1.),
        (open, 0.5),
        (mixed_inflow, 1.),
    ] {
        let mut sim = model(
            Physics {
                open_boundaries: boundaries,
                ..Default::default()
            },
            [0.; 3],
            phase,
        );
        assert!(matches!(
            sim.step_with_open_momentum(DT, |_| false),
            Err(Error::UnsupportedOpenMomentum)
        ));
        assert_eq!(sim.state().generation(), 0);
        assert!(sim.last_report().is_none());
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod bracket {
    use super::*;
    use rheon::{
        Axis, CollisionMesh, CutCellGeometry, MeshPolicy,
        mesh_import::{MeshPlacement, import_mesh},
        voxel_material::PressureBackend,
    };

    fn bracket(backend: PressureBackend, ramp: bool) -> Simulation {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/scenes/cut-bracket.obj");
        let obj = import_mesh(&path, MeshPlacement::default()).unwrap();
        let mesh =
            CollisionMesh::new(obj.vertices, obj.triangles, MeshPolicy::TwoSidedSurface).unwrap();
        let grid = GridGeometry::new([16; 3], [0.0625; 3], [0.; 3]).unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
        let mut open = OpenBoundaries::default();
        open.0[0] = [inlet(0.1), pressure(0.)];
        let mut flow = Simulation::new_with_cut_cells(
            grid.clone(),
            materials(),
            &vec![1.; grid.cell_len()],
            config([0.; 3]),
            Physics {
                open_boundaries: open,
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            backend,
            &cut,
        )
        .unwrap();
        if ramp {
            flow.enable_inlet_ramp(4. * DT).unwrap();
        }
        flow.enable_planar_wall_traction().unwrap();
        if backend.is_cuda() {
            flow.enable_cuda_bulk(LIMIT).unwrap();
        }
        flow
    }

    #[test]
    fn bracket_separates_gradient_and_blocked_face_impulses_without_changing_the_solution() {
        for ramp in [false, true] {
            let mut flow = bracket(PressureBackend::Multigrid, ramp);
            let mut reference = bracket(PressureBackend::Multigrid, ramp);
            let bytes = flow.allocated_bytes();
            assert!(matches!(
                flow.step_with_open_momentum(DT, |stage| stage == Stage::BeforeCommit),
                Err(Error::Cancelled)
            ));
            assert_eq!(flow.state().generation(), 0);
            let mut largest = [0_f64; 3];
            let mut closure = [0_f64; 3];
            for _ in 0..4 {
                let (report, a) = flow.step_with_open_momentum(DT, |_| false).unwrap();
                reference.step(DT, |_| false).unwrap();
                assert_eq!(flow.state().pressure(), reference.state().pressure());
                for axis in [Axis::X, Axis::Y, Axis::Z] {
                    assert_eq!(
                        flow.state().velocity(axis),
                        reference.state().velocity(axis)
                    );
                }
                let solid = report.solid_load.unwrap();
                close(
                    a.solid_pressure_ns[0],
                    solid.pressure.force_n[0] * report.dt,
                );
                close(
                    a.solid_viscosity_ns[0],
                    solid.viscosity.force_n[0] * report.dt,
                );
                check_stages(a);
                for (observed, value) in closure.iter_mut().zip(a.closure_ns) {
                    *observed = observed.max(value.abs());
                }
                for (observed, value) in largest.iter_mut().zip([
                    a.pressure_discretization_ns[0],
                    a.solid_normal_ns[0],
                    a.transport_residual_ns[0],
                ]) {
                    *observed = observed.max(value.abs());
                }
            }
            eprintln!(
                "OPEN MOMENTUM ramp={ramp} peak pressure, normal, transport differences {largest:?} closure {closure:?}"
            );
            assert!(largest[0] > 1e-10 && largest[1] > 1e-10);
            assert_eq!(flow.allocated_bytes(), bytes);
        }
    }

    #[test]
    #[ignore = "requires CUDA hardware and the cuda feature"]
    fn bracket_audit_matches_cuda() {
        let mut cpu = bracket(PressureBackend::Multigrid, true);
        let mut gpu = bracket(PressureBackend::CudaMultigrid, true);
        for _ in 0..4 {
            let (_, a) = cpu.step_with_open_momentum(DT, |_| false).unwrap();
            let (_, b) = gpu.step_with_open_momentum(DT, |_| false).unwrap();
            for d in 0..3 {
                close(a.momentum_after_ns[d], b.momentum_after_ns[d]);
                close(
                    a.pressure_discretization_ns[d],
                    b.pressure_discretization_ns[d],
                );
                close(a.solid_normal_ns[d], b.solid_normal_ns[d]);
                close(a.dual_exterior_ns[d], b.dual_exterior_ns[d]);
                close(a.dual_blocked_ns[d], b.dual_blocked_ns[d]);
                close(a.residual_ns[d], b.residual_ns[d]);
            }
            check_stages(b);
        }
    }

    #[test]
    #[ignore = "requires CUDA hardware and the cuda feature"]
    fn integrated_bracket_stage_matches_cuda_bulk_through_the_ramp_end() {
        let duration = 2.5 * DT;
        let mut cpu = bracket(PressureBackend::Multigrid, false);
        let mut gpu = bracket(PressureBackend::CudaMultigrid, false);
        cpu.enable_integrated_inlet_ramp(duration).unwrap();
        gpu.enable_integrated_inlet_ramp(duration).unwrap();
        assert!(gpu.uses_cuda_momentum() && gpu.uses_cuda_viscosity());
        let mut volume = 0.;
        let mut peak = 0_f64;
        for _ in 0..4 {
            let (reference, a) = cpu.step_with_open_momentum(DT, |_| false).unwrap();
            let (step, b) = gpu.step_with_open_momentum(DT, |_| false).unwrap();
            assert_eq!(step.dt, DT);
            assert_eq!(step.dt, reference.dt);
            check_stages(a);
            check_stages(b);
            let inlet = step.transport.open_exchange[0][0];
            let swept = inlet.volume_in_m3[0];
            volume += swept;
            close(
                swept,
                reference.transport.open_exchange[0][0].volume_in_m3[0],
            );
            // Inlet area is 1 m², so swept volume divided by dt gives
            // the mean speed used for this interval's momentum transfer.
            close(inlet.momentum_in_kg_m_s[0], RHO * swept * swept / DT);
            for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
                close(a.momentum_after_ns[d], b.momentum_after_ns[d]);
                close(a.solid_pressure_ns[d], b.solid_pressure_ns[d]);
                close(a.solid_viscosity_ns[d], b.solid_viscosity_ns[d]);
                close(a.dual_exterior_ns[d], b.dual_exterior_ns[d]);
                close(a.dual_blocked_ns[d], b.dual_blocked_ns[d]);
                let reference = cpu.state().velocity(axis);
                for (u, v) in gpu.state().velocity(axis).iter().zip(reference) {
                    peak = peak.max((u - v).abs());
                }
            }
        }
        eprintln!("INTEGRATED bracket volume={volume:e} CPU/CUDA velocity difference={peak:e}");
        assert!((volume - 0.1 * (4. * DT - duration / 2.)).abs() < 1e-12);
        assert!(peak < 1e-9);
    }
}
