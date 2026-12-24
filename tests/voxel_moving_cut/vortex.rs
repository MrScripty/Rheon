//! Momentum transport away from walls.
use super::*;
use rheon::voxel_material::{CrossingBodies, MaterialProperties, MomentumTransport};
use std::f64::consts::PI;

/// Share of the kinetic energy that a steady vortex keeps for `time`. It
/// fills a closed box without friction. A thin rod stands at its centre,
/// where the fluid is at rest.
fn kept_energy(cells: usize, method: MomentumTransport, time: f64) -> f64 {
    let h = 1. / cells as f64;
    let grid = GridGeometry::new([cells as u64, cells as u64, 4], [h; 3], [0.; 3]).unwrap();
    let r = 0.03 / H;
    let rod = box_mesh([4. - r, 4. - r, -2.], [4. + r, 4. + r, 32. * h + 2.]);
    let fluid = MaterialProperties::new(1000., 1e-6).unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&rod],
            crossed: [[false; 2], [false; 2], [true; 2]],
        },
    )
    .unwrap();
    tank.set_momentum_transport(method).unwrap();
    tank.initialize_velocity(REST, |axis, p| {
        // Faces lie at the low end of a cell along their own axis.
        let [x, y] = [0, 1].map(|d| {
            let shift = if axis == AXES[d] { 0. } else { 0.5 };
            PI * h * (p[d] as f64 + shift)
        });
        match axis {
            Axis::X => x.sin() * y.cos(),
            Axis::Y => -x.cos() * y.sin(),
            Axis::Z => 0.,
        }
    })
    .unwrap();
    let energy = |tank: &MovingCutTank| {
        AXES.map(|a| {
            let squares = tank.state().velocity(a).iter().map(|v| v * v);
            squares.sum::<f64>()
        })
        .iter()
        .sum::<f64>()
    };
    let before = energy(&tank);
    let mut dt = 0.2 * h;
    while time - tank.state().time() > 1e-9 {
        let left = time - tank.state().time();
        let step = tank.step_up_to(dt.min(left), |_| REST, |_| false).unwrap();
        dt = step.next_dt(0.4 * h);
    }
    energy(&tank) / before
}

#[test]
fn limited_momentum_keeps_a_vortex_alive() {
    let [donor, limited] = [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
    ]
    .map(|method| kept_energy(24, method, 1.));
    eprintln!("kept: donor {donor:.4}, limited {limited:.4}");
    assert!(limited < 1.001 && 1. - limited < 0.3 * (1. - donor));
}

#[test]
fn other_momentum_methods_are_refused() {
    let mesh = box_mesh([3.2, 3.3, 3.4], [4.7, 4.6, 4.5]);
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid(),
        MaterialPair::water_air(),
        &[1.; 512],
        config(),
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    let error = tank.set_momentum_transport(MomentumTransport::Centered);
    assert_eq!(error, Err(Error::InvalidSettings));
}

#[cfg(feature = "parallel")]
#[test]
fn limited_momentum_does_not_depend_on_the_thread_count() {
    let run = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| kept_energy(24, MomentumTransport::LimitedLinear, 0.1).to_bits())
    };
    let serial = run(1);
    assert!([2, 3].map(run).into_iter().all(|other| other == serial));
}
