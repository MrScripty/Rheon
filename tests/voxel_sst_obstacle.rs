//! Independent face counts and shear integrals for full-cell SST walls.
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox, SolidMask,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, NoSlipWalls, OpenBoundaries, OpenFace,
        OpenSstSimulation as Flow, PressureBackend, SstBoundaries, SstInflow, SstProduction,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    },
};

const N: [usize; 3] = [8, 7, 6];
const CELLS: usize = N[0] * N[1] * N[2];
const H: [f64; 3] = [0.125, 0.0625, 0.25];
const LIMIT: usize = 16 << 20;
const RHO: f64 = 1.5;
const NU: f64 = 0.00025;
const DT: f64 = 0.001;
const BASE: SstInflow = SstInflow {
    k: 0.003,
    omega: 4.,
};

#[derive(Clone, Copy)]
enum Obstacle {
    Empty,
    Block,
    Span,
    Mask,
}

fn fresh(shape: Obstacle, limit: usize) -> Simulation {
    let grid = GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap();
    let materials = MaterialPair::new(
        MaterialProperties::new(RHO, RHO * NU).unwrap(),
        MaterialProperties::new(0.5, 0.0125).unwrap(),
    );
    let config = VoxelMaterialConfig {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        memory_limit: limit,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 295.,
        },
    }); 2];
    let periodic = [false, false, matches!(shape, Obstacle::Span)];
    let mut walls = NoSlipWalls::default();
    // The mask provides the only walls in its run.
    walls.0[1][0] = !matches!(shape, Obstacle::Mask);
    let mut physics = VoxelMaterialPhysics {
        periodic_axes: periodic,
        no_slip_walls: walls,
        open_boundaries: open,
        ..Default::default()
    };
    physics.solid_box = match shape {
        Obstacle::Empty => None,
        Obstacle::Block => Some(SolidBox::new(&grid, [2, 2, 1], [5, 4, 4]).unwrap()),
        Obstacle::Span => Some(
            SolidBox::new_with_periodic_axes(&grid, [2, 2, 0], [5, 4, N[2]], periodic).unwrap(),
        ),
        Obstacle::Mask => {
            let cells = [[2, 2, 2], [3, 2, 2], [2, 3, 2], [2, 2, 3], [5, 4, 4]];
            let mask = SolidMask::from_cells(&grid, cells).unwrap();
            return Simulation::new_with_solid_mask(
                grid,
                materials,
                &[1.; CELLS],
                config,
                physics,
                PressureBackend::Cpu,
                &mask,
            )
            .unwrap();
        }
    };
    Simulation::new_with_physics(grid, materials, &[1.; CELLS], config, physics).unwrap()
}

fn enable(sim: Simulation, omega: f64) -> Result<Flow, Error> {
    let mut k = [BASE.k; CELLS];
    let mut w = [omega; CELLS];
    for (i, &phase) in sim.state().liquid_fraction().iter().enumerate() {
        if phase == 0. {
            k[i] = f64::NAN;
            w[i] = f64::NAN;
        }
    }
    let mut boundaries = SstBoundaries::default();
    boundaries.0[0] = [Some(BASE); 2];
    Flow::new(sim, &k, &w, boundaries, SstProduction::StrainWork)
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-11 * expected.abs().max(1e-5),
        "{actual:e} vs {expected:e}"
    );
}

fn check_fields(flow: &Flow, dry: usize) {
    let (k, w) = flow.fields();
    assert_eq!((k.len(), w.len()), (CELLS, CELLS));
    let mut count = 0;
    for (i, &phase) in flow.state().liquid_fraction().iter().enumerate() {
        if phase == 0. {
            count += 1;
            assert_eq!([k[i], w[i]], [0.; 2]);
        } else {
            assert_eq!(phase, 1.);
            assert!(k[i].is_finite() && k[i] > 0. && w[i].is_finite() && w[i] > 0.);
        }
    }
    assert_eq!(count, dry);
}

#[test]
fn scalar_means_and_molecular_wall_flux_use_only_wet_volume_and_exposed_faces() {
    let floor = N[0] * N[2];
    // The block is 3 × 2 × 3. The spanning prism has no end caps.
    // Five mask cells share one pair of faces on each axis.
    for (shape, dry, faces) in [
        (Obstacle::Block, 18, [12, 18 + floor, 12]),
        (Obstacle::Span, 36, [24, 36 + floor, 0]),
        (Obstacle::Mask, 5, [8, 8, 8]),
    ] {
        let mut flow = enable(fresh(shape, LIMIT), BASE.omega).unwrap();
        check_fields(&flow, dry);
        assert_eq!(flow.wall_distance_m([N[0], 0, 0]), None);
        assert_eq!(flow.wall_distance_m([2, 2, 2]), None);
        assert_eq!(flow.wall_distance_m([2, 1, 2]), Some(H[1] / 2.));
        close(
            flow.wall_distance_m([1, 1, 2]).unwrap(),
            H[0].hypot(H[1]) / 2.,
        );

        assert_eq!(flow.step(DT, |_| false).unwrap().dt, DT);
        check_fields(&flow, dry);
        let report = flow.report().unwrap();
        let wet = (CELLS - dry) as f64;
        let mut wall_k = 0.;
        let mut wall_w = 0.;
        for (count, h) in faces.into_iter().zip(H) {
            let weight = count as f64 / wet * 2. * DT * NU / h.powi(2);
            wall_k -= weight * BASE.k;
            wall_w += weight * (800. * NU / (h / 2.).powi(2) - BASE.omega);
        }
        let (k, w) = flow.fields();
        for (balance, start, field, wall) in [
            (report.k, BASE.k, k, wall_k),
            (report.omega, BASE.omega, w, wall_w),
        ] {
            close(balance.before, start);
            close(balance.after, field.iter().sum::<f64>() / wet);
            close(balance.wall, wall);
            assert!(balance.defect < 1e-13 * start);
        }
    }
}

#[test]
fn blocked_initial_velocity_and_cancelled_step_leave_the_accepted_state_intact() {
    let mut flow = enable(fresh(Obstacle::Block, LIMIT), BASE.omega).unwrap();
    // A uniform stream satisfies the external conditions and divergence
    // constraint, but penetrates both X faces of the block.
    assert_eq!(
        flow.initialize_velocity(|axis, _| if axis == Axis::X { 1. } else { 0. }),
        Err(Error::InvalidSettings)
    );
    assert!(flow.state().velocity(Axis::X).iter().all(|&u| u == 0.));
    let initial = (flow.fields().0.to_vec(), flow.fields().1.to_vec());
    assert!(matches!(
        flow.step(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(flow.state().generation(), 0);
    assert_eq!(flow.report(), None);
    assert_eq!(flow.fields(), (&initial.0[..], &initial.1[..]));
    assert_eq!(flow.step(DT, |_| false).unwrap().generation, 1);
}

#[test]
fn periodic_prism_shear_has_molecular_drag_and_matched_bulk_production() {
    let mut flow = enable(fresh(Obstacle::Span, LIMIT), BASE.omega).unwrap();
    // Axial flow independent of Z has no convective change or pressure drop.
    let speed = |x: usize, y: usize| 0.23 + 0.03 * x as f64 - 0.01 * y as f64;
    flow.initialize_velocity(|axis, [x, y, _]| {
        if axis == Axis::Z && !((2..5).contains(&x) && (2..4).contains(&y)) {
            speed(x, y)
        } else {
            0.
        }
    })
    .unwrap();
    let (step, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(step.dt, DT);
    for axis in [Axis::X, Axis::Y] {
        assert!(flow.state().velocity(axis).iter().all(|&u| u == 0.));
    }
    let sides = (2..4).map(|y| speed(1, y) + speed(5, y)).sum::<f64>();
    let ends = (2..5).map(|x| speed(x, 1) + speed(x, 4)).sum::<f64>();
    let drag = 2. * RHO * NU * N[2] as f64 * H[2] * (sides * H[1] / H[0] + ends * H[0] / H[1]);
    close(step.solid_load.unwrap().viscosity.force_n[2], drag);
    close(audit.solid_viscosity_ns[2], DT * drag);
    close(audit.closure_ns[2], 0.);

    // Each wet plane has 49 − 4×2 X links and 48 − 3×3 Y links.
    let strain = 41. * (0.03 / H[0]).powi(2) + 39. * (0.01 / H[1]).powi(2);
    let r = flow.report().unwrap();
    close(r.molecular_bulk_work, DT * NU * strain / 50.);
    assert!(r.strain_production > 0.);
    close(r.strain_production, r.bulk_work - r.molecular_bulk_work);
}

#[test]
fn reversing_streams_across_mask_corners_use_the_incoming_reservoir() {
    let mut flow = enable(fresh(Obstacle::Mask, LIMIT), BASE.omega).unwrap();
    let speed = 0.25;
    flow.initialize_velocity(|axis, [_, y, _]| match (axis, y) {
        (Axis::X, 0 | 1) => speed,
        (Axis::X, 5 | 6) => -speed,
        _ => 0.,
    })
    .unwrap();
    let other = SstInflow { k: 0.01, omega: 3. };
    flow.set_inflow_profile(Axis::X, true, |_| other).unwrap();
    assert_eq!(flow.step(DT, |_| false).unwrap().dt, DT);
    let r = flow.report().unwrap();
    let wet = (CELLS - 5) as f64;
    let sweep = DT * speed / H[0] * (2 * N[2]) as f64 / wet;
    for (budget, old, incoming) in [(r.k, BASE.k, other.k), (r.omega, BASE.omega, other.omega)] {
        close(budget.inflow, sweep * (old + incoming));
        close(budget.outflow, sweep * 2. * old);
    }
    // Each shear layer spans seven interior X edges on six Z slices.
    // At y = 2 two adjacent cells and one single cell remove 3 + 2
    // edges. The isolated obstacle at y = 4 removes two more.
    let edges = (2 * (N[0] - 1) * N[2] - 7) as f64;
    close(
        r.molecular_bulk_work,
        DT * NU * (speed / H[1]).powi(2) * edges / wet,
    );
    assert!(r.strain_production > 0.);
    close(r.strain_production, r.bulk_work - r.molecular_bulk_work);
}

#[test]
fn invalid_wet_omega_is_rejected_and_embedded_distance_is_budgeted() {
    assert!(matches!(
        enable(fresh(Obstacle::Block, LIMIT), 0.),
        Err(Error::InvalidSettings)
    ));
    let extra = |shape| {
        let sim = fresh(shape, LIMIT);
        let base = sim.allocated_bytes();
        let required = enable(sim, BASE.omega).unwrap().allocated_bytes();
        (required, required - base)
    };
    let (required, embedded) = extra(Obstacle::Block);
    assert_eq!(
        embedded - extra(Obstacle::Empty).1,
        CELLS * size_of::<f64>()
    );
    let limit = required - 1;
    assert_eq!(
        enable(fresh(Obstacle::Block, limit), BASE.omega).err(),
        Some(Error::BufferLimit { required, limit })
    );
}
