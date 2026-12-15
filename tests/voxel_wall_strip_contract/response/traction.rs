//! Rebuild only direct wall impulses using patch outputs. This bypasses
//! the viscosity row traversal and its implicit layer bookkeeping.
use super::*;
use std::collections::BTreeMap;

fn velocity_weight(sim: &Simulation, d: usize, q: [usize; 3]) -> f64 {
    let state = sim.state();
    let grid = state.geometry();
    let v = state.cut_cell_geometry().unwrap().fluid_volumes();
    let volume = |p| v[grid.cell_index(p).unwrap()];
    let mut left = q;
    left[d] -= 1;
    let m = RHO * 0.5 * (volume(left) + volume(q));
    let index = grid.face_index(AXES[d], q).unwrap();
    assert!(m > 0.);
    -sim.cut_pressure_impulse_weights(AXES[d]).unwrap()[index] / m
}

fn driven(cut: &CutCellGeometry) -> Simulation {
    let mut s = flow(cut, [1., 0.], 0., LIMIT);
    s.enable_cut_pressure_response(Axis::X, |w| w.area_vector_m2[0] < 0., || false)
        .unwrap();
    s
}

fn scatter_shear(s: &Simulation, cell: [usize; 3], shear: Vector, area: f64) -> f64 {
    let mut force = 0.;
    for (d, stress) in shear.into_iter().enumerate() {
        let mut q = cell;
        let lo = velocity_weight(s, d, q);
        q[d] += 1;
        let hi = velocity_weight(s, d, q);
        force += 0.5 * (lo + hi) * stress * area;
    }
    force
}

#[test]
fn full_cell_reaction_on_both_staggered_faces() {
    let cut = prism(LOW, HIGH);
    let mut s = driven(&cut);
    s.step(DT, |_| false).unwrap();
    let (r, _, loads) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
    let response = r.pressure_response.unwrap();
    let mut check = [0.; 3];
    for (load, patch) in loads.iter().zip(s.state().cut_wall_units()) {
        let u = patch.unwrap();
        let n = u.wall.area_vector_m2.iter().position(|a| *a != 0.).unwrap();
        check[n] += scatter_shear(
            &s,
            u.sample_cell,
            load.shear_pa,
            u.wall.area_vector_m2[n].abs(),
        );
    }
    assert_eq!(response.strip_wall_n, [0.; 3]);
    assert_eq!(response.strip_n, [0.; 3]);
    assert_eq!(response.oblique_n, 0.);
    for (measured, expected) in response.fallback_n.into_iter().zip(check) {
        assert!(expected.abs() > 1e-8 && (measured - expected).abs() < 1e-13);
    }
}

#[test]
fn oblique_wall_contribution_matches_scattered_octahedron_shear() {
    use rheon::mesh_import::import_mesh;
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-octahedron.obj");
    let data = import_mesh(&path, Default::default()).unwrap();
    let mesh =
        CollisionMesh::new(data.vertices, data.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([16; 3], [1. / 16.; 3], [0.; 3]).unwrap();
    let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut s = driven(&cut);
    s.step(DT, |_| false).unwrap();
    let (step, _, loads) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
    let r = step.pressure_response.unwrap();
    let mut expected = 0.;
    for (load, patch) in loads.iter().zip(s.state().cut_wall_units()) {
        let patch = patch.unwrap();
        let [a, b, c] = patch.wall.area_vector_m2;
        assert!(a != 0. && b != 0. && c != 0.);
        expected += scatter_shear(&s, patch.sample_cell, load.shear_pa, a.hypot(b).hypot(c));
    }
    assert_eq!(r.fallback_n, [0.; 3]);
    assert_eq!(r.strip_wall_n, [0.; 3]);
    assert!(expected.abs() > 1e-8 && (r.oblique_n - expected).abs() < 1e-13);
    assert!(r.residual_n.abs() < 1e-9);
}

#[test]
fn direct_strip_wall_links_recovered_from_patch_pairs() {
    let cut = prism(LOW, HIGH);
    let mut s = driven(&cut);
    s.enable_wall_strips(SPLIT).unwrap();
    let mut control = driven(&cut);
    control.enable_planar_wall_traction().unwrap();
    // Both first steps project exactly the same stationary predictor.
    s.step(DT, |_| false).unwrap();
    control.step(DT, |_| false).unwrap();
    for a in AXES {
        assert_eq!(s.state().velocity(a), control.state().velocity(a));
    }
    let (step, _, loads) = s.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (_, _, planar) = control.step_with_open_wall_loads(DT, |_| false).unwrap();
    let response = step.pressure_response.unwrap();
    let mut rows = BTreeMap::new();
    for ((a, b), units) in loads.iter().zip(planar).zip(s.state().cut_wall_units()) {
        let u = units.unwrap();
        let w = u.wall;
        let n = w.area_vector_m2.iter().position(|v| *v != 0.).unwrap();
        let q = [w.cell % 16, w.cell / 16 % 16, w.cell / 256];
        for (t, fraction) in u.strip_fraction.into_iter().enumerate() {
            if fraction == 0. {
                continue;
            }
            let mut row = q;
            row[t] = 0;
            let cells = rows.entry((n, t, row)).or_insert([0.; 16]);
            let shear = a.shear_pa[t] - (1. - fraction) * b.shear_pa[t];
            cells[q[t]] += w.area_vector_m2[n].abs() * shear;
        }
    }
    let mut check = [0.; 3];
    let mut columns = 0;
    for ((n, t, mut q), cells) in rows {
        let begin = LOW[t].ceil() as usize + 1;
        let end = HIGH[t].floor() as usize - 2;
        // Each cell gets half its left and half its right column force.
        // At either end the column beyond the footprint is absent.
        let mut left = 0.;
        for (i, &force) in cells.iter().enumerate().take(end).skip(begin) {
            let right = 2. * force - left;
            q[t] = i + 1;
            check[n] += right * velocity_weight(&s, t, q);
            left = right;
            columns += 1;
        }
        assert!((left - 2. * cells[end]).abs() < 1e-14);
    }
    assert_eq!(columns, s.wall_strip_columns());
    for (measured, expected) in response.strip_wall_n.into_iter().zip(check) {
        assert!(
            expected.abs() > 1e-8 && (measured - expected).abs() < 1e-13,
            "{measured} {expected}"
        );
    }
}
