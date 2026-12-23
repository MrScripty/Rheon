//! Independent pressure quadrature on the X slab of a stretched periodic box.
use super::{
    Axis, Error, RefinedCutCells, Simulation, State, VoxelMaterialConfig, VoxelMaterialPhysics,
};
use crate::{
    GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, RefinedEnergyStage, RefinedStepReport,
        VoxelMaterialStage as Stage,
    },
};

const H: [f64; 3] = [0.125, 0.25, 0.0625];
const RHO: f64 = 2.;
const DT: f64 = 1. / 512.;
const COARSE_MASS: f64 = RHO * H[0] * H[1] * H[2];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Half,
    Span,
    Matched,
}

fn slab(sign: f64) -> RefinedCutCells {
    let grid = GridGeometry::new([8; 3], H, [-0.5, -1., -0.25]).unwrap();
    let fluid = MaterialProperties::new(RHO, 1. / 128.).unwrap();
    let mut parent = Simulation::new_with_physics(
        grid,
        MaterialPair::new(fluid, fluid),
        &[1.; 512],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-13,
                divergence_limit: 1e-8,
                max_iterations: 1000,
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
    // Each component is independent of its own coordinate. Average 3s²
    // over a face interval as 3s² + h²/4. The two stripes and checkerboard
    // are all present, with first moments varying along both periodic rows.
    let field = |h: [f64; 3]| {
        move |axis: Axis, [x, y, z]: [f64; 3]| {
            let square = |s: f64, width: f64| 3. * s * s + width * width / 4.;
            sign * match axis {
                Axis::X => (1. + y + y * z + square(y, h[1])) / 8. + z / 4. + square(z, h[2]),
                Axis::Y => x / 4. + z / 8.,
                Axis::Z => x / 4. - y / 8. + x * y / 8.,
            }
        }
    };
    parent.initialize_periodic_velocity(field(H)).unwrap();
    RefinedCutCells::new_periodic(parent, [2, 0, 0], [6, 8, 8], 0, field(H.map(|h| h / 2.)))
        .unwrap()
}

fn differences(values: [f64; 4]) -> [f64; 4] {
    let mean = values.iter().sum::<f64>() / 4.;
    values.map(|v| v - mean)
}

// Gather the two stripes incident on a link, including the wrap, and
// subtract their row mean. Each stripe is a signed sum over four faces.
fn offset(tiles: &[[f64; 4]], [x, y, z]: [usize; 3], d: usize) -> f64 {
    let (base, sign) = if x == 1 { (0, -1.) } else { (64, 1.) };
    let stripe = |i: usize| {
        if d == 1 {
            let [a, b, c, e] = tiles[base + 8 * z + i];
            b + e - a - c
        } else {
            let [a, b, c, e] = tiles[base + 8 * i + y];
            c + e - a - b
        }
    };
    let link = if d == 1 { y } else { z };
    let adjacent = stripe((link + 7) % 8) + stripe(link % 8);
    let mean = (0..8).map(stripe).sum::<f64>() / 8.;
    sign * H[d] / (32. * H[0]) * (adjacent - 2. * mean)
}

// The matched mass subtracts these scaled differences from the full
// span quadratic form. Walk the exterior from the right slab end through
// the periodic wrap to the left end. Four cells join five normal faces
// but only three pairs of neighbouring tangential velocities.
fn paired_differences(coarse: &State, tiles: &[[f64; 4]]) -> Vec<f64> {
    let speed = |axis: Axis, p: [usize; 3]| {
        let i = coarse.geometry().face_index(axis, p).unwrap();
        let shift = if axis != Axis::X && matches!(p[0], 1 | 6) {
            offset(tiles, p, axis.index())
        } else {
            0.
        };
        coarse.velocity(axis)[i] - shift
    };
    let normal = (COARSE_MASS / 8.).sqrt();
    let tangent = (COARSE_MASS / 16.).sqrt();
    let mut jumps = Vec::new();
    for z in 0..8 {
        for y in 0..8 {
            let u = [6, 7, 0, 1, 2].map(|x| speed(Axis::X, [x, y, z]));
            for pair in u.windows(2) {
                jumps.push(normal * (pair[1] - pair[0]));
            }
            for axis in [Axis::Y, Axis::Z] {
                let columns = [6, 7, 0, 1];
                let u = columns.map(|x| speed(axis, [x, y, z]));
                for pair in u.windows(2) {
                    jumps.push(tangent * (pair[1] - pair[0]));
                }
                // Along the component's own axis, every row is closed.
                for (x, start) in columns.into_iter().zip(u) {
                    let mut end = [x, y, z];
                    end[axis.index()] = (end[axis.index()] + 1) % 8;
                    jumps.push(tangent * (speed(axis, end) - start));
                }
            }
        }
    }
    assert_eq!(jumps.len(), 64 * (4 + 2 * (3 + 4)));
    jumps
}

struct Snapshot {
    tiles: Vec<[f64; 4]>,
    // Velocity times sqrt(mass), for the stored and paired metrics.
    fields: [Vec<f64>; 2],
    // Negative part of the matched metric, in the same units.
    jumps: Vec<f64>,
}

impl Snapshot {
    fn read(coarse: &State, fine: &State, method: Method) -> Self {
        let mut tiles = Vec::new();
        for x in [0, 8] {
            for z in 0..8 {
                for y in 0..8 {
                    tiles.push(differences(std::array::from_fn(|i| {
                        let q = [x, 2 * y + i % 2, 2 * z + i / 2];
                        fine.velocity(Axis::X)[fine.geometry().face_index(Axis::X, q).unwrap()]
                    })));
                }
            }
        }
        // Each physical cell supplies half its mass on both adjacent
        // faces. Only the coarse exterior tangential velocities shift.
        let mut fields = [Vec::new(), Vec::new()];
        for (state, exterior) in [(coarse, true), (fine, false)] {
            let grid = state.geometry();
            let [nx, ny, nz] = grid.counts();
            let scale = (RHO * grid.cell_volume() / 2.).sqrt();
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        if exterior && (2..6).contains(&x) {
                            continue;
                        }
                        for axis in Axis::ALL {
                            let d = axis.index();
                            for side in 0..2 {
                                let mut q = [x, y, z];
                                q[d] += side;
                                let u = state.velocity(axis)[grid.face_index(axis, q).unwrap()];
                                let shift = if exterior && matches!(x, 1 | 6) && d != 0 {
                                    offset(&tiles, q, d)
                                } else {
                                    0.
                                };
                                fields[0].push(scale * u);
                                fields[1].push(scale * (u - shift));
                            }
                        }
                    }
                }
            }
        }
        if method != Method::Half {
            // Divide the exterior half-mass equally between four deviations.
            let scale = (COARSE_MASS / 8.).sqrt();
            fields[1].extend(tiles.iter().flatten().map(|u| scale * u));
        }
        let jumps = if method == Method::Matched {
            paired_differences(coarse, &tiles)
        } else {
            Vec::new()
        };
        Self {
            tiles,
            fields,
            jumps,
        }
    }

    fn check(&self, stage: RefinedEnergyStage) {
        for (metric, expected) in [stage.kinetic_j, stage.paired_j].into_iter().enumerate() {
            let mut measured = self.fields[metric].iter().map(|u| u * u).sum::<f64>() / 2.;
            if metric == 1 {
                measured -= self.jumps.iter().map(|d| d * d).sum::<f64>() / 2.;
            }
            assert!(
                (measured - expected).abs() < 2e-13,
                "{measured} vs {expected}"
            );
        }
    }

    fn pressure(&self, start: &Self, metric: usize) -> (f64, f64) {
        let mut work = 0.;
        let mut loss = 0.;
        for (u, old) in self.fields[metric].iter().zip(&start.fields[metric]) {
            work += u * (u - old);
            loss += (u - old).powi(2) / 2.;
        }
        if metric == 1 {
            for (d, old) in self.jumps.iter().zip(&start.jumps) {
                work -= d * (d - old);
                loss -= (d - old).powi(2) / 2.;
            }
        }
        (work, loss)
    }
}

fn check_deviations(
    flow: &RefinedCutCells,
    report: RefinedStepReport,
    start: &Snapshot,
    end: &Snapshot,
    method: Method,
) {
    let span = method != Method::Half;
    let sub = report.subface_pressure.unwrap();
    let pressure =
        |state: &State, q| state.pressure().unwrap()[state.geometry().cell_index(q).unwrap()];
    let mut squared = 0.;
    let mut peak = 0_f64;
    let mut applied = 0.;
    let mut residual = 0.;
    let mut returned = 0.;
    let distance = H[0] * if span { 0.75 } else { 0.25 };
    for (i, tile) in end.tiles.iter().enumerate() {
        let (sign, x, inner) = if i < 64 { (-1., 1, 0) } else { (1., 6, 7) };
        let y = i % 8;
        let z = i / 8 % 8;
        let p = |j, k| pressure(flow.coarse(), [x, j, k]);
        let dy = (p((y + 1) % 8, z) - p((y + 7) % 8, z)) / 8.;
        let dz = (p(y, (z + 1) % 8) - p(y, (z + 7) % 8)) / 8.;
        let inside = differences(std::array::from_fn(|j| {
            pressure(flow.fine(), [inner, 2 * y + j % 2, 2 * z + j / 2])
        }));
        let outside = [-dy - dz, dy - dz, -dy + dz, dy + dz];
        for j in 0..4 {
            let target = sign * DT * (inside[j] - outside[j]) / (RHO * distance);
            let change = tile[j] - start.tiles[i][j];
            let error = target - change;
            squared += error * error;
            peak = peak.max(error.abs());
            applied += COARSE_MASS / 16. * change * tile[j];
            residual += RHO * distance * H[1] * H[2] / 4. * error * tile[j];
            returned += sign * DT * H[1] * H[2] / 4. * outside[j] * tile[j];
        }
    }
    assert!(applied.abs() > 1e-12);
    assert!((peak - sub.maximum_m_s).abs() < 1e-14);
    assert!(((squared / 512.).sqrt() - sub.rms_m_s).abs() < 1e-14);
    assert!((residual - sub.residual_work_j).abs() < 1e-14);
    assert!((applied - sub.applied_work_j).abs() < 1e-14);
    let extra = if span { 2. * applied } else { 0. };
    assert!((extra - sub.coarse_deviation_work_j).abs() < 1e-14);
    let mean = report.normal_pressure.unwrap().residual_work_j;
    let transfer = sub.moment_transfer.unwrap();
    let paired = transfer.paired_residual_j;
    assert!((returned - transfer.returned_work_j).abs() < 1e-14);
    assert!((returned - sub.trace_work_j).abs() < 1e-14);
    let (mass_stored, mass_residual) = if method == Method::Matched {
        let mass = report.matched_pressure.unwrap();
        for impulse in mass.impulse_ns {
            assert!(impulse.abs() < 1e-15, "net matched impulse {impulse} N s");
        }
        (mass.stored_work_j, mass.target_work_j - mass.paired_work_j)
    } else {
        assert!(report.matched_pressure.is_none());
        (0., 0.)
    };
    assert!((mean + residual + mass_residual - paired).abs() < 1e-13);
    let stored = mean + residual + returned + extra - transfer.staggered_work_j - mass_stored;
    assert!((stored - report.pressure_work_residual_j.unwrap()).abs() < 1e-13);
}

#[test]
fn full_span_needs_an_active_pressure_iteration() {
    let mut flow = slab(1.);
    flow.enable_two_way();
    assert_eq!(
        flow.enable_full_span_subface_pressure(),
        Err(Error::UnsupportedWallRefinement)
    );
}

#[test]
fn both_pressure_metrics_close_under_reversal_and_variable_subface_speeds() {
    for sign in [-1., 1.] {
        for method in [Method::Half, Method::Span, Method::Matched] {
            let mut flow = slab(sign);
            flow.enable_two_way_with_pressure_passes(2, 2, 2);
            match method {
                Method::Half => flow.enable_zero_mean_subface_pressure().unwrap(),
                Method::Span => flow.enable_full_span_subface_pressure().unwrap(),
                Method::Matched => flow.enable_matched_subface_pressure().unwrap(),
            }
            flow.enable_viscous_coupling().unwrap();
            flow.enable_subface_viscosity().unwrap();
            let initial = Snapshot::read(flow.coarse(), flow.fine(), method);
            let mut stages = Vec::new();
            let (report, energy) = flow
                .step_with_periodic_stages(
                    DT,
                    |_| false,
                    |stage, a, b| stages.push((stage, Snapshot::read(a, b, method))),
                )
                .unwrap();
            assert_eq!(report.fine.dt, DT);
            assert_eq!(stages.len(), 2);
            assert_eq!(stages[0].0, Stage::Transport);
            assert_eq!(stages[1].0, Stage::Viscosity);
            let start = &stages[1].1;
            let end = Snapshot::read(flow.coarse(), flow.fine(), method);
            initial.check(energy.before);
            stages[0].1.check(energy.transported);
            start.check(energy.diffused);
            end.check(energy.after);
            assert_ne!(start.tiles, initial.tiles);
            check_deviations(&flow, report, start, &end, method);
            let (stored, loss) = end.pressure(start, 0);
            let (paired, paired_loss) = end.pressure(start, 1);
            assert!((stored - energy.projection_work_j).abs() < 1e-14);
            assert!((paired - energy.paired_projection_work_j).abs() < 1e-14);
            assert!((loss - energy.projection_loss_j).abs() < 1e-14);
            assert!((paired_loss - energy.paired_projection_loss_j).abs() < 1e-14);
            let moment = report.subface_pressure.unwrap().moment_transfer.unwrap();
            assert!((stored + report.pressure_work_residual_j.unwrap()).abs() < 1e-12);
            assert!((paired + moment.paired_residual_j).abs() < 1e-12);
        }
    }
}
