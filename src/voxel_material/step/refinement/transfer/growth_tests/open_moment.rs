//! Independent discrete integration by parts on the newly refined shell.
//! See docs/implementation/voxel-growth-momentum.md for signs and scope.
use super::*;

fn rate(s: &State, a: Axis, p: [usize; 3]) -> f64 {
    let i = s.geometry().face_index(a, p).unwrap();
    s.cut_cell_geometry().unwrap().open_areas(a)[i] * s.velocity(a)[i]
}

// The old block's outward normal points INTO the shell. Count each parent
// face in four quarters and measure x from the centre of the unit cube.
fn interface(flow: &RefinedCutCells) -> (f64, f64) {
    let parent = flow.coarse();
    let fine = flow.fine();
    let mut moment = 0.;
    let mut offsets = 0.;
    for a in Axis::ALL {
        let d = a.index();
        if !fine.refinement_axes()[d] {
            continue;
        }
        for mut q in crate::periodic::lower_plane(fine.geometry(), d) {
            for sign in [-1., 1.] {
                q[d] = if sign < 0. {
                    0
                } else {
                    fine.geometry().counts()[d]
                };
                let p = std::array::from_fn(|j| flow.block().lower()[j] + q[j] / 2);
                let x = parent.geometry().face_position(a, p).unwrap()[0] - 0.5;
                let xf = fine.geometry().face_position(a, q).unwrap()[0] - 0.5;
                let flux = rate(fine, a, q);
                moment += sign * (x * rate(parent, a, p) / 4. - xf * flux);
                offsets += sign * (x - xf) * flux;
            }
        }
    }
    (moment, offsets)
}

fn openings(s: &State) -> [f64; 2] {
    let grid = s.geometry();
    for axis in [Axis::Y, Axis::Z] {
        let d = axis.index();
        for mut q in crate::periodic::lower_plane(grid, d) {
            assert_eq!(rate(s, axis, q), 0.);
            q[d] = grid.counts()[d];
            assert_eq!(rate(s, axis, q), 0.);
        }
    }
    // Compensate before subtracting the coarse and fine through-flows.
    [0, grid.counts()[0]].map(|x| {
        sum(crate::periodic::lower_plane(grid, 0).map(|[_, y, z]| rate(s, Axis::X, [x, y, z])))
            .unwrap()
    })
}

// Only the exterior of the old block contributes. It must be fully wet
// for the staggered momentum identity on each rectangular cell to hold.
fn divergence_moment(s: &State, block: WallBlock, ratio: usize) -> f64 {
    let grid = s.geometry();
    let cut = s.cut_cell_geometry().unwrap();
    let [nx, ny, _] = grid.counts();
    let mut moment = 0.;
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        let p = [i % nx, (i / nx) % ny, i / (nx * ny)];
        if block.contains(p.map(|k| k / ratio)) {
            continue;
        }
        assert_eq!(volume, grid.cell_volume());
        let mut net = 0.;
        for a in Axis::ALL {
            let mut q = p;
            q[a.index()] += 1;
            net += rate(s, a, q) - rate(s, a, p);
        }
        moment += (grid.cell_position(p).unwrap()[0] - 0.5) * net;
    }
    moment
}

#[test]
fn old_flux_moment_predicts_full_coverage_inlet_momentum_jump() {
    // Reference impulses from voxel_wall_refinement cpu-mg 16 2 with
    // --two-way --inlet=0.1 --steps=2 --end-time=0.002 --grow=4,0.0005.
    for (variant, expected) in [
        ("independent", 5.8085938483e-6),
        ("mean", 7.3594703077e-6),
        ("subface", 7.3658274391e-6),
    ] {
        let mut flow = inlet_flow(0.1, [false; 3], MomentumTransport::Centered, false);
        if variant == "independent" {
            flow.enable_two_way_with_independent_advection(2, 2);
        } else {
            flow.enable_two_way_with_pressure_passes(2, 2, 2);
            if variant == "subface" {
                flow.enable_subface_pressure().unwrap();
            }
            flow.enable_viscous_coupling().unwrap();
            assert_eq!(flow.initialize_coupled_inlet(|_| false).unwrap(), 2);
        }
        flow.enable_adaptive_growth(4, 0.0005).unwrap();
        let first = flow.step(0.001, |_| false).unwrap();
        assert_eq!(first.fine.dt, 0.001);
        assert_eq!(first.subface_pressure.is_some(), variant == "subface");
        assert_eq!(flow.fine().refinement_axes(), [true; 3]);
        let (inner, offsets) = interface(&flow);
        let padding = flow.next_padding();
        let (block, next, transfer) = grow(&mut flow, padding);
        let new = next.state();
        let coarse = flow.coarse();
        assert_eq!(new.geometry().counts(), [32; 3]);
        assert_eq!(new.time(), first.fine.time);
        check_overlap(&flow, block, new);

        let [inlet, outlet] = openings(coarse);
        let [fine_in, fine_out] = openings(new);
        let outer = 0.5 * ((fine_out - outlet) + (fine_in - inlet));
        let div =
            divergence_moment(new, flow.block(), 2) - divergence_moment(coarse, flow.block(), 1);
        let rho = coarse.density(0).unwrap();
        let predicted = rho * (inner + outer - div);
        let jump = transfer.momentum_change[0];
        let before =
            integral(coarse, Some(flow.block()), Axis::X) + integral(flow.fine(), None, Axis::X);
        let observed = integral(new, None, Axis::X) - before;
        eprintln!(
            "{variant} jump={jump:e} predicted={predicted:e} inner={inner:e} offsets={offsets:e} outer={outer:e} div={div:e}"
        );
        for q in [inlet, outlet, fine_in, fine_out] {
            assert!((q - 0.1).abs() < 1e-12, "{variant}: {q:e}");
        }
        assert!(div.abs() < 1e-12);
        assert!((observed - predicted).abs() < 1e-14);
        assert!((jump - predicted).abs() < 1e-16);
        assert!((jump - rho * offsets).abs() < 1e-12);
        assert!((jump - expected).abs() < 1e-12);
    }
}

// Compare with the same accepted fields transferred without redistributing
// the outlet speeds. Neither the inlet nor any one outlet tile may gain flux.
fn check_physical_faces(flow: &RefinedCutCells, control: &State, new: &State, reverse: bool) {
    let parent = flow.coarse();
    let [nx, ny, nz] = parent.geometry().counts();
    let outlet = if reverse { 0 } else { nx };
    let inlet = 2 * (nx - outlet);
    let mut changed = false;
    for z in 0..nz {
        for y in 0..ny {
            let mut actual = 0.;
            let mut before = 0.;
            for j in 2 * z..2 * z + 2 {
                for i in 2 * y..2 * y + 2 {
                    let index = new.geometry().face_index(Axis::X, [inlet, i, j]).unwrap();
                    assert_eq!(
                        new.velocity(Axis::X)[index],
                        if reverse { -0.1 } else { 0.1 }
                    );
                    let q = [2 * outlet, i, j];
                    let old = rate(control, Axis::X, q);
                    let next = rate(new, Axis::X, q);
                    changed |= old != next;
                    before += old;
                    actual += next;
                }
            }
            assert!((actual - before).abs() < 1e-18);
            // Already refined outlet tiles retain their own solved rates.
            if !flow.block().contains([outlet.min(nx - 1), y, z]) {
                assert!((actual - rate(parent, Axis::X, [outlet, y, z])).abs() < 1e-12);
            }
        }
    }
    assert!(changed);
}

#[test]
fn balanced_full_growth_preserves_xyz_momentum_and_each_outlet_tile() {
    for (reverse, pad) in [(false, 2), (true, 2), (false, 3)] {
        let mut flow = inlet_flow(0.1, [false; 3], MomentumTransport::Centered, reverse);
        if pad == 3 {
            flow = RefinedCutCells::new(flow.parent, pad, 0).unwrap();
            assert!(!flow.fine().refinement_axes()[0]);
        }
        flow.enable_two_way_with_pressure_passes(2, 2, 2);
        flow.enable_subface_pressure().unwrap();
        flow.enable_viscous_coupling().unwrap();
        assert_eq!(flow.initialize_balanced_inlet(|_| false).unwrap(), 2);
        flow.enable_adaptive_growth(4, 0.0005).unwrap();
        flow.step(0.001, |_| false).unwrap();
        let (inner, offsets) = interface(&flow);
        assert!(inner.abs() < 1e-14 && offsets.abs() < 1e-14);
        let padding = flow.next_padding();
        let (_, control, raw) = grow_with(&mut flow, padding, Mode::TwoWay);
        let (block, next, result) = grow(&mut flow, padding);
        let new = next.state();
        assert_eq!(new.geometry().counts(), [32; 3]);
        check_physical_faces(&flow, control.state(), new, reverse);
        eprintln!(
            "pad={pad} reverse={reverse} before outlet pairs={:?} after={:?} max divergence={:e}",
            raw.momentum_change, result.momentum_change, result.divergence
        );
        assert!(raw.momentum_change[0].abs() < 1e-14);
        assert!(raw.momentum_change[1..].iter().any(|v| v.abs() > 1e-9));
        check_growth(&flow, block, new, result);
        for axis in Axis::ALL {
            let before = integral(flow.coarse(), Some(flow.block()), axis)
                + integral(flow.fine(), None, axis);
            assert!((integral(new, None, axis) - before).abs() < 1e-14);
            assert!(result.momentum_change[axis.index()].abs() < 1e-14);
        }
        let old = flow.block();
        let cancelled = flow.step(0.001, |stage| stage == Stage::BeforeCommit);
        assert!(matches!(cancelled, Err(Error::Cancelled)));
        assert_eq!(flow.block(), old);
        check_overlap(&flow, block, new);
        let retry = flow.step(0.001, |_| false).unwrap();
        assert_eq!(
            retry.transfer_momentum_change_ns,
            Some(result.momentum_change)
        );
        assert_eq!(flow.block(), block);
    }
}
