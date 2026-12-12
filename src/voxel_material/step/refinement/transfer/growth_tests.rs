use super::super::{super::validation::bracket, RefinedCutCells};
use super::*;
use crate::voxel_material::{
    MomentumTransport::{self, Incremental},
    PressureBackend::Multigrid,
    VoxelMaterialPhysics,
};

mod open_moment;

fn grow(flow: &mut RefinedCutCells, padding: [usize; 3]) -> (WallBlock, Simulation, Transfer) {
    grow_with(flow, padding, flow.two_way.into())
}

fn grow_with(
    flow: &mut RefinedCutCells,
    padding: [usize; 3],
    mode: Mode,
) -> (WallBlock, Simulation, Transfer) {
    let cut = flow.coarse().cut_cell_geometry().unwrap();
    let block = WallBlock::cover(cut, padding).unwrap();
    let (mut new, _) =
        RefinedCutCells::make_child(&flow.parent, block, flow.allocated_bytes(), 0).unwrap();
    let result = extend(
        &mut flow.parent,
        &flow.child,
        flow.block,
        &mut new,
        block,
        mode,
        &mut |_| false,
    )
    .unwrap();
    (block, new, result)
}

// Integrate the full composite independently, including the exterior.
fn integral(state: &State, omit: Option<WallBlock>, axis: Axis) -> f64 {
    let grid = state.geometry();
    let [nx, ny, _] = grid.counts();
    let mut result = 0.;
    for (i, &v) in state
        .cut_cell_geometry()
        .unwrap()
        .fluid_volumes()
        .iter()
        .enumerate()
    {
        let mut p = [i % nx, (i / nx) % ny, i / (nx * ny)];
        if v == 0. || omit.is_some_and(|b| b.contains(p)) {
            continue;
        }
        let u = |q| state.velocity(axis)[grid.face_index(axis, q).unwrap()];
        let lower = u(p);
        p[axis.index()] += 1;
        result += 0.5 * (lower + u(p)) * v * state.density(i).unwrap();
    }
    result
}

#[test]
fn growth_balances_an_asymmetric_bracket_and_keeps_old_faces() {
    let mut flow = RefinedCutCells::new(bracket(16, Multigrid, Incremental).0, 2, 0).unwrap();
    flow.enable_two_way();
    flow.step(0.00625, |_| false).unwrap();
    // One pair of planes moves, then all axes span the periodic box.
    for padding in [[2, 2, 3], [4, 4, 4]] {
        let (block, next, result) = grow(&mut flow, padding);
        check_growth(&flow, block, next.state(), result);
    }
}

fn check_growth(flow: &RefinedCutCells, block: WallBlock, new: &State, result: Transfer) {
    let old = flow.fine();
    let volume = |s: &State| {
        sum(s
            .cut_cell_geometry()
            .unwrap()
            .fluid_volumes()
            .iter()
            .copied())
        .unwrap()
    };
    let added = new.grid.cell_len() - old.grid.cell_len();
    assert!((volume(new) - volume(old) - added as f64 * new.grid.cell_volume()).abs() < 1e-14);
    assert!(result.divergence < 1e-8);
    for axis in Axis::ALL {
        let outer = |b| integral(flow.coarse(), Some(b), axis);
        let before = outer(flow.block()) + integral(old, None, axis);
        let after = outer(block) + integral(new, None, axis);
        let delta = result.momentum_change[axis.index()];
        assert!(
            (after - before - delta).abs() < 1e-14,
            "{axis:?} {before} {after} {delta}"
        );
        if new.open_boundaries().0[axis.index()] == [None; 2] {
            assert!((after - before).abs() < 1e-14);
            assert!(delta.abs() < 1e-16);
        }
    }
    check_overlap(flow, block, new);
}

fn check_overlap(flow: &RefinedCutCells, block: WallBlock, new: &State) {
    let old = flow.fine();
    for axis in Axis::ALL {
        let [nx, ny, nz] = old.geometry().face_counts(axis);
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let p = [x, y, z];
                    let q = std::array::from_fn(|d| p[d] + 2 * (flow.block.low[d] - block.low[d]));
                    let i = old.geometry().face_index(axis, p).unwrap();
                    let j = new.geometry().face_index(axis, q).unwrap();
                    assert_eq!(old.velocity(axis)[i], new.velocity(axis)[j]);
                }
            }
        }
    }
}

#[test]
fn transferred_head_is_affine_to_the_physical_box_walls() {
    let (template, _) = bracket(16, Multigrid, Incremental);
    let state = template.state();
    let mut config = template.config;
    config.gravity = [1., -0.5, 0.25];
    let parent = Simulation::new_with_cut_cells(
        state.geometry().clone(),
        state.materials(),
        state.liquid_fraction(),
        config,
        VoxelMaterialPhysics {
            momentum_transport: Incremental,
            ..Default::default()
        },
        Multigrid,
        state.cut_cell_geometry().unwrap(),
    )
    .unwrap();
    let mut flow = RefinedCutCells::new(parent, 2, 0).unwrap();
    flow.enable_two_way();
    flow.step(0.002, |_| false).unwrap();
    for (grid, offset) in [(&mut flow.parent, 2.), (&mut flow.child, -5.)] {
        for i in 0..grid.state.pressure.len() {
            if !grid.state.solid_index(i) {
                grid.state.pressure[i] += offset;
            }
        }
    }
    let (_, next, _) = grow(&mut flow, [4; 3]);
    let s = next.state();
    assert_eq!(s.refinement_axes(), [false; 3]);
    let pressure = s.pressure().unwrap();
    for (i, &p) in pressure.iter().enumerate() {
        if s.solid_index(i) {
            assert_eq!(p, 0.);
            continue;
        }
        let cell = crate::voxel_material::coordinate(s.geometry(), i);
        let head = (0..3)
            .map(|d| config.gravity[d] * cell[d] as f64 * s.geometry().spacing()[d])
            .sum::<f64>();
        assert!((p - pressure[0] - head).abs() < 1e-8, "{cell:?} {p} {head}");
    }
}

// Move opposite rates on adjacent subfaces and close the circulation
// through the connecting tangential face. Neither the four-face sum nor
// either cell's divergence changes. The two rows have unequal strengths.
fn perturb_interfaces(state: &mut State) {
    let cut = state.cut_cell_geometry().unwrap().clone();
    for axis in Axis::ALL {
        let d = axis.index();
        if !state.refinement_axes()[d] {
            continue;
        }
        let tangent = Axis::ALL[(d + 1) % 3];
        for high in [false, true] {
            for (row, rate) in [(0, 1. / 65536.), (1, -1. / 131072.)] {
                let mut first = [0; 3];
                first[d] = if high { state.grid.counts()[d] } else { 0 };
                first[(d + 2) % 3] = row;
                let mut second = first;
                second[tangent.index()] += 1;
                let mut middle = second;
                middle[d] -= usize::from(high);
                for (a, q, change) in [
                    (axis, first, rate),
                    (axis, second, -rate),
                    (tangent, middle, if high { -rate } else { rate }),
                ] {
                    let i = state.grid.face_index(a, q).unwrap();
                    state.velocity[a.index()][i] += change / cut.open_areas(a)[i];
                }
            }
        }
    }
    assert!(max_divergence(state, &mut |_| false).unwrap() < 1e-8);
}

#[test]
fn partial_then_full_growth_keeps_independent_subface_rates() {
    let mut flow = RefinedCutCells::new(bracket(16, Multigrid, Incremental).0, 2, 0).unwrap();
    flow.enable_two_way();
    flow.step(0.002, |_| false).unwrap();
    perturb_interfaces(&mut flow.child.state);
    for padding in [[2, 2, 3], [4; 3]] {
        let (block, next, transfer) = grow(&mut flow, padding);
        check_growth(&flow, block, next.state(), transfer);
        flow.child = next;
        flow.block = block;
    }
}

fn inlet_flow(
    speed_m_s: f64,
    periodic_axes: [bool; 3],
    momentum_transport: MomentumTransport,
    reverse: bool,
) -> RefinedCutCells {
    use crate::voxel_material::{Inflow, OpenBoundaries, OpenFace};
    let (template, _) = bracket(16, Multigrid, Incremental);
    let state = template.state();
    let mut config = template.config;
    config.gravity = [0.; 3];
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet { speed_m_s, inflow }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    if reverse {
        open.0[0].reverse();
    }
    let parent = Simulation::new_with_cut_cells(
        state.geometry().clone(),
        state.materials(),
        state.liquid_fraction(),
        config,
        VoxelMaterialPhysics {
            periodic_axes,
            momentum_transport,
            open_boundaries: open,
            ..Default::default()
        },
        Multigrid,
        state.cut_cell_geometry().unwrap(),
    )
    .unwrap();
    RefinedCutCells::new(parent, 2, 0).unwrap()
}

#[test]
fn cancelled_shell_fill_can_retry_to_physical_inlet_and_periodic_seams() {
    let mut flow = inlet_flow(
        0.0625,
        [false, true, true],
        MomentumTransport::DonorCell,
        false,
    );
    let config = flow.parent.config;
    let open = flow.coarse().open_boundaries();
    flow.enable_two_way();
    flow.step(0.002, |_| false).unwrap();
    perturb_interfaces(&mut flow.child.state);
    let block = WallBlock::cover(flow.coarse().cut_cell_geometry().unwrap(), [4; 3]).unwrap();
    let (mut next, _) =
        RefinedCutCells::make_child(&flow.parent, block, flow.allocated_bytes(), 0).unwrap();
    // Cancel after closing the coarse flux and filling two slices.
    let mut checks = 0;
    flow.parent
        .transport
        .close_flux(&flow.parent.state, config.pressure.divergence_limit, || {
            checks += 1;
            false
        })
        .unwrap();
    let mut visits = 0;
    let cancelled = extend(
        &mut flow.parent,
        &flow.child,
        flow.block,
        &mut next,
        block,
        Mode::TwoWay,
        &mut |_| {
            visits += 1;
            visits == checks + 3
        },
    );
    assert!(matches!(cancelled, Err(Error::Cancelled)));
    let result = extend(
        &mut flow.parent,
        &flow.child,
        flow.block,
        &mut next,
        block,
        Mode::TwoWay,
        &mut |_| false,
    )
    .unwrap();
    check_growth(&flow, block, next.state(), result);
    assert_eq!(next.state().open_boundaries(), open);
    for axis in Axis::ALL {
        let d = axis.index();
        let grid = next.state().geometry();
        for mut p in crate::periodic::lower_plane(grid, d) {
            let u = next.state().velocity(axis);
            let low = u[grid.face_index(axis, p).unwrap()];
            p[d] = grid.counts()[d];
            if axis == Axis::X {
                assert_eq!(low, 0.0625);
            } else {
                assert_eq!(low, u[grid.face_index(axis, p).unwrap()]);
            }
        }
    }
}
