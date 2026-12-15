//! Signed fluxes on the same tile exercise both directions of exchange.
use super::{
    Axis, Error, RefinedCutCells, Simulation, VoxelMaterialConfig, VoxelMaterialPhysics, WallBlock,
};
use crate::{
    GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, VoxelMaterialStage as Stage,
        VoxelMaterialState as State,
    },
};

const DT: f64 = 1. / 256.;
const RHO: f64 = 2.;

// In local coordinates u(y), 0, w(x,y) are discretely solenoidal.
// Their point values are also their exact face averages. On the fourth
// coarse Y row the two child rows carry -1/64 and +3/64 m/s.
fn velocity(axis: Axis, [x, y, _]: [f64; 3]) -> f64 {
    match axis {
        Axis::X => y - 27. / 64.,
        Axis::Y => 0.,
        Axis::Z => 0.5 * x + 0.25 * y,
    }
}

fn slab(rotation: usize) -> RefinedCutCells {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let mut parent = Simulation::new_with_physics(
        grid,
        MaterialPair::new(fluid, fluid),
        &[1.; 512],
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
    let sample = |axis: Axis, mut p: [f64; 3]| {
        p.rotate_left(rotation);
        velocity(Axis::ALL[(axis.index() + 3 - rotation) % 3], p)
    };
    parent.initialize_periodic_velocity(sample).unwrap();
    let mut low = [0; 3];
    let mut high = [8; 3];
    low[rotation] = 2;
    high[rotation] = 6;
    let mut flow = RefinedCutCells::new_periodic(parent, low, high, 0, sample).unwrap();
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_cycle_interface_advection().unwrap();
    flow.enable_zero_mean_subface_pressure().unwrap();
    flow.enable_viscous_coupling().unwrap();
    flow
}

fn transported(dt: f64) -> Vec<f64> {
    let mut flow = slab(0);
    let block = flow.block();
    let mut speeds = Vec::new();
    let (step, energy) = flow
        .step_with_periodic_stages(
            dt,
            |_| false,
            |stage, coarse, fine| {
                if stage == Stage::Transport {
                    visit(block, coarse, fine, |_, _, _, w| speeds.push(w));
                }
            },
        )
        .unwrap();
    assert_eq!(step.coarse.dt, dt);
    assert_eq!(step.fine.dt, dt);
    assert!(step.interface_flux_error_m3_s < 1e-14);
    for stage in [energy.transported, energy.diffused, energy.after] {
        for (initial, actual) in energy.before.momentum_ns.into_iter().zip(stage.momentum_ns) {
            assert!((initial - actual).abs() < 1e-12);
        }
    }
    let work = energy.projection_work_j - energy.projection_loss_j;
    assert!((energy.after.kinetic_j - energy.diffused.kinetic_j - work).abs() < 1e-13);
    speeds
}

// Z faces are periodic on both levels, so every disjoint physical cell
// owns one full Z velocity mass at its lower face.
fn visit(
    block: WallBlock,
    coarse: &State,
    fine: &State,
    mut sample: impl FnMut(bool, [f64; 3], f64, f64),
) {
    for (state, inner) in [(coarse, false), (fine, true)] {
        let grid = state.geometry();
        let [nx, ny, nz] = grid.counts();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let q = [i, j, k];
                    if !inner && block.contains(q) {
                        continue;
                    }
                    let p = grid.face_position(Axis::Z, q).unwrap();
                    let w = state.velocity(Axis::Z)[grid.face_index(Axis::Z, q).unwrap()];
                    sample(inner, p, RHO * grid.cell_volume(), w);
                }
            }
        }
    }
}

#[test]
fn counterflow_has_zero_tangential_power_and_transports_the_local_ramp() {
    // With frozen mass rates the Z increment is a cubic in step length,
    // even though the normal predictor can change. Recover the three
    // coefficients from full transport steps at h, 2h and 3h.
    let [one, two, three] = [DT, 2. * DT, 3. * DT].map(transported);
    let flow = slab(0);
    let mut i = 0;
    let mut checked = 0;
    let mut work = 0.;
    let mut change = 0.;
    let mut predicted = 0.;
    visit(
        flow.block(),
        flow.coarse(),
        flow.fine(),
        |inner, p, mass, w| {
            let d = one[i] - w;
            let c = (three[i] - w - 3. * (two[i] - w) + 3. * d) / 6.;
            let b = (two[i] - w - 2. * d) / 2. - 3. * c;
            let a = d - b - c;
            work += mass * w * a;
            change += mass * d * (w + 0.5 * d);
            // For a skew generator A, b=h²A²w/2 and c=h³A³w/6 imply
            // ΔK = -||b||²_M / 6 + ||c||²_M / 2 under SSPRK3.
            predicted += mass * (0.5 * c * c - b * b / 6.);
            // At the fine cells touching either transition, the linear
            // trace must sample the true plane. Exclude wrapped Y slopes.
            let [x, y, _] = p;
            if inner && !(0.3125..=0.6875).contains(&x) && (0.125..0.875).contains(&y) {
                let exact = -0.5 * velocity(Axis::X, p);
                assert!((a / DT - exact).abs() < 1e-12, "{p:?} {a:e} {exact:e}");
                checked += 1;
            }
            i += 1;
        },
    );
    assert_eq!(checked, 2 * 12 * 16);
    assert_eq!([one.len(), two.len(), three.len()], [i; 3]);
    assert!(work.abs() < 1e-14);
    assert!(predicted < -1e-13);
    assert!((change - predicted).abs() < 1e-14);
}

#[test]
fn cancelled_counterflow_repeats_the_rotated_step() {
    let mut reference = slab(0);
    reference.step(DT, |_| false).unwrap();
    for rotation in 0..3 {
        let mut flow = slab(rotation);
        let result = flow.step_with_periodic_energy(DT, |s| s == Stage::BeforeCommit);
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(flow.last_report().is_none());
        assert_eq!(flow.coarse().generation(), 0);
        assert_eq!(flow.fine().generation(), 0);
        flow.step(DT, |_| false).unwrap();
        for (before, rotated) in [
            (reference.coarse(), flow.coarse()),
            (reference.fine(), flow.fine()),
        ] {
            for axis in Axis::ALL {
                let other = Axis::ALL[(axis.index() + rotation) % 3];
                let [nx, ny, nz] = before.geometry().face_counts(axis);
                for z in 0..nz {
                    for y in 0..ny {
                        for x in 0..nx {
                            let mut q = [x, y, z];
                            let i = before.geometry().face_index(axis, q).unwrap();
                            q.rotate_right(rotation);
                            let j = rotated.geometry().face_index(other, q).unwrap();
                            let delta = rotated.velocity(other)[j] - before.velocity(axis)[i];
                            assert!(delta.abs() < 1e-9, "{other:?} {q:?} {delta:e}");
                        }
                    }
                }
            }
        }
    }
}
