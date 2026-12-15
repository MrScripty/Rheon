use super::*;
use rheon::voxel_material::CutWallLoad;

fn case(args: &str) -> Result<Case> {
    Case::parse(args.split_whitespace().map(String::from))
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "actual {a}, expected {b}");
}

#[test]
fn shape_and_shift_validate_before_construction() {
    for arg in ["nan", "inf", "-0.1e100", "8", "-3"] {
        let err = case(&format!("cpu-mg 8 64 donor diamond {arg}"))
            .err()
            .unwrap();
        assert_eq!(
            err.to_string(),
            "expected finite shift leaving two cells at each opening"
        );
    }
    let err = case("cpu-mg 8 64 donor circle").err().unwrap();
    assert_eq!(err.to_string(), "expected square or diamond");
    assert!(case("cuda-mg 128 65536 centered square -0.125").is_ok());
}

#[test]
fn diamond_tip_intersection_straddles_first_two_bins() {
    let c = case("cpu-mg 8 64 donor diamond").unwrap();
    let cut = c.geometry().unwrap();
    let mapping = bands::Bands::new(&c, &cut).unwrap();
    // Set unit pressure only between the left tip and x = 5/8. Both
    // faces push downstream. The corner patch crosses the first bin edge.
    let loads: Vec<_> = cut
        .walls()
        .iter()
        .map(|wall| CutWallLoad {
            pressure_pa: f64::from(wall.centroid_m[0] < 0.625),
            ..Default::default()
        })
        .collect();
    let bins = mapping.forces(&loads).unwrap();
    let radius = 2_f64.sqrt() / 8.;
    close(bins[0][0], radius / 2.);
    close(bins[1][0], 2. * (radius - 0.125) - radius / 2.);
    for [p, _] in &bins[2..] {
        close(*p, 0.);
    }
    assert!(mapping.min_wet_fraction > 0. && mapping.min_wet_fraction < 1.);
}

#[test]
fn square_sides_fold_in_opposite_directions_and_split_shifted_shear() {
    let c = case("cpu-mg 16 64 donor square 0.25").unwrap();
    let cut = c.geometry().unwrap();
    let mapping = bands::Bands::new(&c, &cut).unwrap();
    let loads: Vec<_> = cut
        .walls()
        .iter()
        .map(|wall| {
            let [x, y, _] = wall.centroid_m;
            CutWallLoad {
                pressure_pa: if (y - 0.5).abs() < 0.0625 { 1. } else { 2. },
                shear_pa: [
                    f64::from(x > 0.6875 && x < 0.75 && wall.area_vector_m2[0] == 0.),
                    0.,
                    0.,
                ],
                ..Default::default()
            }
        })
        .collect();
    let bins = mapping.forces(&loads).unwrap();
    for ([p, s], expected) in bins.iter().zip([0.125, 0.25, -0.25, -0.125]) {
        close(*p, expected);
        close(*s, 0.);
    }
    // The shift puts one quarter of the loaded cell in bin 4 on each side.
    close(bins[4][1], 2. * 0.25 / 16.);
    close(bins[5][1], 2. * 0.75 / 16.);
    for [_, s] in &bins[6..] {
        close(*s, 0.);
    }
    close(mapping.min_wet_fraction, 0.25);
}

fn history(args: &str) -> Vec<Vec<String>> {
    let result = case(args).unwrap().history().unwrap();
    let text = String::from_utf8(result).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next().unwrap().split(',').count(), 47);
    lines
        .map(|line| line.split(',').map(str::to_owned).collect())
        .collect()
}

#[test]
fn wall_options_are_exclusive_and_corner_includes_triangles() {
    let flags = ["--aperture", "--corner", "--wedge"];
    for first in flags {
        for second in flags {
            assert!(case(&format!("{first} {second} cpu-mg 8 16 centered diamond")).is_err());
        }
    }
    for (flag, suffix) in [
        ("", ""),
        ("--aperture", "-aperture"),
        ("--corner", "-corner"),
        ("--wedge", "-wedge"),
    ] {
        let args = format!("{flag} cpu-mg 8 16 centered diamond");
        let c = case(&args).unwrap();
        let sim = c.simulation(&c.geometry().unwrap()).unwrap();
        assert_eq!(sim.state().uses_prism_aperture_traction(), !flag.is_empty());
        assert_eq!(
            sim.state().uses_prism_corner_traction(),
            matches!(flag, "--corner" | "--wedge")
        );
        assert_eq!(sim.state().uses_prism_wedge_traction(), flag == "--wedge");
        let rows = history(&args);
        let scheme = format!("centered{suffix}");
        assert!(rows.iter().all(|row| row[3] == scheme));
    }
    let rows = history("--corner cpu-mg 8 16 donor diamond");
    assert!(rows.iter().all(|row| row[3] == "donor-corner"));
    let rows = history("--wedge cpu-mg 8 16 donor diamond");
    assert!(rows.iter().all(|row| row[3] == "donor-wedge"));
}

#[test]
fn wedge_sampling_reaches_both_slopes_only_when_tips_are_inside_cells() {
    use rheon::voxel_material::CutWallStencil;
    for (n, shift) in [
        (32, 0.),
        (32, 0.25),
        (32, -0.25),
        (48, 0.),
        (48, 0.25),
        (48, -0.25),
        (64, 0.),
        (64, 0.25),
        (64, -0.25),
        (128, 0.0625),
    ] {
        let c = case(&format!("--wedge cpu-mg {n} 1024 centered diamond {shift}")).unwrap();
        let cut = c.geometry().unwrap();
        let sim = c.simulation(&cut).unwrap();
        let mut active = std::collections::BTreeMap::new();
        for patch in sim.state().cut_wall_units() {
            let u = patch.unwrap();
            if let CutWallStencil::PrismWedge {
                transverse_distance_m,
                high_weights,
            } = u.stencil
            {
                assert!(transverse_distance_m > 0.);
                assert!(high_weights.iter().all(|w| (0.0..=1.0).contains(w)));
                let pair = active.entry(u.wall.cell).or_insert((u.stencil, 0));
                assert_eq!(pair.0, u.stencil);
                pair.1 += 1;
            }
        }
        // Both Y tips, with one pair per span layer. The X tips always
        // land on a grid line, and with zero shift the Y tips do too.
        assert_eq!(
            active.len(),
            if shift == 0. { 0 } else { 8 },
            "N={n}, shift={shift}"
        );
        assert!(active.values().all(|(_, count)| *count == 2));
    }
}

#[test]
fn optional_output_paths_precede_wall_options_and_cannot_collide() {
    let parse = |args: &str| {
        let mut it = args.split_whitespace().map(String::from).peekable();
        let paths = outputs(&mut it)?;
        Case::parse(it)?;
        Ok::<_, Box<dyn Error>>(paths)
    };
    let ok = "cpu-mg 8 16 centered diamond";
    for flags in [
        "--fields --work work.csv",
        "--fields same.csv --work ./same.csv",
        "--fields Cargo.toml",
        "--work",
        "--work work.csv --work repeat.csv",
        "--work work.csv --fields fields.csv",
        "--corner --work work.csv",
    ] {
        assert!(parse(&format!("{flags} {ok}")).is_err());
    }
    let paths = parse(&format!("--fields mesh.csv --work work.csv --wedge {ok}")).unwrap();
    assert!(paths[0].as_ref().unwrap().ends_with("mesh.csv"));
    assert!(paths[1].as_ref().unwrap().ends_with("work.csv"));
    let only = parse(&format!("--work work.csv {ok}")).unwrap();
    assert_eq!(only[0], None);
    assert_eq!(only[1], paths[1]);
}

#[test]
fn wall_work_means_reproduce_each_layer_of_the_accepted_stages() {
    let c = case("--wedge cpu-mg 8 32 centered diamond 0.125").unwrap();
    let cut = c.geometry().unwrap();
    let mut fields = fields::Means::new(&c);
    let mut work = work::Means::default();
    assert!(work.csv(&c).is_err());
    let h = c.run(Some(&mut fields), Some(&mut work)).unwrap();
    assert_eq!(h, c.history().unwrap());
    assert!(fields.csv(&c).is_ok());
    let mut sim = c.simulation(&cut).unwrap();
    let dt = 0.125 / c.steps as f64;
    let samples: Vec<_> = (0..c.steps)
        .map(|_| sim.step_with_open_wall_work(dt, |_| false).unwrap().2)
        .collect();
    let text = String::from_utf8(work.csv(&c).unwrap()).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        concat!(
            "shape,n,shift_x_cells,steps,scheme,patch,i,j,k,x_m,y_m,z_m,sx_m2,sy_m2,sz_m2,",
            "ramp_pa,ramp_tx_pa,ramp_ty_pa,ramp_tz_pa,ramp_w,",
            "hold_pa,hold_tx_pa,hold_ty_pa,hold_tz_pa,hold_w"
        )
    );
    let mut total = [0.; 2];
    for (index, wall) in cut.walls().iter().enumerate() {
        let row: Vec<_> = lines.next().unwrap().split(',').collect();
        assert_eq!(row.len(), 25);
        assert_eq!(&row[..5], ["diamond", "8", "0.125", "32", "centered-wedge"]);
        let integer = |k: usize| row[k].parse::<usize>().unwrap();
        assert_eq!(integer(5), index);
        assert_eq!(
            cut.geometry()
                .cell_index([integer(6), integer(7), integer(8)]),
            Some(wall.cell)
        );
        let value = |k: usize| row[k].parse::<f64>().unwrap();
        for d in 0..3 {
            close(value(9 + d), wall.centroid_m[d]);
            close(value(12 + d), wall.area_vector_m2[d]);
        }
        for (window, block) in samples.chunks_exact(c.steps / 2).enumerate() {
            let mean = |term: fn(&rheon::voxel_material::CutWallWork, usize) -> f64| {
                block.iter().map(|s| term(s, index)).sum::<f64>() / block.len() as f64
            };
            let start = 15 + 5 * window;
            close(value(start), mean(|s, i| s.loads[i].pressure_pa));
            for d in 0..3 {
                let stress = block
                    .iter()
                    .map(|s| s.loads[index].shear_pa[d])
                    .sum::<f64>()
                    / block.len() as f64;
                close(value(start + 1 + d), stress);
            }
            close(value(start + 4), mean(|s, i| s.shear_dissipation_w[i]));
            assert!(value(start + 4) >= 0.);
            total[window] += value(start + 4);
        }
    }
    assert!(lines.next().is_none());
    assert!(total.iter().all(|&w| w > 0.));
}

#[test]
fn partial_voxel_histories_recover_each_force_from_eight_pairs() {
    for args in [
        "cpu-mg 8 16 donor square 0.25",
        "cpu-mg 8 16 centered diamond",
    ] {
        let data = history(args);
        assert_eq!(data.len(), 16);
        for (i, row) in data.iter().enumerate() {
            assert_eq!(row.len(), 47);
            let value = |j: usize| row[j].parse::<f64>().unwrap();
            close(value(6), (i + 1) as f64 / 128.);
            assert!(value(30) > 0. && value(30) < 1.);
            for j in 0..2 {
                close(value(8 + j), (0..8).map(|k| value(31 + 2 * k + j)).sum());
            }
        }
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires CUDA hardware"]
fn cuda_agrees_at_every_wall_band() {
    let cpu = history("cpu-mg 8 16 centered diamond");
    let gpu = history("cuda-mg 8 16 centered diamond");
    assert_eq!(cpu.len(), gpu.len());
    for (a, b) in cpu.iter().zip(gpu) {
        for i in 31..47 {
            let delta = a[i].parse::<f64>().unwrap() - b[i].parse::<f64>().unwrap();
            assert!(delta.abs() < 1e-10);
        }
    }
}

#[test]
fn non_dyadic_grid_keeps_mirror_symmetry_at_tied_wall_samples() {
    let case = case("cpu-mg 24 128 centered diamond").unwrap();
    let cut = case.geometry().unwrap();
    let mut sim = case.simulation(&cut).unwrap();
    let dt = 0.125 / 128.;
    for _ in 0..3 {
        let (_, budget) = sim.step_with_open_momentum(dt, |_| false).unwrap();
        for y in [budget.solid_viscosity_ns[1], budget.solid_pressure_ns[1]] {
            assert!((y / dt).abs() < 1e-10, "lateral force {} N", y / dt);
        }
    }
}
