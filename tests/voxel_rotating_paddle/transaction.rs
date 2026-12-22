//! Transaction and opening checks on the first split of the real blade.
use super::*;
use rheon::voxel_material::{
    Inflow, OpenFace, VoxelMaterialError as Error, VoxelMaterialStage as Stage,
};

fn grid() -> GridGeometry {
    GridGeometry::at_cell_density([20, 12, 12], 60, [22. * H, 0., 20. * H]).unwrap()
}

fn compare(a: &MovingCutTank, b: &MovingCutTank) {
    assert_eq!(a.allocated_bytes(), b.allocated_bytes());
    assert_eq!(a.state().time(), b.state().time());
    assert_eq!(a.state().generation(), b.state().generation());
    assert_eq!(a.state().cut_cell_geometry(), b.state().cut_cell_geometry());
    assert_eq!(a.state().liquid_fraction(), b.state().liquid_fraction());
    assert_eq!(a.state().pressure(), b.state().pressure());
    for axis in AXES {
        assert_eq!(a.state().velocity(axis), b.state().velocity(axis));
    }
    assert!(a.fragments().eq(b.fragments()));
    assert!(a.fragment_apertures().eq(b.fragment_apertures()));
    assert_eq!(
        a.last_report().map(|r| r.time),
        b.last_report().map(|r| r.time)
    );
}

#[test]
fn rejected_split_and_rejoin_leave_both_controls_untouched() {
    let mut tank = setup(grid(), 19, true);
    let mut control = setup(grid(), 19, true);
    for t in [&mut tank, &mut control] {
        t.initialize_velocity(wall((angle(20) - angle(19)) / DT), |_, _| 0.)
            .unwrap();
    }
    for i in 19..21 {
        let speed = wall((angle(i + 1) - angle(i)) / DT);
        for at in [
            Stage::Transport,
            Stage::Viscosity,
            Stage::Projection,
            Stage::BeforeCommit,
        ] {
            assert!(matches!(
                tank.step(DT, speed, |s| s == at),
                Err(Error::Cancelled)
            ));
            compare(&tank, &control);
        }
        for t in [&mut tank, &mut control] {
            t.step(DT, speed, |_| false).unwrap();
        }
        compare(&tank, &control);
        assert_eq!(tank.fragments().count(), if i == 19 { 14 } else { 0 });
    }
}

fn open(first: usize, limit: usize) -> Result<MovingCutTank, Error> {
    let grid = grid();
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [1.5, -1.5].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 0.375,
                temperature_kelvin: 293.15,
            },
        })
    });
    MovingCutTank::new_with_fragmented_prism(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![0.375; grid.cell_len()],
        VoxelMaterialConfig {
            pressure: SETTINGS,
            gravity: [0.; 3],
            memory_limit: limit,
        },
        physics,
        PressureBackend::Multigrid,
        &blade(first),
    )
}

#[test]
fn uniform_fluid_survives_the_split_with_pressure_backflow() {
    let mut tank = open(19, LIMIT).unwrap();
    tank.initialize_velocity(wall((angle(20) - angle(19)) / DT), |_, _| 0.)
        .unwrap();
    let mut transfer = [0.; 2];
    let mut at = 19;
    for to in [20, 21, 20, 19] {
        let step = tank
            .step(DT, wall((angle(to) - angle(at)) / DT), |_| false)
            .unwrap();
        assert!(
            step.cumulative_phase_errors_m3
                .into_iter()
                .all(|e| e < 1e-13)
        );
        for b in step.transport.open_exchange[0] {
            transfer[0] += b.volume_in_m3[0];
            transfer[1] += b.volume_out_m3[0];
            assert!((b.volume_in_m3[0] * 5. - b.volume_in_m3[1] * 3.).abs() < 1e-14);
            assert!((b.volume_out_m3[0] * 5. - b.volume_out_m3[1] * 3.).abs() < 1e-14);
        }
        let s = tank.state();
        let volumes = s.cut_cell_geometry().unwrap().fluid_volumes();
        for (&v, &f) in volumes.iter().zip(s.liquid_fraction()) {
            let expected = if v > 0. { 0.375 } else { 0. };
            assert!((f - expected).abs() < 1e-11, "step {to}: {f} at V={v}");
        }
        assert_eq!(tank.fragments().count(), if to == 20 { 14 } else { 0 });
        for part in tank.fragments() {
            assert!((part.liquid_fraction - 0.375).abs() < 1e-11);
        }
        at = to;
    }
    assert!(transfer[0] > 1e-8 && (transfer[0] - transfer[1]).abs() < 1e-13);
}

#[test]
fn fragmented_geometry_and_first_step_charge_retained_and_trial_vectors() {
    let retained = open(20, LIMIT).unwrap().allocated_bytes();
    assert!(matches!(
        open(20,retained-1),
        Err(Error::BufferLimit{required,limit}) if required==retained && limit==retained-1
    ));
    let mut exact = open(20, retained).unwrap();
    let control = open(20, LIMIT).unwrap();
    let motion = wall((angle(21) - angle(20)) / DT);
    assert!(matches!(
        exact.step(DT,motion,|_|false),
        Err(Error::BufferLimit{required,limit}) if required>limit && limit==retained
    ));
    compare(&exact, &control);
    assert!(matches!(
        exact.step(
            DT,
            RigidWallVelocity {
                angular_velocity_rad_s: [1., 0., 0.],
                ..motion
            },
            |_| false
        ),
        Err(Error::InvalidSolidMotion)
    ));
    compare(&exact, &control);
}
