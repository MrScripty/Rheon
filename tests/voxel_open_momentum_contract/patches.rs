//! The interval report samples pressure after projection and wall shear
//! before diffusion. Exercise both axis-aligned and sloping patches.
use super::*;
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, MeshPolicy,
    voxel_material::{
        CutWallLoad, CutWallStencil, CutWallWork, PressureBackend, VoxelMaterialStepReport,
    },
};

fn tetrahedron() -> CutCellGeometry {
    let grid = GridGeometry::new([12; 3], [0.125; 3], [0.; 3]).unwrap();
    let mesh = CollisionMesh::new(
        vec![
            [0.375; 3],
            [1., 0.375, 0.375],
            [0.375, 1., 0.375],
            [0.375, 0.375, 1.],
        ],
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap()
}

fn prism(section: [[f64; 2]; 4]) -> CutCellGeometry {
    let grid = GridGeometry::new([12, 12, 4], [0.125, 0.125, 0.25], [0.; 3]).unwrap();
    let vertices = [0., 1.]
        .into_iter()
        .flat_map(|z| section.map(|[x, y]| [0.75 + x, 0.75 + y, z]))
        .collect();
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    CutCellGeometry::from_periodic_prism(&grid, &mesh, Axis::Z, LIMIT).unwrap()
}

fn driven(
    cut: &CutCellGeometry,
    backend: PressureBackend,
    planar: bool,
    memory_limit: usize,
) -> Simulation {
    let mut open = OpenBoundaries::default();
    open.0[0] = [inlet(0.1), pressure(0.)];
    let grid = cut.geometry();
    let mut sim = Simulation::new_with_cut_cells(
        grid.clone(),
        materials(),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            memory_limit,
            ..config([0.; 3])
        },
        Physics {
            open_boundaries: open,
            periodic_axes: [false, false, cut.spanning_axis() == Some(Axis::Z)],
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
        cut,
    )
    .unwrap();
    if planar {
        sim.enable_planar_wall_traction().unwrap();
    }
    sim.enable_integrated_inlet_ramp(2.5 * DT).unwrap();
    if backend.is_cuda() {
        sim.enable_cuda_bulk(LIMIT).unwrap();
    }
    sim
}

fn length([x, y, z]: [f64; 3]) -> f64 {
    x.hypot(y).hypot(z)
}

fn check_forces(sim: &Simulation, step: &VoxelMaterialStepReport, loads: &[CutWallLoad]) {
    let state = sim.state();
    let walls = state.cut_cell_geometry().unwrap().walls();
    let pressure = state.pressure().unwrap();
    let solid = step.solid_load.unwrap();
    let mut pressure_force = [0.; 3];
    let mut shear_force = [0.; 3];
    let mut shear_torque = [0.; 3];
    let mut area_sum = 0.;
    let mut weighted_sum = 0.;
    let mut peak = 0_f64;
    assert_eq!(loads.len(), walls.len());
    for (wall, load) in walls.iter().zip(loads) {
        assert_eq!(load.cell_pressure_pa, pressure[wall.cell]);
        let normal_area = wall.area_vector_m2;
        let area = length(normal_area);
        let shear = load.shear_pa;
        let arm: [f64; 3] = std::array::from_fn(|d| wall.centroid_m[d] - solid.center_m[d]);
        let mut normal_force = 0.;
        for d in 0..3 {
            normal_force += shear[d] * normal_area[d];
            pressure_force[d] -= load.pressure_pa * normal_area[d];
            shear_force[d] += shear[d] * area;
            // Uniform shear acts at the centroid. Linear pressure moments
            // also depend on the within-patch covariance.
            let i = (d + 1) % 3;
            let j = (d + 2) % 3;
            shear_torque[d] += area * (arm[i] * shear[j] - arm[j] * shear[i]);
        }
        assert!((normal_force / area).abs() < 1e-12);
        area_sum += area;
        weighted_sum += area * length(shear);
        peak = peak.max(length(shear));
    }
    let summary = step.viscosity.cut_wall_shear.unwrap();
    close(peak, summary.peak_magnitude_pa);
    close(weighted_sum / area_sum, summary.mean_magnitude_pa);
    for d in 0..3 {
        assert!((pressure_force[d] - solid.pressure.force_n[d]).abs() < 1e-12);
        assert!((shear_force[d] - solid.viscosity.force_n[d]).abs() < 1e-12);
        assert!((shear_torque[d] - solid.viscosity.torque_n_m[d]).abs() < 1e-12);
    }
}

#[test]
fn hydrostatic_pressure_is_evaluated_at_each_patch_centroid() {
    let cut = tetrahedron();
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let g = 0.25;
    let head = |x: f64| 1.25 + RHO * g * x;
    let mut open = OpenBoundaries::default();
    open.0[0] = [pressure(head(0.)), pressure(head(1.5))];
    let mut sim = Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        config([g, 0., 0.]),
        Physics {
            open_boundaries: open,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    let (step, audit, loads) = sim.step_with_open_wall_loads(DT, |_| false).unwrap();
    check_stages(audit);
    check_forces(&sim, &step, &loads);
    for (load, wall) in loads.iter().zip(cut.walls()) {
        close(load.pressure_pa, head(wall.centroid_m[0]));
        let x = (wall.cell % grid.counts()[0]) as f64 + 0.5;
        close(load.cell_pressure_pa, head(x * grid.spacing()[0]));
        assert_eq!(load.shear_pa, [0.; 3]);
    }
    let volume = 0.625_f64.powi(3) / 6.;
    close(audit.solid_pressure_ns[0], -RHO * g * volume * step.dt);
    let (_, _, work) = sim.step_with_open_wall_work(DT, |_| false).unwrap();
    assert_eq!(work.shear_dissipation_w, vec![0.; cut.walls().len()]);
}

#[test]
fn shear_power_uses_the_viscous_stage_and_includes_each_tied_anchor() {
    let r = 2.5 * 0.125;
    let diamond = prism([[-r, 0.], [0., -r], [r, 0.], [0., r]]);
    for cut in [tetrahedron(), diamond] {
        let prism = cut.spanning_axis().is_some();
        let mut bulk: Option<(f64, f64)> = None;
        let mut tied = false;
        for enhanced in [false, true] {
            let new = || {
                let mut sim = driven(&cut, PressureBackend::Multigrid, enhanced && !prism, LIMIT);
                if enhanced && prism {
                    sim.enable_prism_corner_traction().unwrap();
                }
                sim
            };
            let mut sim = new();
            let (step, audit, work) = sim.step_with_open_wall_work(DT, |_| false).unwrap();
            let (control, expected, loads) =
                new().step_with_open_wall_loads(DT, |_| false).unwrap();
            assert_eq!(step.dt, DT);
            assert_eq!(step.solid_load, control.solid_load);
            assert_eq!(step.viscosity.dissipation, control.viscosity.dissipation);
            assert_eq!(audit, expected);
            assert_eq!(work.loads, loads);
            assert_eq!(work.shear_dissipation_w.len(), cut.walls().len());
            let mut total = 0.;
            for ((load, power), row) in work
                .loads
                .iter()
                .zip(work.shear_dissipation_w)
                .zip(sim.state().cut_wall_units())
            {
                assert!(power >= 0.);
                total += power;
                let sample = row.unwrap();
                if sample.stencil == CutWallStencil::FullCell {
                    // One anchor has power A d |tau|² / mu. For tied
                    // anchors this is a lower bound by convexity.
                    let area = length(sample.wall.area_vector_m2);
                    let single =
                        area * sample.sample_distance_m * length(load.shear_pa).powi(2) / MU;
                    if prism {
                        assert!(power >= single - 1e-14);
                        tied |= power - single > 1e-12;
                    } else {
                        assert!((power - single).abs() < 1e-14);
                    }
                }
            }
            assert!(total > 0. && total < step.viscosity.dissipation);
            // The first trial sees identical transported velocities and
            // bulk strains. Only the wall operator changes between runs.
            let remainder = step.viscosity.dissipation - total;
            if let Some((previous, wall)) = bulk {
                assert!((remainder - previous).abs() < 1e-13);
                assert!((total - wall).abs() > 1e-10);
            }
            bulk = Some((remainder, total));
        }
        assert_eq!(tied, prism);
    }
}

#[test]
fn ramp_uses_viscous_stage_shear_and_leaves_the_ordinary_trajectory_unchanged() {
    let cut = tetrahedron();
    for planar in [false, true] {
        let new = || driven(&cut, PressureBackend::Multigrid, planar, LIMIT);
        let mut flow = new();
        let mut reference = new();
        let mut gap = 0_f64;
        let mut planar_seen = false;
        for _ in 0..3 {
            let (step, audit, loads) = flow.step_with_open_wall_loads(DT, |_| false).unwrap();
            let (control, expected) = reference.step_with_open_momentum(DT, |_| false).unwrap();
            assert_eq!(step.solid_load, control.solid_load);
            assert_eq!(audit, expected);
            assert_eq!(flow.state().pressure(), reference.state().pressure());
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                assert_eq!(
                    flow.state().velocity(axis),
                    reference.state().velocity(axis)
                );
            }
            check_stages(audit);
            check_forces(&flow, &step, &loads);
            for (load, row) in loads.iter().zip(flow.state().cut_wall_units()) {
                let endpoint = row.unwrap();
                planar_seen |= endpoint.stencil != CutWallStencil::FullCell;
                let delta = std::array::from_fn(|d| endpoint.shear_pa[d] - load.shear_pa[d]);
                gap = gap.max(length(delta));
            }
        }
        eprintln!(
            "PATCHES planar={planar} count={} max_endpoint_shear_gap={gap:e} Pa",
            cut.walls().len()
        );
        assert_eq!(planar_seen, planar);
        assert!(gap > 1e-6);
    }
}

#[test]
fn patch_capture_is_transactional_and_honors_its_payload_limit() {
    let cut = tetrahedron();
    let new = |limit| driven(&cut, PressureBackend::Multigrid, true, limit);
    let mut reference = new(LIMIT);
    let bytes = reference.allocated_bytes();
    assert_eq!(size_of::<CutWallLoad>(), 40);
    let required = bytes + 40 * cut.walls().len();
    let limit = required - 1;
    let mut tight = new(limit);
    assert!(matches!(
        tight.step_with_open_wall_loads(DT, |_| false),
        Err(Error::BufferLimit { required: r, limit: l }) if (r, l) == (required, limit)
    ));
    assert_eq!(tight.state().generation(), 0);
    assert!(tight.last_report().is_none());
    tight.step_with_open_momentum(DT, |_| false).unwrap();

    let mut exact = new(required);
    for point in [Stage::Viscosity, Stage::BeforeCommit] {
        assert!(matches!(
            exact.step_with_open_wall_loads(DT, |stage| stage == point),
            Err(Error::Cancelled)
        ));
        assert_eq!(exact.state().generation(), 0);
        assert!(exact.last_report().is_none());
        assert_eq!(exact.allocated_bytes(), bytes);
    }
    let (_, audit, loads) = exact.step_with_open_wall_loads(DT, |_| false).unwrap();
    let (_, expected, clean) = reference.step_with_open_wall_loads(DT, |_| false).unwrap();
    assert_eq!(audit, expected);
    assert_eq!(loads, clean);
    assert_eq!(exact.allocated_bytes(), bytes);
}

#[test]
fn rejected_intervals_leave_no_stale_wall_samples() {
    let cut = tetrahedron();
    let new = || driven(&cut, PressureBackend::Multigrid, true, LIMIT);
    let (step, audit, loads) = new().step_with_open_wall_loads(1., |_| false).unwrap();
    assert!(step.attempts > 1);
    let (control, expected, clean) = new().step_with_open_wall_loads(step.dt, |_| false).unwrap();
    assert_eq!(control.attempts, 1);
    assert_eq!(audit, expected);
    assert_eq!(loads, clean);
}

#[test]
fn wall_work_budgets_both_vectors_and_replaces_discarded_samples() {
    let cut = tetrahedron();
    let new = |limit| driven(&cut, PressureBackend::Multigrid, true, limit);
    let mut control = new(LIMIT);
    let bytes = control.allocated_bytes();
    let required = bytes + (size_of::<CutWallLoad>() + size_of::<f64>()) * cut.walls().len();
    let limit = required - 1;
    let mut tight = new(limit);
    assert!(matches!(
        tight.step_with_open_wall_work(DT, |_| false),
        Err(Error::BufferLimit { required: r, limit: l }) if (r, l) == (required, limit)
    ));
    assert_eq!(tight.state().generation(), 0);
    tight.step_with_open_wall_loads(DT, |_| false).unwrap();

    let mut exact = new(required);
    for point in [Stage::Viscosity, Stage::BeforeCommit] {
        assert!(matches!(
            exact.step_with_open_wall_work(DT, |stage| stage == point),
            Err(Error::Cancelled)
        ));
        assert_eq!(exact.state().generation(), 0);
        assert!(exact.last_report().is_none());
        assert_eq!(exact.allocated_bytes(), bytes);
    }
    let (step, audit, work) = exact.step_with_open_wall_work(1., |_| false).unwrap();
    assert!(step.attempts > 1);
    let (direct, expected, clean) = control
        .step_with_open_wall_work(step.dt, |_| false)
        .unwrap();
    assert_eq!(direct.attempts, 1);
    assert_eq!(audit, expected);
    assert_eq!(work, clean);
    let CutWallWork {
        loads,
        shear_dissipation_w,
    } = work;
    assert_eq!(loads.len(), cut.walls().len());
    assert_eq!(shear_dissipation_w.len(), loads.len());
    assert_eq!(exact.allocated_bytes(), bytes);
}

#[test]
fn implicit_wall_strips_reject_explicit_work_but_retain_interval_loads() {
    let r = 2.5 * 0.125;
    let square = prism([[-r, -r], [r, -r], [r, r], [-r, r]]);
    let mut sim = driven(&square, PressureBackend::Multigrid, true, LIMIT);
    sim.enable_wall_strips(4).unwrap();
    assert!(matches!(
        sim.step_with_open_wall_work(DT, |_| false),
        Err(Error::UnsupportedOpenMomentum)
    ));
    assert_eq!(sim.state().generation(), 0);
    assert!(sim.last_report().is_none());
    sim.step_with_open_wall_loads(DT, |_| false).unwrap();
}

#[test]
fn non_cut_grids_reject_patch_capture_before_advancing() {
    let mut sim = starting_channel(2. * DT);
    assert!(matches!(
        sim.step_with_open_wall_work(DT, |_| false),
        Err(Error::UnsupportedOpenMomentum)
    ));
    assert!(matches!(
        sim.step_with_open_wall_loads(DT, |_| false),
        Err(Error::UnsupportedOpenMomentum)
    ));
    assert_eq!(sim.state().generation(), 0);
    assert!(sim.last_report().is_none());
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_bulk_reproduces_each_patch_load() {
    let cut = tetrahedron();
    let mut host = driven(&cut, PressureBackend::Multigrid, true, LIMIT);
    let mut device = driven(&cut, PressureBackend::CudaMultigrid, true, LIMIT);
    let mut pressure_error = 0_f64;
    let mut shear_error = 0_f64;
    for _ in 0..3 {
        let (_, _, expected) = host.step_with_open_wall_loads(DT, |_| false).unwrap();
        let (step, audit, actual) = device.step_with_open_wall_loads(DT, |_| false).unwrap();
        check_stages(audit);
        check_forces(&device, &step, &actual);
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().zip(expected) {
            pressure_error = pressure_error.max((a.pressure_pa - b.pressure_pa).abs());
            close(a.cell_pressure_pa, b.cell_pressure_pa);
            let delta = std::array::from_fn(|d| a.shear_pa[d] - b.shear_pa[d]);
            shear_error = shear_error.max(length(delta));
        }
    }
    eprintln!(
        "PATCHES CPU/CUDA peak pressure difference {pressure_error:e} Pa, shear difference {shear_error:e} Pa"
    );
    assert!(pressure_error < 1e-9 && shear_error < 1e-9);
    let (_, _, expected) = host.step_with_open_wall_work(DT, |_| false).unwrap();
    let (step, audit, actual) = device.step_with_open_wall_work(DT, |_| false).unwrap();
    check_stages(audit);
    check_forces(&device, &step, &actual.loads);
    assert_eq!(actual.shear_dissipation_w.len(), cut.walls().len());
    for (a, b) in actual
        .shear_dissipation_w
        .iter()
        .zip(expected.shear_dissipation_w)
    {
        assert!((a - b).abs() < 1e-12);
    }
}
