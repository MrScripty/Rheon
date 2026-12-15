//! A uniform normal translation reduces shear transport to a linear
//! one-dimensional problem on the disjoint cells of the two levels.
use crate::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, RefinedCutCells, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage, VoxelMaterialState,
    },
};

const RHO: f64 = 2.;
const DT: f64 = 1. / 64.;
const N: usize = 12;
type Line = [f64; N];
// The low-side exterior stencil wraps through the periodic seam. Each
// layer spans a unit cross section. Widths are in fine cells.
const WIDTH: Line = [2., 1., 1., 1., 1., 1., 1., 1., 1., 2., 2., 2.];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trace {
    Centered,
    Affine,
    Skew,
    Cycle,
}

const TRACES: [Trace; 4] = [Trace::Centered, Trace::Affine, Trace::Skew, Trace::Cycle];

fn reference(trace: Trace, u: f64, initial: Line) -> Line {
    // Assemble the conservative momentum matrix directly on the ring.
    // For a linear trace each weight is the opposite cell's width
    // divided by the sum. Uniform faces always use the half sum.
    let mut rate = [[0.; N]; N];
    for i in 0..N {
        let j = (i + 1) % N;
        let left = if trace == Trace::Affine {
            WIDTH[j] / (WIDTH[i] + WIDTH[j])
        } else {
            0.5
        };
        for (column, weight) in [(i, left), (j, 1. - left)] {
            rate[i][column] -= RHO * u * weight;
            rate[j][column] += RHO * u * weight;
        }
    }
    if trace == Trace::Skew {
        // Nearest coarse, next coarse, then four fine layers inward.
        // Each interface uses its own signed outward fine mass flux.
        let p = [1., 0., -1., 0., 0., 0.];
        let q = [-2., -6., 0.5, 1.5, 2.5, 3.5];
        for (cells, flux) in [
            ([0, 11, 1, 2, 3, 4], -RHO * u),
            ([9, 10, 8, 7, 6, 5], RHO * u),
        ] {
            for (i, row) in cells.into_iter().enumerate() {
                for (j, column) in cells.into_iter().enumerate() {
                    rate[row][column] += flux * (p[i] * q[j] - q[i] * p[j]) / 164.;
                }
            }
        }
    }
    if trace == Trace::Cycle {
        // Expand the antisymmetric product of the two adjacent jumps
        // into a directed triangle. Derive each weight from the physical
        // widths, including the two triples across the periodic seam.
        for (i, width) in WIDTH.into_iter().enumerate() {
            let left = (i + N - 1) % N;
            let right = (i + 1) % N;
            let dl = 0.5 * (WIDTH[left] + width);
            let dr = 0.5 * (width + WIDTH[right]);
            let flux = RHO * u * (width.powi(2) - 1.) / (8. * dl * dr);
            for (a, b) in [(left, i), (i, right), (right, left)] {
                rate[a][b] -= flux;
                rate[b][a] += flux;
            }
        }
    }
    // For frozen mass flux, SSPRK3 is exactly I + L + L²/2 + L³/6
    // with L = dt M⁻¹ rate including every interface term at every stage.
    let apply = |v: Line| -> Line {
        std::array::from_fn(|i| {
            let sum = rate[i].into_iter().zip(v).map(|(a, b)| a * b).sum::<f64>();
            DT * sum / (RHO * WIDTH[i] / 16.)
        })
    };
    let first = apply(initial);
    let second = apply(first);
    let third = apply(second);
    std::array::from_fn(|i| initial[i] + first[i] + second[i] / 2. + third[i] / 6.)
}

fn slab(
    trace: Trace,
    normal: Axis,
    tangent: Axis,
    u: f64,
    profile: impl Fn(f64, f64) -> f64,
) -> RefinedCutCells {
    let d = normal.index();
    let mut n = [4; 3];
    n[d] = 8;
    let grid = GridGeometry::new(n.map(|i| i as u64), n.map(|i| 1. / i as f64), [0.; 3]).unwrap();
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let mut parent = VoxelMaterialSimulation::new_with_physics(
        grid,
        MaterialPair::new(fluid, fluid),
        &[1.; 8 * 4 * 4],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 500,
            },
            memory_limit: 8 << 20,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
    )
    .unwrap();
    let velocity = |a, point: [f64; 3], width| {
        if a == normal {
            u
        } else if a == tangent {
            profile(point[d], width)
        } else {
            0.
        }
    };
    parent
        .initialize_periodic_velocity(|a, p| velocity(a, p, 1. / 8.))
        .unwrap();
    let mut low = [0; 3];
    let mut high = n;
    low[d] = 1;
    high[d] = 5;
    let mut flow =
        RefinedCutCells::new_periodic(parent, low, high, 0, |a, p| velocity(a, p, 1. / 16.))
            .unwrap();
    flow.enable_two_way();
    flow.enable_viscous_coupling().unwrap();
    match trace {
        Trace::Centered => {}
        Trace::Affine => flow.enable_affine_interface_advection().unwrap(),
        Trace::Skew => flow.enable_skew_interface_advection().unwrap(),
        Trace::Cycle => flow.enable_cycle_interface_advection().unwrap(),
    }
    flow
}

fn kinetic(u: f64, v: Line) -> f64 {
    WIDTH
        .into_iter()
        .zip(v)
        .map(|(w, speed)| 0.5 * RHO * w / 16. * (u * u + speed * speed))
        .sum()
}

// Compare every active tangential face, including the duplicate seam.
fn compare(state: &VoxelMaterialState, normal: Axis, tangent: Axis, expected: &Line) -> usize {
    let d = normal.index();
    let fine = state.refinement_axes()[d];
    let grid = state.geometry();
    let [nx, ny, nz] = grid.face_counts(tangent);
    let mut count = 0;
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let point = [i, j, k];
                let layer = match (fine, point[d]) {
                    (true, l) => l + 1,
                    (false, 0) => 0,
                    (false, 1..5) => continue, // Covered by the slab.
                    (false, l) => l + 4,
                };
                let id = grid.face_index(tangent, point).unwrap();
                let actual = state.velocity(tangent)[id];
                let error = actual - expected[layer];
                assert!(
                    error.abs() < 2e-14,
                    "{normal:?} {tangent:?} layer {layer} error {error:e}"
                );
                count += 1;
            }
        }
    }
    count
}

#[test]
fn inviscid_transport_matches_the_ring_in_each_orientation() {
    let profile = |x: f64| 0.25 + 0.5 * (std::f64::consts::TAU * x + 0.37).sin();
    let mut x = 0.;
    let initial = WIDTH.map(|w| {
        let v = profile((x + 0.5 * w) / 16.);
        x += w;
        v
    });
    for trace in TRACES {
        for normal in Axis::ALL {
            let d = normal.index();
            for (u, offset) in [(0.5, 1), (-0.5, 1), (0.5, 2), (-0.5, 2)] {
                let tangent = Axis::ALL[(d + offset) % 3];
                let mut flow = slab(trace, normal, tangent, u, |x, _| profile(x));
                let expected = reference(trace, u, initial);
                let mut observed = 0;
                let (step, energy) = flow
                    .step_with_periodic_stages(
                        DT,
                        |_| false,
                        |stage, parent, child| {
                            if stage != VoxelMaterialStage::Transport {
                                return;
                            }
                            for state in [parent, child] {
                                observed += compare(state, normal, tangent, &expected);
                            }
                        },
                    )
                    .unwrap();
                assert_eq!(observed, 4 * 5 * 4 + 8 * 9 * 8);
                assert_eq!(step.fine.dt, DT);
                assert_eq!(step.coarse.dt, DT);
                assert!((energy.transported.kinetic_j - kinetic(u, expected)).abs() < 2e-14);
                for (a, b) in energy
                    .before
                    .momentum_ns
                    .into_iter()
                    .zip(energy.transported.momentum_ns)
                {
                    assert!((a - b).abs() < 2e-14);
                }
            }
        }
    }
}

#[test]
fn isolated_coarse_inflow_pulse_gains_energy_only_with_affine_trace() {
    for u in [0.5, -0.5] {
        let start = if u > 0. { 0. } else { 0.625 };
        let pulse = |x, _| {
            if (start..start + 0.125).contains(&x) {
                1.
            } else {
                0.
            }
        };
        let mut initial = [0.; N];
        initial[if u > 0. { 0 } else { 9 }] = 1.;
        for trace in TRACES {
            let mut flow = slab(trace, Axis::X, Axis::Y, u, pulse);
            let (_, energy) = flow.step_with_periodic_energy(DT, |_| false).unwrap();
            let change = energy.transported.kinetic_j - energy.before.kinetic_j;
            let predicted = kinetic(u, reference(trace, u, initial)) - kinetic(u, initial);
            assert!(
                (change - predicted).abs() < 2e-14,
                "{trace:?} {u} {change:e} vs {predicted:e}"
            );
            if trace == Trace::Affine {
                assert!(change > 0.002);
            } else {
                assert!(change < 0.);
            }
        }
    }
}

#[test]
fn cycle_reduces_shear_wave_error_through_a_full_periodic_transit() {
    use std::f64::consts::{PI, TAU};

    // Face average of v = sin(2π(x − t) + 0.37) for u = 1 m/s.
    let wave = |x: f64, h: f64| (TAU * x + 0.37).sin() * (PI * h).sin() / (PI * h);
    let errors = |trace| {
        let mut flow = slab(trace, Axis::X, Axis::Y, 1., wave);
        let mut errors = [0.; 2];
        for step in 1..=64 {
            let (_, energy) = flow.step_with_periodic_energy(DT, |_| false).unwrap();
            assert!(energy.after.kinetic_j <= energy.before.kinetic_j + 2e-14);
            for (value, exact) in energy.after.momentum_ns.into_iter().zip([RHO, 0., 0.]) {
                assert!((value - exact).abs() < 2e-13);
            }
            if step % 32 != 0 {
                continue;
            }
            // Half a circuit also checks the phase before the exact
            // solution returns to the initial data. Count each Y seam once.
            let t = step as f64 * DT;
            let mut square = 0.;
            let mut volume = 0.;
            for state in [flow.coarse(), flow.fine()] {
                assert_eq!(state.time(), t);
                let grid = state.geometry();
                let [nx, ny, nz] = grid.counts();
                for i in 0..nx {
                    if !state.refinement_axes()[0] && (1..5).contains(&i) {
                        continue;
                    }
                    let x = grid.face_position(Axis::Y, [i, 0, 0]).unwrap()[0];
                    let exact = wave(x - t, grid.spacing()[0]);
                    for j in 0..ny {
                        for k in 0..nz {
                            let id = grid.face_index(Axis::Y, [i, j, k]).unwrap();
                            let error = state.velocity(Axis::Y)[id] - exact;
                            square += grid.cell_volume() * error * error;
                            volume += grid.cell_volume();
                        }
                    }
                }
            }
            assert_eq!(volume, 1.);
            errors[step / 32 - 1] = square.sqrt();
        }
        errors
    };
    let centered = errors(Trace::Centered);
    let cycle = errors(Trace::Cycle);
    for (actual, control) in cycle.into_iter().zip(centered) {
        assert!(
            4. * actual < control,
            "cycle {actual:e}, centered {control:e}"
        );
    }
    // The reduced model bounds the one-circuit RMS over all initial
    // phases by 0.070 m/s at N = 16 and fine Courant number 0.25.
    assert!(cycle[1] < 0.070);
}
