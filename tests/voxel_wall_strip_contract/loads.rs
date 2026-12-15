//! Integrate the published tractions independently of the solver's accumulators.
use super::*;
use rheon::CutCellWall;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 2e-11, "{a:e} vs {b:e}");
}

fn norm([x, y, z]: Vector) -> f64 {
    x.hypot(y).hypot(z)
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn cell(wall: &CutCellWall) -> [usize; 3] {
    [wall.cell % 16, wall.cell / 16 % 16, wall.cell / 256]
}

// Endpoints of the pressure difference are the furthest connected
// neighbours one cell either side, falling back to the cell itself.
fn pressure_gradient(cut: &CutCellGeometry, p: &[f64], wall: &CutCellWall) -> Vector {
    let grid = cut.geometry();
    std::array::from_fn(|d| {
        let axis = AXES[d];
        let mut low = cell(wall);
        let mut high = low;
        let mut next = low;
        next[d] += 1;
        let open = |face| cut.open_areas(axis)[grid.face_index(axis, face).unwrap()] > 0.;
        if open(low) {
            low[d] -= 1;
        }
        if open(next) {
            high = next;
        }
        let value = |q| p[grid.cell_index(q).unwrap()];
        (value(high) - value(low)) / (H[d] * (high[d] - low[d]).max(1) as f64)
    })
}

pub(super) fn check(flow: &Simulation, step: Step, audit: OpenMomentum, loads: &[CutWallLoad]) {
    let state = flow.state();
    let cut = state.cut_cell_geometry().unwrap();
    let p = state.pressure().unwrap();
    let solid = step.solid_load.unwrap();
    let mut pressure = [0.; 3];
    let mut pressure_torque = [0.; 3];
    let mut shear = [0.; 3];
    let mut shear_torque = [0.; 3];
    let mut area = 0.;
    let mut weighted = 0.;
    let mut peak = 0_f64;
    assert_eq!(cut.walls().len(), loads.len());
    for (wall, load) in cut.walls().iter().zip(loads) {
        let da = wall.area_vector_m2;
        let patch = norm(da);
        let center = cut.geometry().cell_position(cell(wall)).unwrap();
        let gradient = pressure_gradient(cut, p, wall);
        let arm: Vector = std::array::from_fn(|d| wall.centroid_m[d] - solid.center_m[d]);
        let mut expected = p[wall.cell];
        for d in 0..3 {
            expected += gradient[d] * (wall.centroid_m[d] - center[d]);
        }
        assert_eq!(load.cell_pressure_pa, p[wall.cell]);
        close(load.pressure_pa, expected);
        // The first moment of linear pressure includes a covariance
        // correction even though its force acts at the mean pressure.
        let correction = wall.covariance_m2().map(|row| {
            row.into_iter()
                .zip(gradient)
                .map(|(c, g)| c * g)
                .sum::<f64>()
        });
        let moment = cross(
            std::array::from_fn(|d| arm[d] * expected + correction[d]),
            da,
        );
        let tangential = cross(arm, load.shear_pa);
        for d in 0..3 {
            pressure[d] -= da[d] * expected;
            pressure_torque[d] -= moment[d];
            shear[d] += patch * load.shear_pa[d];
            shear_torque[d] += patch * tangential[d];
            if da[d] != 0. {
                close(load.shear_pa[d], 0.);
            }
        }
        area += patch;
        weighted += patch * norm(load.shear_pa);
        peak = peak.max(norm(load.shear_pa));
    }
    for d in 0..3 {
        close(pressure[d], solid.pressure.force_n[d]);
        close(pressure_torque[d], solid.pressure.torque_n_m[d]);
        close(shear[d], solid.viscosity.force_n[d]);
        close(shear_torque[d], solid.viscosity.torque_n_m[d]);
        close(audit.solid_pressure_ns[d], pressure[d] * step.dt);
        close(audit.solid_viscosity_ns[d], shear[d] * step.dt);
        close(audit.closure_ns[d], 0.);
    }
    let v = step.viscosity;
    let summary = v.cut_wall_shear.unwrap();
    close(summary.mean_magnitude_pa, weighted / area);
    close(summary.peak_magnitude_pa, peak);
    assert_eq!(v.wall_reaction, solid.viscosity);
    assert!(v.implicit_damping_j >= 0. && v.dissipation >= 0.);
    assert!(v.work_error <= v.work_budget && v.identity_error <= v.arithmetic_budget);
    close(
        v.kinetic_after,
        v.kinetic_before - step.dt * v.dissipation + v.prescribed_work_j - v.implicit_damping_j
            + v.explicit_correction_j,
    );
}

// Exclude both the cut border and a one-cell margin of full footprints.
// Each eligible MAC face covers half its two neighbouring patches.
fn coverage(wall: &CutCellWall, normal: usize) -> Vector {
    let q = cell(wall);
    let range = |d: usize| (LOW[d].ceil() as usize + 1)..(HIGH[d].floor() as usize - 1);
    if (0..3).any(|d| d != normal && !range(d).contains(&q[d])) {
        return [0.; 3];
    }
    std::array::from_fn(|d| {
        if d == normal {
            return 0.;
        }
        let both = [q[d] - 1, q[d] + 1];
        0.5 * both.into_iter().filter(|i| range(d).contains(i)).count() as f64
    })
}

#[test]
fn pressure_starts_the_flow_before_all_six_sides_develop_shear() {
    let cut = prism(LOW, HIGH);
    let build = || {
        model(
            &cut,
            PressureBackend::Multigrid,
            LIMIT,
            MU,
            1.,
            openings(false, 1.),
        )
    };
    let mut flow = build();
    let mut planar = build();
    flow.enable_wall_strips(SPLIT).unwrap();
    planar.enable_planar_wall_traction().unwrap();
    // The intact 5 × 6 × 6 footprints leave a 3 × 4 × 4 interior.
    assert_eq!(flow.wall_strip_columns(), 2 * (24 + 17 + 17));
    assert_eq!(flow.wall_strip_conflicts(), 0);
    let (first, audit, initial) = flow.step_with_open_wall_loads(DT, |_| false).unwrap();
    check(&flow, first, audit, &initial);
    assert!(initial.iter().all(|r| r.shear_pa == [0.; 3]));
    assert!(norm(first.solid_load.unwrap().pressure.force_n) > 1e-4);
    planar.step(DT, |_| false).unwrap();
    for axis in AXES {
        assert_eq!(flow.state().velocity(axis), planar.state().velocity(axis));
    }
    assert!(
        flow.state()
            .cut_wall_shear_pa()
            .any(|r| norm(r.unwrap().1) > 1e-6)
    );

    // Both models enter the next interval with identical velocity and
    // zero sublayer deviations. Fallback components must still agree.
    let (step, audit, loads) = flow.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (_, _, control) = planar.step_with_open_wall_loads(DT, |_| false).unwrap();
    check(&flow, step, audit, &loads);
    let mut changed = [[0_f64; 2]; 3];
    let mut mixed = 0;
    let mut fallback = 0;
    let mut interval_gap = 0_f64;
    let mut alternating = std::collections::BTreeMap::new();
    let state = flow.state();
    for (((units, shear), load), reference) in state
        .cut_wall_units()
        .zip(state.cut_wall_shear_pa())
        .zip(&loads)
        .zip(control)
    {
        let u = units.unwrap();
        assert_eq!(u.shear_pa, shear.unwrap().1);
        let da = u.wall.area_vector_m2;
        let normal = da.iter().position(|&a| a != 0.).unwrap();
        let side = usize::from(da[normal] > 0.);
        let expected = coverage(u.wall, normal);
        assert_eq!(u.strip_fraction, expected, "cell {:?}", cell(u.wall));
        for (d, &fraction) in expected.iter().enumerate() {
            let delta = (load.shear_pa[d] - reference.shear_pa[d]).abs();
            interval_gap = interval_gap.max((load.shear_pa[d] - u.shear_pa[d]).abs());
            if fraction == 0. {
                close(delta, 0.);
                fallback += usize::from(d != normal && load.shear_pa[d].abs() > 1e-8);
            } else {
                mixed += usize::from(fraction == 0.5);
                changed[normal][side] = changed[normal][side].max(delta);
                // A column applies half its force to either neighbour.
                // Remove the uncovered part of the planar traction and
                // alternate signs across each row. Every pair must cancel,
                // including the two half-covered end footprints.
                let q = cell(u.wall);
                let key = (normal, side, d, q[3 - normal - d]);
                let sign = if q[d].is_multiple_of(2) { 1. } else { -1. };
                let stress = load.shear_pa[d] - (1. - fraction) * reference.shear_pa[d];
                *alternating.entry(key).or_insert(0.) += sign * norm(da) * stress;
            }
        }
        if expected.iter().sum::<f64>() == 2. {
            let wet = if side == 0 {
                LOW[normal].fract()
            } else {
                1. - HIGH[normal].fract()
            };
            let layers = (wet * SPLIT as f64).round().max(1.);
            close(u.normal_distance_m, H[normal] * wet / (2. * layers));
        }
        close(
            u.y_plus.unwrap(),
            u.normal_distance_m * (norm(u.shear_pa) / RHO).sqrt() * RHO / MU,
        );
    }
    assert_eq!(alternating.len(), 2 * (8 + 7 + 7));
    for sum in alternating.into_values() {
        assert!(sum.abs() < 1e-15, "unbalanced half-patch forces {sum:e}");
    }
    assert!(changed.iter().flatten().all(|&x| x > 1e-8), "{changed:?}");
    assert!(mixed > 0 && fallback > 0 && interval_gap > 1e-6);
    let solid = step.solid_load.unwrap();
    assert!(norm(solid.viscosity.torque_n_m) > 1e-10 && norm(solid.pressure.torque_n_m) > 1e-9);
}
