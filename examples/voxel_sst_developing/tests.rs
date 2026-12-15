use super::*;

const INPUT: &str = "ny,height,re_l,j,u,v_high,k,omega
4,0.04,500000,0,0.5,0.001,0.003,150
4,0.04,500000,1,0.75,0.002,0.002,75
4,0.04,500000,2,0.9,0.003,0.001,30
4,0.04,500000,3,1,0.004,0.0001,5
";

fn case(mode: &str) -> Case {
    Case {
        profile: Profile::read(INPUT.as_bytes()).unwrap(),
        out: PathBuf::new(),
        nx: 5,
        length: 1.25,
        limit: 0.0001,
        samples: 1,
        mode: mode.to_owned(),
        k_scale: 1.,
        omega_scale: 1.,
    }
}

#[test]
fn rejects_missing_corrupted_or_reordered_layers() {
    for bad in [
        INPUT.lines().take(4).collect::<Vec<_>>().join("\n"),
        INPUT.replace("v_high", "v"),
        INPUT.replace(",1,0.75,", ",2,0.75,"),
        INPUT.replacen("0.04", "0.08", 1),
        INPUT.replace("0.5,", "NaN,"),
        INPUT.replace("0.002,", "inf,"),
        INPUT.replace(",0.003,150", ",-0.003,150"),
        INPUT.replace(",150", ",0"),
        INPUT.replace(",150", ",150,"),
    ] {
        assert!(Profile::read(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn incoming_traces_and_startup_can_vary_independently() {
    for mode in ["profile", "flat", "flush", "normal"] {
        let case = case(mode);
        let layer = &case.profile.layers[1];
        let dns = SstInflow {
            k: 0.002,
            omega: 75.,
        };
        assert_eq!(
            case.initial(layer),
            if mode == "flush" { UNIFORM } else { dns }
        );
        assert_eq!(
            case.incoming(layer),
            if mode == "flat" { UNIFORM } else { dns }
        );
        assert_eq!(
            case.transverse(layer),
            if mode == "normal" { 0. } else { 0.002 }
        );
    }
}

#[test]
fn scaled_incoming_flux_uses_layer_velocity_and_actual_box_length() {
    let mut case = case("profile");
    case.k_scale = 2.;
    case.omega_scale = 0.5;
    let mut flow = case.flow().unwrap();
    let grid = flow.state().geometry();
    let (k, omega) = flow.fields();
    for i in 0..case.nx {
        for (j, row) in case.profile.layers.iter().enumerate() {
            for z in 0..common::NZ {
                let p = [i, j, z];
                let c = grid.cell_index(p).unwrap();
                assert_eq!((k[c], omega[c]), (row.turbulence.k, row.turbulence.omega));
                let face = grid.face_index(Axis::X, p).unwrap();
                assert_eq!(flow.state().velocity(Axis::X)[face], row.u);
            }
        }
    }
    let (step, _) = flow.step_with_open_momentum(case.limit, |_| false).unwrap();
    let r = flow.report().unwrap();
    let rate = step.dt / (4. * case.length);
    let k = rate * 2. * (0.5 * 0.003 + 0.75 * 0.002 + 0.9 * 0.001 + 0.0001);
    let omega = rate * 0.5 * (0.5 * 150. + 0.75 * 75. + 0.9 * 30. + 5.);
    let backflow = [0, 1]
        .map(|d| step.transport.open_exchange[d][1].volume_in_m3[1])
        .into_iter()
        .sum::<f64>()
        / (case.length * case.profile.height * 0.04);
    for (actual, expected) in [
        (r.k.inflow, k + OUTSIDE.k * backflow),
        (r.omega.inflow, omega + OUTSIDE.omega * backflow),
    ] {
        assert!((actual - expected).abs() < expected * 1e-12);
    }
}

#[test]
fn rejects_oversized_grid_and_unrepresentable_inlet() {
    let mut study = case("profile");
    study.nx = MAX_VOXEL_AXIS_CELLS + 1;
    assert!(study.flow().is_err());
    study.nx = 5;
    study.omega_scale = f64::MAX;
    assert!(study.flow().is_err());
    study.omega_scale = 1.;
    study.k_scale = f64::MIN_POSITIVE;
    assert!(study.flow().is_err());
}
