//! Direct real-valued stage equations for a short, nonuniform strip.
use super::super::*;

// Eliminate both stages together with full rows and partial pivoting.
fn solve(mut rows: Vec<Vec<f64>>) -> Vec<f64> {
    let n = rows.len();
    for i in 0..n {
        let pivot = (i..n)
            .max_by(|&a, &b| rows[a][i].abs().total_cmp(&rows[b][i].abs()))
            .unwrap();
        rows.swap(i, pivot);
        let scale = rows[i][i];
        assert!(scale.abs() > 1e-15);
        for x in &mut rows[i] {
            *x /= scale;
        }
        let unit = rows[i].clone();
        for (j, row) in rows.iter_mut().enumerate() {
            if j != i {
                let factor = row[i];
                for (x, y) in row.iter_mut().zip(&unit) {
                    *x -= factor * y;
                }
            }
        }
    }
    rows.into_iter().map(|row| row[n]).collect()
}

const CROSS: [f64; 4] = [0., -1.7, 3.4, -0.6];

fn forcing(layer: &Layer<4>) -> f64 {
    layer.transverse.iter().zip(CROSS).map(|(a, b)| a * b).sum()
}

fn stages(strip: &Strip<4>, u: &[f64], dt: f64, increments: [[f64; 4]; 2]) -> Vec<f64> {
    let n = u.len();
    let mut rows = vec![vec![0.; 2 * n + 1]; 2 * n];
    let a = [[5. / 12., -1. / 12.], [0.75, 0.25]];
    for (stage, weights) in a.into_iter().enumerate() {
        for (i, layer) in strip.layers.iter().enumerate() {
            let row = &mut rows[stage * n + i];
            row[stage * n + i] = strip.rho * layer.width;
            let source =
                weights[0] * increments[0][layer.parent] + weights[1] * increments[1][layer.parent];
            row[2 * n] = strip.rho * layer.width * (u[i] + source);
            // Tangential momentum gains right traction and loses left
            // traction. The stationary wall has no velocity unknown.
            for (k, sign) in [(i, 1.), (i + 1, -1.)] {
                let Some(link) = strip.layers.get(k) else {
                    continue;
                };
                for (s, weight) in weights.into_iter().enumerate() {
                    let coeff = sign * dt * weight * strip.mu;
                    let j = s * n + k;
                    row[j] += coeff / link.distance;
                    if k > 0 {
                        row[j - 1] -= coeff / link.distance;
                    }
                    row[2 * n] -= coeff * forcing(link);
                }
            }
        }
    }
    solve(rows)
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 2e-14 + 2e-11 * expected.abs(),
        "{actual:e} vs {expected:e}"
    );
}

#[test]
fn stages_match_dense_solve_with_transverse_forcing_and_initial_modes() {
    check_stages([[0.; 4]; 2]);
}

#[test]
fn signed_parent_accelerations_match_dense_stages_and_power_balance() {
    check_stages([[0.35, -0.4, 0.6, 0.]; 2]);
    check_stages([[0.1, -0.4, 0., 0.6], [-0.3, -0.1, 0.7, -0.8]]);
}

fn check_stages(increments: [[f64; 4]; 2]) {
    for (wet, dt, depth) in [
        (1., 1e-5, None),
        (0.625, 0.001, None),
        (0.16, 0.03, None),
        (0.88, 0.03, Some(0.006)),
        (0.2, 0.001, Some(0.01171875)),
        (0.16, 1e-5, Some(0.028)),
        (1., 0.001, Some(0.0468)),
    ] {
        let column = Column {
            origin: [0; 3],
            faces: [0, 1, 2, 3],
            mass_kg: [wet, 1., 1., 1.].map(|w| w * 1.75 * 0.015625),
            wet,
            patches: Default::default(),
        };
        let mut strip = Strip::new(&column, 1., 1.75, 0.023, 4);
        // A partial split in the third parent can add a short tail.
        strip.layers.reserve(1);
        strip
            .reset(partition(column.mass_kg, 1.75, wet, 4, depth).unwrap())
            .unwrap();
        let u: Vec<_> = strip
            .layers
            .iter_mut()
            .enumerate()
            .map(|(i, l)| {
                l.speed = (i as f64 * 1.3).cos() - 0.2;
                l.speed
            })
            .collect();
        let old = strip.restrict();
        let solution = stages(&strip, &u, dt, increments);
        let (first, end) = solution.split_at(u.len());
        let result = strip.radau_forced(old, CROSS, dt, increments).unwrap();
        let mut means = [0.; 4];
        let mut damping = 0.;
        let mut source_work = 0.;
        let mut source_scale = 0.;
        let mut momentum = 0.;
        let mut energy = 0.;
        for (i, l) in strip.layers.iter().enumerate() {
            close(l.speed, end[i]);
            close(
                end[i] + 2. * std::f64::consts::SQRT_2 * l.speed_im,
                first[i],
            );
            close(result.means[l.parent] + l.deviation, end[i]);
            means[l.parent] += l.width * end[i] / strip.depth[l.parent];
            damping += strip.rho * l.width * (3. * first[i] - end[i] - 2. * u[i]).powi(2) / 8.;
            let mass = strip.rho * l.width;
            let a = 0.75 * increments[0][l.parent];
            let b = 0.25 * increments[1][l.parent];
            momentum += mass * (l.speed - u[i] - a - b);
            energy += 0.5 * mass * (l.speed * l.speed - u[i] * u[i]);
            source_work += mass * (a * first[i] + b * end[i]);
            source_scale += mass * ((a * first[i]).abs() + (b * end[i]).abs());
        }
        let mut loss = 0.;
        let mut transverse = [0.; 4];
        for (v, weight) in [(first, 0.75), (end, 0.25)] {
            let mut left = 0.;
            for (l, &right) in strip.layers.iter().zip(v) {
                let strain = (right - left) / l.distance + forcing(l);
                let impulse = dt * weight * strip.mu * l.distance * strain;
                loss += impulse * strain;
                for (j, w) in transverse.iter_mut().zip(l.transverse) {
                    *j += impulse * w;
                }
                left = right;
            }
        }
        let wall = dt * strip.mu * (0.75 * first[0] + 0.25 * end[0]) / strip.layers[0].distance;
        close(result.impulse, wall);
        close(result.dissipation, loss);
        close(result.damping, damping);
        close(result.source_work, source_work);
        close(result.source_scale, source_scale);
        close(momentum + result.impulse, 0.);
        close(
            energy + result.dissipation + result.damping,
            result.source_work + dot(result.transverse, CROSS),
        );
        for (a, b) in result
            .means
            .into_iter()
            .zip(means)
            .chain(result.transverse.into_iter().zip(transverse))
        {
            close(a, b);
        }
    }
}

mod source;

#[test]
fn underflow_in_wall_work_preserves_linear_impulse_and_bounds_lost_energy() {
    let column = Column {
        origin: [0; 3],
        faces: [0, 1, 2, 3],
        mass_kg: [0.5, 1., 1., 1.],
        wet: 0.5,
        patches: Default::default(),
    };
    let solve = |amplitude: f64| {
        let mut strip = Strip::new(&column, 1., 1., 0.1, 4);
        strip
            .radau([amplitude; 4], CROSS.map(|x| x * amplitude), 0.01)
            .unwrap()
    };
    let regular = solve(1.);
    let scale = 2_f64.powi(-510);
    let tiny = solve(scale);
    assert_eq!(regular.work.tiny, 0.);
    assert_eq!(tiny.impulse / scale, regular.impulse);
    assert_eq!(tiny.transverse.map(|v| v / scale), regular.transverse);
    assert_eq!(tiny.means.map(|v| v / scale), regular.means);
    assert!(tiny.impulse > 0.);
    let exact_loss = (regular.damping + regular.dissipation) * scale * scale;
    assert!(exact_loss.is_subnormal());
    assert_eq!(tiny.dissipation + tiny.damping, 0.);
    assert!(tiny.work.tiny.is_normal() && tiny.work.tiny >= exact_loss);
    assert!(tiny.work.tiny < 100. * f64::MIN_POSITIVE);

    // Even the reaction (linear in the data) can become subnormal.
    // Compare to the well-scaled solve in units of the tiniest f64.
    let scale = f64::MIN_POSITIVE;
    let tail = solve(scale);
    assert!(tail.impulse.is_subnormal() && tail.impulse > 0.);
    assert!((tail.impulse - regular.impulse * scale).abs() <= f64::from_bits(16));
    assert!(tail.work.tiny.is_normal());
    assert_eq!(tail.damping + tail.dissipation, 0.);
}
