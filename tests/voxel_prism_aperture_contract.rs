//! Transverse traction on a diamond with two types of partial cell.
//! Rotate the body, inlet and span acceleration together.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CutWallStencil, Inflow, MaterialPair, MaterialProperties, MomentumTransport,
        OpenBoundaries, OpenFace, PressureBackend, RefinedCutCells, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialState as State,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 64 << 20;
const DT: f64 = 1. / 2048.;
const MU: f64 = 0.01;
const H: f64 = 1. / 16.;
const R: f64 = 2.75 * H;

fn rotated<T>(mut v: [T; 3], flow: usize) -> [T; 3] {
    v.rotate_right(flow);
    v
}

fn model(flow: usize, prism: bool, span_acceleration: f64) -> Simulation {
    let grid = GridGeometry::new(
        rotated([24, 16, 4], flow),
        rotated([H, H, 0.25], flow),
        [0.; 3],
    )
    .unwrap();
    let caps = if prism { [0., 1.] } else { [0.25, 0.75] };
    let vertices = caps
        .into_iter()
        .flat_map(|s| {
            [
                [0.75 - R, 0.5, s],
                [0.75, 0.5 - R, s],
                [0.75 + R, 0.5, s],
                [0.75, 0.5 + R, s],
            ]
            .map(|p| rotated(p, flow))
        })
        .collect();
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    let cut = if prism {
        CutCellGeometry::from_periodic_prism(&grid, &mesh, AXES[(flow + 2) % 3], LIMIT)
    } else {
        CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT)
    }
    .unwrap();
    let fluid = MaterialProperties::new(1., MU).unwrap();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[flow] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.25,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let mut sim = Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: rotated([0., 0., span_acceleration], flow),
            memory_limit: LIMIT,
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 1000,
            },
        },
        VoxelMaterialPhysics {
            periodic_axes: rotated([false, false, true], flow),
            open_boundaries: open,
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    sim.enable_integrated_inlet_ramp(2. * DT).unwrap();
    sim
}

fn norm([x, y, z]: [f64; 3]) -> f64 {
    x.hypot(y).hypot(z)
}

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-11,
        "{actual:e} vs {expected:e}"
    );
}

fn check_samples(state: &State, flow: usize) {
    assert!(state.uses_prism_aperture_traction());
    let cut = state.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let h = grid.spacing()[flow];
    let span = (flow + 2) % 3;
    let layers = grid.counts()[span];
    let mut counts = [0; 2];
    for entry in state.cut_wall_units() {
        let units = entry.unwrap();
        let wet = cut.fluid_volumes()[units.wall.cell] / grid.cell_volume();
        // In one quadrant a side traverses floor(R/h) triangular wet
        // corners and one more triangular dry corner. The leg of a wet
        // triangle is ceil(R/h)*h - R. Its midpoint is half an altitude
        // from the wall, measured perpendicular to the 45-degree side.
        let triangular = wet < 0.5;
        counts[usize::from(triangular)] += 1;
        let distance = if triangular {
            let CutWallStencil::PrismAperture {
                transverse_distance_m,
            } = units.stencil
            else {
                panic!("missing aperture rule for wet fraction {wet}")
            };
            let leg = (R / h).ceil() * h - R;
            near(transverse_distance_m, leg / (2. * 2_f64.sqrt()));
            // Project the two measured leg speeds onto the wall tangent.
            // Check actual shear as well as the selected stencil label.
            let k = units.wall.cell;
            let [nx, ny, _] = grid.counts();
            let speed = |d: usize| {
                let lo = [k % nx, k / nx % ny, k / (nx * ny)];
                let mut hi = lo;
                hi[d] += 1;
                let axis = AXES[d];
                let open = |q| cut.open_areas(axis)[grid.face_index(axis, q).unwrap()] > 0.;
                assert_ne!(open(lo), open(hi));
                let face = if open(hi) { hi } else { lo };
                state.velocity(axis)[grid.face_index(axis, face).unwrap()]
            };
            let across = (flow + 1) % 3;
            let s = units.wall.area_vector_m2;
            let tangent = |u: f64, v: f64| (s[flow] * v - s[across] * u) / norm(s);
            near(
                tangent(units.shear_pa[flow], units.shear_pa[across]),
                MU * tangent(speed(flow), speed(across)) / transverse_distance_m,
            );
            transverse_distance_m.max(units.sample_distance_m)
        } else {
            assert_eq!(units.stencil, CutWallStencil::FullCell);
            units.sample_distance_m
        };
        near(units.normal_distance_m, distance);
        assert_eq!(units.strip_fraction, [0.; 3]);
        let friction = norm(units.shear_pa).sqrt();
        near(units.friction_velocity_m_s, friction);
        near(units.y_plus.unwrap(), friction * distance / MU);
    }
    let corners = (R / h).floor() as usize;
    assert_eq!(counts, [4 * layers * (corners + 1), 4 * layers * corners]);
}

#[test]
fn cyclic_prisms_conserve_momentum_and_viscous_work_under_span_acceleration() {
    let mut reference: Option<Vec<f64>> = None;
    for flow in 0..3 {
        let mut sim = model(flow, true, 0.125);
        sim.enable_prism_aperture_traction().unwrap();
        let mut history = Vec::new();
        let span = (flow + 2) % 3;
        for step in 1..=4 {
            let (r, b, loads) = sim.step_with_open_wall_loads(DT, |_| false).unwrap();
            assert_eq!(r.dt, DT);
            assert_eq!(r.generation, step);
            assert!(r.projection.actual_divergence_max < 1e-8);
            near(r.phase_masses[0], 1.5 - 2. * R * R);
            assert_eq!(r.phase_masses[1], 0.);
            near(b.gravity_ns[span], r.phase_masses[0] * DT * 0.125);
            assert!(b.closure_ns.iter().all(|v| v.abs() < 1e-12));
            let v = r.viscosity;
            assert!(DT * v.spectral_bound <= 1.);
            assert!(v.work_error <= v.work_budget);
            assert!(v.identity_error <= v.arithmetic_budget);
            if step > 1 {
                assert!(v.dissipation > 0.);
                assert!(v.kinetic_after < v.kinetic_before + v.prescribed_work_j);
            }
            near(
                v.kinetic_after - v.kinetic_before,
                v.prescribed_work_j - DT * v.dissipation + v.explicit_correction_j,
            );
            let state = sim.state();
            check_samples(state, flow);
            let walls = state.cut_cell_geometry().unwrap().walls();
            assert_eq!(loads.len(), walls.len());
            let mut force = [0.; 3];
            for (wall, load) in walls.iter().zip(loads) {
                let s = wall.area_vector_m2;
                near((0..3).map(|d| s[d] * load.shear_pa[d]).sum(), 0.);
                for (f, tau) in force.iter_mut().zip(load.shear_pa) {
                    *f += norm(s) * tau;
                }
            }
            for (d, f) in force.iter().enumerate() {
                near(*f, r.solid_load.unwrap().viscosity.force_n[d]);
                near(*f * DT, b.solid_viscosity_ns[d]);
            }
            if step > 1 {
                assert!(force[flow] > 0. && force[span] > 0.);
            }
            history.push([force[flow], force[span], v.dissipation]);
        }
        if let Some(expected) = &reference {
            for (a, b) in history.iter().flatten().zip(expected) {
                near(*a, *b);
            }
        } else {
            reference = Some(history.into_iter().flatten().collect::<Vec<_>>());
        }
    }
}

#[test]
fn aperture_traction_requires_a_fresh_periodic_prism_and_excludes_strips() {
    let mut closed = model(0, false, 0.);
    assert_eq!(
        closed.enable_prism_aperture_traction(),
        Err(Error::UnsupportedPrismTraction)
    );
    assert!(!closed.state().uses_prism_aperture_traction());
    let mut late = model(1, true, 0.);
    assert!(!late.state().uses_prism_aperture_traction());
    assert!(
        late.state()
            .cut_wall_units()
            .all(|row| row.unwrap().stencil == CutWallStencil::FullCell)
    );
    late.step(DT, |_| false).unwrap();
    assert_eq!(
        late.enable_prism_aperture_traction(),
        Err(Error::UnsupportedPrismTraction)
    );
    assert!(!late.state().uses_prism_aperture_traction());
    let mut selected = model(2, true, 0.);
    selected.enable_prism_aperture_traction().unwrap();
    assert_eq!(
        selected.enable_wall_strips(4),
        Err(Error::UnsupportedWallStrips)
    );
    assert!(!selected.state().uses_wall_strips());
    check_samples(selected.state(), 2);
}

#[test]
fn nested_child_recomputes_its_aperture_samples_at_fine_spacing() {
    let mut sim = model(0, true, 0.);
    sim.enable_prism_aperture_traction().unwrap();
    let mut nested = RefinedCutCells::new(sim, 2, LIMIT).unwrap();
    let step = nested.step(DT, |_| false).unwrap();
    assert_eq!(step.coarse.dt, step.fine.dt);
    assert_eq!(nested.fine().geometry().spacing()[0], H / 2.);
    check_samples(nested.coarse(), 0);
    check_samples(nested.fine(), 0);
}
