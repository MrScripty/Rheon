//! Coverage from the exact solid outlines, independently of the strip builder.
use super::*;
use rheon::voxel_material::CutWallStencil;

type Cell = [usize; 3];

fn build(cut: &CutCellGeometry) -> Simulation {
    let open = openings(true, 1.);
    let mut flow = model(cut, PressureBackend::Multigrid, LIMIT, MU, 1., open);
    flow.enable_integrated_inlet_ramp(2.5 * DT).unwrap();
    flow
}

fn check_coverage(
    flow: &Simulation,
    columns: usize,
    conflicts: usize,
    allowed: impl Fn(usize, Cell) -> bool,
) {
    assert_eq!(flow.wall_strip_columns(), columns);
    assert_eq!(flow.wall_strip_conflicts(), conflicts);
    let mut counted = 0.;
    for item in flow.state().cut_wall_units() {
        let units = item.unwrap();
        let da = units.wall.area_vector_m2;
        let n = da.iter().position(|&a| a != 0.).unwrap();
        let i = units.wall.cell;
        let q = [i % 16, i / 16 % 16, i / 256];
        // One half of this footprint per eligible adjacent pair. Neither
        // a clipped remnant nor an isolated full footprint forms a pair.
        let expected: Vector = std::array::from_fn(|d| {
            if n == d || !allowed(n, q) {
                return 0.;
            }
            let mut left = q;
            let mut right = q;
            left[d] -= 1;
            right[d] += 1;
            0.5 * (usize::from(allowed(n, left)) + usize::from(allowed(n, right))) as f64
        });
        assert_eq!(units.strip_fraction, expected, "normal {n} at {q:?}");
        if expected != [0.; 3] {
            assert_ne!(units.stencil, CutWallStencil::FullCell);
        }
        // A complete footprint may be split between source triangles.
        let area = H[(n + 1) % 3] * H[(n + 2) % 3];
        counted += da[n].abs() / area * units.strip_fraction.iter().sum::<f64>();
    }
    assert!((counted - columns as f64).abs() < 1e-10);
}

fn rectangle(low: Vector, high: Vector, margin: usize) -> impl Fn(usize, Cell) -> bool {
    move |n, q| {
        (0..3).filter(|&d| d != n).all(|d| {
            let full = low[d].ceil() as usize + margin..high[d].floor() as usize - margin;
            full.contains(&q[d])
        })
    }
}

// At a reentrant corner one face of a full-cell tangent sample can
// be held fixed by a perpendicular wall. It carries half the force.
fn constrained_force(sim: &Simulation, loads: &[CutWallLoad]) -> Vector {
    let cut = sim.state().cut_cell_geometry().unwrap();
    let mut blocked = [0.; 3];
    for (units, load) in sim.state().cut_wall_units().zip(loads) {
        let u = units.unwrap();
        if u.stencil != CutWallStencil::FullCell {
            continue;
        }
        let [x, y, z] = u.wall.area_vector_m2;
        let area = x.hypot(y).hypot(z);
        for (d, axis) in AXES.into_iter().enumerate() {
            if u.wall.area_vector_m2[d] != 0. {
                continue;
            }
            let mut high = u.sample_cell;
            high[d] += 1;
            for face in [u.sample_cell, high] {
                let k = cut.geometry().face_index(axis, face).unwrap();
                if cut.open_areas(axis)[k] == 0. {
                    blocked[d] += 0.5 * load.shear_pa[d] * area;
                }
            }
        }
    }
    blocked
}

fn capture(sim: &mut Simulation) -> Vec<CutWallLoad> {
    let (step, audit, loads) = sim.step_with_open_wall_loads(DT, |_| false).unwrap();
    assert_eq!(step.dt, DT);
    let v = step.viscosity;
    assert!(v.dissipation > 0.);
    assert_eq!(v.implicit_damping_j > 0., sim.state().uses_wall_strips());
    for (d, force) in constrained_force(sim, &loads).into_iter().enumerate() {
        assert!((v.constrained_solid_shear_n[d] - force).abs() < 2e-11);
        assert!((audit.constrained_shear_ns[d] + DT * force).abs() < 2e-11);
    }
    loads::check(sim, step, audit, &loads);
    loads
}

#[test]
fn remove_only_the_margin_on_a_translated_prism() {
    let cut = prism(LOW, HIGH);
    let mut inset = build(&cut);
    let mut edge = build(&cut);
    inset.enable_wall_strips(SPLIT).unwrap();
    edge.enable_edge_wall_strips(SPLIT).unwrap();
    // The full tangential extents are 5 × 6 × 6 cells. The old inset
    // leaves 3 × 4 × 4. A rectangle a × b supplies (a-1)b + a(b-1) pairs.
    check_coverage(&inset, 116, 0, rectangle(LOW, HIGH, 1));
    check_coverage(&edge, 316, 0, rectangle(LOW, HIGH, 0));
    let old = capture(&mut inset);
    let new = capture(&mut edge);
    let mut changed = [[false; 2]; 3];
    let mut uncovered = 0;
    for ((before, after), (a, b)) in inset
        .state()
        .cut_wall_units()
        .zip(edge.state().cut_wall_units())
        .zip(old.iter().zip(&new))
    {
        let (before, after) = (before.unwrap(), after.unwrap());
        let da = after.wall.area_vector_m2;
        let n = da.iter().position(|&v| v != 0.).unwrap();
        for d in 0..3 {
            let difference = (a.shear_pa[d] - b.shear_pa[d]).abs();
            if after.strip_fraction[d] == 0. {
                // Same predictor, same explicit fallback even though the
                // projected endpoint can differ between wall treatments.
                assert!(difference < 1e-12);
                uncovered += usize::from(d != n && a.shear_pa[d].abs() > 1e-8);
            } else if before.strip_fraction[d] == 0. {
                changed[n][usize::from(da[n] > 0.)] |= difference > 1e-8;
            }
        }
    }
    assert!(uncovered > 0 && changed.into_iter().flatten().all(|hit| hit));
}

#[test]
fn a_single_complete_pair_suffices_but_one_cell_and_a_remnant_do_not() {
    let low = [4.25; 3];
    let high = [7.75, 6.75, 6.75];
    let mut pair = build(&prism(low, high));
    assert_eq!(
        pair.enable_wall_strips(SPLIT),
        Err(Error::UnsupportedWallStrips)
    );
    pair.enable_edge_wall_strips(SPLIT).unwrap();
    // Only X has two intact cells. Each Y and Z plane gets one X pair.
    check_coverage(&pair, 4, 0, rectangle(low, high, 0));
    let mut isolated = build(&prism(low, [6.75; 3]));
    assert_eq!(
        isolated.enable_edge_wall_strips(SPLIT),
        Err(Error::UnsupportedWallStrips)
    );
    assert!(!isolated.state().uses_wall_strips());
}

pub(super) fn slot(grid: &GridGeometry) -> CutCellGeometry {
    // C extruded from z=4 to 12. Two shelves face each other across
    // y=5..10. Their four-velocity columns meet inside this gap.
    let outline = [
        [2., 2.],
        [14., 2.],
        [14., 5.],
        [4., 5.],
        [4., 10.],
        [14., 10.],
        [14., 14.],
        [2., 14.],
    ];
    let vertices = [4., 12.]
        .into_iter()
        .flat_map(|z| {
            outline
                .into_iter()
                .map(move |[x, y]| [x * H[0], y * H[1], z * H[2]])
        })
        .collect();
    let mut triangles = Vec::new();
    for [a, b, c] in [
        [0, 1, 2],
        [0, 2, 3],
        [0, 3, 4],
        [0, 4, 7],
        [4, 5, 6],
        [4, 6, 7],
    ] {
        triangles.extend([[c, b, a], [a + 8, b + 8, c + 8]]);
    }
    for i in 0..8 {
        let j = (i + 1) % 8;
        triangles.extend([[i, j, j + 8], [i, j + 8, i + 8]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap();
    CutCellGeometry::from_closed_mesh(grid, &mesh, LIMIT).unwrap()
}

#[test]
fn both_sides_of_an_overlapping_slot_revert_to_the_wall_operator() {
    let cut = slot(&GridGeometry::new([16; 3], H, [0.; 3]).unwrap());
    let mut inset = build(&cut);
    let mut edge = build(&cut);
    inset.enable_wall_strips(SPLIT).unwrap();
    edge.enable_edge_wall_strips(SPLIT).unwrap();
    let cap =
        |x, y| (2..14).contains(&x) && (2..14).contains(&y) && (x < 4 || !(5..10).contains(&y));
    // Only the Z caps have four layers of exterior clearance. Removing
    // the inset gives 82 X pairs and 72 Y pairs per cap, up from 27+12.
    // Inside the slot each shelf has an 8 × 8 candidate region (7 × 6
    // inset). The return at x=4 has one row of 7 Z pairs (5 inset).
    check_coverage(&inset, 2 * (27 + 12), 2 * 71 + 5, |n, [x, y, _]| {
        n == 2 && cap(x, y) && cap(x - 1, y) && cap(x + 1, y) && cap(x, y - 1) && cap(x, y + 1)
    });
    check_coverage(&edge, 2 * (82 + 72), 2 * 112 + 7, |n, [x, y, _]| {
        n == 2 && cap(x, y)
    });
    let before = endpoint(&edge);
    assert!(matches!(
        edge.step_with_open_wall_loads(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(before, endpoint(&edge));
    assert!(edge.last_report().is_none());
    let mut control = build(&cut);
    control.enable_planar_wall_traction().unwrap();
    let reference = capture(&mut control);
    let blocked = constrained_force(&control, &reference);
    assert!(blocked[0].abs() > 1e-5 && blocked[1].abs() > 1e-7);
    for sim in [&mut inset, &mut edge] {
        let mut loaded = [false; 2];
        for ((wall, a), b) in cut.walls().iter().zip(&reference).zip(capture(sim)) {
            let sign = wall.area_vector_m2[1];
            if sign == 0. || !matches!(wall.cell / 16 % 16, 5 | 9) {
                continue;
            }
            for d in 0..3 {
                assert!((a.shear_pa[d] - b.shear_pa[d]).abs() < 1e-12);
            }
            loaded[usize::from(sign > 0.)] |= a.shear_pa[0].abs() > 1e-8;
        }
        assert_eq!(loaded, [true; 2]);
    }
}

#[test]
fn composite_momentum_counts_the_fine_corner_constraint_once() {
    use rheon::voxel_material::RefinedCutCells;

    // Double the parent spacing around the same centre. The fine grid
    // recovers the original aligned slot with uncovered parent on all sides.
    let grid = GridGeometry::new([16; 3], H.map(|h| 2. * h), H.map(|h| -8. * h)).unwrap();
    let mut parent = build(&slot(&grid));
    parent.enable_planar_wall_traction().unwrap();
    let mut flow = RefinedCutCells::new(parent, 2, 0).unwrap();
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    assert_eq!(flow.fine().geometry().spacing(), H);
    let (report, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    let blocked = report.fine.viscosity.constrained_solid_shear_n;
    assert!(blocked[0].abs() > 1e-5 && blocked[1].abs() > 1e-8);
    for (d, force) in blocked.into_iter().enumerate() {
        assert!((audit.balance.constrained_shear_ns[d] + report.fine.dt * force).abs() < 1e-13);
        assert!(audit.balance.closure_ns[d].abs() < 1e-11);
    }
}
