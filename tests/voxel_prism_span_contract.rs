//! A periodic prism preserves identical cross sections through the complete
//! open flow step. Plane-dependent data must still solve the 3D problem.
use rheon::{
    Axis, GridGeometry, OperatorError, PressureSettings, SolidBox,
    voxel_material::{
        Inflow, MaterialPair, MaterialProjectionWorkspace, MaterialProperties, MomentumTransport,
        OpenBoundaries, OpenFace, PressureBackend, ProjectionReport, VoxelMaterialConfig,
        VoxelMaterialError, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 16 << 20;
const DT: f64 = 1. / 64.;
const PRESSURE: PressureSettings = PressureSettings {
    relative_residual: 0.,
    absolute_residual: 1e-11,
    divergence_limit: 1e-8,
    max_iterations: 1000,
};

fn points([nx, ny, nz]: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..nz).flat_map(move |k| (0..ny).flat_map(move |j| (0..nx).map(move |i| [i, j, k])))
}

fn prism(
    backend: PressureBackend,
    span: usize,
    reverse: bool,
    stratified: bool,
) -> VoxelMaterialSimulation {
    let flow = (span + 1) % 3;
    // The odd span also exercises coarsening across uneven blocks.
    let rotate = |mut a: [usize; 3]| {
        a.rotate_right(flow);
        a
    };
    let grid = GridGeometry::new(
        rotate([16, 8, 5]).map(|n| n as u64),
        rotate([8, 8, 5]).map(|n| 1. / n as f64),
        [0.; 3],
    )
    .unwrap();
    let mut periodic = [false; 3];
    periodic[span] = true;
    let prism =
        SolidBox::new_with_periodic_axes(&grid, rotate([5, 3, 0]), rotate([7, 5, 5]), periodic)
            .unwrap();
    let mut open = OpenBoundaries::default();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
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
    if reverse {
        open.0[flow].reverse();
    }
    let fractions: Vec<_> = points(grid.counts())
        .map(|p| if stratified && p[span] == 2 { 0. } else { 1. })
        .collect();
    let fluid = MaterialProperties::new(1., 0.01).unwrap();
    let gas = MaterialProperties::new(0.5, 0.01).unwrap();
    let mut sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::new(fluid, gas),
        &fractions,
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PRESSURE,
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            open_boundaries: open,
            periodic_axes: periodic,
            solid_box: Some(prism),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
    )
    .unwrap();
    sim.enable_integrated_inlet_ramp(4. * DT).unwrap();
    sim
}

fn check_projection(
    grid: &GridGeometry,
    velocity: [&[f64]; 3],
    report: ProjectionReport,
    limit: f64,
) {
    // For these uncut cells, the integrated pressure residual is the
    // corrected outward volume flux divided by the accepted step.
    let mut squares = 0.;
    for p in points(grid.counts()) {
        let mut div = 0.;
        for (d, a) in AXES.into_iter().enumerate() {
            let mut upper = p;
            upper[d] += 1;
            let v = |q| velocity[d][grid.face_index(a, q).unwrap()];
            div += (v(upper) - v(p)) / grid.spacing()[d];
        }
        assert!(div.abs() <= PRESSURE.divergence_limit, "{p:?}: {div}");
        squares += (div * grid.cell_volume() / DT).powi(2);
    }
    assert!(report.actual_divergence_max <= PRESSURE.divergence_limit);
    assert!(report.pressure.predicted_divergence_max <= PRESSURE.divergence_limit);
    assert!(report.pressure.true_residual_l2 <= limit);
    // Allow for cancellation when differencing the corrected velocities.
    assert!(squares.sqrt() <= limit * 1.001);
}

fn run_prism(backend: PressureBackend) {
    for span in 0..3 {
        for reverse in [false, true] {
            let flow = (span + 1) % 3;
            let mut sim = prism(backend, span, reverse, false);
            let mut swept = 0.;
            for step in 1..=8 {
                let (r, b) = sim.step_with_open_momentum(DT, |_| false).unwrap();
                assert_eq!(r.dt, DT);
                assert!(b.closure_ns.iter().all(|v| v.abs() < 1e-12));
                assert!((r.phase_masses[0] - 1.9375).abs() < 1e-12);
                assert_eq!(r.phase_masses[1], 0.);
                let ends = r.transport.open_exchange[flow];
                let inflow = ends[usize::from(reverse)].volume_in_m3[0];
                let outlet = ends[usize::from(!reverse)];
                assert!((inflow + outlet.volume_in_m3[0] - outlet.volume_out_m3[0]).abs() < 1e-13);
                swept += inflow;
                if step == 4 {
                    assert!((swept - 1. / 128.).abs() < 1e-13);
                }
                let s = sim.state();
                let g = s.geometry();
                let base = |mut p: [usize; 3]| {
                    p[span] = 0;
                    p
                };
                let pressure = s.pressure().unwrap();
                for p in points(g.counts()) {
                    let value = |q| pressure[g.cell_index(q).unwrap()];
                    assert_eq!(
                        value(p),
                        value(base(p)),
                        "pressure at {p:?}, span {span}, step {step}"
                    );
                }
                for (d, a) in AXES.into_iter().enumerate() {
                    for p in points(g.face_counts(a)) {
                        let value = |q| s.velocity(a)[g.face_index(a, q).unwrap()];
                        let expected = if d == span { 0. } else { value(base(p)) };
                        assert_eq!(
                            value(p),
                            expected,
                            "{a:?} at {p:?}, span {span}, step {step}"
                        );
                    }
                }
                check_projection(
                    g,
                    AXES.map(|a| s.velocity(a)),
                    r.projection,
                    PRESSURE.absolute_residual,
                );
            }
            assert!((swept - 3. / 128.).abs() < 1e-13);
        }
    }
}

#[test]
fn every_prism_orientation_preserves_identical_planes_and_zero_span_speed() {
    run_prism(PressureBackend::Multigrid);
}

#[test]
fn matching_periodic_copies_cannot_carry_flow_through_a_spanning_solid() {
    for (span, axis) in AXES.into_iter().enumerate() {
        let sim = prism(PressureBackend::Cpu, span, false, false);
        let state = sim.state();
        let grid = state.geometry();
        let mut ws = MaterialProjectionWorkspace::new(state, LIMIT).unwrap();
        let mut predictor = AXES.map(|a| state.velocity(a).to_vec());
        let (low, _) = state.solid_box().unwrap().bounds();
        let index = grid.face_index(axis, low).unwrap();
        let mut high = low;
        high[span] = grid.counts()[span];
        // This speed is well below the divergence tolerance. A blocked
        // face must still have exactly zero normal speed on both copies.
        for face in [low, high] {
            predictor[span][grid.face_index(axis, face).unwrap()] = 2.0_f64.powi(-40);
        }
        assert_eq!(
            ws.project(
                state,
                predictor.each_ref().map(Vec::as_slice),
                DT,
                PRESSURE,
                || false
            )
            .err(),
            Some(VoxelMaterialError::Operator(
                OperatorError::NonZeroWallVelocity { axis, index }
            ))
        );
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an NVIDIA CUDA device"]
fn cuda_preserves_exact_planes_in_all_three_orientations() {
    run_prism(PressureBackend::CudaMultigrid);
}

fn perturbed_projections(backend: PressureBackend) {
    for (stratified, seam) in [(false, false), (false, true), (true, false)] {
        let sim = prism(backend, 2, false, stratified);
        let state = sim.state();
        let g = state.geometry();
        let mut ws = MaterialProjectionWorkspace::new_with_backend(state, LIMIT, backend).unwrap();
        // A weak pulse within a single plane or through the periodic seam.
        // In the third case repeat the predictor and vary only density.
        let speed = if stratified { 0.125 } else { 2.0_f64.powi(-40) };
        let mut predictor = AXES.map(|a| vec![0.; g.face_len(a)]);
        if seam {
            for k in [0, 5] {
                predictor[2][g.face_index(Axis::Z, [3, 3, k]).unwrap()] = speed;
            }
        } else {
            for k in 0..5 {
                if stratified || k == 2 {
                    predictor[0][g.face_index(Axis::X, [3, 3, k]).unwrap()] = speed;
                }
            }
        }
        let limit = speed * 1e-10;
        let projected = ws
            .project(
                state,
                predictor.each_ref().map(Vec::as_slice),
                DT,
                PressureSettings {
                    absolute_residual: limit,
                    ..PRESSURE
                },
                || false,
            )
            .unwrap();
        check_projection(
            g,
            AXES.map(|a| projected.velocity(a)),
            projected.report(),
            limit,
        );
        let p = |k| projected.pressure()[g.cell_index([3, 3, k]).unwrap()];
        let (lo, hi) = if seam { (4, 0) } else { (1, 2) };
        let face = g.face_index(Axis::Z, [3, 3, hi]).unwrap();
        let z = projected.velocity(Axis::Z)[face];
        assert!((p(lo) - p(hi)).abs() > 1e-3 * speed);
        assert!(z.abs() > 1e-3 * speed);
        let density = if stratified { 0.75 } else { 1. };
        let exact = predictor[2][face] + DT * (p(lo) - p(hi)) / (g.spacing()[2] * density);
        assert!((z - exact).abs() < 1e-14 * speed);
    }
}

#[test]
fn pressure_couples_planes_for_momentum_or_density_variation() {
    perturbed_projections(PressureBackend::Multigrid);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an NVIDIA CUDA device"]
fn cuda_retains_pressure_variation_and_spanwise_flow() {
    perturbed_projections(PressureBackend::CudaMultigrid);
}
