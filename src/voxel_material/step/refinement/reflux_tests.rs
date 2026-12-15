//! Independent impulse tests on the time step and on transport alone.
use super::{
    Axis, CutCellGeometry, Error, GridGeometry, RefinedCutCells, Simulation, Stage, State,
    WallBlock,
};
use crate::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};

const LIMIT: usize = 64 << 20;
const RHO: f64 = 3.25;
const W: f64 = 0.25;
const U: f64 = 0.5;
const DT: f64 = 1. / 128.;
const AREA: f64 = 1. / 8.;

fn fixture(n: [u64; 3], scheme: MomentumTransport, backend: PressureBackend) -> RefinedCutCells {
    let grid = GridGeometry::new(n, n.map(|x| 1. / x as f64), [0.; 3]).unwrap();
    let mut vertices = Vec::new();
    for d in 0..3 {
        for sign in [-1., 1.] {
            let mut point = [0.5; 3];
            point[d] += sign * 0.145;
            vertices.push(point);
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
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let constructor = if backend.is_cuda() && scheme == MomentumTransport::DonorCell {
        Simulation::new_with_subcycled_cut_cells
    } else {
        Simulation::new_with_cut_cells
    };
    let mut parent = constructor(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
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
    let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
    flow.enable_two_way();
    flow
}

fn slab(scheme: MomentumTransport, backend: PressureBackend) -> RefinedCutCells {
    let flow = fixture([8, 8, 16], scheme, backend);
    assert_eq!(flow.fine().refinement_axes(), [false, false, true]);
    flow
}

#[test]
fn periodic_cut_slab_requires_room_and_a_fixed_centered_solver() {
    let parent = |scheme| fixture([8, 8, 16], scheme, PressureBackend::Multigrid).parent;
    for (scheme, normal, pad) in [
        (MomentumTransport::Centered, Axis::X, 2),
        (MomentumTransport::Centered, Axis::Z, 8),
        (MomentumTransport::Incremental, Axis::Z, 2),
        (MomentumTransport::DonorCell, Axis::Z, 2),
    ] {
        assert!(matches!(
            RefinedCutCells::new_periodic_cut_slab(parent(scheme), normal, pad, LIMIT),
            Err(Error::UnsupportedWallRefinement)
        ));
    }
    let mut ordinary = slab(MomentumTransport::Centered, PressureBackend::Multigrid);
    assert!(ordinary.enable_cycle_interface_advection().is_err());
    let mut f = RefinedCutCells::new_periodic_cut_slab(ordinary.parent, Axis::Z, 2, LIMIT).unwrap();
    assert!(f.enable_adaptive_growth(4, 0.01).is_err());
    f.enable_two_way_with_pressure_passes(2, 2, 2);
    f.enable_zero_mean_subface_pressure().unwrap();
    f.enable_viscous_coupling().unwrap();
    f.enable_cubic_interface_shear().unwrap();
    f.enable_cycle_interface_advection().unwrap();
    assert!(f.enable_skew_interface_advection().is_err());
    assert!(f.enable_affine_interface_advection().is_err());
    assert!(matches!(
        f.step_with_periodic_energy(DT, |_| false),
        Err(Error::UnsupportedPeriodicFlow)
    ));
    assert_eq!(f.coarse().generation(), 0);
    assert_eq!(f.fine().generation(), 0);
}

#[test]
fn periodic_cut_slab_spans_transverse_axes_and_preserves_rest() {
    for axis in Axis::ALL {
        let parent = fixture(
            [16; 3],
            MomentumTransport::Centered,
            PressureBackend::Multigrid,
        )
        .parent;
        let mut f = RefinedCutCells::new_periodic_cut_slab(parent, axis, 2, LIMIT).unwrap();
        for d in 0..3 {
            if d == axis.index() {
                assert!(f.block().lower()[d] > 0 && f.block().upper()[d] < 16);
            } else {
                assert_eq!((f.block().lower()[d], f.block().upper()[d]), (0, 16));
            }
        }
        f.enable_two_way_with_pressure_passes(2, 2, 2);
        f.enable_zero_mean_subface_pressure().unwrap();
        f.enable_viscous_coupling().unwrap();
        f.enable_cubic_interface_shear().unwrap();
        f.enable_cycle_interface_advection().unwrap();
        let fixed = f.block();
        let report = f.step(DT, |_| false).unwrap();
        assert_eq!(f.block(), fixed);
        assert_eq!(report.fine.dt, DT);
        assert_eq!(report.interface_flux_error_m3_s, 0.);
        assert_eq!(report.fine.solid_load.unwrap().pressure.force_n, [0.; 3]);
        for state in [f.coarse(), f.fine()] {
            for a in Axis::ALL {
                assert!(state.velocity(a).iter().all(|&v| v == 0.));
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Signal {
    Incoming,
    Outgoing,
    Constant,
}

// A periodic strip carries tangential momentum across a slab of finer cells.
// u_z depends only on y, and u_x only on y and z. With zero viscosity the
// resulting flow has zero pressure gradient and never touches the solid.
fn seed(flow: &mut RefinedCutCells, signal: Signal, high: bool) {
    let low = flow.block().lower()[2];
    let top = flow.block().upper()[2];
    let outside = if high { top } else { low - 1 };
    let inside = if high { top - 1 } else { low };
    let sign = if high { 1. } else { -1. };
    let w = sign
        * W
        * if matches!(signal, Signal::Incoming) {
            -1.
        } else {
            1.
        };
    for (state, fine) in [
        (&mut flow.parent.state, false),
        (&mut flow.child.state, true),
    ] {
        let grid = &state.grid;
        let [nx, ny, nz] = grid.counts();
        let last = if high { nz - 1 } else { 0 };
        for y in 0..ny / 8 {
            for z in 0..=nz {
                for x in 0..nx {
                    let i = grid.face_index(Axis::Z, [x, y, z]).unwrap();
                    state.velocity[2][i] = w;
                }
            }
            for z in 0..nz {
                let u = match signal {
                    Signal::Incoming if !fine && z == outside => U,
                    // The fine pulse has the same cell mean, twice the exit speed.
                    Signal::Outgoing if fine && z == last => 2. * U,
                    Signal::Outgoing if !fine && z == inside => U,
                    Signal::Constant => U,
                    _ => 0.,
                };
                for x in 0..=nx {
                    let i = grid.face_index(Axis::X, [x, y, z]).unwrap();
                    state.velocity[0][i] = sign * u;
                }
            }
        }
    }
}

fn coordinates([nx, ny, nz]: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..nz).flat_map(move |z| (0..ny).flat_map(move |y| (0..nx).map(move |x| [x, y, z])))
}

// Integrate from physical wet volumes and the two bounding velocities,
// independently of the dual advection operators or applied corrections.
fn momentum(state: &State, axis: Axis, include: impl Fn([usize; 3]) -> bool) -> f64 {
    let grid = state.geometry();
    let volumes = state.cut_cell_geometry().unwrap().fluid_volumes();
    let mut total = 0.;
    for p in coordinates(grid.counts()).filter(|&p| include(p)) {
        let v = volumes[grid.cell_index(p).unwrap()];
        let mut high = p;
        high[axis.index()] += 1;
        total += 0.5 * RHO * v * (speed(state, axis, p) + speed(state, axis, high));
    }
    total
}

fn speed(state: &State, axis: Axis, face: [usize; 3]) -> f64 {
    state.velocity(axis)[state.geometry().face_index(axis, face).unwrap()]
}

fn composite(flow: &RefinedCutCells) -> f64 {
    let covered = flow.block().lower()[2]..flow.block().upper()[2];
    momentum(flow.coarse(), Axis::X, |p| !covered.contains(&p[2]))
        + momentum(flow.fine(), Axis::X, |_| true)
}

fn step(flow: &mut RefinedCutCells, dt: f64) {
    let step = flow.step(dt, |_| false).unwrap();
    for r in [step.coarse, step.fine] {
        assert_eq!(r.dt, dt);
        assert!(r.projection.actual_divergence_max < 1e-12);
        let load = r.solid_load.unwrap();
        assert_eq!(load.viscosity.force_n, [0.; 3]);
        assert!(load.pressure.force_n.iter().all(|v| v.abs() < 1e-13));
    }
    assert!(step.interface_flux_error_m3_s < 1e-15);
}

fn layers(flow: &RefinedCutCells, high: bool) -> (f64, f64) {
    let outside = if high {
        flow.block().upper()[2]
    } else {
        flow.block().lower()[2] - 1
    };
    let inside = if high {
        flow.fine().geometry().counts()[2] - 1
    } else {
        0
    };
    (
        momentum(flow.coarse(), Axis::X, |p| p[2] == outside),
        momentum(flow.fine(), Axis::X, |p| p[2] == inside),
    )
}

fn donor(signal: Signal, high: bool) {
    let mut flow = slab(MomentumTransport::DonorCell, PressureBackend::Multigrid);
    seed(&mut flow, signal, high);
    let sign = if high { 1. } else { -1. };
    let before = composite(&flow);
    assert_eq!(before, RHO * AREA * sign * U / 16.);
    step(&mut flow, DT);
    let (coarse, fine) = layers(&flow, high);
    let (received, remaining, trace) = match signal {
        Signal::Incoming => (fine, coarse, U),
        Signal::Outgoing => (coarse, fine, 2. * U),
        Signal::Constant => unreachable!(),
    };
    let expected = RHO * AREA * W * trace * DT * sign;
    let defect = composite(&flow) - before;
    assert!(
        (received - expected).abs() < 1e-14,
        "{signal:?} high={high} received={received} expected={expected} defect={defect}"
    );
    assert!((remaining - (before - expected)).abs() < 1e-14);
    assert!(defect.abs() < 1e-14, "{defect}");
}

#[test]
fn donor_pulse_leaving_either_interface() {
    for high in [true, false] {
        donor(Signal::Outgoing, high);
    }
}

#[test]
fn donor_pulse_entering_either_interface() {
    for high in [true, false] {
        donor(Signal::Incoming, high);
    }
}

#[test]
fn uniform_tangential_speed_crosses_both_interfaces_unchanged() {
    for scheme in [
        MomentumTransport::DonorCell,
        MomentumTransport::Centered,
        MomentumTransport::LimitedLinear,
        MomentumTransport::Incremental,
    ] {
        let mut flow = slab(scheme, PressureBackend::Multigrid);
        seed(&mut flow, Signal::Constant, true);
        step(&mut flow, DT);
        assert!((composite(&flow) - RHO * AREA * U).abs() < 1e-14);
        for state in [flow.coarse(), flow.fine()] {
            let grid = state.geometry();
            for axis in Axis::ALL {
                for p in coordinates(grid.face_counts(axis)) {
                    let expected = if p[1] < grid.counts()[1] / 8 {
                        [U, 0., W][axis.index()]
                    } else {
                        0.
                    };
                    assert!((speed(state, axis, p) - expected).abs() < 1e-14);
                }
            }
        }
    }
}

fn staged_pulses(scheme: MomentumTransport) {
    for (signal, high) in [(Signal::Incoming, false), (Signal::Outgoing, true)] {
        let mut flow = slab(scheme, PressureBackend::Multigrid);
        seed(&mut flow, signal, high);
        let before = composite(&flow);
        // Pressures are refreshed on a dt change. Advection still runs once.
        for dt in [DT, DT / 2., DT] {
            step(&mut flow, dt);
            let defect = composite(&flow) - before;
            let (outside, inside) = layers(&flow, high);
            assert!(
                defect.abs() < 1e-14,
                "{scheme:?} {signal:?} dt={dt} defect={defect} outside={outside} inside={inside}"
            );
            assert!(if high { outside > 0. } else { inside < 0. });
        }
    }
}

#[test]
fn limited_linear_conserves_pulse_momentum() {
    staged_pulses(MomentumTransport::LimitedLinear);
}

#[test]
fn centered_conserves_pulse_momentum() {
    staged_pulses(MomentumTransport::Centered);
}

#[test]
fn incremental_conserves_pulse_momentum() {
    staged_pulses(MomentumTransport::Incremental);
}

fn compare(a: &RefinedCutCells, b: &RefinedCutCells, tolerance: f64) {
    let close = |a: &[f64], b: &[f64]| {
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance));
    };
    for (x, y) in [(a.coarse(), b.coarse()), (a.fine(), b.fine())] {
        assert_eq!(x.time(), y.time());
        assert_eq!(x.generation(), y.generation());
        assert_eq!(x.liquid_fraction(), y.liquid_fraction());
        close(x.pressure().unwrap(), y.pressure().unwrap());
        for axis in Axis::ALL {
            close(x.velocity(axis), y.velocity(axis));
        }
    }
}

#[test]
fn cancelled_pulse_is_transferred_once_on_retry() {
    let mut a = slab(MomentumTransport::Centered, PressureBackend::Multigrid);
    let mut b = slab(MomentumTransport::Centered, PressureBackend::Multigrid);
    for flow in [&mut a, &mut b] {
        seed(flow, Signal::Incoming, true);
        step(flow, DT);
    }
    assert!(matches!(
        a.step(DT / 2., |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    compare(&a, &b, 0.);
    for flow in [&mut a, &mut b] {
        step(flow, DT / 2.);
    }
    compare(&a, &b, 0.);
    assert!((composite(&a) - RHO * AREA * U / 16.).abs() < 1e-14);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn pulse_transfer_matches_cuda_bulk() {
    for (scheme, signal) in [
        (MomentumTransport::DonorCell, Signal::Incoming),
        (MomentumTransport::Centered, Signal::Outgoing),
        (MomentumTransport::Incremental, Signal::Incoming),
    ] {
        let mut cpu = slab(scheme, PressureBackend::Multigrid);
        let mut gpu = slab(scheme, PressureBackend::CudaMultigrid);
        assert!(gpu.parent.uses_cuda_momentum() && gpu.child.uses_cuda_momentum());
        for flow in [&mut cpu, &mut gpu] {
            seed(flow, signal, true);
        }
        let expected = composite(&cpu);
        for dt in [DT, DT / 2.] {
            for flow in [&mut cpu, &mut gpu] {
                step(flow, dt);
                let defect = composite(flow) - expected;
                assert!(defect.abs() < 1e-14, "{scheme:?} {defect}");
            }
            compare(&cpu, &gpu, 1e-12);
        }
    }
}

// Circulate around four adjacent cubic cells. Each cell gets the same
// inflow and outflow, including cells cut by the refinement boundary.
fn circulate(state: &mut State, a: Axis, b: Axis, corner: [usize; 3], velocity: f64) {
    let mut lo_a = corner;
    let mut lo_b = corner;
    lo_a[a.index()] -= 1;
    lo_b[b.index()] -= 1;
    for (axis, p, sign) in [
        (a, lo_b, 1.),
        (b, corner, 1.),
        (a, corner, -1.),
        (b, lo_a, -1.),
    ] {
        let i = state.geometry().face_index(axis, p).unwrap();
        state.velocity[axis.index()][i] += sign * velocity;
    }
}

fn circulation(
    scheme: MomentumTransport,
    backend: PressureBackend,
    high_edge: bool,
) -> RefinedCutCells {
    let mut flow = fixture([16; 3], scheme, backend);
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    let low = flow.block().lower();
    let high = flow.block().upper();
    let coarse = &mut flow.parent.state;
    // Three unequal curls meet either at a low corner (three artificial
    // planes) or two cells inward from a high corner (two planes).
    for (a, b, speed) in [
        (Axis::X, Axis::Y, 7. / 32.),
        (Axis::Y, Axis::Z, -3. / 16.),
        (Axis::Z, Axis::X, 3. / 32.),
    ] {
        let mut p = low;
        if high_edge {
            p = high.map(|x| x - 1);
            p[2] -= 2;
            p[a.index()] += 1;
            p[b.index()] += 1;
        }
        circulate(coarse, a, b, p, speed);
    }

    let fine = &mut flow.child.state;
    // Split each rate evenly. Linear normal interpolation gives every
    // child the parent divergence. A fine-only curl then breaks symmetry.
    for axis in Axis::ALL {
        let d = axis.index();
        for q in coordinates(fine.grid.face_counts(axis)) {
            let mut p = std::array::from_fn(|i| low[i] + q[i] / 2);
            let mut u = speed(coarse, axis, p);
            if q[d] % 2 == 1 {
                p[d] += 1;
                u = 0.5 * (u + speed(coarse, axis, p));
            }
            let i = fine.grid.face_index(axis, q).unwrap();
            fine.velocity[d][i] = u;
        }
    }
    let curl = if high_edge {
        let [x, y, z] = fine.grid.counts();
        [x - 1, y - 1, z - 5]
    } else {
        [1, 1, 0]
    };
    circulate(fine, Axis::X, Axis::Y, curl, 5. / 64.);
    for state in [coarse, fine] {
        for p in coordinates(state.grid.counts()) {
            let mut div = 0.;
            for axis in Axis::ALL {
                let mut hi = p;
                hi[axis.index()] += 1;
                div += speed(state, axis, hi) - speed(state, axis, p);
            }
            assert_eq!(div, 0.);
        }
    }
    flow
}

fn tile_balance(coarse: &State, fine: &State, block: WallBlock) {
    let low = block.lower();
    let high = block.upper();
    for axis in Axis::ALL {
        let n = axis.index();
        if low[n] == 0 {
            continue;
        }
        let t = (n + 1) % 3;
        let b = (n + 2) % 3;
        let rate = |state: &State, p| {
            let i = state.geometry().face_index(axis, p).unwrap();
            state.cut_cell_geometry().unwrap().open_areas(axis)[i] * state.velocity(axis)[i]
        };
        for plane in [low[n], high[n]] {
            for row in low[b]..high[b] {
                for col in low[t]..high[t] {
                    let mut p = [0; 3];
                    p[n] = plane;
                    p[t] = col;
                    p[b] = row;
                    let mut total = 0.;
                    for j in 0..2 {
                        for i in 0..2 {
                            let mut q = std::array::from_fn(|d| 2 * (p[d] - low[d]));
                            q[t] += i;
                            q[b] += j;
                            total += rate(fine, q);
                        }
                    }
                    let error = total - rate(coarse, p);
                    assert!(error.abs() < 1e-17, "{axis:?} {p:?} rate error={error}");
                }
            }
        }
    }
}

#[test]
fn counterflow_with_zero_coarse_rate_still_transports_momentum() {
    let mut flow = slab(MomentumTransport::DonorCell, PressureBackend::Multigrid);
    let block = flow.block();
    let fine = &mut flow.child.state;
    let [nx, _, nz] = fine.grid.counts();
    // Two equal streams cross each coarse tile in opposite directions.
    // At the high plane only the positive stream carries a pulse out.
    // The incoming half receives the zero exterior tangential velocity.
    for (y, sign) in [(0, 1.), (1, -1.)] {
        for z in 0..=nz {
            for x in 0..nx {
                let i = fine.grid.face_index(Axis::Z, [x, y, z]).unwrap();
                fine.velocity[2][i] = sign * W;
            }
        }
        for x in 0..=nx {
            let i = fine.grid.face_index(Axis::X, [x, y, nz - 1]).unwrap();
            fine.velocity[0][i] = sign * U;
        }
    }
    tile_balance(flow.coarse(), flow.fine(), block);
    assert_eq!(composite(&flow), 0.);
    RefinedCutCells::advect_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        DT,
        &mut |_| false,
    )
    .unwrap();
    let outer = &flow.parent.candidate;
    let inner = &flow.child.candidate;
    tile_balance(outer, inner, block);
    let expected = RHO * AREA * 0.5 * W * U * DT;
    let received = momentum(outer, Axis::X, |p| p[2] == block.upper()[2]);
    assert!(
        (received - expected).abs() < 1e-16,
        "{received} vs {expected}"
    );
    assert!((momentum(inner, Axis::X, |_| true) + expected).abs() < 1e-16);
}

fn advected(
    scheme: MomentumTransport,
    backend: PressureBackend,
    high_edge: bool,
) -> RefinedCutCells {
    let mut flow = circulation(scheme, backend, high_edge);
    let block = flow.block();
    tile_balance(flow.coarse(), flow.fine(), block);
    RefinedCutCells::advect_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        DT,
        &mut |_| false,
    )
    .unwrap();
    let outer = &flow.parent.candidate;
    let inner = &flow.child.candidate;
    for axis in Axis::ALL {
        let outside =
            |p: [usize; 3]| (0..3).any(|d| p[d] < block.lower()[d] || p[d] >= block.upper()[d]);
        // Count the prescribed fine half masses and the exterior coarse
        // halves. There are no pressure, body or viscous impulses yet.
        let dp = momentum(outer, axis, outside) - momentum(flow.coarse(), axis, outside);
        let df = momentum(inner, axis, |_| true) - momentum(flow.fine(), axis, |_| true);
        assert!(
            dp.abs() > 1e-10 && df.abs() > 1e-10,
            "{scheme:?} {axis:?} high_edge={high_edge} spurious no-op {dp} {df}"
        );
        assert!(
            (dp + df).abs() < 1e-16,
            "{scheme:?} {axis:?} high_edge={high_edge} outer={dp} inner={df} defect={}",
            dp + df
        );
    }
    tile_balance(outer, inner, block);
    flow
}

#[test]
fn three_component_transport_conserves_impulse_at_edges_and_corners() {
    for scheme in [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
        MomentumTransport::Centered,
        MomentumTransport::Incremental,
    ] {
        for high_edge in [false, true] {
            advected(scheme, PressureBackend::Multigrid, high_edge);
        }
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn corner_transport_matches_cuda_bulk() {
    for scheme in [MomentumTransport::DonorCell, MomentumTransport::Centered] {
        let cpu = advected(scheme, PressureBackend::Multigrid, false);
        let gpu = advected(scheme, PressureBackend::CudaMultigrid, false);
        for (a, b) in [(&cpu.parent, &gpu.parent), (&cpu.child, &gpu.child)] {
            assert!(b.uses_cuda_momentum());
            for axis in Axis::ALL {
                let u = a.candidate.velocity(axis);
                let v = b.candidate.velocity(axis);
                assert!(u.iter().zip(v).all(|(x, y)| (x - y).abs() < 1e-13));
            }
        }
    }
}
