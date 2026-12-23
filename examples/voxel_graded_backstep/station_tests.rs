//! Acceptance checks for the opt-in intermediate wake sections.
use super::{
    tests::{case, rows},
    *,
};

#[test]
fn station_sampling_requires_balance_and_aligned_faces() -> Result<()> {
    let parse = |args: &[&str]| Options::parse(args.iter().map(|s| s.to_string()));
    let mut c = case(Mode::Limited, 0.)?;
    c.options = parse(&[
        "limited",
        LIMITED_X,
        BALANCE,
        STATION_FLAG,
        "--clock",
        "steps",
    ])?;
    assert_eq!(c.options.balance, Balance::Stations);
    assert_eq!(c.options.clock, Some("steps".into()));
    for x_per_h in [1, 3, 5] {
        c.x_per_h = x_per_h;
        assert!(c.flow().err().unwrap().to_string().contains("even X_PER_H"));
    }
    for invalid in [
        &[STATION_FLAG][..],
        &[STATION_FLAG, BALANCE],
        &[BALANCE, STATION_FLAG, STATION_FLAG],
        &[BALANCE, "--clock", STATION_FLAG],
        &["--clock", "steps", STATION_FLAG],
    ] {
        assert!(parse(invalid).is_err());
    }
    Ok(())
}

fn station_tables() -> Tables<Vec<u8>> {
    Tables {
        balance: Some(Vec::new()),
        stations: Some(StationTables::default()),
        ..Tables::default()
    }
}

#[test]
fn rejected_clock_step_publishes_no_station_data() -> Result<()> {
    let mut c = case(Mode::Donor, 0.)?;
    c.x_per_h = 2;
    c.options.balance = Balance::Stations;
    let mut f = c.flow()?;
    let mut input = "step,time,dt\n1,1,1\n".as_bytes();
    let mut tables = station_tables();
    let err = c
        .march(&mut f, &mut tables, Some(Replay::new(&mut input)?))
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<Error>(),
        Some(Error::Courant { .. })
    ));
    assert!(f.report().is_none());
    let extra = tables.stations.unwrap();
    for (bytes, header) in [
        (extra.balance, balance::HEADER),
        (extra.profiles, PROFILES),
        (extra.shear, shear::HEADER),
    ] {
        assert_eq!(bytes, format!("{header}\n").as_bytes());
    }
    Ok(())
}

fn close(a: f64, b: f64) {
    assert!(
        (a - b).abs() < 256. * f64::EPSILON * (1. + b.abs()),
        "{a} vs {b}"
    );
}

#[test]
fn three_sections_recover_each_applied_impulse_on_every_accepted_interval() -> Result<()> {
    // X_PER_H = 2 puts a single cell in each of the two narrow sections.
    // The 3D case uses a nonuniform periodic perturbation and two stages.
    for (mode, disturbance, x_per_h, nz) in [(Mode::Donor, 0., 2, 1), (Mode::Limited, 0.02, 4, 4)] {
        let mut c = case(mode, disturbance)?;
        c.x_per_h = x_per_h;
        c.nz = nz;
        c.options.balance = Balance::Stations;
        let mut tables = station_tables();
        c.march(&mut c.flow()?, &mut tables, None)?;
        let budgets = rows(&tables.budgets);
        assert!(budgets[0][3] > 1.);
        let regions = rows(tables.balance.as_ref().unwrap());
        let subs = rows(&tables.stations.as_ref().unwrap().balance);
        let n = c.input.height;
        assert_eq!(regions.len(), budgets.len() * 2 * n);
        assert_eq!(subs.len(), budgets.len() * 3 * n);
        for (step, clock) in budgets.iter().enumerate() {
            for j in 0..n {
                let whole = &regions[step * 2 * n + j];
                let pieces = [0, 1, 2].map(|part| &subs[(step * 3 + part) * n + j]);
                for (p, pair) in pieces.iter().zip([[4., 5.], [5., 5.5], [5.5, 6.]]) {
                    assert_eq!(p.len(), 22);
                    assert_eq!(p[..3], clock[..3]);
                    assert_eq!(p[3..5], pair);
                    assert_eq!(p[5..7], whole[5..7]);
                    close(p[8] - p[7], p[9..19].iter().sum());
                    close(p[21], 0.);
                }
                // Every newly measured internal section cancels twice,
                // once as the right edge and once as the left.
                for l in [9, 11, 13] {
                    assert_eq!(pieces[0][l], whole[l]);
                    assert_eq!(pieces[2][l + 1], whole[l + 1]);
                    for p in pieces.windows(2) {
                        assert_eq!(p[0][l + 1], -p[1][l]);
                    }
                }
                for col in [7, 8, 15, 16, 17, 18, 19, 20] {
                    close(pieces.iter().map(|row| row[col]).sum(), whole[col]);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn intermediate_profiles_and_shear_share_exact_planes_and_replay_clock() -> Result<()> {
    let mut c = case(Mode::Limited, 0.02)?;
    c.x_per_h = 4;
    c.dt_max = 0.03125;
    c.options.balance = Balance::Stations;
    let mut flow = c.flow()?;
    let mut tables = station_tables();
    c.march(&mut flow, &mut tables, None)?;
    let extra = tables.stations.as_ref().unwrap();
    let profiles = rows(&extra.profiles);
    let shear = rows(&extra.shear);
    let (nx, ny) = (c.nx(), c.input.u.len());
    assert_eq!(profiles.len(), 2 * c.samples as usize * ny);
    assert_eq!(shear.len(), 2 * c.samples as usize * (ny - 1));
    let u = flow.velocity(Axis::X);
    let v = flow.velocity(Axis::Y);
    for (s, slab) in profiles.chunks_exact(ny).enumerate() {
        let (x, i) = [(5., 36), (5.5, 38)][s % 2];
        for (j, row) in slab.iter().enumerate() {
            assert_eq!(row[1..4], [(1 + s / 2) as f64, x, j as f64]);
            assert_eq!(row[4], 0.5 * (c.input.y[j] + c.input.y[j + 1]));
            if j > 0 {
                let edge = &shear[s * (ny - 1) + j - 1];
                assert_eq!(row[..4], edge[..4]);
                assert_eq!(edge[4], c.input.y[j]);
                if row[1] == f64::from(c.samples) {
                    let total: f64 = (0..c.nz)
                        .map(|k| flow.xy_shear([i, j, k]).unwrap().total_pa)
                        .sum();
                    close(edge[10], total / c.nz as f64);
                }
            }
            if row[1] == f64::from(c.samples) {
                let (mut ax, mut ay) = (0., 0.);
                for k in 0..c.nz {
                    let a = i + (nx + 1) * (j + ny * k);
                    let b = i + nx * (j + (ny + 1) * k);
                    ax += u[a - 1] + 2. * u[a] + u[a + 1];
                    ay += v[b - 1] + v[b] + v[b + nx - 1] + v[b + nx];
                }
                close(row[5], ax / (4 * c.nz) as f64);
                close(row[6], ay / (4 * c.nz) as f64);
            }
        }
    }
    let mut schedule = tables.budgets.as_slice();
    let mut replay = station_tables();
    c.march(
        &mut c.flow()?,
        &mut replay,
        Some(Replay::new(&mut schedule)?),
    )?;
    assert_eq!(tables, replay);

    c.options.balance = Balance::Regions;
    let mut legacy = Tables {
        balance: Some(Vec::new()),
        ..Tables::default()
    };
    c.march(&mut c.flow()?, &mut legacy, None)?;
    tables.stations = None;
    assert_eq!(tables, legacy);
    Ok(())
}
