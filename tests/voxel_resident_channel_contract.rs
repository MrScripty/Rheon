//! Compare the packed CUDA channel against the general MAC stepper and an exact discrete flow.
#![cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]

use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ChannelForcing as Drive, ForcedCutSimulation as Cpu, MaterialPair, MaterialProperties,
        MomentumTransport, NoSlipWalls, PressureBackend, ResidentChannel as Gpu,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
        VoxelMaterialSimulation,
    },
};
use std::f64::consts::TAU;

const NU: f64 = 0.125;
const LIMIT: usize = 1 << 26;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn geometry([x, y, z]: [u64; 3]) -> GridGeometry {
    let h = [3. / x as f64, 2. / y as f64, 2.5 / z as f64];
    GridGeometry::new([x, y, z], h, [0.; 3]).unwrap()
}

fn cells(g: &GridGeometry) -> impl Iterator<Item = [usize; 3]> + use<> {
    let [x, y, _] = g.counts();
    (0..g.cell_len()).map(move |i| [i % x, i / x % y, i / (x * y)])
}

// Divergence-free rolls from a discrete curl, plus two transverse shears.
fn wave(g: &GridGeometry, axis: Axis, [x, j, z]: [usize; 3]) -> f64 {
    let [nx, ny, nz] = g.counts();
    let [_, dy, dz] = g.spacing();
    let y = (j as f64 + 0.5) * dy;
    let potential = |j: usize, k: usize| {
        let h = j as f64 / ny as f64;
        0.4 * h * (1. - h) * (TAU * (k % nz) as f64 / nz as f64).sin()
    };
    match axis {
        Axis::X => 1. + 0.2 * y + 0.3 * (TAU * (z as f64 + 0.5) / nz as f64).cos(),
        Axis::Y => (potential(j, z + 1) - potential(j, z)) / dz,
        Axis::Z => {
            0.2 * (TAU * x as f64 / nx as f64).sin() - (potential(j + 1, z) - potential(j, z)) / dy
        }
    }
}

fn reference(g: &GridGeometry, cw: Option<f64>, acceleration: f64) -> Cpu {
    let props = MaterialProperties::new(1., NU).unwrap();
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        g.clone(),
        MaterialPair::new(props, props),
        &vec![0.; g.cell_len()],
        VoxelMaterialConfig {
            gravity: [acceleration, 0., 0.],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        PressureBackend::Cpu,
    )
    .unwrap();
    let mut cpu = Cpu::new_channel(sim).unwrap();
    cpu.enable_channel_modes().unwrap();
    if let Some(cw) = cw {
        cpu.enable_channel_wale(cw).unwrap();
    }
    cpu.initialize_channel_velocity(|a, p| wave(g, a, p))
        .unwrap();
    cpu
}

fn packed(cpu: &Cpu) -> Vec<f64> {
    let state = cpu.state();
    let g = state.geometry();
    AXES.into_iter()
        .flat_map(|a| cells(g).map(move |p| state.velocity(a)[g.face_index(a, p).unwrap()]))
        .collect()
}

fn snapshot(gpu: &mut Gpu, n: usize) -> (Vec<f64>, Vec<f64>) {
    let mut u = vec![f64::NAN; 3 * n];
    let mut p = vec![f64::NAN; n];
    gpu.read(&mut u, &mut p).unwrap();
    (u, p)
}

#[track_caller]
fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-10 * (1. + expected.abs()),
        "{actual} vs {expected}"
    );
}

// Use the CPU's full MAC arrays including both boundary copies for the
// Courant rate and all cell-centred plane statistics.
fn sample(cpu: &Cpu) -> (f64, Vec<[f64; 7]>) {
    let state = cpu.state();
    let g = state.geometry();
    let [nx, ny, nz] = g.counts();
    let mut stats = vec![[0.; 7]; ny];
    let mut rate = 0_f64;
    for p in cells(g) {
        let mut incoming = 0.;
        let mut outgoing = 0.;
        let [u, v, w] = std::array::from_fn(|d| {
            let a = AXES[d];
            let mut high = p;
            high[d] += 1;
            let lo = state.velocity(a)[g.face_index(a, p).unwrap()];
            let hi = state.velocity(a)[g.face_index(a, high).unwrap()];
            incoming += (lo.max(0.) + (-hi).max(0.)) / g.spacing()[d];
            outgoing += (hi.max(0.) + (-lo).max(0.)) / g.spacing()[d];
            0.5 * (lo + hi)
        });
        rate = rate.max(incoming).max(outgoing);
        for (s, val) in stats[p[1]]
            .iter_mut()
            .zip([u, v, w, u * u, v * v, w * w, u * v])
        {
            *s += val / (nx * nz) as f64;
        }
    }
    (rate, stats)
}

fn compare(counts: [u64; 3], cw: Option<f64>, drive: Drive) {
    let g = geometry(counts);
    let volume = g.cell_volume() * g.cell_len() as f64;
    let area = volume / 2.;
    let acceleration = match drive {
        Drive::Acceleration(a) => a,
        Drive::BulkSpeed(_) => 0.,
    };
    let mut cpu = reference(&g, cw, acceleration);
    let initial = packed(&cpu);
    let mut gpu = Gpu::new(g.clone(), NU, cw, &initial, LIMIT).unwrap();
    let mean = |u: &[f64]| u[..g.cell_len()].iter().sum::<f64>() / g.cell_len() as f64;
    let kinetic = |u: &[f64]| 0.5 * g.cell_volume() * u.iter().map(|u| u * u).sum::<f64>();
    let mut bulk = mean(&initial);
    let mut energy = kinetic(&initial);
    let (mut rate, _) = sample(&cpu);
    for requested in [0.002, 0.2, 0.003] {
        let r = gpu.step(requested, drive, || false).unwrap();
        let s = match drive {
            Drive::Acceleration(a) => {
                let s = cpu.step_channel(requested, |_| false).unwrap();
                close(r.drive_impulse_ns, volume * s.dt * a);
                close(
                    r.drive_work_j,
                    volume * s.dt * a * (r.bulk - 0.5 * s.dt * a),
                );
                s
            }
            Drive::BulkSpeed(target) => {
                let b = cpu
                    .step_channel_at_bulk_speed(requested, Axis::X, target, |_| false)
                    .unwrap();
                close(r.bulk, target);
                close(r.drive_impulse_ns, b.impulse_ns[0]);
                close(r.drive_work_j, b.work_j);
                b.step
            }
        };
        assert_eq!(gpu.generation(), s.generation);
        close(gpu.time(), s.time);
        close(r.dt, s.dt);
        assert_eq!(r.attempts, s.attempts);
        if requested == 0.2 {
            assert!(r.attempts > 1 && r.dt < requested);
        }
        let (end, rows) = sample(&cpu);
        close(r.courant, rate.max(end) * s.dt);
        assert!(r.courant <= 0.5 && r.max_divergence < 1e-11 && r.max_layer_defect < 1e-11);
        assert!(r.rhs_l2 > 0. && r.pressure_residual_l2 < 1e-11 * r.rhs_l2);
        assert!(r.impulse_defect_ns < 1e-11 && r.work_defect_j < 1e-11);
        rate = end;
        assert_eq!(gpu.planes().len(), rows.len());
        for (plane, row) in gpu.planes().iter().zip(rows) {
            for (actual, expected) in plane.moments.into_iter().zip(row) {
                close(actual, expected);
            }
            close(plane.pressure_delta, 0.);
        }
        let (u, p) = snapshot(&mut gpu, g.cell_len());
        let expected = packed(&cpu);
        for (a, &b) in u.into_iter().zip(&expected) {
            close(a, b);
        }
        let pressure = cpu.state().pressure().unwrap();
        assert_eq!(p[0], 0.);
        assert!(pressure.iter().any(|p| p.abs() > 1e-6));
        for (a, &b) in p.into_iter().zip(pressure) {
            close(a, b - pressure[0]);
        }
        let v = s.viscosity;
        for (tau, f) in r.wall_pa.into_iter().zip(v.domain_wall_force_n[1]) {
            close(tau * area, f[0]);
        }
        close(r.bulk, mean(&expected));
        close(
            volume * (r.bulk - bulk),
            r.drive_impulse_ns - s.dt * area * r.wall_pa.iter().sum::<f64>(),
        );
        bulk = r.bulk;
        close(r.advection_loss_j, energy - v.kinetic_before);
        energy = kinetic(&expected);
        close(r.kinetic_j, energy);
        close(
            r.projection_loss_j,
            v.kinetic_after + r.drive_work_j - energy,
        );
        close(r.dissipation_j, s.dt * v.dissipation);
        close(r.explicit_j, v.explicit_correction_j);
        let eddy = cpu.channel_eddy_viscosity();
        close(r.nu_t_mean, eddy.map_or(0., |e| e.mean_m2_s));
        close(r.nu_t_peak, eddy.map_or(0., |e| e.max_m2_s));
        assert_eq!(r.nu_t_peak > 0., cw.is_some());
    }
}

#[test]
#[ignore = "requires a CUDA device"]
fn rectangular_grids_match_cpu_pressure_modes_and_full_mac_steps() {
    compare([16, 10, 12], None, Drive::Acceleration(0.8));
    compare([13, 9, 11], Some(0.5), Drive::BulkSpeed(1.3));
}

#[test]
#[ignore = "requires a CUDA device"]
fn steady_discrete_poiseuille_flow_has_linear_stress_and_zero_eddy_viscosity() {
    let g = geometry([12, 8, 10]);
    let dy = g.spacing()[1];
    let mut initial = vec![0.; 3 * g.cell_len()];
    for (u, [_, j, _]) in initial.iter_mut().zip(cells(&g)) {
        let y = dy * (j as f64 + 0.5);
        *u = (y * (2. - y) + 0.25 * dy * dy) / (2. * NU);
    }
    let mut gpu = Gpu::new(g.clone(), NU, Some(0.5), &initial, LIMIT).unwrap();
    for _ in 0..4 {
        let r = gpu.step(0.002, Drive::Acceleration(1.), || false).unwrap();
        for tau in r.wall_pa {
            close(tau, 1.);
        }
        close(r.nu_t_peak, 0.);
        for (j, plane) in gpu.planes().iter().enumerate() {
            close(plane.molecular_pa, 1. - j as f64 * dy);
            close(plane.modeled_pa, 0.);
            close(plane.advective_pa, 0.);
        }
    }
    let (u, p) = snapshot(&mut gpu, g.cell_len());
    for (a, b) in u.into_iter().zip(initial) {
        close(a, b);
    }
    for pressure in p {
        close(pressure, 0.);
    }
}

#[test]
#[ignore = "requires a CUDA device"]
fn transient_shear_and_velocity_converge_under_joint_refinement() {
    // X-independent flow. Both modes diffuse without advection, pressure or
    // eddy viscosity. The wall traction uses the state before diffusion.
    let mut previous = [f64::INFINITY; 2];
    for n in [8, 16, 32, 64] {
        let g = geometry([8, n, n]);
        let [_, dy, dz] = g.spacing();
        let ky = TAU / 4.;
        let kz = TAU / 2.5;
        let steps = (n * n / 8) as i32;
        let dt = 0.125 / f64::from(steps);
        let mode = |[_, j, k]: [usize; 3], mean, span| {
            (ky * dy * (j as f64 + 0.5)).sin()
                * (mean + 0.25 * span * (kz * dz * (k as f64 + 0.5)).cos())
        };
        let mut initial = vec![0.; 3 * g.cell_len()];
        for (u, p) in initial.iter_mut().zip(cells(&g)) {
            *u = mode(p, 1., 1.);
        }
        let mut gpu = Gpu::new(g.clone(), NU, Some(0.5), &initial, LIMIT).unwrap();
        let discrete = |wave: f64, h: f64| (2. * (0.5_f64 * wave * h).sin() / h).powi(2);
        let decay = |lambda: f64, count| (1. - dt * NU * lambda).powi(count);
        let ly = discrete(ky, dy);
        let lz = discrete(kz, dz);
        let mut shear_error = 0_f64;
        for i in 0..steps {
            let step = gpu.step(dt, Drive::Acceleration(0.), || false).unwrap();
            close(step.dt, dt);
            close(step.nu_t_peak, 0.);
            let exact = NU * ky * (-NU * ky * ky * dt * f64::from(i)).exp();
            for tau in step.wall_pa {
                close(tau, 2. * NU * (ky * dy / 2.).sin() / dy * decay(ly, i));
                shear_error = shear_error.max((tau / exact - 1.).abs());
            }
        }
        let (u, _) = snapshot(&mut gpu, g.cell_len());
        let mut error = 0.;
        let mut scale = 0.;
        let continuum = |lambda: f64| (-NU * lambda * 0.125).exp();
        for (value, p) in u.into_iter().zip(cells(&g)) {
            close(value, mode(p, decay(ly, steps), decay(ly + lz, steps)));
            let exact = mode(p, continuum(ky * ky), continuum(ky * ky + kz * kz));
            error += (value - exact).powi(2);
            scale += exact * exact;
        }
        let errors = [(error / scale).sqrt(), shear_error];
        eprintln!("Y and Z {n}, relative velocity and peak applied shear errors {errors:?}");
        for (coarse, fine) in previous.into_iter().zip(errors) {
            assert!(fine > 0. && fine < coarse / 3.8);
        }
        previous = errors;
    }
}

#[test]
#[ignore = "requires a CUDA device"]
fn budget_lengths_and_cancellation_preserve_the_accepted_slot() {
    let g = geometry([9, 8, 7]);
    let n = g.cell_len();
    let seed = packed(&reference(&g, None, 0.));
    let make = |u: &[f64], limit| Gpu::new(g.clone(), NU, None, u, limit);
    assert!(matches!(
        make(&seed[1..], LIMIT),
        Err(Error::LengthMismatch)
    ));
    let mut invalid = seed.clone();
    invalid[n] = 1.;
    assert!(make(&invalid, LIMIT).is_err());
    invalid.clone_from(&seed);
    invalid[0] += 0.1;
    assert!(matches!(
        make(&invalid, LIMIT),
        Err(Error::Divergence { .. })
    ));
    invalid[0] = f64::INFINITY;
    assert!(make(&invalid, LIMIT).is_err());
    let size = make(&seed, LIMIT).unwrap().device_bytes();
    assert!(size > size_of_val(seed.as_slice()) && size <= LIMIT);
    assert!(make(&seed, size - 1).is_err());
    let mut gpu = make(&seed, size).unwrap();
    let drive = Drive::Acceleration(1.);
    assert_eq!(snapshot(&mut gpu, n), (seed, vec![0.; n]));
    gpu.step(0.002, drive, || false).unwrap();
    let accepted = snapshot(&mut gpu, n);
    let planes = gpu.planes().to_vec();
    let time = gpu.time();
    let mut u = vec![0.; 3 * n];
    let mut p = vec![0.; n];
    assert!(matches!(
        gpu.read(&mut u[1..], &mut p),
        Err(Error::LengthMismatch)
    ));
    assert!(matches!(
        gpu.read(&mut u, &mut p[1..]),
        Err(Error::LengthMismatch)
    ));
    assert!(matches!(
        gpu.step(f64::NAN, drive, || false),
        Err(Error::InvalidTimeStep)
    ));
    assert!(matches!(
        gpu.step(0.003, Drive::BulkSpeed(f64::NAN), || false),
        Err(Error::InvalidSettings)
    ));
    // Check cancellation before prediction, after prediction and after projection.
    for stop in 1..=3 {
        let mut polls = 0;
        let result = gpu.step(0.003, drive, || {
            polls += 1;
            polls == stop
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(gpu.generation(), 1);
        assert_eq!(gpu.time(), time);
        assert_eq!(snapshot(&mut gpu, n), accepted);
        assert_eq!(gpu.planes(), planes);
    }
    gpu.step(0.003, drive, || false).unwrap();
    assert_eq!(gpu.generation(), 2);
}

// Scatter the CPU's cell-centred samples into boxes starting at the origin.
// All cells have the same volume. Form products only after averaging each box.
fn box_moments(cpu: &Cpu, [fx, fy, fz]: [usize; 3]) -> Vec<[f64; 7]> {
    let state = cpu.state();
    let g = state.geometry();
    let [nx, ny, nz] = g.counts();
    let area = (nx / fx) * (nz / fz);
    let mut boxes = vec![[0.; 3]; (ny / fy) * area];
    for p @ [x, y, z] in cells(g) {
        let index = (y / fy) * area + (z / fz) * (nx / fx) + x / fx;
        for (d, a) in AXES.into_iter().enumerate() {
            let mut high = p;
            high[d] += 1;
            let face = |q| state.velocity(a)[g.face_index(a, q).unwrap()];
            boxes[index][d] += 0.5 * (face(p) + face(high));
        }
    }
    let mut rows = vec![[0.; 7]; ny / fy];
    for (row, plane) in rows.iter_mut().zip(boxes.chunks_exact(area)) {
        for cell in plane {
            let [u, v, w] = cell.map(|sum| sum / (fx * fy * fz) as f64);
            for (s, val) in row.iter_mut().zip([u, v, w, u * u, v * v, w * w, u * v]) {
                *s += val / area as f64;
            }
        }
    }
    rows
}

fn check_filter(cpu: &Cpu, gpu: &mut Gpu, factors: [usize; 3]) -> Vec<[f64; 7]> {
    let expected = box_moments(cpu, factors);
    let mut actual = vec![[f64::NAN; 7]; expected.len()];
    gpu.filtered_moments(factors, &mut actual).unwrap();
    for (&a, b) in actual.iter().flatten().zip(expected.into_iter().flatten()) {
        close(a, b);
    }
    actual
}

#[test]
#[ignore = "requires a CUDA device"]
fn filtered_moments_average_mac_velocities_before_forming_products() {
    for (counts, factors) in [([16, 12, 18], [4, 3, 2]), ([15, 9, 21], [5, 3, 7])] {
        let g = geometry(counts);
        let mut cpu = reference(&g, Some(0.5), 0.8);
        let mut gpu = Gpu::new(g.clone(), NU, Some(0.5), &packed(&cpu), LIMIT).unwrap();
        for generation in 0..=2 {
            if generation > 0 {
                cpu.step_channel(0.002, |_| false).unwrap();
                gpu.step(0.002, Drive::Acceleration(0.8), || false).unwrap();
            }
            let fields = snapshot(&mut gpu, g.cell_len());
            let planes = gpu.planes().to_vec();
            let identity = check_filter(&cpu, &mut gpu, [1; 3]);
            let span = check_filter(&cpu, &mut gpu, [1, 1, 3]);
            let variance = |m: [f64; 7]| m[3] - m[0] * m[0];
            for ((raw, smooth), p) in identity.into_iter().zip(span).zip(&planes) {
                for (a, b) in raw.into_iter().zip(p.moments) {
                    close(a, b);
                }
                close(raw[0], smooth[0]);
                assert!(variance(smooth) > 0. && variance(raw) - variance(smooth) > 1e-4);
            }
            check_filter(&cpu, &mut gpu, factors);
            check_filter(&cpu, &mut gpu, [1, 3, 1]);
            let whole = check_filter(&cpu, &mut gpu, g.counts());
            close(whole[0][0], gpu.bulk());
            close(variance(whole[0]), 0.);
            assert_eq!(gpu.generation(), generation);
            assert_eq!(gpu.time(), cpu.state().time());
            assert_eq!(gpu.planes(), planes);
            assert_eq!(snapshot(&mut gpu, g.cell_len()), fields);
        }
    }
}

#[test]
#[ignore = "requires a CUDA device"]
fn rejected_filters_and_cancelled_trials_keep_the_accepted_sample() {
    let g = geometry([15, 9, 21]);
    let mut cpu = reference(&g, None, 1.);
    let mut gpu = Gpu::new(g.clone(), NU, None, &packed(&cpu), LIMIT).unwrap();
    cpu.step_channel(0.002, |_| false).unwrap();
    gpu.step(0.002, Drive::Acceleration(1.), || false).unwrap();
    let accepted = snapshot(&mut gpu, g.cell_len());
    let planes = gpu.planes().to_vec();
    let time = gpu.time();
    let mut rows = [[0.; 7]; 9];
    for d in 0..3 {
        for bad in [0, 2, usize::MAX] {
            let mut factors = [1; 3];
            factors[d] = bad;
            // A truncated row count must not make a partial Y box valid.
            let len = rows.len().checked_div(factors[1]).unwrap_or(rows.len());
            assert!(gpu.filtered_moments(factors, &mut rows[..len]).is_err());
        }
    }
    for len in [0, 2, 4, 9] {
        assert!(gpu.filtered_moments([3; 3], &mut rows[..len]).is_err());
    }
    // The cancelled projection has filled the other slot with a distinct bulk speed.
    let mut polls = 0;
    let result = gpu.step(0.002, Drive::BulkSpeed(0.5), || {
        polls += 1;
        polls == 3
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    check_filter(&cpu, &mut gpu, [3; 3]);
    assert_eq!(gpu.generation(), 1);
    assert_eq!(gpu.time(), time);
    assert_eq!(gpu.planes(), planes);
    assert_eq!(snapshot(&mut gpu, g.cell_len()), accepted);
}
