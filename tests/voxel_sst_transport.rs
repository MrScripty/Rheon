//! One SST step from the accepted MAC state. The point law is shared with
//! the solver. This reference visits each scalar face once and scatters
//! its signed transfer into the two adjacent control volumes.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
        VoxelMaterialState, sst,
    },
};
use std::f64::consts::TAU;

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: [usize; 3] = [9, 8, 7];
const H: [f64; 3] = [0.19, 0.25, 0.22];
const NU: f64 = 0.00085;
const RHO: f64 = 1.7;
const DT: f64 = 0.001;

type Cell = [usize; 3];

fn cells() -> impl Iterator<Item = Cell> {
    (0..N[2]).flat_map(|z| (0..N[1]).flat_map(move |y| (0..N[0]).map(move |x| [x, y, z])))
}

fn index([x, y, z]: Cell) -> usize {
    x + N[0] * (y + N[1] * z)
}

fn high(mut p: Cell, axis: usize) -> Cell {
    p[axis] += 1;
    p
}

// Discrete curl of two periodic edge potentials plus streamwise shear.
// Both potentials vanish identically on the impermeable planes.
fn rolls(a: Axis, p: Cell) -> f64 {
    let envelope = |j: f64| {
        let t = j / N[1] as f64;
        4. * t * (1. - t)
    };
    let potential = |[x, y, z]: Cell| {
        let alpha = TAU * (x % N[0]) as f64 / N[0] as f64;
        let beta = TAU * (z % N[2]) as f64 / N[2] as f64;
        let f = envelope(y as f64);
        [
            0.06 * f * (alpha - beta).cos(),
            0.08 * f * (alpha + beta).sin(),
        ]
    };
    let derivative = |d: usize, i: usize| (potential(high(p, d))[i] - potential(p)[i]) / H[d];
    match a {
        Axis::X => 0.5 * envelope(p[1] as f64 + 0.5) + derivative(1, 1),
        Axis::Y => derivative(2, 0) - derivative(0, 1),
        Axis::Z => -derivative(1, 0),
    }
}

fn channel() -> ForcedCutSimulation {
    let fluid = MaterialProperties::new(RHO, NU * RHO).unwrap();
    let g = GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap();
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        g.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![0.; g.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            memory_limit: 1 << 26,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        PressureBackend::Cpu,
    )
    .unwrap();
    let mut flow = ForcedCutSimulation::new_channel(sim).unwrap();
    flow.enable_channel_modes().unwrap();
    flow.initialize_channel_velocity(rolls).unwrap();
    flow
}

// A reflected ghost cell gives the prescribed value halfway from the
// fluid centre to the ghost. Tangential directions are periodic.
fn derivative(p: Cell, d: usize, wall: f64, sample: impl Fn(Cell) -> f64) -> f64 {
    let mut left = p;
    let mut right = p;
    left[d] = (p[d] + N[d] - 1) % N[d];
    right[d] = (p[d] + 1) % N[d];
    let ghost = || 2. * wall - sample(p);
    let lo = if d == 1 && p[d] == 0 {
        ghost()
    } else {
        sample(left)
    };
    let hi = if d == 1 && right[d] == 0 {
        ghost()
    } else {
        sample(right)
    };
    (hi - lo) / (2. * H[d])
}

fn reference(state: &VoxelMaterialState, old: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let grid = state.geometry();
    let face = |d: usize, p| {
        let a = AXES[d];
        state.velocity(a)[grid.face_index(a, p).unwrap()]
    };
    let wall = [0., sst::wall_omega(NU, H[1] / 2.).unwrap()];
    let terms: Vec<_> = cells()
        .map(|p| {
            let [k, omega] = old[index(p)];
            let velocity_gradient = std::array::from_fn(|a| {
                let centred = |q| (face(a, q) + face(a, high(q, a))) / 2.;
                std::array::from_fn(|b| {
                    if a == b {
                        (face(a, high(p, a)) - face(a, p)) / H[a]
                    } else {
                        derivative(p, b, 0., centred)
                    }
                })
            });
            let grad =
                |s: usize| std::array::from_fn(|d| derivative(p, d, wall[s], |q| old[index(q)][s]));
            sst::evaluate(&sst::SstPoint {
                nu: NU,
                density: RHO,
                k,
                omega,
                wall_distance: H[1] * (p[1].min(N[1] - 1 - p[1]) as f64 + 0.5),
                velocity_gradient,
                grad_k: grad(0),
                grad_omega: grad(1),
            })
            .unwrap()
        })
        .collect();
    // Both signs must participate in the explicit source / implicit sink split.
    assert!(terms.iter().any(|t| t.cross_diffusion > 1e-4));
    assert!(terms.iter().any(|t| t.cross_diffusion < -1e-4));
    let diffusivity = |i: usize| [terms[i].k_diffusivity, terms[i].omega_diffusivity];
    let mut transfer = vec![[0.; 2]; old.len()];
    for (d, h) in H.into_iter().enumerate() {
        let area = H[(d + 1) % 3] * H[(d + 2) % 3];
        for p in cells() {
            let i = index(p);
            let mut q = high(p, d);
            if d == 1 && (p[d] == 0 || q[d] == N[d]) {
                for (s, value) in wall.into_iter().enumerate() {
                    transfer[i][s] += area * NU * (value - old[i][s]) / (h / 2.);
                }
                if q[d] == N[d] {
                    continue;
                }
            }
            let normal = face(d, q);
            q[d] %= N[d];
            let j = index(q);
            let donor = if normal >= 0. { i } else { j };
            for (s, (a, b)) in diffusivity(i).into_iter().zip(diffusivity(j)).enumerate() {
                let gradient = (old[j][s] - old[i][s]) / h;
                let flux = area * (normal * old[donor][s] - 0.5 * (a + b) * gradient);
                transfer[i][s] -= flux;
                transfer[j][s] += flux;
            }
        }
    }
    terms
        .into_iter()
        .enumerate()
        .map(|(i, t)| {
            let update = |s: usize, production: f64, destruction: f64, cross: f64| {
                let q = old[i][s];
                let source = transfer[i][s] / grid.cell_volume() + production + cross.max(0.);
                let sink = (destruction - cross.min(0.)) / q;
                (q + DT * source) / (1. + DT * sink)
            };
            [
                update(0, t.k_production, t.k_destruction, 0.),
                update(
                    1,
                    t.omega_production,
                    t.omega_destruction,
                    t.cross_diffusion,
                ),
            ]
        })
        .collect()
}

#[test]
fn sst_step_matches_frozen_three_dimensional_face_transfers_and_sources() {
    let mut flow = channel();
    let old: Vec<_> = cells()
        .map(|[x, y, z]| {
            let a = TAU * x as f64 / N[0] as f64;
            let b = TAU * (y as f64 + 0.5) / N[1] as f64;
            let c = TAU * z as f64 / N[2] as f64;
            [
                0.012 + 0.003 * a.sin() + 0.002 * c.cos() + 0.001 * b.cos(),
                1.6 + 0.24 * a.cos() + 0.25 * b.cos() + 0.2 * c.sin(),
            ]
        })
        .collect();
    let (k, omega): (Vec<_>, Vec<_>) = old.iter().map(|&[k, w]| (k, w)).unzip();
    flow.enable_channel_sst(&k, &omega).unwrap();
    let expected = reference(flow.state(), &old);
    let step = flow.step_channel(DT, |_| false).unwrap();
    assert_eq!(step.dt, DT);
    let (k, omega) = flow.channel_sst().unwrap();
    for (s, name, actual) in [(0, "k", k), (1, "omega", omega)] {
        assert_eq!(actual.len(), expected.len());
        for p in cells() {
            let a = actual[index(p)];
            let b = expected[index(p)][s];
            assert!(
                a > 0. && (a - b).abs() <= 3e-12 * b,
                "{name} at {p:?} got {a}, expected {b}"
            );
        }
    }
}
