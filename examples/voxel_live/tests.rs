use super::*;

fn recipe(args: &str) -> Run {
    let args = args
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let (scene, grid, density, swing) = Scene::parse(&args).unwrap();
    Run::new(scene, grid, density, swing).unwrap()
}

#[test]
fn reject_commands_and_inconsistent_worker_recipes() {
    assert!(!command(&mut &b""[..]).unwrap());
    assert!(command(&mut &b"step\n"[..]).unwrap());
    assert!(command(&mut &b"step"[..]).is_err());
    assert!(command(&mut &b"start\n"[..]).is_err());
    for invalid in [
        "dam3d-block 24 12 8 20 90 extra",
        "dam3d-block 256 256 256 20 90",
        "dam3d-block 4294967296 12 8 20 90",
        "grid3d-paddle 24 9 24 30 29",
        "grid3d-paddle 24 9 24 24 90",
        "grid3d-spill-return 24 6 9 24 90",
        "paddle 24 9 24 30 90",
    ] {
        let args = invalid
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(Scene::parse(&args).is_none(), "{invalid}");
    }
}

#[test]
fn dam_mask_and_water_are_independent_of_rendering() {
    let mut run = recipe("dam3d-block 24 12 8 20 90");
    let mut buf = Vec::new();
    emit(&run, &mut buf).unwrap();
    assert_eq!(buf.last(), Some(&b'\n'));
    let first: Value = serde_json::from_slice(&buf).unwrap();
    assert_eq!(first["model"]["engine"], "rheon");
    assert_eq!(first["model"]["grid"], json!([24, 12, 8]));
    let view = first["frame"]["alpha"].as_array().unwrap();
    assert_eq!(view.iter().filter(|v| **v == -1.).count(), 36);
    assert!(
        run.state()
            .liquid_fraction()
            .iter()
            .all(|f| *f == 0. || *f == 1.)
    );
    assert!((run.water() - 0.036).abs() < 1e-12);
    run.advance().unwrap();
    let end = run.sample().unwrap();
    assert!(end["model"].is_null());
    assert_eq!(end["diagnostics"]["wall_error_m_s"], 0.);
    assert!((run.water() - 0.036).abs() < 1e-12);
    assert!(
        end["diagnostics"]["max_spanwise_speed_m_s"]
            .as_f64()
            .unwrap()
            > 1e-4
    );
}

#[test]
fn live_paddle_uses_a_cut_solid_and_reports_only_available_water() {
    for n in [24, 48] {
        let mut run = recipe(&format!(
            "grid3d-paddle {n} {} {n} {} 90",
            3 * n / 8,
            5 * n / 4
        ));
        let start = run.sample().unwrap();
        assert_eq!(start["model"]["solver"], "Rheon · solid blade PLIC");
        assert_eq!(start["model"]["scenario"], "grid3d-paddle");
        let geometry = run.state().cut_cell_geometry().unwrap();
        assert!((geometry.solid_volume_m3() - 0.0014).abs() < 1e-14);
        let initial = geometry.solid_centroid_m();
        assert!((run.water() - 0.06005).abs() < 1e-12);
        assert!(
            start["frame"]["alpha"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == -1.)
        );
        if !cfg!(debug_assertions) || n == 24 {
            run.advance().unwrap();
            let moved = run.state().cut_cell_geometry().unwrap().solid_centroid_m();
            assert!(moved[2] > initial[2]);
            let frame = run.sample().unwrap();
            assert!(frame["model"].is_null());
            let d = &frame["diagnostics"];
            assert!((d["water_m3"].as_f64().unwrap() - 0.06005).abs() < 1e-12);
            assert!(d["volume_error_m3"].as_f64().unwrap() < 1e-12);
            assert!(d["max_divergence_s_inv"].as_f64().unwrap() <= 1e-7);
        }
    }
}

#[test]
#[ignore = "one complete live cycle with a resolved solid, run in release"]
fn the_solid_paddle_preserves_inventory_through_a_full_return() {
    let mut run = recipe("grid3d-paddle 24 9 24 30 90");
    for i in 1..=60 {
        run.advance().unwrap();
        assert!((run.state().time() - i as f64 / 60.).abs() < 1e-12);
        assert!((run.water() - 0.06005).abs() < 1e-12);
        let frame = run.sample().unwrap();
        let f = frame["frame"]["alpha"].as_array().unwrap();
        assert!(f.iter().filter(|x| x.as_f64().unwrap() >= 0.99).count() > 800);
        assert!(
            f.iter()
                .filter(|x| (0.0..=0.01).contains(&x.as_f64().unwrap()))
                .count()
                > 2600
        );
    }
}

#[test]
fn the_forced_paddle_drives_a_transverse_velocity_before_the_render_mask_moves() {
    let mut run = recipe("grid3d-paddle-forced 24 9 24 30 90");
    let start = run.sample().unwrap();
    run.advance().unwrap();
    let end = run.sample().unwrap();
    assert!((run.water() - 0.0608).abs() < 1e-12);
    assert!(
        run.state()
            .velocity(rheon::Axis::Z)
            .iter()
            .any(|v| v.abs() > 0.01)
    );
    let mask = |s: &Value| {
        s["frame"]["alpha"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| *v == -1.)
            .collect::<Vec<_>>()
    };
    assert_eq!(mask(&start), mask(&end));
    assert_ne!(start["frame"]["alpha"], end["frame"]["alpha"]);
}

// Exercise real multi-second worker histories in release builds. Integrated
// litres alone also pass for a tank of numerically homogenized water and air.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "run the live tank regressions with --release"
)]
fn the_dam_front_remains_concentrated_after_passing_the_block() {
    let mut run = recipe("dam3d-block 24 12 8 20 90");
    assert_eq!(run.model()["solver"], "Rheon · Water/Air PLIC");
    for frame in 1..=60 {
        run.advance().unwrap();
        assert!((run.water() - 0.036).abs() < 1e-12);
        assert_eq!(run.wall_error(), 0.);
        if frame >= 30 {
            let f = run.state().liquid_fraction();
            let beyond = f
                .iter()
                .enumerate()
                .filter(|(i, a)| i % 24 >= 15 && **a >= 0.5)
                .map(|(_, &a)| a)
                .sum::<f64>()
                * run.state().geometry().cell_volume();
            assert!(
                beyond > 0.001,
                "frame {frame} has only {beyond} m³ downstream in half-full cells"
            );
            assert!(f.iter().filter(|&&a| a <= 0.01).count() > 1500);
        }
    }
    assert!((run.state().time() - 1.).abs() < 1e-12);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "run the live tank regressions with --release"
)]
fn the_forced_paddle_retains_distinct_liquid_and_gas_after_two_cycles() {
    let mut run = recipe("grid3d-paddle-forced 24 9 24 30 90");
    assert_eq!(run.model()["solver"], "Rheon · forced blade PLIC");
    for _ in 0..120 {
        run.advance().unwrap();
        assert!((run.water() - 0.0608).abs() < 1e-12);
        let f = run.state().liquid_fraction();
        assert!(f.iter().filter(|&&a| a >= 0.99).count() > 1000);
        assert!(f.iter().filter(|&&a| a <= 0.01).count() > 2800);
    }
    assert!((run.state().time() - 2.).abs() < 1e-12);
}

#[test]
#[ignore = "large live grids, run with --release"]
fn dam_release_accelerates_the_interior_on_every_live_grid() {
    for n in [72, 96, 144] {
        for scene in ["block", "empty"] {
            let mut run = recipe(&format!(
                "dam3d-{scene} {n} {} {} {} 90",
                n / 2,
                n / 3,
                n * 5 / 6
            ));
            run.advance().unwrap();
            let state = run.state();
            let grid = state.geometry();
            // Average Y faces bracketing the initial column center in X and Z.
            let [x, y, z] = [n / 8, n / 8, n / 6];
            let face = |i, k| {
                state.velocity(rheon::Axis::Y)[grid.face_index(rheon::Axis::Y, [i, y, k]).unwrap()]
            };
            let ay = (face(x - 1, z - 1) + face(x - 1, z) + face(x, z - 1) + face(x, z))
                / (4. * state.time());
            eprintln!(
                "{scene} {n} {} center ay={ay:.7} m/s²",
                run.pressure_label()
            );
            assert!((ay + 9.81 / 2.).abs() < 0.05);
            assert!(run.divergence < 1e-7);
        }
    }
}

#[test]
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[ignore = "requires CUDA hardware"]
fn cuda_pressure_preserves_the_dam_release_and_empty_tank_symmetry() {
    use rheon::voxel_material::PressureBackend;
    let diff = |a: &[f64], b: &[f64]| {
        a.iter()
            .zip(b)
            .map(|(i, j)| (i - j).abs())
            .fold(0., f64::max)
    };
    for block in [false, true] {
        let scene = Scene::Dam { block };
        let run = |backend| {
            Run::with_backend(
                scene,
                rheon::GridGeometry::at_cell_density([24, 12, 8], 20, [0.; 3]).unwrap(),
                20,
                std::f64::consts::FRAC_PI_2,
                backend,
            )
            .unwrap()
        };
        let mut host = run(PressureBackend::Multigrid);
        let mut device = run(PressureBackend::CudaMultigrid);
        assert!(device.pressure_label().starts_with("CUDA"));
        for i in 1..=12 {
            host.advance().unwrap();
            device.advance().unwrap();
            assert!((device.water() - 0.036).abs() < 1e-12);
            assert!(device.divergence < 1e-7);
            assert_eq!(device.wall_error(), 0.);
            let (a, b) = (host.state(), device.state());
            assert_eq!(a.time(), b.time());
            assert!(diff(a.liquid_fraction(), b.liquid_fraction()) < 1e-7);
            for axis in AXES {
                let delta = diff(a.velocity(axis), b.velocity(axis));
                assert!(delta < 1e-6, "frame {i} on {axis:?} differs by {delta} m/s");
            }
            if !block {
                assert!(b.velocity(rheon::Axis::Z).iter().all(|&u| u == 0.));
            }
        }
    }
}
