//! Finite rigid motion. Analytic box overlaps are independent of the
//! solver's clipped triangles and the pressure operator's apertures.
#[path = "voxel_moving_cut/bodies.rs"]
mod bodies;
#[path = "voxel_moving_cut/channel.rs"]
mod channel;
#[path = "voxel_moving_cut/clearance.rs"]
mod clearance;
#[path = "voxel_moving_cut/crossing.rs"]
mod crossing;
#[path = "voxel_moving_cut/edges.rs"]
mod edges;
#[path = "voxel_moving_cut/fill.rs"]
mod fill;
#[path = "voxel_moving_cut/jet.rs"]
mod jet;
#[path = "voxel_moving_cut/level.rs"]
mod level;
#[path = "voxel_moving_cut/notches.rs"]
mod notches;
#[cfg(not(target_arch = "wasm32"))]
#[path = "voxel_moving_cut/oblique.rs"]
mod oblique;
#[path = "voxel_moving_cut/pinhole.rs"]
mod pinhole;
#[path = "voxel_moving_cut/pipe_mouth.rs"]
mod pipe_mouth;
#[path = "voxel_moving_cut/piston.rs"]
mod piston;
#[path = "voxel_moving_cut/pockets.rs"]
mod pockets;
#[path = "voxel_moving_cut/shell.rs"]
mod shell;
#[path = "voxel_moving_cut/slanted.rs"]
mod slanted;
#[path = "voxel_moving_cut/sliver.rs"]
mod sliver;
#[path = "voxel_moving_cut/still.rs"]
mod still;
#[path = "voxel_moving_cut/tag.rs"]
mod tag;
#[path = "voxel_moving_cut/through.rs"]
mod through;
#[path = "voxel_moving_cut/turbulent.rs"]
mod turbulent;
#[path = "voxel_moving_cut/visibility.rs"]
mod visibility;
#[path = "voxel_moving_cut/vortex.rs"]
mod vortex;

use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MovingCutTank, OpenFace, PressureBackend, RigidWallVelocity,
        VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: f64 = 0.125;
const LIMIT: usize = 64 << 20;
const REST: RigidWallVelocity = RigidWallVelocity {
    pivot_m: [0.5; 3],
    translation_m_s: [0.; 3],
    angular_velocity_rad_s: [0.; 3],
};

fn grid() -> GridGeometry {
    GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap()
}

fn config() -> Config {
    Config {
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-14,
            divergence_limit: 1e-7,
            max_iterations: 2000,
        },
        gravity: [0.; 3],
        memory_limit: LIMIT,
    }
}

fn cut(lo: [f64; 3], hi: [f64; 3]) -> CutCellGeometry {
    CutCellGeometry::from_closed_mesh(&grid(), &box_mesh(lo, hi), LIMIT).unwrap()
}

fn box_mesh(lo: [f64; 3], hi: [f64; 3]) -> CollisionMesh {
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| H * if i & (1 << d) == 0 { lo[d] } else { hi[d] }))
        .collect();
    let triangles = vec![
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

fn setup(
    body: &CutCellGeometry,
    initial: &[f64],
    physics: Physics,
    settings: Config,
    backend: PressureBackend,
) -> MovingCutTank {
    let sim = Simulation::new_with_cut_cells(
        grid(),
        MaterialPair::water_air(),
        initial,
        settings,
        physics,
        backend,
        body,
    )
    .unwrap();
    MovingCutTank::new(sim).unwrap()
}

fn translation(d: usize, sign: f64, backend: PressureBackend) {
    // Initially occupies exactly two full planes and two half planes.
    // Cut the transverse directions at fractional positions too.
    let mut low = [2.25; 3];
    let mut high = [5.75; 3];
    low[d] = 2.5;
    high[d] = 5.5;
    let body = cut(low, high);
    let mut physics = Physics::default();
    let inflow = Inflow {
        liquid_fraction: 0.25,
        temperature_kelvin: 293.15,
    };
    let entry = usize::from(sign < 0.);
    physics.open_boundaries.0[d][entry] = Some(OpenFace::VelocityInlet {
        speed_m_s: 0.25,
        inflow,
    });
    physics.open_boundaries.0[d][1 - entry] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    });
    let mut tank = setup(&body, &[0.25; 512], physics, config(), backend);
    let mut wall = REST;
    wall.translation_m_s[d] = sign * 0.25;
    tank.initialize_velocity(wall, |a, _| if a == AXES[d] { sign * 0.25 } else { 0. })
        .unwrap();
    let mut born = 0;
    let mut died = 0;
    let mut implicit = 0;
    for k in 1..=5 {
        let dt = 0.125;
        let r = tank
            .step(dt, wall, |_| false)
            .unwrap_or_else(|e| panic!("axis {d}, x{sign}, step {k}: {e:?}"));
        wall.pivot_m[d] += dt * wall.translation_m_s[d];
        let t = r.transport;
        born += t.new_fluid_cells;
        died += t.new_dry_cells;
        implicit += t.implicit_cells;
        assert_eq!(r.generation, k);
        assert_eq!(r.time, k as f64 * dt);
        assert!(r.sweep_projection.actual_divergence_max < 1e-7);
        assert!(r.projection.actual_divergence_max < 1e-7);
        assert!(t.max_volume_error_m3 < 1e-13);
        assert!(t.dual_mass_error_kg < 1e-11);
        assert!(r.sweep_pressure_work_j.abs() < 1e-8);
        assert!(r.viscosity.dissipation.abs() < 1e-16);
        let volume = 1. - 3. * 3.5 * 3.5 * H.powi(3);
        for (phase, ratio) in [0.25, 0.75].into_iter().enumerate() {
            assert!(
                (t.phase_volumes[phase] - volume * ratio).abs() < 1e-12,
                "{d} {sign} {k} {phase}: {t:?} vs {}",
                volume * ratio
            );
            let exchanged = 0.25 * dt * ratio;
            assert!((t.open_exchange[d][entry].volume_in_m3[phase] - exchanged).abs() < 1e-12);
            assert!((t.open_exchange[d][1 - entry].volume_out_m3[phase] - exchanged).abs() < 1e-12);
            assert!(r.cumulative_phase_errors_m3[phase] < 1e-12);
        }
        let current = tank.state().cut_cell_geometry().unwrap();
        for (i, &v) in current.fluid_volumes().iter().enumerate() {
            let p = [i % 8, i / 8 % 8, i / 64];
            let blocked: f64 = (0..3)
                .map(|a| {
                    let shift = if d == a { sign * 0.25 * k as f64 } else { 0. };
                    let x = p[a] as f64;
                    ((x + 1.).min(high[a] + shift) - x.max(low[a] + shift)).max(0.)
                })
                .product();
            assert!((v - H.powi(3) * (1. - blocked)).abs() < 1e-14);
            let target = if blocked == 1. { 0. } else { 0.25 };
            assert_eq!(tank.state().liquid_fraction()[i], target);
        }
        for axis in AXES {
            for (&u, &area) in tank
                .state()
                .velocity(axis)
                .iter()
                .zip(current.open_areas(axis))
            {
                let expected = if area == 0. || axis != AXES[d] {
                    0.
                } else {
                    sign * 0.25
                };
                assert!((u - expected).abs() < 1e-9, "{u} vs {expected}");
            }
        }
    }
    assert_eq!((born, died), (4, 4));
    assert!(implicit >= born + died);
}

#[test]
fn moving_with_uniform_open_flow_preserves_both_phases_as_cells_appear_and_disappear() {
    for d in 0..3 {
        translation(d, 1., PressureBackend::Multigrid);
        translation(d, -1., PressureBackend::Cpu);
    }
}

#[test]
fn sharp_front_and_translating_solid_travel_together_without_a_diffuse_tail() {
    // The front passes through the four partially blocked edges of the
    // body. In the moving frame both the front and the body are at rest.
    let body = cut([2.25; 3], [5.25, 5.75, 5.75]);
    for reversed in [false, true] {
        let water = |f: f64| if reversed { 1. - f } else { f };
        let exact = |i: usize, shift: f64| water((3.25 + shift - (i % 8) as f64).clamp(0., 1.));
        let mut physics = Physics::default();
        let inflow = Inflow {
            liquid_fraction: water(1.),
            temperature_kelvin: 293.15,
        };
        physics.open_boundaries.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: 0.25,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.,
                inflow: Inflow {
                    liquid_fraction: water(0.),
                    ..inflow
                },
            }),
        ];
        let initial = (0..512).map(|i| exact(i, 0.)).collect::<Vec<_>>();
        let mut tank = setup(
            &body,
            &initial,
            physics,
            config(),
            PressureBackend::Multigrid,
        );
        let mut wall = REST;
        wall.translation_m_s[0] = 0.25;
        tank.initialize_velocity(wall, |a, _| if a == Axis::X { 0.25 } else { 0. })
            .unwrap();
        for k in 1..=6 {
            let r = tank.step(0.125, wall, |_| false).unwrap();
            wall.pivot_m[0] += 0.125 * 0.25;
            let s = tank.state();
            let v = s.cut_cell_geometry().unwrap().fluid_volumes();
            for (i, &f) in s.liquid_fraction().iter().enumerate() {
                let expected = if v[i] == 0. {
                    0.
                } else {
                    exact(i, 0.25 * k as f64)
                };
                assert!(
                    (f - expected).abs() < 1e-9,
                    "step {k} cell {i} has {f} instead of {expected}"
                );
            }
            assert!(r.cumulative_phase_errors_m3.iter().all(|&x| x < 1e-12));
            assert!(r.transport.dual_mass_error_kg < 1e-11);
        }
    }
}

#[test]
fn rapid_endpoint_flow_retries_without_publishing_the_pressure_or_time() {
    let body = cut([2.25; 3], [5.75; 3]);
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [20_000., 0.].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 293.15,
            },
        })
    });
    let mut tank = setup(&body, &[1.; 512], physics, config(), PressureBackend::Cpu);
    tank.initialize_velocity(REST, |_, _| 0.).unwrap();
    assert!(matches!(tank.step(0.125, REST, |_| false),
        Err(Error::Courant {actual, limit: 1.}) if actual > 1.));
    assert_eq!(tank.state().time(), 0.);
    assert_eq!(tank.state().generation(), 0);
    assert!(tank.last_report().is_none());
    assert!(tank.state().pressure().is_none());
    for a in AXES {
        assert!(tank.state().velocity(a).iter().all(|&x| x == 0.));
    }
    let r = tank.step(0.03125, REST, |_| false).unwrap();
    let speed = AXES
        .into_iter()
        .flat_map(|a| tank.state().velocity(a))
        .fold(0_f64, |m, u| m.max(u.abs()));
    assert_eq!(r.endpoint_courant, speed * r.dt / H);
    assert!(r.endpoint_courant > 0. && r.endpoint_courant <= 1.);
}

#[test]
fn pressure_difference_first_acts_when_time_advances() {
    let body = cut([2.25; 3], [5.75; 3]);
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [1., 0.].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 293.15,
            },
        })
    });
    let mut tank = setup(&body, &[1.; 512], physics, config(), PressureBackend::Cpu);
    tank.initialize_velocity(REST, |_, _| 0.).unwrap();
    for a in AXES {
        assert!(tank.state().velocity(a).iter().all(|&x| x == 0.));
    }
    tank.step(0.125, REST, |_| false).unwrap();
    assert!(tank.state().velocity(Axis::X).iter().any(|&x| x > 1e-5));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reentrant_bracket_advects_a_front_at_the_notch_between_two_pressure_ends() {
    use rheon::mesh_import::{MeshPlacement, import_mesh};
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let obj = import_mesh(&path, MeshPlacement::default()).unwrap();
    let mesh =
        CollisionMesh::new(obj.vertices, obj.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let h = 1. / 16.;
    let grid = GridGeometry::new([16; 3], [h; 3], [0.; 3]).unwrap();
    let bracket = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [1., 0.].map(|liquid_fraction| {
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction,
                temperature_kelvin: 293.15,
            },
        })
    });
    let f = (0..grid.cell_len())
        .map(|i| f64::from(i % 16 < 8))
        .collect::<Vec<_>>();
    let initial = 0.5 - (0.29 * 0.21 + 0.21 * 0.37) * 0.44;
    // Pressure faces switch which reservoir supplies incoming material.
    // Inside the notch the analytical solution is a translating plane.
    for sign in [-1., 1.] {
        let sim = Simulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::water_air(),
            &f,
            config(),
            physics,
            PressureBackend::Multigrid,
            &bracket,
        )
        .unwrap();
        let mut tank = MovingCutTank::new(sim).unwrap();
        let tagged = f
            .iter()
            .zip(bracket.fluid_volumes())
            .map(|(&a, &v)| if v == 0. { 0. } else { 1. - a })
            .collect::<Vec<_>>();
        tank.enable_gas_tag(&tagged, [[0., 1.], [0.; 2], [0.; 2]])
            .unwrap();
        let speed = sign * 0.125;
        let mut wall = REST;
        wall.translation_m_s[0] = speed;
        tank.initialize_velocity(wall, |a, _| if a == Axis::X { speed } else { 0. })
            .unwrap();
        for step in 1..=8 {
            let r = tank
                .step(0.125, wall, |_| false)
                .unwrap_or_else(|e| panic!("sign {sign}, step {step}: {e:?}"));
            let shift = speed * r.time;
            wall.pivot_m[0] = 0.5 + shift;
            let s = tank.state();
            let cut = s.cut_cell_geometry().unwrap();
            let water = r.transport.phase_volumes[0];
            assert!(
                (water - initial - shift).abs() < 1e-11,
                "{water} vs {}",
                initial + shift
            );
            let entry = usize::from(sign < 0.);
            let exchange = r.transport.open_exchange[0];
            let label = tank.gas_tag_report().unwrap();
            assert!((label.volume_m3 - r.transport.phase_volumes[1]).abs() < 1e-11);
            assert!((label.volume_in_m3[0][entry] - exchange[entry].volume_in_m3[1]).abs() < 1e-12);
            assert!(
                (label.volume_out_m3[0][1 - entry] - exchange[1 - entry].volume_out_m3[1]).abs()
                    < 1e-12
            );
            assert!(label.balance_error_m3 <= label.budget_m3);
            for phase in 0..2 {
                let expected = if phase == entry { h * 0.25 } else { 0. };
                assert!((exchange[entry].volume_in_m3[phase] - expected).abs() < 1e-11);
                assert!((exchange[1 - entry].volume_out_m3[1 - phase] - expected).abs() < 1e-11);
            }
            let mut err = 0.;
            for (i, (&alpha, &v)) in s
                .liquid_fraction()
                .iter()
                .zip(cut.fluid_volumes())
                .enumerate()
            {
                let expected = ((0.5 + shift) / h - (i % 16) as f64).clamp(0., 1.);
                err += v * (alpha - expected).abs();
            }
            assert!(
                err < 1e-10,
                "sign {sign} step {step}: integrated error {err}"
            );
        }
    }
}

fn rotating() -> MovingCutTank {
    let body = cut([2.375, 2.25, 2.875], [5.625, 5.75, 5.125]);
    let f: Vec<_> = (0..512).map(|i| f64::from(i / 8 % 8 < 4)).collect();
    setup(
        &body,
        &f,
        Physics::default(),
        config(),
        PressureBackend::Multigrid,
    )
}

// The extended velocity (fluid plus rotating solid) must have zero
// net flux through each voxel. Integrate the rigid part independently
// by intersecting the grid face with four rotating half-planes.
fn rigid_flux(d: usize, p: [usize; 3], angle: f64) -> f64 {
    if d == 1 {
        return 0.;
    }
    let y = p[1] as f64;
    let height = ((y + 1.).min(5.75) - y.max(2.25)).max(0.);
    let fixed = p[d] as f64 - 4.;
    let mut lo = p[2 - d] as f64 - 4.;
    let mut hi = lo + 1.;
    let (sin, cos) = angle.sin_cos();
    for (x, z, half) in [(cos, -sin, 1.625), (sin, cos, 1.125)] {
        let (a, b) = if d == 0 { (x, z) } else { (z, x) };
        let mid = -a * fixed / b;
        let width = half / b.abs();
        lo = lo.max(mid - width);
        hi = hi.min(mid + width);
    }
    let sign = if d == 0 { 1. } else { -1. };
    sign * H.powi(3) * height * (hi - lo).max(0.) * 0.5 * (hi + lo)
}

fn check_rigid_divergence(tank: &MovingCutTank, angle: f64) {
    let s = tank.state();
    let cut = s.cut_cell_geometry().unwrap();
    let mut signal = 0f64;
    for i in 0..512 {
        let p = [i % 8, i / 8 % 8, i / 64];
        let mut volume_rate = 0.;
        let mut displacement = 0.;
        for (d, a) in AXES.into_iter().enumerate() {
            for side in [0, 1] {
                let mut q = p;
                q[d] += side;
                let face = s.geometry().face_index(a, q).unwrap();
                let sign = if side == 0 { -1. } else { 1. };
                let area = cut.open_areas(a)[face];
                volume_rate += sign * area * s.velocity(a)[face];
                displacement += sign * rigid_flux(d, q, angle);
            }
        }
        signal = signal.max(displacement.abs());
        assert!(
            (volume_rate + displacement).abs() < 1e-7 * H.powi(3),
            "cell {p:?}, angle {angle}, flow {volume_rate}, solid {displacement}"
        );
    }
    assert!(signal > 0.1 * H.powi(3));
}

#[test]
fn rotating_blade_in_a_closed_tank_conserves_both_inventory_and_pose() {
    let mut tank = rotating();
    let mut wall = REST;
    wall.angular_velocity_rad_s[1] = 1.;
    let dt = 0.02;
    let solid = 3.25 * 3.5 * 2.25 * H.powi(3);
    let stock = 0.5 * (1. - solid);
    let mut changes = 0;
    for k in 1..=36 {
        let r = tank
            .step(dt, wall, |_| false)
            .unwrap_or_else(|e| panic!("step {k}: {e:?}"));
        let s = tank.state();
        let body = s.cut_cell_geometry().unwrap();
        let angle = k as f64 * dt;
        let [x, y, z] = body.source_mesh().vertices()[0];
        assert!((x - 0.5 + H * (1.625 * angle.cos() + 1.125 * angle.sin())).abs() < 1e-13);
        assert!((z - 0.5 + H * (1.125 * angle.cos() - 1.625 * angle.sin())).abs() < 1e-13);
        assert!((y - 2.25 * H).abs() < 1e-14);
        assert!((body.solid_volume_m3() - solid).abs() < 1e-13);
        changes += r.transport.new_fluid_cells + r.transport.new_dry_cells;
        check_rigid_divergence(&tank, angle);
        assert!(r.sweep_projection.actual_divergence_max < 1e-7);
        assert!(r.projection.actual_divergence_max < 1e-7);
        assert!(r.transport.max_volume_error_m3 < 1e-13);
        assert!(s.liquid_fraction().iter().all(|x| (0.0..=1.).contains(x)));
        for v in r.transport.phase_volumes {
            assert!((v - stock).abs() < 1e-12, "{v} vs {stock}");
        }
        for a in AXES {
            for (&u, &area) in s.velocity(a).iter().zip(body.open_areas(a)) {
                assert!(u.is_finite());
                if area == 0. {
                    assert_eq!(u, 0.);
                }
            }
        }
    }
    assert!(changes > 0);
}

#[test]
fn failure_after_remeshing_cannot_publish_a_partial_step() {
    let mut tank = rotating();
    let mut control = rotating();
    let label = tank
        .state()
        .cut_cell_geometry()
        .unwrap()
        .fluid_volumes()
        .iter()
        .zip(tank.state().liquid_fraction())
        .enumerate()
        .map(|(i, (&v, &f))| if v > 0. && i % 8 < 4 { 1. - f } else { 0. })
        .collect::<Vec<_>>();
    let used = tank.allocated_bytes();
    let extra = MovingCutTank::gas_tag_payload(tank.state()).unwrap();
    tank.enable_gas_tag(&label, [[0.; 2]; 3]).unwrap();
    assert_eq!(tank.allocated_bytes(), used + extra);
    let mut wall = REST;
    wall.angular_velocity_rad_s[1] = 1.;
    for t in [&mut tank, &mut control] {
        t.step(0.02, wall, |_| false).unwrap();
    }
    let original = tank.state().cut_cell_geometry().unwrap().clone();
    let before = tank.tagged_gas_fraction().unwrap().to_vec();
    let previous = tank.gas_tag_report();
    let old_charge = tank.allocated_bytes();
    for abort in [
        Stage::Transport,
        Stage::Gravity,
        Stage::Projection,
        Stage::BeforeCommit,
    ] {
        assert!(matches!(
            tank.step(0.01, wall, |s| s == abort),
            Err(Error::Cancelled)
        ));
        assert_eq!(tank.state().cut_cell_geometry().unwrap(), &original);
        assert_eq!(
            tank.state().liquid_fraction(),
            control.state().liquid_fraction()
        );
        assert_eq!(tank.state().pressure(), control.state().pressure());
        assert_eq!(tank.state().generation(), 1);
        assert_eq!(tank.allocated_bytes(), old_charge);
        assert_eq!(tank.last_report().unwrap().time, 0.02);
        assert_eq!(tank.tagged_gas_fraction().unwrap(), before);
        assert_eq!(tank.gas_tag_report(), previous);
    }
    assert!(matches!(
        tank.step(10., wall, |_| false),
        Err(Error::Courant { .. })
    ));
    for t in [&mut tank, &mut control] {
        t.step(0.02, wall, |_| false).unwrap();
    }
    assert_eq!(
        tank.state().cut_cell_geometry(),
        control.state().cut_cell_geometry()
    );
    assert_eq!(
        tank.state().liquid_fraction(),
        control.state().liquid_fraction()
    );
    for a in AXES {
        assert_eq!(tank.state().velocity(a), control.state().velocity(a));
    }
}

#[test]
fn two_labels_partition_the_gas_during_birth_and_death_of_cut_cells() {
    let mut low = rotating();
    let mut high = rotating();
    let mut wall = REST;
    wall.angular_velocity_rad_s[1] = 1.;
    let mut stocks = [0.; 2];
    for (k, tank) in [&mut low, &mut high].into_iter().enumerate() {
        let body = tank.state().cut_cell_geometry().unwrap();
        let initial = body
            .fluid_volumes()
            .iter()
            .zip(tank.state().liquid_fraction())
            .enumerate()
            .map(|(i, (&v, &f))| if v > 0. && i % 8 / 4 == k { 1. - f } else { 0. })
            .collect::<Vec<_>>();
        stocks[k] = body
            .fluid_volumes()
            .iter()
            .zip(&initial)
            .map(|(v, a)| v * a)
            .sum();
        tank.enable_gas_tag(&initial, [[0.; 2]; 3]).unwrap();
    }
    let mut births = 0;
    let mut deaths = 0;
    for step in 0..20 {
        if step == 10 {
            wall.angular_velocity_rad_s[1] = -1.;
        }
        for (k, tank) in [&mut low, &mut high].into_iter().enumerate() {
            let r = tank.step(0.02, wall, |_| false).unwrap();
            let label = tank.gas_tag_report().unwrap();
            assert!((label.volume_m3 - stocks[k]).abs() < 1e-12);
            assert!(label.balance_error_m3 <= label.budget_m3);
            births += r.transport.new_fluid_cells;
            deaths += r.transport.new_dry_cells;
        }
        assert_eq!(
            low.state().liquid_fraction(),
            high.state().liquid_fraction()
        );
        assert_eq!(low.state().pressure(), high.state().pressure());
        let body = low.state().cut_cell_geometry().unwrap();
        for (i, (&a, &b)) in low
            .tagged_gas_fraction()
            .unwrap()
            .iter()
            .zip(high.tagged_gas_fraction().unwrap())
            .enumerate()
        {
            let gas = if body.fluid_volumes()[i] > 0. {
                1. - low.state().liquid_fraction()[i]
            } else {
                0.
            };
            assert!(a >= 0. && b >= 0. && a <= gas && b <= gas);
            assert!(
                (a + b - gas).abs() < 1e-11,
                "step {step} cell {i}: {a}+{b} vs {gas}"
            );
        }
    }
    assert!(births > 0 && deaths > 0);
}
