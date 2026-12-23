//! Check the pressure comparison using independent surface quadrature,
//! wet dual volumes and the original time-resolved startup output.
use super::*;

fn case(args: &str) -> Case {
    Case::parse(args.split_whitespace().map(String::from)).unwrap()
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 2e-12, "{actual} vs {expected}");
}

fn patches(c: &Case, p: &[f64]) -> Vec<[f64; 19]> {
    let input = p.iter().map(f64::to_string).collect::<Vec<_>>().join("\n");
    let csv = String::from_utf8(pressure::evaluate(c, input.as_bytes()).unwrap()).unwrap();
    let mut rows = csv.lines();
    assert_eq!(
        rows.next().unwrap(),
        "i,j,x_m,y_m,sx_m2,sy_m2,quadratic_area_m2,cell_n,linear_n,quadratic_n,applied_n,b0,b1,b2,b3,b4,b5,b6,b7"
    );
    rows.map(|row| {
        row.split(',')
            .map(|v| v.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    })
    .collect()
}

// For an open X link the pressure jump acts on half of each adjacent
// wet cell. Subtract the full duct's telescoped gradient at the two ends.
fn reaction(cut: &CutCellGeometry, p: &[f64]) -> f64 {
    let g = cut.geometry();
    let [nx, ny, nz] = g.counts();
    let [dx, dy, _] = g.spacing();
    let wet = cut.fluid_volumes();
    let mut force = 0.;
    for j in 0..ny {
        let start = j * nx;
        force -= dy * (p[start + nx - 1] - p[start]);
        for i in 1..nx {
            let face = g.face_index(Axis::X, [i, j, 0]).unwrap();
            if cut.open_areas(Axis::X)[face] > 0. {
                let k = start + i;
                let mass = 0.5 * (wet[k - 1] + wet[k]) * nz as f64;
                force += mass * (p[k] - p[k - 1]) / dx;
            }
        }
    }
    force
}

#[test]
fn affine_and_quadratic_pressures_recover_patch_integrals_and_wet_reaction() {
    for args in [
        "cpu-mg 16 2 centered square",
        "cpu-mg 16 2 centered square 0.25",
        "cpu-mg 16 2 centered diamond",
        "cpu-mg 16 2 centered diamond -0.125",
    ] {
        let c = case(args);
        let cut = c.geometry().unwrap();
        let n = c.n;
        for curvature in [0., 1.] {
            let pressure =
                |x: f64, y: f64| 2. - 3. * x + 0.5 * y + curvature * (x * x + x * y - 2. * y * y);
            let pos = |i| (i as f64 + 0.5) / n as f64;
            let p: Vec<_> = (0..2 * n * n)
                .map(|k| pressure(pos(k % (2 * n)), pos(k / (2 * n))))
                .collect();
            let rows = patches(&c, &p);
            assert_eq!(rows.len() * 4, cut.walls().len());
            let mut areas = [0.; 8];
            for row in &rows {
                let [
                    i,
                    j,
                    x,
                    y,
                    sx,
                    sy,
                    quadratic_area,
                    cell,
                    linear,
                    quadratic,
                    _,
                    shares @ ..,
                ] = *row;
                let k = i as usize + 2 * n * j as usize;
                assert!(cut.fluid_volumes()[k] > 0.);
                close(cell, -sx * p[k]);
                if curvature == 0. {
                    close(linear, -sx * pressure(x, y));
                }
                let area = sx.hypot(sy);
                close(quadratic_area, area);
                // The perpendicular to (sx,sy) spans the patch over a metre
                // of depth. Two Gauss points integrate the trace exactly.
                let gauss = |a| pressure(x - a * sy, y + a * sx);
                let t = 0.5 / 3_f64.sqrt();
                close(quadratic, -0.5 * sx * (gauss(-t) + gauss(t)));
                close(shares.iter().sum(), 1.);
                for (a, w) in areas.iter_mut().zip(shares) {
                    assert!((0.0..=1.).contains(&w));
                    *a += area * w;
                }
            }
            for a in areas {
                close(a, 0.125);
            }
            // The integral of the affine X derivative over either solid
            // equals its value at the centre times the displaced volume.
            let exact = (3. - curvature * (2. * c.center() + 0.5)) / 16.;
            close(rows.iter().map(|r| r[9]).sum(), exact);
            close(rows.iter().map(|r| r[10]).sum(), reaction(&cut, &p));
        }
    }
}

#[test]
fn invalid_pressure_planes_are_rejected_before_evaluation() {
    let c = case("cpu-mg 8 2 centered square");
    let full = "0 ".repeat(128);
    let short = "0 ".repeat(127);
    for input in [
        short.clone(),
        format!("{full}1"),
        format!("{short}NaN"),
        format!("{short}-inf"),
    ] {
        let error = pressure::evaluate(&c, input.as_bytes()).unwrap_err();
        assert_eq!(error.to_string(), "expected 2*N*N finite pressures in Pa");
    }
    let large = format!("{full}{}", " ".repeat(128 * 64));
    assert_eq!(
        pressure::evaluate(&c, large.as_bytes())
            .unwrap_err()
            .to_string(),
        "oversized pressure input"
    );
}

#[test]
fn mean_fields_preserve_the_midpoint_inlet_and_eight_pressure_bands() {
    let c = case("cpu-mg 8 16 centered diamond");
    let mut means = fields::Means::new(&c);
    let history = String::from_utf8(c.run(Some(&mut means), None).unwrap()).unwrap();
    let trace: Vec<_> = history
        .lines()
        .skip(1)
        .map(|r| r.split(',').collect::<Vec<_>>())
        .collect();
    assert_eq!(trace.len(), c.steps);
    let csv = String::from_utf8(means.csv(&c).unwrap()).unwrap();
    let mut lines = csv.lines();
    assert_eq!(
        lines.next().unwrap(),
        "shape,n,shift_x_cells,steps,i,j,wet,ax,ay,ramp_pa,ramp_u,ramp_v,hold_pa,hold_u,hold_v"
    );
    let rows: Vec<_> = lines.map(|r| r.split(',').collect::<Vec<_>>()).collect();
    assert_eq!(rows.len(), 2 * c.n * c.n);
    for (window, steps) in trace.chunks_exact(8).enumerate() {
        let mut p = Vec::new();
        for (k, row) in rows.iter().enumerate() {
            assert_eq!(&row[..4], ["diamond", "8", "0", "16"]);
            let value = |i: usize| row[i].parse::<f64>().unwrap();
            close(value(4), (k % 16) as f64);
            close(value(5), (k / 16) as f64);
            if k % 16 == 0 {
                // A symmetric smoothstep ramp averages exactly half speed
                // under trapezoidal integration, even on this coarse clock.
                close(value(10 + 3 * window), [0.125, 0.25][window]);
            }
            p.push(value(9 + 3 * window));
        }
        let walls = patches(&c, &p);
        let mean = |i: usize| {
            steps
                .iter()
                .map(|r| r[i].parse::<f64>().unwrap())
                .sum::<f64>()
                / 8.
        };
        for band in 0..8 {
            close(
                walls.iter().map(|r| r[8] * r[11 + band]).sum(),
                mean(31 + 2 * band),
            );
        }
        close(walls.iter().map(|r| r[10]).sum(), mean(10));
    }
}

#[test]
fn both_face_components_use_trapezoidal_time_weights_on_the_wet_grid() {
    let c = case("cpu-mg 8 8 centered diamond");
    let cut = c.geometry().unwrap();
    let g = cut.geometry();
    let mut sim = c.simulation(&cut).unwrap();
    let mut means = fields::Means::new(&c);
    let axes = [Axis::X, Axis::Y];
    let mut endpoints = vec![axes.map(|a| vec![0.; g.face_len(a)])];
    for step in 1..=c.steps {
        let dt = 0.125 / c.steps as f64;
        let (report, _) = sim.step_with_open_momentum(dt, |_| false).unwrap();
        assert_eq!(report.dt, dt);
        endpoints.push(axes.map(|a| sim.state().velocity(a).to_vec()));
        means.observe(&c, step, &sim).unwrap();
    }
    let csv = String::from_utf8(means.csv(&c).unwrap()).unwrap();
    let mut transverse = 0_f64;
    for (k, line) in csv.lines().skip(1).enumerate() {
        let q = [k % 16, k / 16, 0];
        let row: Vec<f64> = line
            .split(',')
            .skip(6)
            .map(|v| v.parse().unwrap())
            .collect();
        close(row[0], cut.fluid_volumes()[k] / g.cell_volume());
        for (d, axis) in axes.into_iter().enumerate() {
            let face = g.face_index(axis, q).unwrap();
            let full_area = g.cell_volume() / g.spacing()[d];
            close(row[1 + d], cut.open_areas(axis)[face] / full_area);
            for window in 0..2 {
                // The boundary at t = 62.5 ms contributes to both means.
                let v = |s: usize| endpoints[s + 4 * window][d][face];
                let mean = (0.5 * (v(0) + v(4)) + v(1) + v(2) + v(3)) / 4.;
                close(row[4 + d + 3 * window], mean);
                if d == 1 {
                    transverse = transverse.max(mean.abs());
                }
            }
        }
    }
    assert!(transverse > 1e-3);
}

#[test]
fn means_reject_missing_intervals_and_nonidentical_pressure_planes() {
    let c = case("cpu-mg 8 16 centered square");
    let cut = c.geometry().unwrap();
    let mut means = fields::Means::new(&c);
    // A vertical gravity head produces a resolved difference across Z.
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(1., 0.).unwrap();
    let mut sim = Simulation::new(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            pressure: PRESSURE,
            gravity: [0., 0., -1.],
            memory_limit: LIMIT,
        },
    )
    .unwrap();
    let error = means.observe(&c, 1, &sim).unwrap_err();
    assert_eq!(error.to_string(), "missing interval pressure");
    sim.step(0.125 / 16., |_| false).unwrap();
    let p = sim.state().pressure().unwrap();
    assert!((p[0] - p[128]).abs() > 0.24);
    let error = means.observe(&c, 2, &sim).unwrap_err();
    assert_eq!(error.to_string(), "out-of-order pressure sample");
    let error = means.observe(&c, 1, &sim).unwrap_err();
    assert_eq!(error.to_string(), "expected identical periodic planes");
    assert_eq!(
        means.csv(&c).unwrap_err().to_string(),
        "incomplete pressure history"
    );
}
