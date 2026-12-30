//! Bodies at rest let a step reuse the flow and the pressure before it.
use super::*;

/// Flow around a box: from an inlet, or by gravity in a sealed tank. The steps
/// are short, so the pressure changes little between them.
fn run(sealed: bool, backend: PressureBackend) -> (MovingCutTank, Vec<[usize; 2]>) {
    let mut physics = Physics::default();
    let mut settings = config();
    let mut initial = vec![1.; grid().cell_len()];
    if sealed {
        settings.gravity = [0., -9.81, 0.];
        for (id, f) in initial.iter_mut().enumerate() {
            *f = f64::from(u8::from(id % 8 < 3));
        }
    } else {
        let inflow = Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 293.15,
        };
        physics.open_boundaries.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: 0.25,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.,
                inflow,
            }),
        ];
    }
    let body = cut([2.25; 3], [5.75; 3]);
    let mut tank = setup(&body, &initial, physics, settings, backend);
    tank.initialize_velocity(
        REST,
        |axis, _| {
            if axis == Axis::X && !sealed { 0.25 } else { 0. }
        },
    )
    .unwrap();
    let iterations = (0..5)
        .map(|_| {
            let step = tank.step(1. / 4096., REST, |_| false).unwrap();
            assert!(step.projection.actual_divergence_max <= 1e-7);
            assert!(step.sweep_projection.actual_divergence_max <= 1e-7);
            [step.sweep_projection, step.projection].map(|p| p.pressure.iterations)
        })
        .collect();
    (tank, iterations)
}

fn compare(a: &MovingCutTank, b: &MovingCutTank) {
    for axis in AXES {
        let [u, v] = [a, b].map(|t| t.state().velocity(axis));
        for (u, v) in u.iter().zip(v) {
            assert!((u - v).abs() < 1e-8, "{u} and {v}");
        }
    }
    let [p, q] = [a, b].map(|t| t.state().pressure().unwrap());
    // A sealed tank fixes the pressure in a cell that depends on the solver.
    let shift = p[0] - q[0];
    let size = p.iter().fold(0_f64, |m, x| m.max((x - p[0]).abs()));
    for (p, q) in p.iter().zip(q).filter(|(p, q)| **p != 0. && **q != 0.) {
        assert!((p - q - shift).abs() < 1e-6 * size.max(1.), "{p} and {q}");
    }
    let [f, g] = [a, b].map(|t| t.state().liquid_fraction());
    for (f, g) in f.iter().zip(g) {
        assert!((f - g).abs() < 1e-8, "{f} and {g}");
    }
}

#[test]
fn still_bodies_reuse_the_last_flow_and_pressure() {
    for sealed in [false, true] {
        // The plain solver always starts from zero.
        let (cold, _) = run(sealed, PressureBackend::Cpu);
        let (warm, iterations) = run(sealed, PressureBackend::Multigrid);
        compare(&warm, &cold);
        let [first, later @ ..] = iterations.as_slice() else {
            unreachable!()
        };
        for [sweep, end] in later {
            assert_eq!(*sweep, 0, "{iterations:?}");
            assert!(*end < first[1], "{iterations:?}");
        }
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_reuses_the_last_flow_and_pressure_like_the_cpu() {
    for sealed in [false, true] {
        let (host, a) = run(sealed, PressureBackend::Multigrid);
        let (device, b) = run(sealed, PressureBackend::CudaMultigrid);
        compare(&device, &host);
        for (a, b) in a.iter().zip(&b).skip(1) {
            assert_eq!([a[0], b[0]], [0; 2]);
            // Their multigrid cycles differ, so the counts do too.
            let [few, many] = [a[1].min(b[1]), a[1].max(b[1])];
            assert!(4 * many <= 5 * few, "{a:?} and {b:?}");
        }
    }
}
