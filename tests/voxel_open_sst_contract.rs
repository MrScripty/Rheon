//! Check scalar transport at openings independently of the SST update.
//! The pointwise constitutive law is shared. The tests prescribe analytic
//! face fluxes or use a uniform scalar whose net advective flux must vanish.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ChannelSstBalance, Inflow, MaterialPair, MaterialProperties, NoSlipWalls, OpenBoundaries,
        OpenFace, OpenSstSimulation, SstBoundaries, SstInflow, SstProduction, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation, sst,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: [usize; 3] = [5, 6, 7];
const CELLS: usize = N[0] * N[1] * N[2];
const H: [f64; 3] = [0.1, 0.14, 0.09];
const RHO: f64 = 1.7;
const NU: f64 = 0.00018;
const DT: f64 = 0.002;
const SPEED: f64 = 0.91;
const GAS: Inflow = Inflow {
    liquid_fraction: 0.,
    temperature_kelvin: 295.,
};
const INLET: OpenFace = OpenFace::VelocityInlet {
    speed_m_s: SPEED,
    inflow: GAS,
};
const TOLERANCE: PressureSettings = PressureSettings {
    relative_residual: 1e-12,
    absolute_residual: 1e-13,
    divergence_limit: 1e-8,
    max_iterations: 2000,
};

type Cell = [usize; 3];

fn cell(i: usize) -> Cell {
    [i % N[0], i / N[0] % N[1], i / (N[0] * N[1])]
}

fn index([x, y, z]: Cell) -> usize {
    x + N[0] * (y + N[1] * z)
}

fn pressure(pressure_pa: f64) -> OpenFace {
    OpenFace::Pressure {
        pressure_pa,
        inflow: GAS,
    }
}

fn fresh(physics: VoxelMaterialPhysics<'_>, settings: PressureSettings) -> VoxelMaterialSimulation {
    let gas = MaterialProperties::new(RHO, RHO * NU).unwrap();
    VoxelMaterialSimulation::new_with_physics(
        GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap(),
        MaterialPair::new(gas, gas),
        &[0.; CELLS],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: settings,
            memory_limit: 16 << 20,
        },
        physics,
    )
    .unwrap()
}

fn flow(
    physics: VoxelMaterialPhysics<'_>,
    boundaries: SstBoundaries,
    fields: &[[f64; 2]],
    settings: PressureSettings,
) -> OpenSstSimulation {
    let (k, omega): (Vec<_>, Vec<_>) = fields.iter().map(|&[k, w]| (k, w)).unzip();
    OpenSstSimulation::new(
        fresh(physics, settings),
        &k,
        &omega,
        boundaries,
        SstProduction::CellGradient,
    )
    .unwrap()
}

fn close(label: &str, value: f64, expected: f64) {
    assert!(
        (value - expected).abs() <= 2e-11 * expected.abs().max(1e-5),
        "{label} was {value:e}, expected {expected:e}"
    );
}

fn check_balance(b: ChannelSstBalance) {
    assert!(b.inflow > 0. && b.outflow > 0.);
    let delta = b.inflow - b.outflow + b.production - b.destruction + b.cross_diffusion + b.wall;
    close("scalar balance", b.after, b.before + delta);
    assert!(b.defect <= 1e-13 * b.before);
}

const GRADIENTS: [[f64; 3]; 2] = [[0.002, 0.001, 0.003], [0.9, 1.3, -1.0]];
fn affine(p: Cell) -> [f64; 2] {
    let mut q = [0.003, 3.];
    for d in 0..3 {
        for s in 0..2 {
            q[s] += GRADIENTS[s][d] * H[d] * (p[d] as f64 + 0.5);
        }
    }
    q
}

fn wall(d: usize) -> [f64; 2] {
    [0., 60. * NU / (0.075 * (H[d] / 2.).powi(2))]
}

// One low wall and one perpendicular high wall. The opposite faces allow
// free slip. A face with zero normal gradient removes half the affine slope
// at a boundary cell. Each no-slip face adds its own Dirichlet term.
fn plug_terms(p: Cell, stream: usize, speed: f64) -> sst::SstTerms {
    let lo = (stream + 1) % 3;
    let hi = (stream + 2) % 3;
    let distance = ((p[lo] as f64 + 0.5) * H[lo]).min(((N[hi] - p[hi]) as f64 - 0.5) * H[hi]);
    let mut velocity_gradient = [[0.; 3]; 3];
    let [k, omega] = affine(p);
    let mut gradient = GRADIENTS;
    for d in 0..3 {
        if p[d] == 0 || p[d] + 1 == N[d] {
            for row in &mut gradient {
                row[d] *= 0.5;
            }
        }
    }
    for (d, sign, at_wall) in [(lo, 1., p[lo] == 0), (hi, -1., p[hi] + 1 == N[hi])] {
        if at_wall {
            velocity_gradient[stream][d] = sign * speed / H[d];
            for (s, q) in [k, omega].into_iter().enumerate() {
                gradient[s][d] += sign * (q - wall(d)[s]) / H[d];
            }
        }
    }
    sst::evaluate(&sst::SstPoint {
        nu: NU,
        density: RHO,
        k,
        omega,
        wall_distance: distance,
        velocity_gradient,
        grad_k: gradient[0],
        grad_omega: gradient[1],
    })
    .unwrap()
}

fn plug_transfer(
    stream: usize,
    speed: f64,
    s: usize,
    reservoir: f64,
    old: &[[f64; 2]],
    terms: &[sst::SstTerms],
) -> (Vec<f64>, f64, f64) {
    let lo = (stream + 1) % 3;
    let hi = (stream + 2) % 3;
    let mut change = vec![0.; CELLS];
    let mut wall_total = 0.;
    let mut outflow = 0.;
    let sweep = DT * SPEED / H[stream];
    let diffusion = |i: usize| [terms[i].k_diffusivity, terms[i].omega_diffusivity][s];
    for (i, q) in old.iter().enumerate() {
        let p = cell(i);
        // Scatter each internal diffusive flux exactly once.
        for d in 0..3 {
            let mut high = p;
            high[d] += 1;
            if high[d] < N[d] {
                let j = index(high);
                let diff = 0.5 * (diffusion(i) + diffusion(j));
                let delta = DT * diff * (old[j][s] - q[s]) / H[d].powi(2);
                change[i] += delta;
                change[j] -= delta;
            }
        }
        for (d, adjacent) in [(lo, p[lo] == 0), (hi, p[hi] + 1 == N[hi])] {
            if adjacent {
                let delta = 2. * DT * NU * (wall(d)[s] - q[s]) / H[d].powi(2);
                change[i] += delta;
                wall_total += delta;
            }
        }
        let layer = if speed > 0. {
            p[stream]
        } else {
            N[stream] - 1 - p[stream]
        };
        if layer + 1 == N[stream] {
            outflow += sweep * q[s];
        }
        let donor = if layer == 0 {
            reservoir
        } else {
            q[s] - speed.signum() * GRADIENTS[s][stream] * H[stream]
        };
        change[i] += sweep * (donor - q[s]);
    }
    (change, wall_total / CELLS as f64, outflow / CELLS as f64)
}

#[test]
fn rotated_plug_matches_cell_updates_and_all_boundary_transfers() {
    let old = (0..CELLS).map(|i| affine(cell(i))).collect::<Vec<_>>();
    let upstream = SstInflow {
        k: 0.027,
        omega: 9.,
    };
    let downstream = SstInflow { k: 0.9, omega: 72. };
    for (stream, axis) in AXES.into_iter().enumerate() {
        let lo = (stream + 1) % 3;
        let hi = (stream + 2) % 3;
        for entry in [0, 1] {
            let mut openings = OpenBoundaries::default();
            openings.0[stream][entry] = Some(INLET);
            openings.0[stream][1 - entry] = Some(pressure(0.));
            let mut reservoirs = SstBoundaries::default();
            reservoirs.0[stream][entry] = Some(upstream);
            reservoirs.0[stream][1 - entry] = Some(downstream);
            let mut walls = NoSlipWalls::default();
            walls.0[lo][0] = true;
            walls.0[hi][1] = true;
            let mut flow = flow(
                VoxelMaterialPhysics {
                    open_boundaries: openings,
                    no_slip_walls: walls,
                    ..Default::default()
                },
                reservoirs,
                &old,
                TOLERANCE,
            );
            let speed = if entry == 0 { SPEED } else { -SPEED };
            assert!(
                flow.state()
                    .velocity(axis)
                    .iter()
                    .all(|u| (u - speed).abs() < 1e-10)
            );
            let terms = (0..CELLS)
                .map(|i| plug_terms(cell(i), stream, speed))
                .collect::<Vec<_>>();
            assert!(terms.iter().any(|t| (0.1..0.9).contains(&t.f1)));
            let r = flow.step(DT, |_| false).unwrap();
            assert_eq!(r.dt, DT);
            let report = flow.report().unwrap();
            let (k, omega) = flow.fields();
            let uncapped = terms
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let p = cell(i);
                    let low = if p[lo] == 0 {
                        (speed / H[lo]).powi(2)
                    } else {
                        0.
                    };
                    let high = if p[hi] + 1 == N[hi] {
                        (speed / H[hi]).powi(2)
                    } else {
                        0.
                    };
                    t.nu_t * (low + high)
                })
                .sum::<f64>()
                * DT
                / CELLS as f64;
            close("uncapped production", report.strain_production, uncapped);
            assert!(report.k.production > 0. && report.k.production < uncapped);
            // Plug flow has no bulk velocity gradient. The production above
            // samples wall-adjacent cells, while each wall uses molecular stress.
            close("bulk strain work", report.bulk_work, 0.);
            close("molecular bulk strain work", report.molecular_bulk_work, 0.);
            for (s, actual, reservoir, budget) in [
                (0, k, upstream.k, report.k),
                (1, omega, upstream.omega, report.omega),
            ] {
                let (change, wall_input, exported) =
                    plug_transfer(stream, speed, s, reservoir, &old, &terms);
                let mut produced = 0.;
                let mut destroyed = 0.;
                let mut mixed = 0.;
                for (i, t) in terms.iter().enumerate() {
                    let q = old[i][s];
                    let source = [t.k_production, t.omega_production][s];
                    let sink = [t.k_destruction, t.omega_destruction][s];
                    let cross = [0., t.cross_diffusion][s];
                    let expected = (q + change[i] + DT * (source + cross.max(0.)))
                        / (1. + DT * (sink - cross.min(0.)) / q);
                    produced += DT * source;
                    destroyed += DT * sink * expected / q;
                    mixed += DT * (cross.max(0.) + cross.min(0.) * expected / q);
                    assert!(actual[i] > 0.);
                    close("plug", actual[i], expected);
                }
                check_balance(budget);
                let count = CELLS as f64;
                close(
                    "before",
                    budget.before,
                    old.iter().map(|q| q[s]).sum::<f64>() / count,
                );
                close("after", budget.after, actual.iter().sum::<f64>() / count);
                close("production", budget.production, produced / count);
                close("destruction", budget.destruction, destroyed / count);
                close("cross", budget.cross_diffusion, mixed / count);
                close("wall", budget.wall, wall_input);
                close(
                    "inlet",
                    budget.inflow,
                    DT * SPEED * reservoir / (N[stream] as f64 * H[stream]),
                );
                close("outlet", budget.outflow, exported);
            }
        }
    }
}

#[test]
fn either_pressure_face_can_supply_turbulence_after_startup_from_rest() {
    let reservoirs = [
        SstInflow {
            k: 0.012,
            omega: 1.5,
        },
        SstInflow {
            k: 0.084,
            omega: 8.1,
        },
    ];
    let mut boundaries = SstBoundaries::default();
    boundaries.0[0] = reservoirs.map(Some);
    let length = H[0] * N[0] as f64;
    let delta_pa = 17.;
    for entry in [0, 1] {
        let mut openings = OpenBoundaries::default();
        openings.0[0][entry] = Some(pressure(delta_pa));
        openings.0[0][1 - entry] = Some(pressure(0.));
        let mut sim = flow(
            VoxelMaterialPhysics {
                open_boundaries: openings,
                no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
                periodic_axes: [false, false, true],
                ..Default::default()
            },
            boundaries,
            &[[0., 3.]; CELLS],
            TOLERANCE,
        );
        sim.enable_pressure_modes().unwrap();
        assert_eq!(sim.step(DT, |_| false).unwrap().dt, DT);
        let first = sim.report().unwrap();
        assert_eq!((first.k.inflow, first.omega.inflow), (0., 0.));
        assert!(sim.fields().0.iter().all(|&q| q == 0.));
        let omega = sim.fields().1.to_vec();
        let speed = DT * delta_pa / (RHO * length);
        let sign = if entry == 0 { 1. } else { -1. };
        for &u in sim.state().velocity(Axis::X) {
            close("pressure acceleration", u, sign * speed);
        }

        assert_eq!(sim.step(DT, |_| false).unwrap().dt, DT);
        let report = sim.report().unwrap();
        let reservoir = reservoirs[entry];
        let volume_fraction = speed * DT / length;
        close(
            "k imported by pressure",
            report.k.inflow,
            volume_fraction * reservoir.k,
        );
        close(
            "omega imported by pressure",
            report.omega.inflow,
            volume_fraction * reservoir.omega,
        );
        assert_eq!(report.k.outflow, 0.);
        // Zero initial k eliminates internal k fluxes and production in the
        // second interval. Only the first layer can receive k from upstream.
        for (i, &k) in sim.fields().0.iter().enumerate() {
            if cell(i)[0] == entry * (N[0] - 1) {
                let expected = speed * DT / H[0] * reservoir.k / (1. + DT * 0.09 * omega[i]);
                close("backflow donor", k, expected);
            } else {
                assert_eq!(k, 0.);
            }
        }
        let mean_omega = omega.iter().sum::<f64>() / CELLS as f64;
        close(
            "omega exported",
            report.omega.outflow,
            volume_fraction * mean_omega,
        );
        check_balance(report.omega);
    }
}

#[test]
fn ramp_imports_both_scalars_with_the_prescribed_swept_volume() {
    let mut openings = OpenBoundaries::default();
    openings.0[1] = [Some(pressure(0.)), Some(INLET)];
    let inlet = SstInflow {
        k: 0.052,
        omega: 7.3,
    };
    let mut boundaries = SstBoundaries::default();
    boundaries.0[1] = [Some(SstInflow { k: 0., omega: 1. }), Some(inlet)];
    let duration = 2.5 * DT;
    // Integrate the cubic analytically, including the hold after 2.5 steps.
    let distance = |t: f64| {
        let s = (t / duration).min(1.);
        SPEED * (duration * s.powi(3) * (1. - 0.5 * s) + (t - duration).max(0.))
    };
    for integrated in [false, true] {
        let mut sim = fresh(
            VoxelMaterialPhysics {
                open_boundaries: openings,
                no_slip_walls: NoSlipWalls([[true, false], [false; 2], [false; 2]]),
                periodic_axes: [false, false, true],
                ..Default::default()
            },
            TOLERANCE,
        );
        if integrated {
            sim.enable_integrated_inlet_ramp(duration).unwrap();
        } else {
            sim.enable_inlet_ramp(duration).unwrap();
        }
        let mut flow = OpenSstSimulation::new(
            sim,
            &[0.01; CELLS],
            &[2.; CELLS],
            boundaries,
            SstProduction::CellGradient,
        )
        .unwrap();
        flow.enable_pressure_modes().unwrap();
        for step in 0..5 {
            let t = step as f64 * DT;
            let swept = if integrated {
                distance(t + DT) - distance(t)
            } else {
                let s = (t / duration).min(1.);
                DT * SPEED * s.powi(2) * (3. - 2. * s)
            };
            let result = flow.step(DT, |_| false).unwrap();
            assert_eq!(result.dt, DT);
            let entered = result.transport.open_exchange[1][1].volume_in_m3[1];
            let report = flow.report().unwrap();
            let fraction = swept / (N[1] as f64 * H[1]);
            close(
                "swept fraction",
                entered / (CELLS as f64 * H.iter().product::<f64>()),
                fraction,
            );
            close("ramp k", report.k.inflow, inlet.k * fraction);
            close("ramp omega", report.omega.inflow, inlet.omega * fraction);
            if step == 0 {
                // Only the first layer beside low X has shear at startup.
                // F2 saturates to one here with the supplied k and omega.
                let shear = swept / DT / H[0];
                let eddy = 0.01 / (shear / 0.31).max(2.);
                let production = DT * eddy * shear.powi(2) / N[0] as f64;
                close(
                    "sampled strain production",
                    report.strain_production,
                    production,
                );
            }
        }
    }
}

#[test]
fn two_inlets_use_the_corrected_volume_flux_and_extrapolate_tangential_velocity() {
    let other = OpenFace::VelocityInlet {
        speed_m_s: 0.27,
        inflow: GAS,
    };
    let openings = OpenBoundaries([
        [Some(INLET), Some(pressure(0.))],
        [Some(other), None],
        [None; 2],
    ]);
    let old = SstInflow {
        k: 0.011,
        omega: 3.2,
    };
    let mut sim = flow(
        VoxelMaterialPhysics {
            open_boundaries: openings,
            no_slip_walls: NoSlipWalls([[false; 2], [false; 2], [true, false]]),
            ..Default::default()
        },
        SstBoundaries(openings.0.map(|pair| pair.map(|face| face.map(|_| old)))),
        &[[old.k, old.omega]; CELLS],
        // Leave a measurable continuity residual in the accepted velocity.
        // Advecting with it directly would change a uniform scalar.
        PressureSettings {
            relative_residual: 1e-5,
            divergence_limit: 1e-3,
            ..TOLERANCE
        },
    );
    let state = sim.state();
    let face = |a: usize, p: Cell| {
        state.velocity(AXES[a])[state.geometry().face_index(AXES[a], p).unwrap()]
    };
    let mut divergence = 0_f64;
    let mut expected = Vec::new();
    for i in 0..CELLS {
        let p = cell(i);
        let mut g = [[0.; 3]; 3];
        for (a, row) in g.iter_mut().enumerate() {
            let upper = |mut q: Cell| {
                q[a] += 1;
                face(a, q)
            };
            let centre = |q| 0.5 * (face(a, q) + upper(q));
            for (d, value) in row.iter_mut().enumerate() {
                if d == a {
                    *value = (upper(p) - face(a, p)) / H[a];
                    continue;
                }
                // Average to transverse face centres. Only the low Z face
                // prescribes zero tangential speed in this strain stencil.
                let lower = if d == 2 && p[d] == 0 {
                    0.
                } else {
                    let mut q = p;
                    q[d] = p[d].saturating_sub(1);
                    0.5 * (centre(p) + centre(q))
                };
                let mut q = p;
                q[d] = (p[d] + 1).min(N[d] - 1);
                let higher = 0.5 * (centre(p) + centre(q));
                *value = (higher - lower) / H[d];
            }
        }
        divergence = divergence.max((g[0][0] + g[1][1] + g[2][2]).abs());
        let mut grad_k = [0.; 3];
        let mut grad_omega = [0.; 3];
        let mut diffusion = 0.;
        if p[2] == 0 {
            grad_k[2] = old.k / H[2];
            grad_omega[2] = (old.omega - wall(2)[1]) / H[2];
            diffusion = -2. * NU * old.k / H[2].powi(2);
        }
        let t = sst::evaluate(&sst::SstPoint {
            nu: NU,
            density: RHO,
            k: old.k,
            omega: old.omega,
            wall_distance: H[2] * (p[2] as f64 + 0.5),
            velocity_gradient: g,
            grad_k,
            grad_omega,
        })
        .unwrap();
        expected.push((old.k + DT * (t.k_production + diffusion)) / (1. + DT * 0.09 * old.omega));
    }
    assert!(divergence > 1e-7);
    let step = sim.step(DT, |_| false).unwrap();
    assert_eq!(step.dt, DT);
    assert!(step.transport.correction_max > 0.);
    let report = sim.report().unwrap();
    for (&k, target) in sim.fields().0.iter().zip(expected) {
        close("constant scalar advection", k, target);
    }
    check_balance(report.k);
    check_balance(report.omega);
    for (b, q) in [(report.k, old.k), (report.omega, old.omega)] {
        close("uniform advective transfer", b.inflow, b.outflow);
        let export = step.transport.open_exchange[0][1].volume_out_m3[1];
        let volume = CELLS as f64 * H.iter().product::<f64>();
        close("pressure export", b.outflow, q * export / volume);
    }
}
