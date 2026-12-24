use rheon::{
    Axis, CompressibleCause, CompressibleError, CompressibleStage, GasMixtureFace,
    GasMixtureProperties, GasMixtureSimulation, GridGeometry, IdealGas,
};
use std::f64::consts::{PI, TAU};

fn properties(gamma: [f64; 3], r: [f64; 3]) -> GasMixtureProperties {
    GasMixtureProperties::new(
        gamma
            .into_iter()
            .zip(r)
            .map(|(gamma, r)| IdealGas::new(gamma, r).unwrap())
            .collect(),
    )
    .unwrap()
}

fn close(actual: f64, expected: f64) {
    let tolerance = 256.0 * f64::EPSILON * expected.abs().max(1.0);
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected}"
    );
}

#[test]
fn local_thermodynamics_use_each_species_gas_constant_and_heat_capacity() {
    let gamma = [5.0 / 3.0, 1.4, 1.3];
    let r = [208.0, 297.0, 189.0];
    let partial = [0.5, 0.25, 0.75];
    let eos = properties(gamma, r);
    let temperature = 290.0;
    let density: f64 = partial.iter().sum();
    let velocity = [15.0, -4.0, 8.0];
    let pressure: f64 = (0..3).map(|k| partial[k] * r[k] * temperature).sum();
    let thermal_energy: f64 = (0..3)
        .map(|k| partial[k] * r[k] / (gamma[k] - 1.0) * temperature)
        .sum();
    let kinetic_energy = 0.5 * density * velocity.iter().map(|v| v * v).sum::<f64>();
    let p = eos
        .primitive(
            &partial,
            velocity.map(|v| density * v),
            kinetic_energy + thermal_energy,
        )
        .unwrap();
    close(p.pressure, pressure);
    close(p.temperature, temperature);
    close(p.internal_energy_density, thermal_energy);
    close(p.density, density);
    close(
        p.sound_speed,
        ((1.0 + pressure / thermal_energy) * pressure / density).sqrt(),
    );
    for (actual, expected) in p.velocity.into_iter().zip(velocity) {
        close(actual, expected);
    }
}

#[test]
fn physical_diffusion_converges_to_periodic_fickian_decay() {
    let diffusivity = 0.03;
    let eos = properties([1.4; 3], [1.0; 3])
        .with_mass_diffusivity(diffusivity)
        .unwrap();
    let target = 0.15;
    let amplitude = 0.3;
    let mut errors = Vec::new();
    for n in [12, 24, 48, 96] {
        let dx = 1.0 / n as f64;
        let cell_average = (PI * dx).sin() / (PI * dx);
        let grid = GridGeometry::new([n, 1, 1], [dx, 1.0, 1.0], [0.0; 3]).unwrap();
        let mut simulation = GasMixtureSimulation::from_fn(
            grid,
            eos.clone(),
            0.5,
            1 << 20,
            [[GasMixtureFace::Periodic; 2]; 3],
            |_, [x, _, _], partial| {
                let mode = amplitude * cell_average * (TAU * x).cos();
                partial.copy_from_slice(&[0.5 + mode, 0.5 - mode, 0.0]);
                // This manufactured problem makes acoustic LLF diffusion
                // negligible relative to the prescribed mass diffusivity.
                ([0.0; 3], 1e-12)
            },
        )
        .unwrap();
        let initial = simulation.view().diagnostics.totals;
        for _ in 0..512 {
            let remaining = target - simulation.view().time;
            if remaining <= 0.0 {
                break;
            }
            let report = simulation.step(remaining, |_| false).unwrap();
            assert_eq!(report.method, "llf-ideal-gas-mixture-common-diffusivity-v1");
            assert_eq!(report.eos.mass_diffusivity_m2_s(), diffusivity);
            close(
                report.cfl_bound,
                0.5 / (report.incident_acoustic_rate + 4.0 * diffusivity / dx.powi(2)),
            );
            assert_eq!(report.rejections, 0);
        }
        let view = simulation.view();
        close(view.time, target);
        for (balance, mass) in view.species_balances.iter().zip([0.5, 0.5, 0.0]) {
            close(balance.mass, mass);
            close(balance.ledger_residual, 0.0);
            assert_eq!(balance.boundary_transfer, [[0.0; 2]; 3]);
        }
        close(view.diagnostics.totals[0], initial[0]);
        assert!((view.diagnostics.totals[4] - initial[4]).abs() < initial[4] * 1e-12);
        let decay = (-diffusivity * TAU.powi(2) * target).exp();
        let mut error = 0.0;
        for (x, partial) in view.partial_densities.as_chunks::<3>().0.iter().enumerate() {
            let position = (x as f64 + 0.5) * dx;
            let exact_mode = amplitude * cell_average * (TAU * position).cos() * decay;
            error += ((partial[0] - (0.5 + exact_mode)) / amplitude).powi(2);
            assert_eq!(partial[2], 0.0);
        }
        errors.push((error / n as f64).sqrt());
    }
    eprintln!("gas diffusion normalized RMS errors: {errors:?}");
    assert!(errors[3] < 3e-5, "{errors:?}");
    assert!(
        errors.windows(2).all(|pair| pair[0] > 3.0 * pair[1]),
        "{errors:?}"
    );
}

#[test]
fn gas_counterdiffusion_transfers_species_enthalpy_without_net_mass_flux() {
    let gamma = [1.4, 1.5, 5.0 / 3.0];
    let r = [208.0, 297.0, 190.0];
    let eos = properties(gamma, r);
    let diffusivity = 0.06;
    assert!(eos.clone().with_mass_diffusivity(f64::NAN).is_err());
    let grid = GridGeometry::new([2, 1, 1], [0.1, 0.2, 0.3], [0.0; 3]).unwrap();
    let partial = [[0.7, 0.3, 0.3], [0.2, 0.4, 0.0]];
    let temperature = [315.0, 285.0];
    let build = |properties| {
        GasMixtureSimulation::from_fn(
            grid.clone(),
            properties,
            0.5,
            1 << 20,
            [[GasMixtureFace::SlipWall; 2]; 3],
            |[x, _, _], _, output| {
                output.copy_from_slice(&partial[x]);
                ([0.0; 3], temperature[x])
            },
        )
        .unwrap()
    };
    let dt = 2e-5;
    let mut inviscid = build(eos.clone());
    let mut diffusing = build(eos.with_mass_diffusivity(diffusivity).unwrap());
    assert_eq!(inviscid.step(dt, |_| false).unwrap().accepted_dt, dt);
    let error = diffusing
        .step(dt, |point| point.stage == CompressibleStage::Publication)
        .unwrap_err();
    assert!(matches!(error, CompressibleError::Cancelled(_)));
    assert_eq!(diffusing.view().generation, 0);
    assert_eq!(diffusing.view().partial_densities, partial.as_flattened());
    let diffusive = diffusing.step(dt, |_| false).unwrap();
    assert_eq!(diffusive.accepted_dt, dt);
    let plain = inviscid.view();
    let with_diffusion = diffusing.view();
    let [rho_l, rho_r] = partial.map(|row| row.into_iter().sum::<f64>());
    let face_density = 2.0 * rho_l * rho_r / (rho_l + rho_r);
    let dx = grid.spacing()[0];
    let mut energy_transfer = 0.0;
    for k in 0..3 {
        let gradient = (partial[1][k] / rho_r - partial[0][k] / rho_l) / dx;
        let transfer = -dt * diffusivity * face_density * gradient / dx;
        let cp = gamma[k] * r[k] / (gamma[k] - 1.0);
        energy_transfer += transfer * cp * 0.5 * (temperature[0] + temperature[1]);
        close(
            with_diffusion.partial_densities[k],
            plain.partial_densities[k] - transfer,
        );
        close(
            with_diffusion.partial_densities[k + 3],
            plain.partial_densities[k + 3] + transfer,
        );
        assert_eq!(
            with_diffusion.species_balances[k].boundary_transfer,
            [[0.0; 2]; 3]
        );
        close(with_diffusion.species_balances[k].ledger_residual, 0.0);
    }
    assert!(energy_transfer.abs() > 0.1);
    for (cell, direction) in [-1.0, 1.0].into_iter().enumerate() {
        for d in 0..4 {
            close(
                with_diffusion.conservative[cell][d],
                plain.conservative[cell][d],
            );
        }
        close(
            with_diffusion.conservative[cell][4],
            plain.conservative[cell][4] + direction * energy_transfer,
        );
    }
    assert!(
        diffusive.ledger_residual[4].abs() < 8.0 * f64::EPSILON * diffusive.diagnostics.totals[4]
    );
}

#[test]
fn periodic_species_advection_converges_and_preserves_three_masses() {
    let r = [208.0, 297.0, 189.0];
    let eos = properties([1.4; 3], r);
    let pressure = 2.0;
    let speed = 0.4;
    let amplitude = 0.3;
    let target = 0.625;
    let mut errors = Vec::new();
    for nx in [32, 64, 128, 256] {
        let dx = 1.0 / nx as f64;
        let cell_average = (PI * dx).sin() / (PI * dx);
        let grid = GridGeometry::new([nx, 1, 1], [dx, 1.0, 1.0], [0.0; 3]).unwrap();
        let mut s = GasMixtureSimulation::from_fn(
            grid,
            eos.clone(),
            0.5,
            1 << 20,
            [[GasMixtureFace::Periodic; 2]; 3],
            |_, [x, _, _], partial| {
                let mode = amplitude * cell_average * (TAU * x).sin();
                partial.copy_from_slice(&[0.5 + mode, 0.5 - mode, 0.5]);
                let r_density: f64 = partial.iter().zip(r).map(|(rho, r)| rho * r).sum();
                ([speed, 0.0, 0.0], pressure / r_density)
            },
        )
        .unwrap();
        let initial = s.view().diagnostics.totals;
        let bytes = s.allocated_bytes();
        for _ in 0..2048 {
            let remaining = target - s.view().time;
            if remaining <= 0.0 {
                break;
            }
            s.step(remaining, |_| false).unwrap();
            for balance in s.view().species_balances {
                close(balance.mass, 0.5);
                close(balance.ledger_residual, 0.0);
                assert_eq!(balance.boundary_transfer, [[0.0; 2]; 3]);
            }
        }
        let view = s.view();
        assert_eq!(s.allocated_bytes(), bytes);
        close(view.time, target);
        close(view.diagnostics.min_pressure, pressure);
        for (value, expected) in view.diagnostics.totals.into_iter().zip(initial) {
            close(value, expected);
        }
        let mut error = 0.0;
        for (x, (partial, state)) in view
            .partial_densities
            .as_chunks::<3>()
            .0
            .iter()
            .zip(view.conservative)
            .enumerate()
        {
            let position = (x as f64 + 0.5) * dx - speed * target;
            let mode = amplitude * cell_average * (TAU * position).sin();
            error += ((partial[0] - (0.5 + mode)) / amplitude).powi(2);
            close(partial[2], 0.5);
            close(partial.iter().sum(), state[0]);
        }
        errors.push((error / nx as f64).sqrt());
    }
    eprintln!("periodic species normalized RMS errors: {errors:?}");
    assert!(errors[3] < 0.065, "{errors:?}");
    for pair in errors.windows(2) {
        assert!(pair[0] / pair[1] > 1.7, "{errors:?}");
    }
}

#[test]
fn oblique_species_mode_crosses_all_three_periodic_seams() {
    for diffusivity in [0.0, 0.035] {
        check_oblique_species_mode(diffusivity);
    }
}

fn check_oblique_species_mode(diffusivity: f64) {
    let r = [208.0, 297.0, 189.0];
    let gamma = 1.4;
    let eos = properties([gamma; 3], r)
        .with_mass_diffusivity(diffusivity)
        .unwrap();
    let counts = [11, 8, 5];
    let spacing = [0.21, 0.14, 0.32];
    let wave = [1.0, -2.0, 1.0];
    let velocity = [0.21_f64, -0.17, 0.31];
    let pressure = 2.0;
    let sound = (gamma * pressure / 1.5).sqrt();
    let angle = std::array::from_fn::<_, 3, _>(|d| TAU * wave[d] / counts[d] as f64);
    let phase = |p: [usize; 3]| (0..3).map(|d| angle[d] * p[d] as f64).sum::<f64>();
    let grid = GridGeometry::new(counts, spacing, [0.0; 3]).unwrap();
    let mut s = GasMixtureSimulation::from_fn(
        grid,
        eos,
        0.5,
        1 << 20,
        [[GasMixtureFace::Periodic; 2]; 3],
        |p, _, partial| {
            let mode = 0.2 * phase(p).sin();
            partial.copy_from_slice(&[0.5 + mode, 0.5 - mode, 0.5]);
            let r_density: f64 = partial.iter().zip(r).map(|(rho, r)| rho * r).sum();
            (velocity, pressure / r_density)
        },
    )
    .unwrap();
    let report = s.step(0.001, |_| false).unwrap();
    // Fourier symbol of the unsplit LLF and Fickian operators at fixed
    // density, pressure and velocity at the start of this interval.
    let dissipative: f64 = (0..3)
        .map(|d| {
            let coefficient =
                (velocity[d].abs() + sound) / spacing[d] + 2.0 * diffusivity / spacing[d].powi(2);
            coefficient * (angle[d].cos() - 1.0)
        })
        .sum();
    let advective: f64 = (0..3)
        .map(|d| velocity[d] * angle[d].sin() / spacing[d])
        .sum();
    let view = s.view();
    for (idx, actual) in view.partial_densities.as_chunks::<3>().0.iter().enumerate() {
        let [nx, ny, _] = counts.map(|n| n as usize);
        let theta = phase([idx % nx, idx / nx % ny, idx / (nx * ny)]);
        let mode = 0.2
            * (theta.sin()
                + report.accepted_dt * (theta.sin() * dissipative - theta.cos() * advective));
        close(actual[0], 0.5 + mode);
        close(actual[1], 0.5 - mode);
        close(actual[2], 0.5);
    }
    if diffusivity == 0.0 {
        close(view.diagnostics.min_pressure, pressure);
    }
    for budget in view.species_balances {
        close(budget.ledger_residual, 0.0);
    }
}

#[test]
fn mixed_faces_use_a_composition_dependent_flux_and_publish_one_state() {
    let gamma = [5.0 / 3.0, 1.4, 1.3];
    let r = [208.0, 297.0, 189.0];
    let left = [0.25, 0.7, 0.2];
    let right = [0.8, 0.2, 0.0];
    let u_left = 85.0;
    let u_right = 22.0;
    let t_left = 310.0;
    let t_right = 270.0;
    let [dx, dy, dz] = [0.3, 0.5, 0.7];
    let eos = properties(gamma, r).with_mass_diffusivity(0.06).unwrap();
    let grid = GridGeometry::new([1; 3], [dx, dy, dz], [0.0; 3]).unwrap();
    let faces = [
        [
            GasMixtureFace::Reservoir {
                partial_densities: &left,
                velocity: [u_left, 0.0, 0.0],
                temperature: t_left,
            },
            GasMixtureFace::Extrapolated,
        ],
        [GasMixtureFace::SlipWall; 2],
        [GasMixtureFace::Periodic; 2],
    ];
    let mut s = GasMixtureSimulation::from_fn(grid, eos, 0.5, 1 << 20, faces, |_, _, partial| {
        partial.copy_from_slice(&right);
        ([u_right, 0.0, 0.0], t_right)
    })
    .unwrap();
    let dt = 1.0e-5;
    let state_before = s.view().conservative[0];
    let budgets_before = s.view().species_balances.to_vec();
    let error = s
        .step(dt, |point| point.stage == CompressibleStage::Publication)
        .unwrap_err();
    assert!(matches!(error, CompressibleError::Cancelled(point)
        if point.stage == CompressibleStage::Publication));
    let after_cancel = s.view();
    assert_eq!(after_cancel.partial_densities, right);
    assert_eq!(after_cancel.conservative[0], state_before);
    assert_eq!(after_cancel.species_balances, budgets_before);
    assert_eq!(after_cancel.generation, 0);
    assert_eq!(after_cancel.time, 0.0);
    assert!(after_cancel.last_report.is_none());

    let report = s.step(dt, |_| false).unwrap();
    close(report.accepted_dt, dt);
    let view = s.view();
    assert_eq!(view.generation, 1);
    let coefficients = |partial: [f64; 3], temperature: f64| {
        let density: f64 = partial.iter().sum();
        let p: f64 = (0..3).map(|k| partial[k] * r[k] * temperature).sum();
        let e: f64 = (0..3)
            .map(|k| partial[k] * r[k] * temperature / (gamma[k] - 1.0))
            .sum();
        (density, p, e, ((1.0 + p / e) * p / density).sqrt())
    };
    let (dl, pl, el, cl) = coefficients(left, t_left);
    let (dr, pr, er, cr) = coefficients(right, t_right);
    let alpha = (u_left + cl).max(u_right + cr);
    close(
        report.incident_acoustic_rate,
        (alpha + u_right + cr) / dx + 2.0 * cr / dy + 2.0 * cr / dz,
    );
    let mut new_density = 0.0;
    let mut inlet_mass = 0.0;
    let mut outlet_mass = 0.0;
    for (k, budget) in view.species_balances.iter().enumerate() {
        let inlet = 0.5 * (u_left * left[k] + u_right * right[k] - alpha * (right[k] - left[k]));
        let outlet = u_right * right[k];
        let expected = right[k] + dt / dx * (inlet - outlet);
        close(view.partial_densities[k], expected);
        close(budget.mass, expected * dx * dy * dz);
        close(budget.boundary_transfer[0][0], -inlet * dy * dz * dt);
        close(budget.boundary_transfer[0][1], outlet * dy * dz * dt);
        assert_eq!(budget.boundary_transfer[1..], [[0.0; 2]; 2]);
        close(budget.ledger_residual, 0.0);
        new_density += expected;
        inlet_mass += budget.boundary_transfer[0][0];
        outlet_mass += budget.boundary_transfer[0][1];
    }
    // Derive the energy and momentum update independently of the solver and
    // evaluate the EOS at the new composition, after the inlet adds species 3.
    let ml = dl * u_left;
    let mr = dr * u_right;
    let fl = ml * u_left + pl;
    let fr = mr * u_right + pr;
    let expected_momentum = mr + dt / dx * (0.5 * (fl + fr - alpha * (mr - ml)) - fr);
    let total_l = el + 0.5 * ml * u_left;
    let total_r = er + 0.5 * mr * u_right;
    let flux_l = (total_l + pl) * u_left;
    let flux_r = (total_r + pr) * u_right;
    let expected_energy =
        total_r + dt / dx * (0.5 * (flux_l + flux_r - alpha * (total_r - total_l)) - flux_r);
    let state = view.conservative[0];
    close(state[0], new_density);
    close(state[1], expected_momentum);
    close(state[4], expected_energy);
    let thermal = expected_energy - expected_momentum.powi(2) / (2.0 * new_density);
    let (_, r_density, cv_density, _) =
        coefficients(view.partial_densities.try_into().unwrap(), 1.0);
    close(
        report.diagnostics.min_pressure,
        thermal * r_density / cv_density,
    );
    close(report.diagnostics.min_temperature, thermal / cv_density);
    close(report.boundary_transfer[0][0][0], inlet_mass);
    close(report.boundary_transfer[0][1][0], outlet_mass);
    for (residual, initial) in report.ledger_residual.into_iter().zip(state_before) {
        close(residual / initial.abs().max(1.0) / (dx * dy * dz), 0.0);
    }
}

#[test]
fn initialization_checks_species_shape_state_and_payload() {
    let eos = properties([1.4; 3], [208.0, 297.0, 189.0]);
    let grid = GridGeometry::new([2; 3], [0.2; 3], [0.0; 3]).unwrap();
    let faces = [[GasMixtureFace::SlipWall; 2]; 3];
    let invalid = GasMixtureSimulation::from_fn(
        grid.clone(),
        eos.clone(),
        0.5,
        1 << 20,
        faces,
        |_, _, partial| {
            partial.copy_from_slice(&[1.0, -0.1, 0.0]);
            ([0.0; 3], 300.0)
        },
    );
    assert!(
        matches!(invalid, Err(CompressibleError::InvalidState(failure))
        if failure.component == Some(6) && failure.cell == Some(0)
        && failure.cause == CompressibleCause::NegativeSpeciesDensity)
    );

    let short = GasMixtureFace::Reservoir {
        partial_densities: &[1.0, 0.0],
        velocity: [0.0; 3],
        temperature: 300.0,
    };
    let invalid = GasMixtureSimulation::from_fn(
        grid.clone(),
        eos.clone(),
        0.5,
        1 << 20,
        [faces[0], [GasMixtureFace::SlipWall, short], faces[2]],
        |_, _, _| panic!("invalid reservoir must reject before initializing cells"),
    );
    assert!(matches!(
        invalid,
        Err(CompressibleError::InvalidReservoirComposition {
            axis: Axis::Y,
            upper: true,
            expected: 3,
            actual: 2,
        })
    ));

    let initializer = |_, _, partial: &mut [f64]| {
        partial.copy_from_slice(&[1.0, 0.1, 0.3]);
        ([0.0; 3], 300.0)
    };
    let required =
        GasMixtureSimulation::from_fn(grid.clone(), eos.clone(), 0.5, 1 << 20, faces, initializer)
            .unwrap()
            .allocated_bytes();
    let refused = GasMixtureSimulation::from_fn(grid, eos, 0.5, required - 1, faces, initializer);
    assert!(
        matches!(refused, Err(CompressibleError::BufferLimit { required: actual, limit })
        if actual == required && limit == required - 1)
    );
}

#[test]
fn hllc_keeps_stationary_material_contacts_sharp_along_every_axis() {
    for d in 0..3 {
        let grid = GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap();
        let eos = properties([1.5; 3], [1.0, 2.0, 4.0]).with_hllc();
        let mut sim = GasMixtureSimulation::from_fn(
            grid,
            eos,
            0.45,
            1 << 20,
            [[GasMixtureFace::Periodic; 2]; 3],
            |_, p, partial| {
                partial.fill(0.0);
                if p[d] < 0.5 {
                    partial[0] = 2.0;
                } else {
                    partial[1] = 1.0;
                }
                ([0.0; 3], 1.0)
            },
        )
        .unwrap();
        let initial = sim.view().partial_densities.to_vec();
        for _ in 0..10 {
            let report = sim.step(0.01, |_| false).unwrap();
            assert_eq!(report.method, "hllc-euler-ideal-gas-mixture-v1");
            assert_eq!(report.flux_fallbacks, 0);
            assert_eq!(sim.view().partial_densities, initial);
            close(sim.view().diagnostics.min_pressure, 2.0);
        }
    }
}

#[test]
fn hllc_composition_follows_mass_flux_and_fallback_conserves_every_species() {
    for (speed, expanding) in [(0.5, false), (-0.5, false), (8.0, true)] {
        let grid = GridGeometry::new([2, 1, 1], [0.5, 1.0, 1.0], [0.0; 3]).unwrap();
        let mut sim = GasMixtureSimulation::from_fn(
            grid,
            properties([1.5; 3], [1.0; 3]).with_hllc(),
            0.4,
            1 << 20,
            [[GasMixtureFace::Periodic; 2]; 3],
            |_, [x, _, _], partial| {
                partial.fill(0.0);
                let left = x < 0.5;
                partial[usize::from(!left)] = 1.0;
                (
                    [if left && expanding { -speed } else { speed }, 0.0, 0.0],
                    1.0,
                )
            },
        )
        .unwrap();
        let totals = sim.view().diagnostics.totals;
        let report = sim.step(0.001, |_| false).unwrap();
        if expanding {
            assert_eq!(report.flux_fallbacks, 1);
        } else {
            assert_eq!(report.flux_fallbacks, 0);
            close(
                sim.view().partial_densities[1],
                speed.abs() * report.accepted_dt / 0.5,
            );
        }
        for (a, b) in sim.view().diagnostics.totals.into_iter().zip(totals) {
            close(a, b);
        }
        for b in sim.view().species_balances {
            close(b.initial_mass_change, 0.0);
        }
    }
}

#[test]
fn hllc_sod_interface_matches_rankine_hugoniot_update_with_species() {
    let grid = GridGeometry::new([2, 1, 1], [0.5, 1.0, 1.0], [0.0; 3]).unwrap();
    let mut sim = GasMixtureSimulation::from_fn(
        grid,
        properties([1.4; 3], [1.0; 3]).with_hllc(),
        0.45,
        1 << 20,
        [[GasMixtureFace::Extrapolated; 2]; 3],
        |_, [x, _, _], partial| {
            if x < 0.5 {
                partial.copy_from_slice(&[1.0, 0.0, 0.0]);
                ([0.0; 3], 1.0)
            } else {
                partial.copy_from_slice(&[0.0, 0.125, 0.0]);
                ([0.0; 3], 0.8)
            }
        },
    )
    .unwrap();
    // p_L=1 and p_R=1/10 at rest. Using +/-sqrt(7/5) acoustic bounds
    // gives rho*_L=7/11 and E*_L=167/110. Evaluate the jump relation
    // F_L + S_L (U*_L - U_L) independently of the primitive flux code.
    let wave = -(7.0_f64 / 5.0).sqrt();
    let contact = -0.8 / wave;
    let density = 7.0 / 11.0;
    let flux = [
        wave * (density - 1.0),
        1.0 + wave * density * contact,
        wave * (167.0 / 110.0 - 2.5),
    ];
    let dt = 0.01;
    let step = sim.step(dt, |_| false).unwrap();
    assert_eq!(step.flux_fallbacks, 0);
    close(step.accepted_dt, dt);
    let view = sim.view();
    let [mass, momentum, energy] = flux.map(|v| v * dt / 0.5);
    let expected = [
        [1.0 - mass, dt / 0.5 - momentum, 0.0, 0.0, 2.5 - energy],
        [
            0.125 + mass,
            momentum - 0.1 * dt / 0.5,
            0.0,
            0.0,
            0.25 + energy,
        ],
    ];
    for (cell, target) in view.conservative.iter().zip(expected) {
        for (&a, b) in cell.iter().zip(target) {
            close(a, b);
        }
    }
    for (&a, b) in view
        .partial_densities
        .iter()
        .zip([1.0 - mass, 0.0, 0.0, mass, 0.125, 0.0])
    {
        close(a, b);
    }
}
