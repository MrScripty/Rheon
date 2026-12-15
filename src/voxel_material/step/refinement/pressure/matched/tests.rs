//! Drive the actual nested pressure iteration with exact face averages of
//! a periodic pressure gradient. Reference values come from the independent
//! direct complex solve in tools/slab_pressure_modes_3d.py.
use super::*;
use crate::voxel_material::{
    MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, RefinedCutCells,
    VoxelMaterialConfig, VoxelMaterialPhysics, coordinate,
    step::refinement::{Interface, feedback, pressure},
};
use crate::{GridGeometry, PressureSettings};
use std::f64::consts::TAU;

const DT: f64 = 1. / 1024.;

fn slab(n: usize, normal: usize) -> RefinedCutCells {
    let size = n / 2;
    let grid = GridGeometry::new([size as u64; 3], [1. / size as f64; 3], [0.; 3]).unwrap();
    let liquid = MaterialProperties::new(1., 0.).unwrap();
    let parent = Simulation::new_with_pressure_backend(
        grid,
        MaterialPair::new(liquid, liquid),
        &vec![1.; size.pow(3)],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-13,
                divergence_limit: 1e-8,
                max_iterations: 1000,
            },
            memory_limit: 128 << 20,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )
    .unwrap();
    let mut low = [0; 3];
    let mut high = [size; 3];
    low[normal] = size / 4;
    high[normal] = 3 * size / 4;
    RefinedCutCells::new_periodic(parent, low, high, 0, |_, _| 0.).unwrap()
}

// The gradient of cos(k.x) on a face has two transverse sinc factors.
// Its cell average instead includes the third factor.
fn wave(k: [f64; 3], x: [f64; 3], h: f64, axis: Option<usize>) -> f64 {
    let mut phase = 0.;
    let mut weight = 1.;
    for d in 0..3 {
        phase += k[d] * x[d];
        if Some(d) != axis && k[d] != 0. {
            let t = k[d] * h / 2.;
            weight *= t.sin() / t;
        }
    }
    match axis {
        None => weight * phase.cos(),
        Some(d) => -weight * k[d] * phase.sin(),
    }
}

fn inject(state: &mut State, k: [f64; 3]) {
    let grid = &state.grid;
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, nz] = grid.face_counts(axis);
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let p = [x, y, z];
                    let pos = grid.face_position(axis, p).unwrap();
                    state.velocity[d][grid.face_index(axis, p).unwrap()] =
                        DT * wave(k, pos, grid.spacing()[0], Some(d));
                }
            }
        }
        state.periodic.copy_seam(grid, axis, &mut state.velocity[d]);
    }
}

fn project(n: usize, normal: usize, frequencies: [i32; 3], matched: bool, passes: u8) -> [f64; 2] {
    let k = std::array::from_fn(|a| TAU * frequencies[(a + 3 - normal) % 3] as f64);
    let mut run = slab(n, normal);
    run.enable_two_way_with_pressure_passes(0, 0, passes);
    if matched {
        run.enable_matched_subface_pressure().unwrap();
    } else {
        run.enable_full_span_subface_pressure().unwrap();
    }
    let iterations = run.two_way.unwrap().pressure;
    let block = run.block;
    let (parent, child) = (&mut run.parent, &mut run.child);
    let cancel = &mut |_| false;
    let outer = parent.predict(DT, None, cancel, None).unwrap();
    let inner = child.predict(DT, None, cancel, None).unwrap();
    inject(&mut parent.candidate, k);
    inject(&mut child.candidate, k);
    pressure::prepare(child, block, true).unwrap();
    feedback::restrict(parent, child, block, DT, 2, iterations, cancel).unwrap();
    parent.project_trial(outer, 1, None, cancel).unwrap();
    parent
        .transport
        .close_flux(
            &parent.candidate,
            parent.config.pressure.divergence_limit,
            || false,
        )
        .unwrap();
    let boundary = Interface {
        block,
        parent: &parent.candidate,
        flux: &parent.transport,
    };
    boundary
        .impose_offsets(
            &mut child.candidate,
            iterations.offsets(child.transport.pressure_scratch()),
            false,
        )
        .unwrap();
    child.project_trial(inner, 1, None, cancel).unwrap();
    boundary.check(&child.candidate, true).unwrap();
    let report = pressure::residual(parent, child, block, DT, iterations, None, cancel).unwrap();
    let mut velocity = 0.;
    let mut pressure = 0.;
    for (state, coarse) in [(&parent.candidate, true), (&child.candidate, false)] {
        let grid = &state.grid;
        let mut square = 0.;
        let mut momentum = 0.;
        let mut count = 0;
        for (i, p) in state.pressure.iter().enumerate() {
            let q = coordinate(grid, i);
            if coarse && block.contains(q) {
                continue;
            }
            let dp = p - wave(k, grid.cell_position(q).unwrap(), grid.spacing()[0], None);
            square += dp * dp;
            momentum += dp;
            count += 1;
            for axis in Axis::ALL {
                for side in 0..2 {
                    let mut face = q;
                    face[axis.index()] += side;
                    let u = state.velocity(axis)[grid.face_index(axis, face).unwrap()] / DT;
                    velocity += 0.5 * grid.cell_volume() * u * u;
                }
            }
        }
        // Nonzero transverse harmonics have zero mean on each level.
        pressure += grid.cell_volume() * (square - momentum * momentum / count as f64);
    }
    let metric = [velocity.sqrt(), pressure.sqrt()];
    eprintln!(
        "n={n} axis={normal} k={frequencies:?} matched={matched} passes={passes} errors={metric:?} residuals={:?}",
        [
            report.maximum,
            report.subfaces.unwrap().maximum_m_s,
            report.matched.map_or(0., |m| m.residual_max_m_s)
        ]
    );
    metric
}

fn compare(metrics: [f64; 2], expected: [f64; 2]) {
    for (value, reference) in metrics.into_iter().zip(expected) {
        assert!((value - reference).abs() < 1e-7, "{value} vs {reference}");
    }
}

#[test]
fn oblique_projection_agrees_with_direct_solve() {
    compare(
        project(16, 0, [2, -1, 3], true, 48),
        [1.467735170244281, 0.05056072085239573],
    );
}

#[test]
#[ignore = "three densities, three slab axes, two pressure rules in release mode"]
fn diagonal_regressions_agree_with_direct_solve() {
    for (n, normal, span, matched) in [
        (
            16,
            0,
            [1.6635752552209033, 0.16170814700275774],
            [1.8534961403102637, 0.0637764199143507],
        ),
        (
            24,
            1,
            [0.8629299578859858, 0.08896591434437989],
            [1.012841412599741, 0.035374677008201294],
        ),
        (
            32,
            2,
            [0.5210163135764198, 0.05420500319614013],
            [0.5881307963724955, 0.02349198565460365],
        ),
    ] {
        compare(project(n, normal, [3; 3], false, 64), span);
        compare(project(n, normal, [3; 3], true, 64), matched);
    }
}

#[test]
fn periodic_seams_pair_once_and_leave_positive_mass_on_every_axis() {
    use std::collections::BTreeMap;
    for normal in 0..3 {
        let run = slab(16, normal);
        let state = run.coarse();
        let mut incoming = BTreeMap::new();
        let mut edges = BTreeMap::new();
        visit(state, run.block, Stage::Projection, &mut |_| false, |f| {
            assert!(incoming.insert((f.axis, f.index), f).is_none());
            f.forward(|other, weight| {
                assert_ne!(f.index, other);
                *edges.entry((f.axis, f.index)).or_insert(0.) += weight;
                *edges.entry((f.axis, other)).or_insert(0.) += weight;
                Ok(())
            })
        })
        .unwrap();
        // Four exterior layers, three components and one extra normal plane.
        assert_eq!(incoming.len(), 13 * 8 * 8);
        assert_eq!(edges.len(), incoming.len());
        for (key, face) in incoming {
            // Each (a-b)^2 <= 2*(a^2+b^2), so M >= D/2.
            assert!(2. * edges[&key] <= face.mass / 2.);
            let axis = Axis::ALL[face.axis];
            let stationary = state.velocity(axis);
            assert_eq!(
                face.increment(stationary, stationary, stationary).unwrap(),
                0.
            );
        }
    }
}

#[test]
fn cancelled_redistribution_never_reaches_the_published_state() {
    let mut run = slab(16, 1);
    assert!(run.enable_matched_subface_pressure().is_err());
    run.enable_two_way();
    assert!(run.enable_matched_subface_pressure().is_err());
    run.enable_two_way_with_pressure_passes(0, 0, 2);
    run.enable_matched_subface_pressure().unwrap();
    let result = run.step(DT, |stage| stage == Stage::BeforeCommit);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(run.last_report().is_none());
    assert_eq!(run.fine().generation(), 0);
    assert_eq!(run.coarse().generation(), 0);
    // Every borrowed stage buffer must be replaced before the retry.
    let scratch = run.parent.transport.matched_scratch().unwrap();
    for field in [
        scratch.start,
        scratch.direct,
        scratch.redistribution,
        scratch.flux,
    ] {
        for component in field {
            component.fill(f64::NAN);
        }
    }
    let correction = run.step(DT, |_| false).unwrap().matched_pressure.unwrap();
    assert_eq!(correction.impulse_ns, [0.; 3]);
    assert_eq!(correction.residual_max_m_s, 0.);
    run.enable_two_way_with_pressure_passes(0, 0, 2);
    assert!(run.step(DT, |_| false).unwrap().matched_pressure.is_none());
}
