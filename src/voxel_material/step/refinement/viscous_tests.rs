//! Isolated viscous impulses at a coarse/fine boundary, and a periodic
//! shear wave sampled along a line that remains in the full fluid.
mod subface;

use super::{
    Axis, CutCellGeometry, Error, GridGeometry, RefinedCutCells, Simulation, Stage, State,
};
use crate::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::f64::consts::TAU;

const LIMIT: usize = 96 << 20;
const MU: f64 = 1. / 256.;
const RHO: f64 = 2.;
const DT: f64 = 1. / 65536.;
const WIDTH: [f64; 3] = [1., 1.25, 0.75];

fn fixture(n: [u64; 3], backend: PressureBackend) -> RefinedCutCells {
    let spacing = std::array::from_fn(|d| WIDTH[d] / n[d] as f64);
    let grid = GridGeometry::new(n, spacing, [0.; 3]).unwrap();
    let mut vertices = Vec::new();
    for d in 0..3 {
        for sign in [-1., 1.] {
            let mut p = WIDTH.map(|w| 0.5 * w);
            p[d] += sign * WIDTH[d] * 0.145;
            vertices.push(p);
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
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    let mut parent = Simulation::new_with_cut_cells(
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
            momentum_transport: MomentumTransport::Centered,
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
    flow.enable_viscous_coupling().unwrap();
    flow
}

fn slab(normal: Axis, layers: u64, backend: PressureBackend) -> RefinedCutCells {
    let mut n = [8; 3];
    n[normal.index()] = layers;
    let flow = fixture(n, backend);
    assert_eq!(
        flow.fine().refinement_axes(),
        Axis::ALL.map(|a| a == normal)
    );
    flow
}

fn points([nx, ny, nz]: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..nz).flat_map(move |z| (0..ny).flat_map(move |y| (0..nx).map(move |x| [x, y, z])))
}

fn velocity(state: &State, axis: Axis, p: [usize; 3]) -> f64 {
    state.velocity(axis)[state.geometry().face_index(axis, p).unwrap()]
}

#[derive(Default)]
struct Integral {
    momentum: [f64; 3],
    kinetic: f64,
}

// Each owned primal cell supplies half its mass to each of the bounding
// faces. In particular, the prescribed fine half faces have inertia.
fn integral(state: &State, include: impl Fn([usize; 3]) -> bool) -> Integral {
    let grid = state.geometry();
    let volume = state.cut_cell_geometry().unwrap().fluid_volumes();
    let mut value = Integral::default();
    for p in points(grid.counts()).filter(|&p| include(p)) {
        let mass = RHO * volume[grid.cell_index(p).unwrap()];
        for axis in Axis::ALL {
            let d = axis.index();
            let mut hi = p;
            hi[d] += 1;
            let left = velocity(state, axis, p);
            let right = velocity(state, axis, hi);
            value.momentum[d] += 0.5 * mass * (left + right);
            value.kinetic += 0.25 * mass * (left * left + right * right);
        }
    }
    value
}

fn near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "actual={actual:e} expected={expected:e} tolerance={tolerance:e}"
    );
}

#[derive(Clone, Copy)]
struct Jump {
    normal: Axis,
    tangent: Axis,
    speed: f64,
}

impl Jump {
    fn area(self) -> f64 {
        let d = self.normal.index();
        WIDTH[(d + 1) % 3] * WIDTH[(d + 2) % 3]
    }

    // A static interior and a moving exterior. The velocity gradient
    // has support only at the two artificial boundaries of the slab.
    fn setup(self, backend: PressureBackend) -> RefinedCutCells {
        let mut flow = slab(self.normal, 16, backend);
        let d = self.normal.index();
        let slab = flow.block().lower()[d]..flow.block().upper()[d];
        let grid = flow.coarse().geometry().clone();
        for p in points(grid.face_counts(self.tangent)) {
            if !slab.contains(&p[d]) {
                let i = grid.face_index(self.tangent, p).unwrap();
                for state in [&mut flow.parent.state, &mut flow.parent.candidate] {
                    state.velocity[self.tangent.index()][i] = self.speed;
                }
            }
        }
        flow
    }

    fn check(self, flow: &RefinedCutCells, coarse: &State, fine: &State, dt: f64) {
        let d = self.normal.index();
        let t = self.tangent.index();
        let h = coarse.geometry().spacing()[d];
        let area = self.area();
        let slab = flow.block().lower()[d]..flow.block().upper()[d];
        let length = WIDTH[d] - h * slab.len() as f64;
        let mass = RHO * area * length;
        let momentum = mass * self.speed;
        let initial = 0.5 * momentum * self.speed;

        // The opposing tangential samples are H/2 and H/4 from the
        // interface. F is the force on one fine plane of area A.
        let force = MU * area * self.speed / (0.75 * h);
        let impulse = dt * force;
        let dc = -impulse / (RHO * area * h);
        let df = impulse / (RHO * area * h * 0.5);
        let outer = integral(coarse, |p| !slab.contains(&p[d]));
        let inner = integral(fine, |_| true);
        near(outer.momentum[t], momentum - 2. * impulse, 2e-14);
        near(inner.momentum[t], 2. * impulse, 2e-16);
        for a in 0..3 {
            near(
                outer.momentum[a] + inner.momentum[a],
                if a == t { momentum } else { 0. },
                2e-14,
            );
        }

        // For an explicit update, the kinetic change includes the
        // quadratic term in the impulse on each receiving plane.
        let loss = 2. * impulse * self.speed;
        let update = RHO * area * h * (dc * dc + 0.5 * df * df);
        let kinetic = outer.kinetic + inner.kinetic;
        assert!(kinetic < initial);
        near(kinetic, initial - loss + update, 2e-14);
        for (s, inside) in [(coarse, false), (fine, true)] {
            let n = s.geometry().counts()[d];
            for p in points(s.geometry().face_counts(self.tangent)) {
                let k = p[d];
                let expected = if inside {
                    if k == 0 || k == n - 1 { df } else { 0. }
                } else if slab.contains(&k) {
                    continue;
                } else if k + 1 == slab.start || k == slab.end {
                    self.speed + dc
                } else {
                    self.speed
                };
                near(velocity(s, self.tangent, p), expected, 1e-13);
            }
        }
    }
}

const PLATE: Jump = Jump {
    normal: Axis::Z,
    tangent: Axis::X,
    speed: 0.375,
};

#[test]
fn planar_jump_transfers_the_equal_and_opposite_shear_impulse() {
    for jump in [
        PLATE,
        Jump {
            normal: Axis::X,
            tangent: Axis::Z,
            speed: -0.375,
        },
        Jump {
            normal: Axis::Y,
            tangent: Axis::X,
            speed: 0.625,
        },
    ] {
        let mut flow = jump.setup(PressureBackend::Multigrid);
        let block = flow.block();
        let (outer, inner, interface) = RefinedCutCells::diffuse_pair(
            &mut flow.parent,
            &mut flow.child,
            block,
            Default::default(),
            DT,
            &mut |_| false,
        )
        .unwrap();
        assert_eq!(outer.wall_reaction.force_n, [0.; 3]);
        assert_eq!(inner.wall_reaction.force_n, [0.; 3]);
        jump.check(&flow, &flow.parent.candidate, &flow.child.candidate, DT);
        let d = jump.normal.index();
        let h = flow.coarse().geometry().spacing()[d];
        let force = 2. * MU * jump.area() * jump.speed / (0.75 * h);
        eprintln!(
            "normal={:?} tangent={:?} impulse={:?} power={:.10e}",
            jump.normal, jump.tangent, interface.impulse_into_fine_ns, interface.dissipation_w
        );
        near(interface.shear_dissipation_w, force * jump.speed, 1e-13);
        near(interface.dissipation_w, force * jump.speed, 1e-13);
        near(
            interface.impulse_into_fine_ns[jump.tangent.index()],
            DT * force,
            1e-16,
        );
        let outside = |p: [usize; 3]| !(block.lower()[d]..block.upper()[d]).contains(&p[d]);
        let before = integral(flow.coarse(), outside).kinetic;
        let after = integral(&flow.parent.candidate, outside).kinetic
            + integral(&flow.child.candidate, |_| true).kinetic;
        near(interface.kinetic_before_j, before, 2e-14);
        near(interface.kinetic_after_j, after, 2e-14);
        assert_eq!(interface.prescribed_work_j, 0.);
        assert_eq!(interface.normal_trace_work_j, 0.);
        assert!(interface.work_error_w <= interface.work_budget_w);
        assert!(interface.identity_error_j <= interface.arithmetic_budget_j);
        assert!(DT * interface.spectral_bound_s_inv <= 1.);
    }
}

#[test]
fn axial_stress_accelerates_the_shared_half_cells_together() {
    let mut flow = slab(Axis::Z, 16, PressureBackend::Multigrid);
    let block = flow.block();
    let h = flow.coarse().geometry().spacing()[2];
    let area = WIDTH[0] * WIDTH[1];
    let u = -0.25;
    let upper = block.upper()[2];
    let end = flow.fine().geometry().counts()[2];
    for (state, z) in [
        (&mut flow.parent.candidate, upper),
        (&mut flow.child.candidate, end),
    ] {
        let [nx, ny, _] = state.grid.counts();
        for x in 0..nx {
            for y in 0..ny {
                let i = state.grid.face_index(Axis::Z, [x, y, z]).unwrap();
                state.velocity[2][i] = u;
            }
        }
    }
    let (_, _, interface) = RefinedCutCells::diffuse_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        DT,
        &mut |_| false,
    )
    .unwrap();
    let coarse = &flow.parent.candidate;
    let fine = &flow.child.candidate;
    // Axial stress is 2 mu du/dz. The fine neighbour receives twice the
    // impulse of its coarse counterpart since it is half as far away.
    let force = 2. * MU * area * u / h;
    let impulse = DT * force;
    let mass = RHO * area * h;
    let shared = u - 3. * impulse / (0.75 * mass);
    for (state, plane, neighbour, expected) in [
        (coarse, upper, upper + 1, impulse / mass),
        (fine, end, end - 1, 4. * impulse / mass),
    ] {
        let [nx, ny, _] = state.grid.counts();
        for x in 0..nx {
            for y in 0..ny {
                near(velocity(state, Axis::Z, [x, y, plane]), shared, 1e-14);
                near(velocity(state, Axis::Z, [x, y, neighbour]), expected, 1e-14);
            }
        }
    }
    let outer = integral(coarse, |p| !(block.lower()[2]..upper).contains(&p[2]));
    let inner = integral(fine, |_| true);
    near(inner.momentum[2], 0.25 * mass * u + impulse, 2e-15);
    near(outer.momentum[2], 0.5 * mass * u - impulse, 2e-15);
    near(interface.impulse_into_fine_ns[2], impulse, 2e-16);
    near(interface.shear_dissipation_w, 0., 1e-15);
    near(interface.dissipation_w, 3. * force * u, 1e-13);
    let kinetic = 0.5 * 0.75 * mass * u * u;
    let change = -3. * impulse * u + 0.5 * impulse.powi(2) / mass * (12. + 1. + 8.);
    near(interface.kinetic_before_j, kinetic, 2e-15);
    near(interface.kinetic_after_j, kinetic + change, 2e-15);
    near(outer.kinetic + inner.kinetic, kinetic + change, 2e-15);
}

// Probe the mixed xz strain at the intersection of two artificial planes.
// P is an exterior x face just below the edge. Q is the adjacent shared
// z face. Their derivatives have opposite sign. The two centre distances
// cancel the quadrature widths, leaving a cross force of mu H_y per m/s.
fn corner_impulse(drive_shared: bool) -> f64 {
    let mut flow = fixture([16; 3], PressureBackend::Multigrid);
    let block = flow.block();
    let low = block.lower();
    let high = block.upper();
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    let mid = (low[1] + high[1]) / 2;
    let p = [low[0], mid, low[2] - 1];
    let q = [low[0], mid, low[2]];
    let child = |i, j| [i, 2 * (mid - low[1]) + j, 0];
    let u = if drive_shared { -0.375 } else { 0.5 };
    let coarse = &mut flow.parent.candidate;
    let fine = &mut flow.child.candidate;
    if drive_shared {
        let k = coarse.grid.face_index(Axis::Z, q).unwrap();
        coarse.velocity[2][k] = u;
        for i in 0..2 {
            for j in 0..2 {
                let k = fine.grid.face_index(Axis::Z, child(i, j)).unwrap();
                fine.velocity[2][k] = u;
            }
        }
    } else {
        // A three-sample plateau gives the same exterior velocity at
        // both fine edges along y, with zero transverse slope.
        for y in mid - 1..=mid + 1 {
            let k = coarse.grid.face_index(Axis::X, [p[0], y, p[2]]).unwrap();
            coarse.velocity[0][k] = u;
        }
    }
    let outside = |cell: [usize; 3]| (0..3).any(|d| !(low[d]..high[d]).contains(&cell[d]));
    let outer_before = integral(coarse, outside);
    let inner_before = integral(fine, |_| true);
    let (_, _, interface) = RefinedCutCells::diffuse_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        DT,
        &mut |_| false,
    )
    .unwrap();
    let coarse = &flow.parent.candidate;
    let fine = &flow.child.candidate;
    let outer_after = integral(coarse, outside);
    let inner_after = integral(fine, |_| true);
    for d in 0..3 {
        let gain = inner_after.momentum[d] - inner_before.momentum[d];
        let loss = outer_before.momentum[d] - outer_after.momentum[d];
        near(gain, loss, 1e-16);
        near(interface.impulse_into_fine_ns[d], gain, 1e-16);
    }
    near(interface.normal_trace_work_j, 0., 1e-18);
    assert!(interface.kinetic_after_j < interface.kinetic_before_j);
    let mass = RHO * coarse.grid.cell_volume();
    let response = if drive_shared {
        mass * velocity(coarse, Axis::X, p)
    } else {
        let mut sum = 0.5 * mass * velocity(coarse, Axis::Z, q);
        for i in 0..2 {
            for j in 0..2 {
                sum += 0.5 * RHO * fine.grid.cell_volume() * velocity(fine, Axis::Z, child(i, j));
            }
        }
        sum
    };
    let coupling = response / (DT * u);
    near(coupling, MU * coarse.grid.spacing()[1], 1e-15);
    coupling
}

#[test]
fn mixed_stress_at_two_artificial_planes_has_reciprocal_impulses() {
    near(corner_impulse(false), corner_impulse(true), 1e-15);
}

#[test]
fn holding_normal_deviations_fixed_supplies_the_dissipated_work() {
    let mut flow = slab(Axis::Z, 16, PressureBackend::Multigrid);
    let block = flow.block();
    let fine = &mut flow.child.candidate;
    let [nx, ny, _] = fine.grid.counts();
    let speed = 0.25;
    for x in 0..nx {
        for y in 0..ny {
            let i = fine.grid.face_index(Axis::Z, [x, y, 0]).unwrap();
            fine.velocity[2][i] = if x % 2 == 0 { speed } else { -speed };
        }
    }
    let before = integral(fine, |_| true);
    let (_, _, interface) = RefinedCutCells::diffuse_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        DT,
        &mut |_| false,
    )
    .unwrap();
    // Every tile starts with zero mean speed and all other faces are at
    // rest. Its common acceleration does no first-order kinetic work.
    let fine = &flow.child.candidate;
    for x in (0..nx).step_by(2) {
        for y in 0..ny {
            let a = velocity(fine, Axis::Z, [x, y, 0]);
            let b = velocity(fine, Axis::Z, [x + 1, y, 0]);
            near(a - b, 2. * speed, 1e-15);
        }
    }
    assert!(interface.dissipation_w > 0.);
    near(
        interface.normal_trace_work_j,
        DT * interface.dissipation_w,
        2e-16,
    );
    near(
        interface.prescribed_work_j,
        interface.normal_trace_work_j,
        2e-16,
    );
    near(interface.kinetic_before_j, before.kinetic, 2e-15);
    let exterior = integral(&flow.parent.candidate, |p| {
        !(block.lower()[2]..block.upper()[2]).contains(&p[2])
    });
    let after = exterior.kinetic + integral(fine, |_| true).kinetic;
    near(interface.kinetic_after_j, after, 2e-15);
    assert!(after > before.kinetic);
}

// Project one explicit derivative onto a periodic cosine on a line in
// full fluid. Its neighbours in both transverse directions have exactly
// the same initial velocity. A smooth taper keeps the wave off the body.
fn modal_decay(layers: u64) -> f64 {
    let mut flow = slab(Axis::Z, layers, PressureBackend::Multigrid);
    let block = flow.block();
    let k = TAU / WIDTH[2];
    for s in [&mut flow.parent.candidate, &mut flow.child.candidate] {
        for p in points(s.grid.face_counts(Axis::X)) {
            let [_, y, z] = s.grid.face_position(Axis::X, p).unwrap();
            let distance = y.min(WIDTH[1] - y) / WIDTH[1];
            // Interpolation and its transpose together reach two
            // transverse coarse neighbours. Keep that whole band flat.
            let angle = 0.5 * TAU * ((distance - 0.3125) / 0.03125).clamp(0., 1.);
            let i = s.grid.face_index(Axis::X, p).unwrap();
            s.velocity[0][i] = 0.5 * (1. + angle.cos()) * (k * z).cos();
        }
    }
    let dt = DT * (16. / layers as f64).powi(2);
    RefinedCutCells::diffuse_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        dt,
        &mut |_| false,
    )
    .unwrap();
    let coarse = &flow.parent.candidate;
    let fine = &flow.child.candidate;
    let mut samples = Vec::new();
    for (s, range) in [
        (coarse, 0..block.lower()[2]),
        (fine, 0..fine.geometry().counts()[2]),
        (coarse, block.upper()[2]..coarse.geometry().counts()[2]),
    ] {
        let h = s.geometry().spacing()[2];
        for z in range {
            let center = s.geometry().origin()[2] + (z as f64 + 0.5) * h;
            samples.push((h, (k * center).cos(), velocity(s, Axis::X, [0, 0, z])));
        }
    }
    let mut decay = 0.;
    let mut energy = 0.;
    let mut strain = 0.;
    for (i, &(h, u, new)) in samples.iter().enumerate() {
        let (width, left, _) = samples[(i + samples.len() - 1) % samples.len()];
        strain += (u - left).powi(2) / (0.5 * (h + width));
        decay += h * u * (u - new) / dt;
        energy += h * u * u;
    }
    let rate = decay / energy;
    let discrete = MU / RHO * strain / energy;
    eprintln!(
        "layers={layers} rate={rate:.10e} discrete={discrete:.10e} exact={:.10e}",
        MU / RHO * k * k
    );
    near(rate, discrete, 2e-7 * discrete);
    let exact = MU / RHO * k * k;
    (rate / exact - 1.).abs()
}

#[test]
fn cosine_decay_approaches_the_continuum_rate_across_both_interfaces() {
    let error = [16, 32, 64].map(modal_decay);
    assert!(error[2] < 5e-4, "{error:?}");
    assert!(
        error.windows(2).all(|pair| pair[1] < 0.35 * pair[0]),
        "{error:?}"
    );
}

fn compare(a: &RefinedCutCells, b: &RefinedCutCells, tolerance: f64) {
    for (s, t) in [(a.coarse(), b.coarse()), (a.fine(), b.fine())] {
        assert_eq!(s.time(), t.time());
        assert_eq!(s.generation(), t.generation());
        for axis in Axis::ALL {
            assert!(
                s.velocity(axis)
                    .iter()
                    .zip(t.velocity(axis))
                    .all(|(x, y)| (x - y).abs() <= tolerance)
            );
        }
    }
}

#[test]
fn failed_attempts_leave_one_viscous_impulse_on_commit() {
    let mut a = PLATE.setup(PressureBackend::Multigrid);
    let mut b = PLATE.setup(PressureBackend::Multigrid);
    for stop in [Stage::Viscosity, Stage::BeforeCommit] {
        assert!(matches!(a.step(DT, |s| s == stop), Err(Error::Cancelled)));
        assert!(a.last_report().is_none());
        compare(&a, &b, 0.);
    }
    let r = a.step(0.125, |_| false).unwrap();
    eprintln!("retry attempts={} dt={}", r.fine.attempts, r.fine.dt);
    assert!(r.fine.attempts > 1);
    let dt = r.fine.dt;
    let control = b.step(dt, |_| false).unwrap();
    assert_eq!(control.fine.attempts, 1);
    assert!(r.interface_viscosity.is_some());
    compare(&a, &b, 0.);
    PLATE.check(&a, a.coarse(), a.fine(), dt);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn viscous_step_matches_cuda_and_the_analytic_jump() {
    let mut cpu = PLATE.setup(PressureBackend::Multigrid);
    let mut gpu = PLATE.setup(PressureBackend::CudaMultigrid);
    for flow in [&mut cpu, &mut gpu] {
        let r = flow.step(DT, |_| false).unwrap();
        assert_eq!(r.fine.dt, DT);
        PLATE.check(flow, flow.coarse(), flow.fine(), DT);
        let force =
            2. * MU * PLATE.area() * PLATE.speed / (0.75 * flow.coarse().geometry().spacing()[2]);
        near(
            r.interface_viscosity.unwrap().impulse_into_fine_ns[0],
            DT * force,
            1e-16,
        );
    }
    compare(&cpu, &gpu, 1e-12);
}
