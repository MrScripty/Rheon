//! Check first moments directly from public face positions, areas and speeds.
use super::*;

fn configured(backend: PressureBackend) -> RefinedCutCells {
    // Broken reflection symmetry makes all three moments observable.
    // Unequal spacing distinguishes physical offsets from index offsets.
    let cut = octahedron([12, 14, 16], [7. / 12., 6. / 14., 9. / 16.]);
    let parent = simulation(&cut, 1., channel(1.), backend, false, [0.; 3]);
    let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_subface_pressure().unwrap();
    flow
}

fn tiles(flow: &RefinedCutCells, mut visit: impl FnMut(usize, f64, [usize; 3], [[usize; 3]; 4])) {
    let fine = flow.fine();
    let n = fine.geometry().counts();
    let lower = flow.block().lower();
    for d in 0..3 {
        if !fine.refinement_axes()[d] {
            continue;
        }
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        for (plane, sign) in [(0, -1.), (n[d], 1.)] {
            for j in (0..n[b]).step_by(2) {
                for i in (0..n[a]).step_by(2) {
                    let children =
                        [(i, j), (i, j + 1), (i + 1, j), (i + 1, j + 1)].map(|(x, y)| {
                            let mut q = [0; 3];
                            q[d] = plane;
                            q[a] = x;
                            q[b] = y;
                            q
                        });
                    let p = std::array::from_fn(|t| lower[t] + children[0][t] / 2);
                    visit(d, sign, p, children);
                }
            }
        }
    }
}

// Each parent tile sees the sum of its children's rates at its centre.
// Measure the signed first moment lost by moving the actual fine rates
// there. Physical boundary rates do not contribute to this difference.
fn moments(flow: &RefinedCutCells) -> [f64; 3] {
    let fine = flow.fine();
    let grid = fine.geometry();
    let mut total = [0.; 3];
    tiles(flow, |d, sign, p, children| {
        let axis = AXES[d];
        let area = fine.cut_cell_geometry().unwrap().open_areas(axis);
        let parent = flow.coarse().geometry().face_position(axis, p).unwrap();
        for q in children {
            let child = grid.face_position(axis, q).unwrap();
            let k = grid.face_index(axis, q).unwrap();
            let outward = sign * area[k] * fine.velocity(axis)[k];
            for t in 0..3 {
                total[t] += (child[t] - parent[t]) * outward;
            }
        }
    });
    total
}

fn check_moments(flow: &RefinedCutCells) {
    let terms = moments(flow);
    assert!(terms.iter().all(|v| v.abs() < 5e-16), "{terms:?}");
}

fn evolve(flow: &mut RefinedCutCells) {
    flow.enable_viscous_coupling().unwrap();
    flow.enable_subface_viscosity().unwrap();
    assert_eq!(flow.initialize_balanced_inlet(|_| false).unwrap(), 2);
    assert!(flow.last_report().is_none());
    check_moments(flow);
    for dt in [DT, DT, 0.5 * DT] {
        let report = flow.step(dt, |_| false).unwrap();
        channel_budget(&report);
        check_moments(flow);
        let subface = report.subface_pressure.unwrap();
        let correction = subface.moment_correction_max_m_s.unwrap();
        assert!(correction > 0. && correction.is_finite());
        let free = subface.free_rms_m_s.unwrap();
        assert!(free > 0. && free.is_finite());
    }
}

#[test]
fn flux_moments_vanish_at_initialization_and_after_pressure_and_viscosity() {
    let mut flow = configured(PressureBackend::Multigrid);
    flow.initialize_coupled_inlet(|_| false).unwrap();
    let control = moments(&flow);
    assert!(control.iter().all(|v| v.abs() > 1e-12), "{control:?}");
    evolve(&mut flow);
    assert!(matches!(
        flow.initialize_balanced_inlet(|_| false),
        Err(Error::UnsupportedWallRefinement)
    ));
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn balanced_inlet_matches_cuda() {
    let mut cpu = configured(PressureBackend::Multigrid);
    let mut gpu = configured(PressureBackend::CudaMultigrid);
    evolve(&mut cpu);
    evolve(&mut gpu);
    for (a, b) in [(cpu.coarse(), gpu.coarse()), (cpu.fine(), gpu.fine())] {
        assert_eq!(a.time(), b.time());
        let close = |x: &[f64], y: &[f64]| {
            assert_eq!(x.len(), y.len());
            assert!(x.iter().zip(y).all(|(p, q)| (p - q).abs() < 1e-8));
        };
        close(a.pressure().unwrap(), b.pressure().unwrap());
        for axis in AXES {
            close(a.velocity(axis), b.velocity(axis));
        }
    }
}

#[test]
fn cancellation_preserves_both_velocities_and_the_active_mode() {
    let mut flow = configured(PressureBackend::Multigrid);
    let mut fresh = configured(PressureBackend::Multigrid);
    for at in [Stage::Projection, Stage::BeforeCommit] {
        assert!(matches!(
            flow.initialize_balanced_inlet(|s| s == at),
            Err(Error::Cancelled)
        ));
        same(flow.coarse(), fresh.coarse());
        same(flow.fine(), fresh.fine());
    }
    for f in [&mut flow, &mut fresh] {
        f.initialize_balanced_inlet(|_| false).unwrap();
    }
    assert!(matches!(
        flow.initialize_coupled_inlet(|s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    same(flow.coarse(), fresh.coarse());
    same(flow.fine(), fresh.fine());
    let report = flow.step(DT, |_| false).unwrap();
    fresh.step(DT, |_| false).unwrap();
    assert!(
        report
            .subface_pressure
            .unwrap()
            .moment_correction_max_m_s
            .is_some()
    );
    same(flow.coarse(), fresh.coarse());
    same(flow.fine(), fresh.fine());
    check_moments(&flow);
}

#[test]
fn ordinary_initialization_and_reselecting_two_way_each_clear_the_constraint() {
    for reset_pressure in [false, true] {
        let mut flow = configured(PressureBackend::Multigrid);
        flow.initialize_balanced_inlet(|_| false).unwrap();
        if reset_pressure {
            flow.enable_two_way_with_pressure_passes(2, 2, 2);
            flow.enable_subface_pressure().unwrap();
        } else {
            flow.initialize_coupled_inlet(|_| false).unwrap();
        }
        let report = flow.step(DT, |_| false).unwrap();
        let subface = report.subface_pressure.unwrap();
        assert!(subface.moment_correction_max_m_s.is_none());
        assert!(subface.free_rms_m_s.is_none());
        assert!(moments(&flow).iter().any(|v| v.abs() > 1e-12));
    }
}

#[test]
fn requires_subface_pressure_startup_passes_and_a_velocity_inlet() {
    let reject = |flow: &mut RefinedCutCells| {
        assert!(matches!(
            flow.initialize_balanced_inlet(|_| false),
            Err(Error::UnsupportedWallRefinement)
        ));
    };
    let mut flow = make([8, 12, 12], 1., channel(1.), PressureBackend::Multigrid);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    reject(&mut flow);
    flow.enable_two_way_with_pressure_passes(0, 2, 2);
    flow.enable_subface_pressure().unwrap();
    reject(&mut flow);
    let mut faces = channel(1.);
    faces.0[0][0] = pressure(1., 1.);
    let mut no_inlet = make([8, 12, 12], 1., faces, PressureBackend::Multigrid);
    no_inlet.enable_two_way_with_pressure_passes(2, 2, 2);
    no_inlet.enable_subface_pressure().unwrap();
    reject(&mut no_inlet);
}

#[test]
fn a_single_pair_of_artificial_planes_needs_only_two_moments() {
    let mut partial = make([8, 8, 12], 1., channel(1.), PressureBackend::Multigrid);
    assert_eq!(partial.fine().refinement_axes(), [false, false, true]);
    partial.enable_two_way_with_pressure_passes(2, 2, 2);
    partial.enable_subface_pressure().unwrap();
    assert_eq!(partial.initialize_balanced_inlet(|_| false).unwrap(), 2);
    check_moments(&partial);
    let report = partial.step(DT, |_| false).unwrap();
    channel_budget(&report);
    check_moments(&partial);
}

#[test]
fn full_coverage_has_no_moment_constraint_or_extra_passes() {
    let mut flow = make([8; 3], 1., channel(1.), PressureBackend::Multigrid);
    let control = make([8; 3], 1., channel(1.), PressureBackend::Multigrid);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_subface_pressure().unwrap();
    assert_eq!(flow.initialize_balanced_inlet(|_| false).unwrap(), 0);
    same(flow.coarse(), control.coarse());
    same(flow.fine(), control.fine());
    let report = flow.step(DT, |_| false).unwrap();
    assert!(report.subface_pressure.is_none());
    assert_eq!(report.pressure_passes, 0);
    channel_budget(&report);
}

// Fully interior block with local viscosity. The pre-projection normal
// deviations are therefore those in the previous accepted velocities.
fn direct_pressure_rms(flow: &RefinedCutCells, initial: &[Vec<f64>; 3]) -> [f64; 2] {
    let coarse = flow.coarse();
    let fine = flow.fine();
    let outer = coarse.geometry();
    let inner = fine.geometry();
    let pressure = |p| coarse.pressure().unwrap()[outer.cell_index(p).unwrap()];
    let mut samples = Vec::new();
    tiles(flow, |d, sign, p, children| {
        let axis = AXES[d];
        let mut exterior = p;
        exterior[d] -= usize::from(sign < 0.);
        let xc = outer.cell_position(exterior).unwrap();
        let tile = children.map(|q| {
            let mut inside = q;
            inside[d] -= usize::from(sign > 0.);
            let xf = inner.cell_position(inside).unwrap();
            let mut outside = pressure(exterior);
            let k = inner.face_index(axis, q).unwrap();
            let area = fine.cut_cell_geometry().unwrap().open_areas(axis)[k];
            let mut moment = [0.; 3];
            for t in 0..3 {
                if t == d {
                    continue;
                }
                let mut lo = exterior;
                let mut hi = exterior;
                lo[t] -= 1;
                hi[t] += 1;
                let slope = (pressure(hi) - pressure(lo)) / (2. * outer.spacing()[t]);
                outside += (xf[t] - xc[t]) * slope;
                moment[t] = sign * area * (xf[t] - xc[t]);
            }
            let i = inner.cell_index(inside).unwrap();
            let gradient = (fine.pressure().unwrap()[i] - outside) / (xf[d] - xc[d]);
            let predicted = -DT * gradient / fine.density(i).unwrap();
            let applied = fine.velocity(axis)[k] - initial[d][k];
            (area, moment, predicted - applied)
        });
        let mean = tile.iter().map(|(_, _, r)| r).sum::<f64>() / 4.;
        samples.extend(tile.map(|(a, c, r)| (a, c, r - mean)));
    });

    // Fit three orthogonal constraint reactions with equal mass per
    // subface. Only the final RMS uses area weights.
    let area = samples.iter().map(|(a, _, _)| a).sum::<f64>();
    let rms = |rows: &[(f64, [f64; 3], f64)]| {
        (rows.iter().map(|(a, _, r)| a * r * r).sum::<f64>() / area).sqrt()
    };
    let raw = rms(&samples);
    for t in 0..3 {
        let dot = samples.iter().map(|(_, c, r)| c[t] * r).sum::<f64>();
        let norm = samples.iter().map(|(_, c, _)| c[t] * c[t]).sum::<f64>();
        for (_, c, r) in &mut samples {
            *r -= dot / norm * c[t];
        }
    }
    [raw, rms(&samples)]
}

#[test]
fn pressure_passes_reduce_the_free_residual_and_leave_a_constraint_reaction() {
    let mut previous = f64::INFINITY;
    for passes in [1, 4, 12] {
        let mut flow = configured(PressureBackend::Multigrid);
        flow.enable_two_way_with_pressure_passes(2, 2, passes);
        flow.enable_subface_pressure().unwrap();
        flow.initialize_balanced_inlet(|_| false).unwrap();
        let initial = AXES.map(|axis| flow.fine().velocity(axis).to_vec());
        let report = flow.step(DT, |_| false).unwrap();
        assert_eq!(report.fine.dt, DT);
        assert_eq!(report.pressure_passes, passes);
        let subface = report.subface_pressure.unwrap();
        let [raw, free] = direct_pressure_rms(&flow, &initial);
        eprintln!("passes={passes} raw={raw:e} free={free:e} m/s");
        assert!((subface.rms_m_s - raw).abs() < 1e-15);
        assert!((subface.free_rms_m_s.unwrap() - free).abs() < 1e-15);
        assert!(free < 0.1 * previous);
        previous = free;
        if passes == 12 {
            assert!(raw > 1e-9 && raw > 1000. * free);
        }
    }
}
