//! Reconstruct wet-cell budgets from the public backward-step fields.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{Duct, LayeredReport, LayeredSstSimulation as Flow, Ledge, Profile},
    },
};

const NX: usize = 8;
const NY: usize = 7;
const NZ: usize = 5;
const LIP: usize = 3;
const H: usize = 3;
const Y: [f64; NY + 1] = [0., 0.007, 0.023, 0.056, 0.072, 0.102, 0.16, 0.22];
const DX: f64 = 0.125;
const DZ: f64 = 0.08;
const RHO: f64 = 1.7;
const NU: f64 = 0.00012;
const DT: f64 = 0.00025;
const TOL: f64 = 1e-9;
const BACK: SstInflow = SstInflow {
    k: 0.013,
    omega: 13.,
};

#[track_caller]
fn near(x: f64, y: f64) {
    let tol = 2e-15 + 1e-13 * y.abs();
    assert!((x - y).abs() <= tol, "{x:e} vs {y:e}, tolerance {tol:e}");
}

fn height(j: usize) -> f64 {
    Y[j + 1] - Y[j]
}
fn floor(i: usize) -> usize {
    if i < LIP { H } else { 0 }
}
fn cell(i: usize, j: usize, k: usize) -> usize {
    i + NX * (j + NY * k)
}
fn u(f: &Flow, i: usize, j: usize, k: usize) -> f64 {
    f.velocity(Axis::X)[i + (NX + 1) * (j + NY * k)]
}
fn v(f: &Flow, i: usize, j: usize, k: usize) -> f64 {
    f.velocity(Axis::Y)[i + NX * (j + (NY + 1) * k)]
}
fn w(f: &Flow, i: usize, j: usize, k: usize) -> f64 {
    f.velocity(Axis::Z)[cell(i, j, k)]
}

fn speed(j: usize, k: usize) -> f64 {
    if j < H {
        0.
    } else {
        0.45 + 0.012 * j as f64 + 0.025 * (k as f64).cos()
    }
}

fn scalar(j: usize, k: usize) -> SstInflow {
    SstInflow {
        k: 0.002 + 0.0003 * (j + 2 * k) as f64,
        omega: 7. + 0.4 * (3 * j + k) as f64,
    }
}

fn flow(free_lid: bool) -> Flow {
    let profile = std::array::from_fn::<_, { NY * NZ }, _>(|a| speed(a % NY, a / NY));
    let scalars = std::array::from_fn::<_, { NY * NZ }, _>(|a| scalar(a % NY, a / NY));
    let transverse = std::array::from_fn::<_, { (NY + 1) * NZ }, _>(|a| {
        if (H + 1..NY).contains(&(a % (NY + 1))) {
            0.02 * (a as f64).cos()
        } else {
            0.
        }
    });
    Flow::new_with_backward_step(
        Duct {
            nx: NX,
            nz: NZ,
            dx: DX,
            dz: DZ,
            y: &Y,
            fluid: MaterialProperties::new(RHO, RHO * NU).unwrap(),
            free_lid,
            developed: false,
            backflow: BACK,
        },
        Profile {
            u: &profile,
            v: &transverse,
            w: &profile.map(|x| 0.07 * x),
            scalars: &scalars,
            pressure_drop_per_m: 0.13,
        },
        Ledge {
            lip: LIP,
            height: H,
        },
        4 << 20,
    )
    .unwrap()
}

// A corner streamfunction transfers volume from above the lip into
// the expansion, with a reversed outlet panel below the lip. W is
// independent of span, so its discrete divergence also vanishes.
fn seed(a: Axis, [i, j, k]: [usize; 3]) -> f64 {
    let psi = |x: usize, y: usize| {
        if y == H {
            [0., 0., 0., 0., 0.001, 0.002, 0.004, 0.003, -0.0009][x] * (1. + 0.08 * k as f64)
        } else {
            0.
        }
    };
    match a {
        Axis::X => speed(j, k) + (psi(i, j + 1) - psi(i, j)) / height(j),
        Axis::Y => (psi(i, j) - psi(i + 1, j)) / DX,
        Axis::Z if j >= floor(i) => 0.013 + 0.001 * i as f64 + 0.004 * j as f64,
        Axis::Z => 0.,
    }
}

#[test]
fn prescribed_inlet_flux_excludes_the_step_and_outlet_backflow() {
    let mut f = flow(false);
    f.initialize_velocity(TOL, seed).unwrap();
    let span = NZ as f64 * DZ;
    let depth = Y[NY] - Y[H];
    let volume = span * DX * (NX as f64 * Y[NY] - LIP as f64 * Y[H]);
    let mut discharge = 0.;
    let mut second = 0.;
    let mut energy = 0.;
    let mut omega = 0.;
    for j in H..NY {
        for k in 0..NZ {
            let rate = speed(j, k) * DZ * height(j);
            discharge += rate;
            second += rate * speed(j, k);
            energy += rate * scalar(j, k).k;
            omega += rate * scalar(j, k).omega;
        }
    }
    let reference = 0.5;
    for _ in 0..3 {
        let b = f.inlet_flux(reference).unwrap();
        near(b.area_m2, depth * span);
        near(b.volume_m3_s, discharge);
        near(b.mass_kg_s, RHO * discharge);
        near(b.momentum_x_n, RHO * second);
        near(b.turbulent_energy_w, RHO * energy);
        near(b.omega_m3_s2, omega);
        near(b.displacement_m, depth - discharge / (span * reference));
        near(
            b.momentum_thickness_m,
            (discharge - second / reference) / (span * reference),
        );

        // Scalar transport also imports the outlet reservoir on reversed
        // panels. Its contribution is separate from the prescribed inlet.
        let mut reverse = 0.;
        for k in 0..NZ {
            for j in 0..NY {
                reverse += (-u(&f, NX, j, k)).max(0.) * height(j) * DZ;
            }
        }
        assert!(reverse > 0.);
        let t = f.advance(DT, TOL, || false).unwrap().turbulence;
        near(
            t.k.inflow * volume,
            DT * (b.turbulent_energy_w / RHO + reverse * BACK.k),
        );
        near(
            t.omega.inflow * volume,
            DT * (b.omega_m3_s2 + reverse * BACK.omega),
        );
    }
    assert_ne!(f.turbulence()[0][cell(0, H, 0)], scalar(H, 0).k);
}

#[derive(Default)]
struct Inventory {
    volume: f64,
    scalars: [f64; 2],
    momentum: [f64; 3],
    divergence: f64,
}

fn inventory(f: &Flow) -> Inventory {
    let mut sum = Inventory::default();
    for k in 0..NZ {
        for j in 0..NY {
            assert_eq!(u(f, 0, j, k), speed(j, k));
            let h = height(j);
            let volume = DX * h * DZ;
            for i in 0..NX {
                let c = cell(i, j, k);
                let q = f.turbulence().map(|field| field[c]);
                let low = [u(f, i, j, k), v(f, i, j, k), w(f, i, j, k)];
                let high = [u(f, i + 1, j, k), v(f, i, j + 1, k), w(f, i, j, k + 1)];
                if j < floor(i) {
                    assert_eq!(low, [0.; 3]);
                    assert_eq!(high, [0.; 3]);
                    assert_eq!(q, [0.; 2]);
                    assert_eq!(f.pressure()[c], 0.);
                    continue;
                }
                assert!(q[0] > 0. && q[1] > 0. && f.pressure()[c].is_finite());
                if j == floor(i) {
                    assert_eq!(low[1], 0.);
                }
                if j + 1 == NY {
                    assert_eq!(high[1], 0.);
                }
                if k + 1 == NZ {
                    assert_eq!(high[2], w(f, i, j, 0));
                }
                sum.volume += volume;
                for (amount, value) in sum.scalars.iter_mut().zip(q) {
                    *amount += value * volume;
                }
                let mut net = 0.;
                for (d, area) in [h * DZ, DX * DZ, DX * h].into_iter().enumerate() {
                    net += area * (high[d] - low[d]);
                    // One half mass per face. Omit the prescribed inlet.
                    let left = if d == 0 && i == 0 { 0. } else { low[d] };
                    sum.momentum[d] += 0.5 * RHO * volume * (left + high[d]);
                }
                sum.divergence = sum.divergence.max((net / volume).abs());
            }
        }
    }
    sum
}

fn pressure_force(f: &Flow, r: LayeredReport) -> [f64; 3] {
    let load = r.step_load.unwrap();
    let p = |i, j, k| f.pressure()[cell(i, j, k)];
    let mut gradient = [0.; 3];
    let mut outside = [0.; 3];
    let mut reaction = [0.; 3];
    let mut trace = [0.; 3];
    let (mut work, mut inlet_work) = (0., 0.);
    for k in 0..NZ {
        for i in 0..NX {
            let first = floor(i);
            let area = DX * DZ;
            outside[1] -= area * p(i, NY - 1, k);
            if i < LIP {
                let d1 = 0.5 * height(H);
                let d2 = height(H) + 0.5 * height(H + 1);
                let wall = (d2 * p(i, H, k) - d1 * p(i, H + 1, k)) / (d2 - d1);
                trace[1] -= area * wall;
                reaction[1] -= area * p(i, H, k);
            } else {
                outside[1] += area * p(i, 0, k);
            }
            for j in first..NY {
                let here = p(i, j, k);
                let h = height(j);
                if i == 0 {
                    outside[0] += h * DZ * here;
                    inlet_work += h * DZ * here * speed(j, k);
                } else if i == LIP && j < H {
                    reaction[0] -= h * DZ * here;
                    trace[0] -= h * DZ * (1.5 * here - 0.5 * p(i + 1, j, k));
                }
                // Count each free face once, including the outlet half
                // cell and periodic seam. Wall-normal speeds are fixed.
                let right = if i + 1 == NX { 0. } else { p(i + 1, j, k) };
                let up = if j + 1 == NY { here } else { p(i, j + 1, k) };
                let force = [
                    (here - right) * h * DZ,
                    (here - up) * area,
                    (here - p(i, j, (k + 1) % NZ)) * DX * h,
                ];
                let velocity = [u(f, i + 1, j, k), v(f, i, j + 1, k), w(f, i, j, k + 1)];
                for d in 0..3 {
                    gradient[d] += force[d];
                    work += force[d] * velocity[d];
                }
            }
        }
    }
    for d in 0..3 {
        near(load.pressure_reaction_n[d], reaction[d]);
        near(load.pressure_trace_n[d], trace[d]);
        near(gradient[d], outside[d] - reaction[d]);
    }
    near(work, inlet_work);
    assert!((trace[0] - reaction[0]).abs() > 1e-10);
    gradient
}

#[test]
fn reaction_and_trace_are_distinct_and_all_free_momenta_close() {
    for free_lid in [false, true] {
        let mut f = flow(free_lid);
        assert!(f.initialize_velocity(TOL, seed).unwrap() < 1e-13);
        let mut before = inventory(&f);
        for _ in 0..6 {
            let r = f.advance(DT, TOL, || false).unwrap();
            assert_eq!(r.top, None);
            let after = inventory(&f);
            assert!(after.divergence <= TOL);
            near(after.divergence, r.max_divergence_per_s);
            let pressure = pressure_force(&f, r);
            for (d, force) in pressure.into_iter().enumerate() {
                near(
                    after.momentum[d] - before.momentum[d],
                    r.advection.impulse[d] + r.stress.free_impulse_ns[d] + DT * force,
                );
            }
            let s = r.step_load.unwrap();
            assert_eq!(s.ledge_shear_n[1], 0.);
            assert_eq!(s.riser_shear_n[0], 0.);
            assert!(s.ledge_shear_n[0] > 0. && s.riser_shear_n[2] > 0.);
            let [base, lid] = r.stress.wall_force_n;
            if free_lid {
                assert_eq!(lid, [0.; 3]);
            }
            near(
                r.stress.free_impulse_ns[2],
                -DT * (s.ledge_shear_n[2] + s.riser_shear_n[2] + base[2] + lid[2]),
            );
            let t = r.turbulence;
            assert!(t.strain_production > 0.);
            near(t.bulk_work, r.stress.bulk_loss_j / (RHO * after.volume));
            near(
                t.strain_production,
                (r.stress.bulk_loss_j - r.stress.molecular_bulk_loss_j) / (RHO * after.volume),
            );
            before = after;
        }
    }
}

#[derive(Default)]
struct Flux {
    incoming: [f64; 2],
    outgoing: [f64; 2],
    wall: [f64; 2],
}

impl Flux {
    fn wall_panel(&mut self, area: f64, distance: f64, adjacent: [f64; 2]) {
        let trace = [0., 60. * NU / (0.075 * distance * distance)];
        for d in 0..2 {
            self.wall[d] += DT * area * NU * (trace[d] - adjacent[d]) / distance;
        }
    }

    fn explicit(f: &Flow) -> Self {
        let mut sum = Self::default();
        let mut volume = 0.;
        for k in 0..NZ {
            assert!(u(f, NX, H - 1, k) < 0.);
            for j in 0..NY {
                let area = height(j) * DZ;
                let input = DT * area * speed(j, k);
                let output = DT * area * u(f, NX, j, k);
                let b = scalar(j, k);
                for (d, field) in f.turbulence().into_iter().enumerate() {
                    sum.incoming[d] +=
                        input * [b.k, b.omega][d] + (-output).max(0.) * [BACK.k, BACK.omega][d];
                    sum.outgoing[d] += output.max(0.) * field[cell(NX - 1, j, k)];
                }
                volume += input - output;
                if j < H {
                    sum.wall_panel(area, 0.5 * DX, f.turbulence().map(|q| q[cell(LIP, j, k)]));
                }
            }
        }
        near(volume, 0.);
        sum
    }

    fn implicit(&mut self, f: &Flow, free_lid: bool) {
        for k in 0..NZ {
            for i in 0..NX {
                for j in [floor(i), NY - 1] {
                    if j == NY - 1 && free_lid {
                        continue;
                    }
                    self.wall_panel(
                        DX * DZ,
                        0.5 * height(j),
                        f.turbulence().map(|q| q[cell(i, j, k)]),
                    );
                }
            }
        }
    }
}

#[test]
fn wet_volume_budgets_include_backflow_and_both_step_walls() {
    for free_lid in [false, true] {
        let mut f = flow(free_lid);
        f.initialize_velocity(TOL, seed).unwrap();
        let mut before = inventory(&f);
        let volume = DX * DZ * NZ as f64 * (NX as f64 * Y[NY] - LIP as f64 * Y[H]);
        near(before.volume, volume);
        for _ in 0..6 {
            let mut flux = Flux::explicit(&f);
            let old_omega = f.turbulence()[1].to_vec();
            let t = f.advance(DT, TOL, || false).unwrap().turbulence;
            flux.implicit(&f, free_lid);
            let after = inventory(&f);
            for (d, b) in [t.k, t.omega].into_iter().enumerate() {
                near(b.before * volume, before.scalars[d]);
                near(b.after * volume, after.scalars[d]);
                near(b.inflow * volume, flux.incoming[d]);
                near(b.outflow * volume, flux.outgoing[d]);
                near(b.wall * volume, flux.wall[d]);
                let external = flux.incoming[d] - flux.outgoing[d] + flux.wall[d];
                let source = volume * (b.production - b.destruction + b.cross_diffusion);
                near(after.scalars[d], before.scalars[d] + source + external);
                assert!(b.defect < 1e-12 * b.before);
            }
            let mut sink = 0.;
            for (c, &omega) in old_omega.iter().enumerate() {
                let j = (c / NX) % NY;
                sink += DT * DX * DZ * height(j) * 0.09 * omega * f.turbulence()[0][c];
            }
            near(t.k.destruction * volume, sink);
            assert_eq!(t.k.cross_diffusion, 0.);
            assert!(t.k.production > 0. && t.k.production <= t.strain_production * (1. + 1e-12));
            before = after;
        }
    }
}

fn same(a: &Flow, b: &Flow) {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
    assert_eq!(a.turbulence(), b.turbulence());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.report(), b.report());
}

#[test]
fn rejected_step_face_and_poisoned_scratch_leave_original_state_replayable() {
    let mut f = flow(false);
    let mut clean = flow(false);
    inventory(&f);
    for (axis, point) in [
        (Axis::X, [LIP, H - 1, 2]),
        (Axis::Y, [LIP - 1, H, 3]),
        (Axis::Z, [LIP - 1, H - 1, NZ - 1]),
    ] {
        assert_eq!(
            f.initialize_velocity(TOL, |a, p| {
                if (a, p) == (axis, point) {
                    0.12
                } else {
                    seed(a, p)
                }
            }),
            Err(Error::InvalidSettings)
        );
        same(&f, &clean);
    }
    // Reject the very last face after filling the trial buffer with
    // different values. The next advance must overwrite all of them.
    assert_eq!(
        f.initialize_velocity(TOL, |a, p| {
            if a == Axis::Z && p == [NX - 1, NY - 1, NZ] {
                f64::NAN
            } else {
                seed(a, p)
            }
        }),
        Err(Error::ArithmeticFailure)
    );
    same(&f, &clean);
    for run in [&mut f, &mut clean] {
        run.advance(DT, TOL, || false).unwrap();
    }
    same(&f, &clean);
}

#[test]
fn late_cancellation_or_rejection_preserves_fields_loads_and_clock() {
    let mut f = flow(false);
    let mut clean = flow(false);
    let mut checkpoint = flow(false);
    for run in [&mut f, &mut clean, &mut checkpoint] {
        run.initialize_velocity(TOL, seed).unwrap();
        run.advance(DT, TOL, || false).unwrap();
    }
    assert_eq!(
        f.initialize_velocity(TOL, seed),
        Err(Error::InvalidSettings)
    );
    assert!(matches!(f.advance(1.,TOL,||false),Err(Error::Courant{actual,limit}) if actual>limit));
    same(&f, &checkpoint);
    assert!(
        matches!(f.advance(DT,0.,||false),Err(Error::Divergence{actual,limit:0.}) if actual>0.)
    );
    same(&f, &checkpoint);
    let mut polls = 0;
    clean
        .advance(DT, TOL, || {
            polls += 1;
            false
        })
        .unwrap();
    assert_eq!(
        f.advance(DT, TOL, || {
            polls -= 1;
            polls == 0
        }),
        Err(Error::Cancelled)
    );
    same(&f, &checkpoint);
    f.advance(DT, TOL, || false).unwrap();
    same(&f, &clean);
}
