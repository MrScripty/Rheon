//! Direct full pressure solve without any change of variables. Each
//! physical control has its own unknown, even at the same MAC address.
use super::super::graph::Port;
use super::*;
use crate::Axis;

const DT: f64 = 0.007;
const MAC: usize = 7;
const ROWS: usize = 5;
const CONTROLS: [(usize, usize); 13] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (0, 3),
    (1, 0),
    (1, 2),
    (1, 3), // inactive slot in the middle
    (2, 2), // one occupied part; cell 3 is entirely dry
    (4, 1),
    (4, 2),
    (4, 3),
    (5, 0),
    (6, 0), // ordinary fluid connected to pressure boundaries
];

struct Problem {
    graph: Graph,
    full: Vec<Vec<f64>>,
    mac: Vec<Vec<f64>>,
    load: Vec<f64>,
}

fn couple(a: &mut [Vec<f64>], i: usize, j: usize, w: f64) {
    if i != j {
        a[i][i] += w;
        a[j][j] += w;
        a[i][j] -= w;
        a[j][i] -= w;
    }
}

fn problem(links: bool, bridge: f64) -> Problem {
    let n = CONTROLS.len();
    let mut graph = Graph {
        rows: vec![Row::default(); ROWS],
        panels: Vec::new(),
    };
    for (cell, r) in graph.rows.iter_mut().enumerate() {
        r.cell = cell;
    }
    let mut load = vec![0.; n];
    let mut full = vec![vec![0.; n]; n];
    let mut mac = vec![vec![0.; MAC]; MAC];
    mac[3][3] = 1.; // inactive MAC row
    for (i, &(cell, part)) in CONTROLS.iter().enumerate() {
        load[i] = ((i * 31 + 3) % 17) as f64 / 9. - 0.75;
        if cell < ROWS {
            let r = &mut graph.rows[cell];
            r.volume[part] = if i == 5 {
                1e-7
            } else {
                0.067 + 0.01 * i as f64
            };
            r.balance[part] = DT * load[i];
        } else {
            full[i][i] = 0.8 + cell as f64;
            mac[cell][cell] = full[i][i];
        }
    }

    // Reversed links, parallel Cartesian patches and a singleton path
    // between two otherwise independent groups of jumps.
    let t = if links { 1. } else { 0. };
    for (i, j, w) in [
        (2, 0, 0.25 * t),
        (3, 1, 1.8 * t),
        (2, 3, 2.3 * t),
        (6, 4, 1.2 * t),
        (5, 4, 0.31 * t),
        (8, 9, 0.89 * t),
        (9, 10, 3.5 * t),
        (8, 10, 0.),
        (0, 4, 0.62),
        (6, 1, 0.78),
        (7, 6, 0.52),
        (7, 8, 0.27),
        (10, 2, bridge),
        (11, 0, 0.09),
        (1, 12, 0.83),
        (2, 11, 0.91),
        (12, 3, 0.4),
        (4, 12, 1.1),
        (11, 5, 1.7e-4),
        (12, 6, 0.77),
        (8, 11, 1.31),
        (9, 12, 0.21),
        (11, 10, 0.18),
    ] {
        let [lo, hi] = [CONTROLS[i].0, CONTROLS[j].0];
        couple(&mut full, i, j, w);
        couple(&mut mac, lo, hi, w);
        let mut panel = Panel::default();
        panel.weight = w;
        panel.cartesian = (lo != hi).then_some((Axis::X, graph.panels.len()));
        panel.ports = [i, j].map(|node| {
            let (cell, part) = CONTROLS[node];
            if cell < ROWS {
                graph.rows[cell].degree[part] += w;
            }
            Port {
                cell,
                part,
                index: (cell < ROWS).then_some(cell),
            }
        });
        graph.panels.push(panel);
    }
    Problem {
        graph,
        full,
        mac,
        load,
    }
}

// Partial pivoting, deliberately independent of the production Cholesky solve.
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
    for k in 0..a.len() {
        let p = (k..a.len())
            .max_by(|&i, &j| a[i][k].abs().total_cmp(&a[j][k].abs()))
            .unwrap();
        a.swap(k, p);
        b.swap(k, p);
        let pivot = a[k][k];
        assert!(pivot.abs() > 1e-12);
        for v in &mut a[k][k..] {
            *v /= pivot;
        }
        b[k] /= pivot;
        for i in 0..a.len() {
            if i != k {
                let w = a[i][k];
                let [row, pivot] = a.get_disjoint_mut([i, k]).unwrap();
                for (v, &u) in row[k..].iter_mut().zip(&pivot[k..]) {
                    *v -= w * u;
                }
                b[i] -= w * b[k];
            }
        }
    }
    b
}

fn collapse(x: &[f64]) -> Vec<f64> {
    let mut mac = vec![0.; MAC];
    for ((cell, _), &v) in CONTROLS.into_iter().zip(x) {
        mac[cell] += v;
    }
    mac
}

fn close(x: f64, target: f64) {
    assert!(
        (x - target).abs() < 2e-10 * target.abs().max(1.),
        "{x:e} vs {target:e}"
    );
}

fn recover(elim: &Elimination<'_>, x: &[f64]) -> Vec<f64> {
    let mut y = [[f64::NAN; MAX_PARTS]; ROWS];
    elim.recover(x, &mut y).unwrap();
    for (row, values) in elim.rows.iter().zip(y) {
        for (&v, u) in row.volume.iter().zip(values) {
            if v == 0. {
                assert_eq!(u, 0.);
            }
        }
    }
    CONTROLS
        .map(|(c, p)| if c < ROWS { y[c][p] } else { x[c] })
        .to_vec()
}

#[test]
fn multipart_pressures_and_worst_control_divergence_match_the_unreduced_graph() {
    for (open, bridge) in [(false, 0.), (true, 0.), (false, 0.19), (true, 0.19)] {
        let Problem {
            mut graph,
            full,
            mut mac,
            load,
        } = problem(open, bridge);
        let mut budget = Budget {
            used: 0,
            limit: 1 << 20,
        };
        let elim = Elimination::new(&mut graph, DT, &mut budget, &mut || false).unwrap();
        let sizes: Vec<_> = elim.blocks.iter().map(|b| b.size).collect();
        assert_eq!(sizes, if bridge > 0. { vec![7] } else { vec![5, 2] });

        // First check divergence on a deliberately unfinished MAC solve.
        let trial = [0.75, -1.2, 4., 0., 1., -0.8, -0.25];
        let parts = recover(&elim, &trial);
        let residual: Vec<f64> = full
            .iter()
            .zip(&load)
            .map(|(row, &b)| row.iter().zip(&parts).map(|(w, p)| w * p).sum::<f64>() - b)
            .collect();
        let mut peak = 0f64;
        for ((c, p), &r) in CONTROLS.into_iter().zip(&residual) {
            if c < ROWS {
                peak = peak.max(r.abs() * DT / elim.rows[c].volume[p]);
            }
        }
        close(elim.scaled_residual(&collapse(&residual), DT), peak);

        // The device receives the same correction as explicit columns.
        let mut columns = LowRank::default();
        elim.columns(&mut columns).unwrap();
        let mut constant = [0.; MAC];
        columns.add(&[3.7; MAC], &mut constant);
        assert_eq!(constant, [0.; MAC]);

        // Probe every column and solve the reduced MAC system.
        for j in 0..MAC {
            let mut unit = [0.; MAC];
            unit[j] = 1.;
            let mut col: Vec<_> = mac.iter().map(|r| r[j]).collect();
            let mut same = col.clone();
            elim.subtract(&unit, &mut col).unwrap();
            columns.add(&unit, &mut same);
            for (&a, &b) in same.iter().zip(&col) {
                close(a, b);
            }
            for (r, v) in mac.iter_mut().zip(col) {
                r[j] = v;
            }
        }
        let mut rhs = collapse(&load);
        elim.reduce(&mut rhs).unwrap();
        let x = solve(mac, rhs);
        let exact = solve(full, load);
        for (value, expected) in recover(&elim, &x).into_iter().zip(exact) {
            close(value, expected);
        }
    }
}

#[test]
fn all_parts_have_degree_but_a_pair_cannot_reach_the_bulk_fluid() {
    let mut graph = problem(false, 0.).graph;
    // Join the last two parts of cell 4 only to one another.
    for panel in &mut graph.panels {
        let pair = panel.ports.map(|p| p.cell == 4 && p.part >= 2);
        if pair.contains(&true) {
            panel.weight = if pair == [true, true] { 1. } else { 0. };
        }
    }
    graph.rows[4].degree[2..].fill(1.);
    let mut budget = Budget {
        used: 0,
        limit: 1 << 20,
    };
    assert!(matches!(
        Elimination::new(&mut graph, DT, &mut budget, &mut || false),
        Err(Error::DisconnectedFluid)
    ));
}

#[test]
fn singleton_uses_only_temporary_connectivity_storage() {
    let mut row = Row::default();
    row.volume[3] = 0.25;
    row.degree[3] = 2.;
    let mut panel = Panel::default();
    panel.weight = 2.;
    panel.cartesian = Some((Axis::X, 0));
    panel.ports = [
        Port {
            cell: 0,
            part: 3,
            index: Some(0),
        },
        Port {
            cell: 1,
            part: 0,
            index: None,
        },
    ];
    let mut graph = Graph {
        rows: vec![row],
        panels: vec![panel],
    };
    let already_live = 4096;
    let peak = already_live + (MAX_PARTS + 1) * size_of::<usize>();
    let mut budget = Budget {
        used: already_live,
        limit: peak - 1,
    };
    assert!(matches!(
        Elimination::new(&mut graph, DT, &mut budget, &mut || false),
        Err(Error::BufferLimit { required, limit }) if required == peak && limit == peak - 1
    ));
    budget.limit = peak;
    let elim = Elimination::new(&mut graph, DT, &mut budget, &mut || false).unwrap();
    assert_eq!(budget.used, already_live);
    assert!(elim.blocks.is_empty());
    let mut physical = [[f64::NAN; MAX_PARTS]];
    elim.recover(&[3., 7.], &mut physical).unwrap();
    assert_eq!(physical, [[0., 0., 0., 3.]]);
    assert_eq!(elim.scaled_residual(&[-4., 0.], DT), 16. * DT);
}

#[test]
fn dry_control_cannot_carry_a_panel_or_a_volume_source() {
    for (degree, source) in [(0.5, 0.), (0., 0.5)] {
        let mut graph = problem(true, 0.).graph;
        graph.rows[1].degree[1] = degree;
        graph.rows[1].balance[1] = source;
        let mut budget = Budget {
            used: 0,
            limit: 1 << 20,
        };
        assert!(matches!(
            Elimination::new(&mut graph, DT, &mut budget, &mut || false),
            Err(Error::GeometryMismatch)
        ));
    }
}
