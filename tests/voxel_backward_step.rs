//! The attached step removes different areas from the inlet and floor.
//! A pressure datum change must cancel on the combined wet boundary.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        AlignedWallLoad, BackwardStep, MaterialProperties, MomentumTransport,
        OpenSstSimulation as Flow, PressureBackend, SstInflow, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialStage as Stage,
    },
};

const N: [usize; 3] = [10, 7, 4];
const H: [f64; 3] = [0.125, 0.0625, 0.1875];
const LIP: usize = 4;
const HEIGHT: usize = 3;
const CELLS: usize = N[0] * N[1] * N[2];
const WET: usize = CELLS - LIP * HEIGHT * N[2];
const DT: f64 = 0.002;
const SPEED: f64 = 0.5;
const MU: f64 = 0.000375;
const BASE: SstInflow = SstInflow {
    k: 0.004,
    omega: 5.,
};

fn step() -> BackwardStep {
    BackwardStep {
        lip: LIP,
        height: HEIGHT,
        fluid: MaterialProperties::new(1.5, MU).unwrap(),
        inlet_speed_m_s: SPEED,
        outlet_pressure_pa: 1.25,
        inlet: SstInflow {
            k: 0.012,
            omega: 7.,
        },
        outlet: BASE,
        momentum: MomentumTransport::LimitedLinear,
        pressure_backend: PressureBackend::Cpu,
    }
}

fn new(case: BackwardStep) -> Result<Flow, Error> {
    with_limit(case, 16 << 20)
}

fn with_limit(case: BackwardStep, memory_limit: usize) -> Result<Flow, Error> {
    Flow::new_with_backward_step(
        GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap(),
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-12,
                absolute_residual: 1e-13,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit,
        },
        case,
        &[BASE.k; CELLS],
        &[BASE.omega; CELLS],
    )
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-13 + 2e-10 * expected.abs(),
        "{actual:e} vs {expected:e}"
    );
}

#[test]
fn startup_projects_the_open_part_of_the_inlet_and_resolves_the_lip() {
    let mut flow = new(step()).unwrap();
    let s = flow.state();
    assert_eq!(s.backward_step_cells(), Some([LIP, HEIGHT]));
    assert_eq!(s.periodic_axes(), [false, false, true]);
    assert_eq!(s.generation(), 0);
    assert_eq!(flow.wall_distance_m([0, 0, 0]), None);
    assert_eq!(flow.wall_distance_m([0, HEIGHT, 0]), Some(H[1] / 2.));
    assert_eq!(flow.wall_distance_m([LIP, HEIGHT - 1, 0]), Some(H[0] / 2.));
    close(
        flow.wall_distance_m([LIP, HEIGHT, N[2] - 1]).unwrap(),
        H[0].hypot(H[1]) / 2.,
    );
    let mut discharge = 0.;
    for z in 0..N[2] {
        for y in 0..N[1] {
            let u = |x| s.velocity(Axis::X)[s.geometry().face_index(Axis::X, [x, y, z]).unwrap()];
            assert_eq!(u(0), if y < HEIGHT { 0. } else { SPEED });
            if y < HEIGHT {
                assert_eq!(u(LIP), 0.);
            }
            discharge += u(N[0]) * H[1] * H[2];
        }
    }
    let expected = SPEED * ((N[1] - HEIGHT) * N[2]) as f64 * H[1] * H[2];
    assert!((discharge - expected).abs() < 1e-10);
    let (result, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    close(
        result.transport.open_exchange[0][0].volume_in_m3[1],
        expected * DT,
    );
    let swept = expected * DT / (WET as f64 * H.iter().product::<f64>());
    close(flow.report().unwrap().k.inflow, step().inlet.k * swept);
    for residual in audit.closure_ns {
        close(residual, 0.);
    }
}

// Parallel streams above the step. Both speed and incoming scalar data
// vary across the inlet, so the advected mean must be flux weighted.
fn profile(axis: Axis, [_, y, z]: [usize; 3]) -> f64 {
    if axis == Axis::X && y >= HEIGHT {
        (y + 1 - HEIGHT) as f64 / 8. + (z + 1) as f64 / 32.
    } else {
        0.
    }
}

fn reservoir([_, y, z]: [usize; 3]) -> SstInflow {
    SstInflow {
        k: 0.002 * (y + 1) as f64,
        omega: 4. + 0.5 * z as f64,
    }
}

fn profiled(case: BackwardStep) -> Flow {
    let mut flow = new(case).unwrap();
    flow.initialize_profiled_inlet(Axis::X, false, profile, |_, _| 0.)
        .unwrap();
    let mut seen = [[false; N[1]]; N[2]];
    flow.set_inflow_profile(Axis::X, false, |p @ [x, y, z]| {
        assert_eq!(x, 0);
        assert!(y >= HEIGHT && !seen[z][y]);
        seen[z][y] = true;
        reservoir(p)
    })
    .unwrap();
    assert_eq!(
        seen.into_iter().flatten().filter(|&v| v).count(),
        (N[1] - HEIGHT) * N[2]
    );
    flow
}

#[test]
fn nonuniform_inlet_transports_both_scalars_and_accounts_for_fixed_wall_samples() {
    let mut flow = profiled(step());
    let (result, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(result.dt, DT);
    let mut inlet = [0.; 2];
    let mut swept = 0.;
    let mut reaction = 0.;
    for z in 0..N[2] {
        for y in HEIGHT..N[1] {
            let p = [0, y, z];
            let u = profile(Axis::X, p);
            let q = reservoir(p);
            let weight = u * DT / (H[0] * WET as f64);
            swept += weight;
            inlet[0] += weight * q.k;
            inlet[1] += weight * q.omega;
            if y == HEIGHT || y + 1 == N[1] {
                // Half the shear on the first panel of each wall acts on
                // a prescribed velocity at the inflow edge.
                reaction -= DT * MU * H[0] * H[2] / H[1] * u;
            }
        }
    }
    close(audit.constrained_shear_ns[0], reaction);
    assert!(result.solid_load.unwrap().viscosity.force_n[0] > 0.);
    assert!(audit.wall_shear_ns[0] < 0.);
    let v = result.viscosity;
    assert!(v.dissipation > 0. && v.identity_error <= v.arithmetic_budget);
    assert!(v.work_error <= v.work_budget);
    assert!(flow.eddy_viscosity().unwrap().mean_m2_s > 0.);
    let r = flow.report().unwrap();
    assert!(r.strain_production > 0.);
    close(r.bulk_work, r.molecular_bulk_work + r.strain_production);
    for (b, old, gain) in [(r.k, BASE.k, inlet[0]), (r.omega, BASE.omega, inlet[1])] {
        close(b.inflow, gain);
        close(b.outflow, old * swept);
        close(
            b.after,
            old + gain - old * swept + b.production - b.destruction + b.wall + b.cross_diffusion,
        );
    }
}

#[test]
fn gauge_shift_on_wet_openings_and_floor_balances_the_two_step_faces() {
    let delta = 2.;
    let first = step();
    let second = BackwardStep {
        outlet_pressure_pa: first.outlet_pressure_pa + delta,
        ..first
    };
    let mut low = profiled(first);
    let mut high = profiled(second);
    let (s0, a) = low.step_with_open_momentum(DT, |_| false).unwrap();
    let (s1, b) = high.step_with_open_momentum(DT, |_| false).unwrap();
    let span = N[2] as f64 * H[2];
    for (d, width, covered) in [
        (0, N[1] as f64 * H[1], HEIGHT as f64 * H[1]),
        (1, N[0] as f64 * H[0], LIP as f64 * H[0]),
    ] {
        let change = |side: usize| b.pressure_ns[d][side] - a.pressure_ns[d][side];
        close(change(0), delta * span * (width - covered) * DT);
        close(change(1), -delta * span * width * DT);
        let force =
            s1.solid_load.unwrap().pressure.force_n[d] - s0.solid_load.unwrap().pressure.force_n[d];
        close(force, -delta * span * covered);
        close(change(0) + change(1), DT * force);
        close(a.closure_ns[d], 0.);
        close(b.closure_ns[d], 0.);
    }
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        for (&u, &v) in low
            .state()
            .velocity(axis)
            .iter()
            .zip(high.state().velocity(axis))
        {
            assert!((u - v).abs() < 1e-10);
        }
    }
}

#[test]
fn blocked_normal_or_tangential_inlet_data_are_rejected_without_replacing_the_seed() {
    let mut flow = new(step()).unwrap();
    let seed = flow.state().velocity(Axis::X).to_vec();
    let bytes = flow.allocated_bytes();
    for blocked in [Axis::X, Axis::Y, Axis::Z] {
        let sample = |axis, p| {
            if axis == blocked && p == [0, 1, 1] {
                1.
            } else {
                profile(axis, p)
            }
        };
        assert_eq!(
            flow.initialize_profiled_inlet(Axis::X, false, sample, sample),
            Err(Error::InvalidSettings)
        );
        assert_eq!(flow.state().velocity(Axis::X), seed);
        assert_eq!(flow.state().profiled_inlet(), None);
        assert_eq!(flow.allocated_bytes(), bytes);
    }
    flow.initialize_profiled_inlet(Axis::X, false, profile, |_, _| 0.)
        .unwrap();
    flow.step(DT, |_| false).unwrap();
    let report = flow.report();
    let pressure = flow.state().pressure().unwrap().to_vec();
    assert!(matches!(
        flow.step_with_open_momentum(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(flow.state().generation(), 1);
    assert_eq!(flow.state().pressure().unwrap(), pressure);
    assert_eq!(flow.report(), report);
}

#[test]
fn invalid_step_extents_or_boundary_data_do_not_produce_a_simulation() {
    let base = step();
    for (lip, height) in [(0, HEIGHT), (N[0], HEIGHT), (LIP, 0), (LIP, N[1])] {
        assert_eq!(
            new(BackwardStep {
                lip,
                height,
                ..base
            })
            .err(),
            Some(Error::IncompatibleSolidGeometry)
        );
    }
    for high in [false, true] {
        let mut case = base;
        if high {
            case.outlet_pressure_pa = f64::NAN;
        } else {
            case.inlet_speed_m_s = 0.;
        }
        assert_eq!(
            new(case).err(),
            Some(Error::InvalidOpenFace {
                axis: Axis::X,
                high
            })
        );
    }
    assert_eq!(
        new(BackwardStep {
            momentum: MomentumTransport::Incremental,
            ..base
        })
        .err(),
        Some(Error::UnsupportedIncrementalPressure)
    );
}

#[test]
fn accepted_panels_trace_the_predictor_and_both_scalar_fluxes() {
    let mut flow = profiled(step());
    let mut control = profiled(step());
    let bytes = flow.allocated_bytes();
    assert!(matches!(
        flow.step_with_wall_loads(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(flow.state().generation(), 0);
    assert!(flow.report().is_none());
    let mut seen = std::collections::HashSet::new();
    let (step, audit, loads) = flow.step_with_wall_loads(DT, |_| false).unwrap();
    let (_, plain) = control.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(audit, plain);
    assert_eq!(control.fields(), flow.fields());
    assert_eq!(flow.allocated_bytes(), bytes);
    let state = flow.state();
    let pressure = state.pressure().unwrap();
    let mut solid = [0.; 3];
    let mut shear = [0.; 3];
    let mut wall = [0.; 3];
    let mut flux = [0.; 2];
    assert_eq!(loads.len(), (2 * N[0] + HEIGHT) * N[2]);
    for panel in loads {
        let [x, y, z] = panel.face;
        let (d, interior) = match (panel.axis, panel.high) {
            (Axis::X, true) if x == LIP && y < HEIGHT => (0, true),
            (Axis::Y, true) if x < LIP && y == HEIGHT => (1, true),
            (Axis::Y, true) if x >= LIP && y == 0 => (1, false),
            (Axis::Y, false) if y == N[1] => (1, false),
            _ => panic!("unexpected wall {panel:?}"),
        };
        assert!(seen.insert((d, panel.face)));
        let p = [x, y - usize::from(!panel.high), z];
        let i = state.geometry().cell_index(p).unwrap();
        close(panel.cell_pressure_pa, pressure[i]);
        let nu = MU / 1.5;
        let half = H[d] / 2.;
        close(panel.k_flux, -nu * BASE.k / half);
        let omega_wall = 60. * nu / (0.075 * half * half);
        close(panel.omega_flux, nu * (omega_wall - BASE.omega) / half);
        // The seed is parallel, independent of X. Its first transport
        // increment vanishes even on the staggered grid.
        let expected = if d == 1 {
            MU * profile(Axis::X, p) / half
        } else {
            0.
        };
        close(panel.shear_pa[0], expected);
        close(panel.shear_pa[1], 0.);
        close(panel.shear_pa[2], 0.);
        let area_dt = H[1 - d] * H[2] * step.dt;
        if interior {
            solid[d] -= area_dt * panel.pressure_pa;
            shear[0] += area_dt * panel.shear_pa[0];
        } else {
            wall[0] -= area_dt * panel.shear_pa[0];
        }
        flux[0] += area_dt * panel.k_flux;
        flux[1] += area_dt * panel.omega_flux;
    }
    for d in 0..3 {
        close(solid[d], audit.solid_pressure_ns[d]);
        close(shear[d], audit.solid_viscosity_ns[d]);
        close(wall[d], audit.wall_shear_ns[d]);
    }
    let report = flow.report().unwrap();
    let volume = WET as f64 * H.iter().product::<f64>();
    close(flux[0] / volume, report.k.wall);
    close(flux[1] / volume, report.omega.wall);
}

#[test]
fn panel_capacity_is_charged_only_on_request() {
    let bytes = new(step()).unwrap().allocated_bytes();
    let panels = (2 * N[0] + HEIGHT) * N[2] * size_of::<AlignedWallLoad>();
    let mut flow = with_limit(step(), bytes + panels - 1).unwrap();
    assert!(matches!(
        flow.step_with_wall_loads(DT, |_| false),
        Err(Error::BufferLimit { .. })
    ));
    assert_eq!(flow.state().generation(), 0);
    flow.step_with_open_momentum(DT, |_| false).unwrap();
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires a CUDA device"]
fn cuda_pressure_and_stress_match_cpu_through_the_riser() {
    let mut cpu = profiled(step());
    let mut gpu = profiled(BackwardStep {
        pressure_backend: PressureBackend::CudaMultigrid,
        ..step()
    });
    gpu.enable_cuda_viscosity(64 << 20).unwrap();
    for _ in 0..4 {
        let (_, _, a) = cpu.step_with_wall_loads(DT, |_| false).unwrap();
        let (_, _, b) = gpu.step_with_wall_loads(DT, |_| false).unwrap();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!((x.axis, x.face, x.high), (y.axis, y.face, y.high));
            assert!((x.pressure_pa - y.pressure_pa).abs() < 1e-8);
            for d in 0..3 {
                close(x.shear_pa[d], y.shear_pa[d]);
            }
            close(x.k_flux, y.k_flux);
            close(x.omega_flux, y.omega_flux);
        }
        for (x, y) in [
            (cpu.fields().0, gpu.fields().0),
            (cpu.fields().1, gpu.fields().1),
        ] {
            for (&a, &b) in x.iter().zip(y) {
                close(a, b);
            }
        }
    }
}
