//! PLIC in a translating frame with an immersed solid and transverse openings.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings, SolidMask,
    voxel_material::{
        AdaptiveCutCells, GeometricTank, Inflow, MaterialPair, OpenFace, PressureBackend,
        SolidMotion, TemporalTolerance, VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage, VoxelMaterialState as State,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 64 << 20;
const BODY_MASS: f64 = 24.;
const DRIVE: [f64; 3] = [8., 0., -3.];

fn grid() -> GridGeometry {
    GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap()
}

fn cut() -> CutCellGeometry {
    let vertices = (0..3)
        .flat_map(|d| {
            [-0.25, 0.25].map(|offset| {
                let mut v = [0.5; 3];
                v[d] += offset;
                v
            })
        })
        .collect();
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
    CutCellGeometry::from_convex_mesh(&grid(), &mesh, LIMIT).unwrap()
}

fn config() -> Config {
    Config {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-13,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        gravity: [0.; 3],
        memory_limit: LIMIT,
    }
}

fn fractions() -> Vec<f64> {
    (0..grid().cell_len())
        .map(|i| match i / 8 % 8 {
            0..=3 => 1.,
            4 => 0.5,
            _ => 0.,
        })
        .collect()
}

fn free() -> SolidMotion {
    SolidMotion::FreeTranslation {
        axes: [true, false, true],
        mass_kg: BODY_MASS,
        initial_velocity_m_s: [0.12, 0., -0.07],
        applied_force_n: DRIVE,
    }
}

fn duct(solid_motion: SolidMotion) -> Physics<'static> {
    let mut physics = Physics {
        periodic_axes: [true, false, true],
        solid_motion,
        ..Default::default()
    };
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    physics.open_boundaries.0[1] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.125,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 17.,
            inflow: Inflow {
                liquid_fraction: 0.,
                ..inflow
            },
        }),
    ];
    physics
}

fn build(cut: &CutCellGeometry, physics: Physics, config: Config) -> Result<Simulation, Error> {
    Simulation::new_with_cut_cells(
        grid(),
        MaterialPair::water_air(),
        &fractions(),
        config,
        physics,
        PressureBackend::Cpu,
        cut,
    )
}

#[test]
fn accelerating_cut_mesh_matches_the_inertial_force_and_moves_the_load_center() {
    let body = cut();
    let a = [0.75, 0., -0.5];
    let motion = SolidMotion::Prescribed {
        initial_velocity_m_s: [0.; 3],
        acceleration_m_s2: a,
    };
    let mut moving = GeometricTank::new(build(&body, duct(motion), config()).unwrap()).unwrap();
    let equivalent = Config {
        gravity: a.map(|x| -x),
        ..config()
    };
    let mut fixed =
        GeometricTank::new(build(&body, duct(SolidMotion::Fixed), equivalent).unwrap()).unwrap();
    for _ in 0..4 {
        let report = moving.step(0.002, |_| false).unwrap();
        let reference = fixed.step(0.002, |_| false).unwrap();
        let pose = moving.state().solid_frame().unwrap();
        let load = report.solid_load.unwrap();
        let stationary = reference.solid_load.unwrap();
        for (d, axis) in AXES.into_iter().enumerate() {
            let displacement = 0.5 * a[d] * report.time.powi(2);
            assert!((pose.translation_m[d] - displacement).abs() < 1e-15);
            assert!((load.center_m[d] - stationary.center_m[d] - displacement).abs() < 1e-15);
            assert!((load.pressure.force_n[d] - stationary.pressure.force_n[d]).abs() < 1e-8);
            for ((&u, &v), &area) in moving
                .state()
                .velocity(axis)
                .iter()
                .zip(fixed.state().velocity(axis))
                .zip(body.open_areas(axis))
            {
                assert!((u - v).abs() < 1e-9);
                if area == 0. {
                    assert_eq!(u, 0.);
                }
            }
        }
        for (&a, &b) in moving
            .state()
            .liquid_fraction()
            .iter()
            .zip(fixed.state().liquid_fraction())
        {
            assert!((a - b).abs() < 1e-11);
        }
    }
}

// Compute inertial momentum from wet cell masses and the two bounding
// face speeds, independently of the staggered response matrix.
fn momentum(state: &State) -> [f64; 3] {
    let grid = state.geometry();
    let velocity = state.solid_frame().unwrap().velocity_m_s;
    let mut total = velocity.map(|u| BODY_MASS * u);
    for i in 0..grid.cell_len() {
        let Some(rho) = state.density(i) else {
            continue;
        };
        let volume = state
            .cut_cell_geometry()
            .map_or(grid.cell_volume(), |c| c.fluid_volumes()[i]);
        let lo = [i % 8, i / 8 % 8, i / 64];
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut hi = lo;
            hi[d] += 1;
            let u = |p| state.velocity(axis)[grid.face_index(axis, p).unwrap()];
            total[d] += rho * volume * (velocity[d] + 0.5 * (u(lo) + u(hi)));
        }
    }
    total
}

fn water_change(state: &State, before: &[f64]) -> f64 {
    before
        .iter()
        .zip(state.liquid_fraction())
        .enumerate()
        .filter(|(i, _)| state.density(*i).is_some())
        .map(|(i, (a, b))| {
            let wet = state
                .cut_cell_geometry()
                .map_or(state.geometry().cell_volume(), |c| c.fluid_volumes()[i]);
            (b - a) * wet
        })
        .sum()
}

#[test]
fn closed_cut_mesh_moves_relative_to_the_interface_without_losing_either_phase() {
    let body = cut();
    let initial: Vec<_> = (0..grid().cell_len())
        .map(|i| f64::from(i % 8 < 4))
        .collect();
    let sim = Simulation::new_with_cut_cells(
        grid(),
        MaterialPair::water_air(),
        &initial,
        config(),
        Physics {
            periodic_axes: [true, false, true],
            solid_motion: free(),
            ..Default::default()
        },
        PressureBackend::Cpu,
        &body,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let start = momentum(tank.state());
    for _ in 0..4 {
        let step = tank.step(0.002, |_| false).unwrap();
        let actual = momentum(tank.state());
        for d in [0, 2] {
            assert!((actual[d] - start[d] - step.time * DRIVE[d]).abs() < 1e-8);
        }
        assert!(water_change(tank.state(), &initial).abs() < 1e-12);
    }
    let f = tank.state().liquid_fraction();
    assert!(
        body.walls()
            .iter()
            .any(|w| (f[w.cell] - initial[w.cell]).abs() > 1e-4)
    );
}

#[test]
fn tagged_gas_in_a_free_body_frame_uses_only_the_wet_part_of_cut_cells() {
    let body = cut();
    let initial = fractions();
    let sim = build(
        &body,
        Physics {
            periodic_axes: [true, false, true],
            solid_motion: free(),
            ..Default::default()
        },
        config(),
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let tag: Vec<_> = initial
        .iter()
        .enumerate()
        .map(|(i, &f)| if i % 8 >= 4 { 1. - f } else { 0. })
        .collect();
    let integrate = |field: &[f64]| {
        field
            .iter()
            .zip(body.fluid_volumes())
            .map(|(t, v)| t * v)
            .sum::<f64>()
    };
    let stock = integrate(&tag);
    assert!((stock - grid().cell_volume() * tag.iter().sum::<f64>()).abs() > 0.001);
    tank.enable_gas_tag(&tag, [[0.; 2]; 3]).unwrap();
    for _ in 0..16 {
        tank.step(0.002, |_| false).unwrap();
        let label = tank.tagged_gas_fraction().unwrap();
        let report = tank.gas_tag_report().unwrap();
        assert!((integrate(label) - stock).abs() < 1e-14);
        assert!((report.volume_m3 - stock).abs() < 1e-14);
        assert!(
            label
                .iter()
                .zip(tank.state().liquid_fraction())
                .all(|(&t, &f)| (0.0..=1. - f).contains(&t))
        );
    }
    let label = tank.tagged_gas_fraction().unwrap();
    assert!(
        body.walls()
            .iter()
            .any(|w| (tag[w.cell] - label[w.cell]).abs() > 1e-4)
    );
}

#[test]
fn open_coupling_balances_world_momentum_for_mask_and_cut_solids() {
    let body = cut();
    let mask =
        SolidMask::from_cells(&grid(), [[3, 3, 3], [4, 3, 3], [3, 4, 3], [3, 3, 4]]).unwrap();
    let masked = |physics| {
        Simulation::new_with_solid_mask(
            grid(),
            MaterialPair::water_air(),
            &fractions(),
            config(),
            physics,
            PressureBackend::Cpu,
            &mask,
        )
        .unwrap()
    };
    let cut = build(&body, duct(free()), config()).unwrap();
    let capillary = Physics {
        surface_tension_n_m: 0.072,
        ..duct(free())
    };
    assert!(matches!(
        build(&body, capillary, config()),
        Err(Error::UnsupportedCutCellPhysics)
    ));
    for sim in [masked(duct(free())), cut, masked(capillary)] {
        let mut tank = GeometricTank::new(sim).unwrap();
        let initial = tank.state().solid_frame();
        let before = tank.state().liquid_fraction().to_vec();
        assert!(matches!(
            tank.step(0.002, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(tank.state().generation(), 0);
        assert_eq!(tank.state().solid_frame(), initial);
        assert_eq!(tank.state().liquid_fraction(), before);
        let mut expected = momentum(tank.state());
        let mut water_gain = 0.;
        for _ in 0..4 {
            let velocity = tank.state().solid_frame().unwrap().velocity_m_s;
            let step = tank.step(0.002, |_| false).unwrap();
            let actual = momentum(tank.state());
            let [inlet, outlet] = step.transport.open_exchange[1];
            let water_in = 0.125 * step.dt;
            assert!((inlet.volume_in_m3[0] - water_in).abs() < 1e-12);
            assert!((outlet.volume_out_m3[1] - water_in).abs() < 1e-12);
            water_gain += water_in;
            for d in [0, 2] {
                let injected =
                    velocity[d] * water_in * MaterialPair::water_air().liquid().density();
                assert!((inlet.momentum_in_kg_m_s[d] - injected).abs() < 1e-12);
                expected[d] += DRIVE[d] * step.dt + injected - outlet.momentum_out_kg_m_s[d];
                assert!(
                    (actual[d] - expected[d]).abs() < 1e-8,
                    "axis {d}: {actual:?} vs {expected:?}"
                );
                assert!(
                    step.translation.unwrap().combined_momentum_residual_kg_m_s[d].abs() < 1e-8
                );
            }
        }
        assert!((water_change(tank.state(), &before) - water_gain).abs() < 1e-12);
    }
}

#[test]
fn coupled_cut_workspace_and_motion_guards_are_checked_before_advancing() {
    let body = cut();
    let required = Simulation::minimum_payload_with_cut_cells_and_motion(
        &body,
        false,
        free(),
        PressureBackend::Cpu,
    )
    .unwrap();
    let with_limit = |memory_limit| {
        build(
            &body,
            duct(free()),
            Config {
                memory_limit,
                ..config()
            },
        )
    };
    assert!(matches!(
        with_limit(required - 1),
        Err(Error::BufferLimit { .. })
    ));
    let sim = with_limit(required).unwrap();
    assert_eq!(sim.allocated_bytes(), required);
    let subcycled = |physics| {
        Simulation::new_with_subcycled_cut_cells(
            grid(),
            MaterialPair::water_air(),
            &fractions(),
            config(),
            physics,
            PressureBackend::Cpu,
            &body,
        )
    };
    assert!(matches!(
        subcycled(duct(free())),
        Err(Error::UnsupportedLocalTransport)
    ));
    let fixed = subcycled(Physics::default()).unwrap();
    assert!(matches!(
        GeometricTank::new(fixed),
        Err(Error::InvalidSettings)
    ));
    let extra = GeometricTank::additional_payload(sim.state()).unwrap();
    assert!(extra > 0);
    let total = required + extra;
    assert!(matches!(
        GeometricTank::new(with_limit(total - 1).unwrap()),
        Err(Error::BufferLimit { .. })
    ));
    let mut tank = GeometricTank::new(with_limit(total).unwrap()).unwrap();
    assert_eq!(tank.allocated_bytes(), total);
    let acceleration = AXES.map(|axis| vec![0.; grid().face_len(axis)]);
    assert!(matches!(
        tank.step_forced(0.002, acceleration.each_ref().map(Vec::as_slice), |_| false),
        Err(Error::InvalidSettings)
    ));
    assert_eq!(tank.state().generation(), 0);
    let mut blocked = duct(free());
    blocked.periodic_axes[0] = false;
    assert!(matches!(
        build(&body, blocked, config()),
        Err(Error::InvalidSolidMotion)
    ));
    let mut conflict = duct(free());
    conflict.periodic_axes[1] = true;
    assert!(matches!(
        build(&body, conflict, config()),
        Err(Error::InvalidOpenFace { .. })
    ));
    let tolerance = TemporalTolerance {
        phase_m3: 1e-4,
        speed_m_s: 1e-4,
        force_n: 1e-4,
        torque_n_m: 1e-4,
    };
    assert!(matches!(
        AdaptiveCutCells::new(build(&body, duct(free()), config()).unwrap(), tolerance),
        Err(Error::UnsupportedAdaptiveModel)
    ));
}
