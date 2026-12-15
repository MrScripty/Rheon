//! Integrated balances across a pressure outlet and a reversing top opening.
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, SstInflow,
        layered::{Duct, LayeredReport, LayeredSstSimulation as Flow, Profile, TopOpening},
    },
};

const NX: usize = 6;
const NY: usize = 5;
const NZ: usize = 5;
const DX: f64 = 0.125;
const DZ: f64 = 0.2;
const Y: [f64; NY + 1] = [0., 0.018, 0.063, 0.135, 0.28, 0.375];
const VOLUME: f64 = (NX * NZ) as f64 * DX * DZ * Y[NY];
const RHO: f64 = 1.75;
const NU: f64 = 0.00025;
const DT: f64 = 0.001;
const INLET_U: f64 = 0.9;
const INLET_W: f64 = -0.08;
const BACK: SstInflow = SstInflow {
    k: 0.012,
    omega: 11.,
};

#[track_caller]
fn near(actual: f64, expected: f64) {
    let tolerance = 5e-16 + 2e-14 * expected.abs();
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual:e} vs {expected:e}"
    );
}

fn inlet(j: usize, k: usize) -> SstInflow {
    SstInflow {
        k: 0.002 + 0.0003 * (2 * j + k) as f64,
        omega: 4. + 0.2 * (j + 3 * k) as f64,
    }
}

fn flow(tangential: Option<[f64; 2]>) -> Flow {
    let scalars: [_; NY * NZ] = std::array::from_fn(|a| inlet(a % NY, a / NY));
    let v: [_; (NY + 1) * NZ] = std::array::from_fn(|a| 0.07 * Y[a % (NY + 1)]);
    let mut flow = Flow::new_with_pressure_top(
        Duct {
            nx: NX,
            nz: NZ,
            dx: DX,
            dz: DZ,
            y: &Y,
            fluid: MaterialProperties::new(RHO, RHO * NU).unwrap(),
            free_lid: true,
            developed: false,
            backflow: SstInflow { k: 0., omega: 25. },
        },
        Profile {
            u: &[INLET_U; NY * NZ],
            v: &v,
            w: &[INLET_W; NY * NZ],
            scalars: &scalars,
            pressure_drop_per_m: 0.,
        },
        TopOpening {
            backflow: BACK,
            tangential,
        },
        1 << 20,
    )
    .unwrap();
    // Each spanwise plane has du/dx = -dv/dy. The nonzero mean slope
    // requires a net transfer between the upper and downstream openings.
    let slope = [-0.3, 0.2, 0.4, -0.1, 0.25];
    let residual = flow
        .initialize_velocity(1e-10, |a, [i, j, k]| match a {
            Axis::X => INLET_U + slope[k] * i as f64 * DX,
            Axis::Y => -slope[k] * Y[j],
            Axis::Z => 0.15,
        })
        .unwrap();
    assert!(residual < 1e-13);
    flow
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

fn free_momentum(f: &Flow) -> [f64; 3] {
    // Assign half of each primal mass to each free face. In particular
    // the last V row owns half of the final layer, even during backflow.
    // Changes in streamwise momentum are tiny compared with the
    // initial inventory. Compensate before subtracting successive sums.
    let mut sum = [0.; 3];
    let mut remainder = [0.; 3];
    for k in 0..NZ {
        for j in 0..NY {
            let mass = 0.5 * RHO * DX * DZ * (Y[j + 1] - Y[j]);
            for i in 0..NX {
                let left = if i == 0 { 0. } else { u(f, i, j, k) };
                let pairs = [
                    left + u(f, i + 1, j, k),
                    v(f, i, j, k) + v(f, i, j + 1, k),
                    w(f, i, j, k) + w(f, i, j, k + 1),
                ];
                for d in 0..3 {
                    let term = mass * pairs[d] - remainder[d];
                    let next = sum[d] + term;
                    remainder[d] = (next - sum[d]) - term;
                    sum[d] = next;
                }
            }
        }
    }
    sum
}

fn pressure_impulse(f: &Flow, report: LayeredReport) -> [f64; 3] {
    let p = f.pressure();
    let mut impulse = [0.; 3];
    let (mut work, mut top_work, mut top_impulse) = (0., 0., 0.);
    for k in 0..NZ {
        for j in 0..NY {
            let h = Y[j + 1] - Y[j];
            impulse[0] += DT * h * DZ * p[cell(0, j, k)];
            for i in 0..NX {
                let center = p[cell(i, j, k)];
                let right = if i + 1 == NX {
                    0.
                } else {
                    p[cell(i + 1, j, k)]
                };
                let up = if j + 1 == NY {
                    0.
                } else {
                    p[cell(i, j + 1, k)]
                };
                let next = p[cell(i, j, (k + 1) % NZ)];
                let vertical = DT * DX * DZ * (center - up);
                work += DT * h * DZ * (center - right) * u(f, i + 1, j, k)
                    + vertical * v(f, i, j + 1, k)
                    + DT * DX * h * (center - next) * w(f, i, j, k + 1);
                if j == 0 {
                    impulse[1] += DT * DX * DZ * center;
                }
                if j + 1 == NY {
                    top_impulse += vertical;
                    top_work += vertical * v(f, i, NY, k);
                }
            }
        }
    }
    // Summation by parts leaves only the prescribed inlet work. The top
    // half-cell pressure work is internal despite nonzero normal velocity.
    near(work, INLET_U * impulse[0]);
    let top = report.top.unwrap();
    near(top.pressure_impulse_ns, top_impulse);
    near(top.pressure_work_j, top_work);
    assert!(top_work.abs() > 1e-12);
    impulse
}

#[derive(Default)]
struct Transport {
    impulse: [f64; 3],
    kinetic: f64,
}

impl Transport {
    fn add(&mut self, component: usize, inward_rate: f64, donor: f64) {
        let mass = RHO * DT * inward_rate;
        self.impulse[component] += mass * donor;
        self.kinetic += 0.5 * mass * donor * donor;
    }
}

fn top_transport(f: &Flow, tangential: Option<[f64; 2]>) -> Transport {
    let mut sum = Transport::default();
    for k in 0..NZ {
        let below = (k + NZ - 1) % NZ;
        for i in 0..NX {
            let normal = v(f, i, NY, k);
            let area = DX * DZ;
            sum.add(1, -normal * area, normal);
            // U at the inlet is prescribed. U at the outlet has one
            // adjacent half-panel. W straddles the periodic planes.
            let right = if i + 1 == NX { 0. } else { v(f, i + 1, NY, k) };
            let qx = 0.5 * area * (normal + right);
            let qz = 0.5 * area * (normal + v(f, i, NY, below));
            let x = u(f, i + 1, NY - 1, k);
            let z = w(f, i, NY - 1, k);
            let [bx, bz] = tangential.unwrap_or([x, z]);
            sum.add(0, -qx, if qx < 0. { bx } else { x });
            sum.add(2, -qz, if qz < 0. { bz } else { z });
        }
    }
    sum
}

fn other_transport(f: &Flow) -> Transport {
    let mut sum = Transport::default();
    for k in 0..NZ {
        for j in 0..NY {
            let area = DZ * (Y[j + 1] - Y[j]);
            let outlet = u(f, NX, j, k);
            assert!(outlet > 0.);
            // The first free U mass starts at x = dx/2.
            sum.add(0, 0.5 * area * (INLET_U + u(f, 1, j, k)), INLET_U);
            sum.add(0, -area * outlet, outlet);
            let adjacent = u(f, NX, j, (k + NZ - 1) % NZ);
            sum.add(2, area * INLET_U, INLET_W);
            sum.add(2, -0.5 * area * (outlet + adjacent), w(f, NX - 1, j, k));
            // Each half-panel transports V at its own layer's discharge.
            for row in [j, j + 1] {
                if row == 0 {
                    continue;
                }
                sum.add(1, 0.5 * area * INLET_U, 0.07 * Y[row]);
                sum.add(1, -0.5 * area * outlet, v(f, NX - 1, row, k));
            }
        }
        // The first free V mass can export to the constrained wall row.
        for i in 0..NX {
            let lower = v(f, i, 1, k);
            sum.add(1, 0.5 * DX * DZ * lower, lower.min(0.));
        }
    }
    sum
}

#[test]
fn mixed_top_transport_and_pressure_close_all_free_momenta() {
    for tangential in [Some([0.37, -0.23]), None] {
        let mut f = flow(tangential);
        for _ in 0..6 {
            let before = free_momentum(&f);
            let top = top_transport(&f, tangential);
            let ends = other_transport(&f);
            let r = f.advance(DT, 1e-10, || false).unwrap();
            let pressure = pressure_impulse(&f, r);
            let after = free_momentum(&f);
            for d in 0..3 {
                let advected = top.impulse[d] + ends.impulse[d];
                near(r.advection.top_impulse[d], top.impulse[d]);
                near(r.advection.impulse[d], advected);
                near(
                    after[d] - before[d],
                    advected + pressure[d] + r.stress.free_impulse_ns[d],
                );
            }
            near(r.advection.top_kinetic_transport_j, top.kinetic);
            near(r.advection.kinetic_transport_j, top.kinetic + ends.kinetic);
            near(r.advection.divergence_work_j, 0.);
            assert!(r.advection.donor_dissipation_j > r.advection.explicit_increment_j);
            assert_eq!(r.stress.wall_force_n[1], [0.; 3]);
            assert!(r.turbulence.strain_production > 0.);
            near(
                r.turbulence.strain_production,
                (r.stress.bulk_loss_j - r.stress.molecular_bulk_loss_j) / (RHO * VOLUME),
            );
        }
    }
}

#[derive(Default)]
struct Amount {
    volume: f64,
    scalars: [f64; 2],
}

impl Amount {
    fn add(&mut self, volume: f64, [k, omega]: [f64; 2]) {
        self.volume += volume;
        self.scalars[0] += volume * k;
        self.scalars[1] += volume * omega;
    }
}

fn domain(f: &Flow) -> Amount {
    let mut amount = Amount::default();
    for k in 0..NZ {
        for j in 0..NY {
            let volume = DX * DZ * (Y[j + 1] - Y[j]);
            for i in 0..NX {
                amount.add(volume, f.turbulence().map(|q| q[cell(i, j, k)]));
            }
        }
    }
    near(amount.volume, VOLUME);
    amount
}

fn exchange(f: &Flow) -> [Amount; 4] {
    let [mut input, mut output, mut down, mut up] = std::array::from_fn(|_| Amount::default());
    for k in 0..NZ {
        for j in 0..NY {
            let face = DT * DZ * (Y[j + 1] - Y[j]);
            let trace = inlet(j, k);
            assert_eq!(u(f, 0, j, k), INLET_U);
            assert!(u(f, NX, j, k) > 0.);
            input.add(face * INLET_U, [trace.k, trace.omega]);
            output.add(
                face * u(f, NX, j, k),
                f.turbulence().map(|q| q[cell(NX - 1, j, k)]),
            );
        }
        for i in 0..NX {
            assert_eq!(v(f, i, 0, k), 0.);
            let volume = DT * DX * DZ * v(f, i, NY, k);
            if volume < 0. {
                down.add(-volume, [BACK.k, BACK.omega]);
            } else {
                up.add(volume, f.turbulence().map(|q| q[cell(i, NY - 1, k)]));
            }
        }
    }
    assert!(down.volume > up.volume && up.volume > 0.);
    near(input.volume + down.volume, output.volume + up.volume);
    [input, output, down, up]
}

#[test]
fn top_exchange_closes_physical_volume_and_both_turbulence_budgets() {
    let mut f = flow(Some([0.37, -0.23]));
    let mut before = domain(&f);
    let mut fluxes = exchange(&f);
    for _ in 0..6 {
        let [input, output, down, up] = fluxes;
        let r = f.advance(DT, 1e-10, || false).unwrap();
        let after = domain(&f);
        let top = r.top.unwrap();
        near(top.inflow_m3, down.volume);
        near(top.outflow_m3, up.volume);
        for (d, b) in [r.turbulence.k, r.turbulence.omega].into_iter().enumerate() {
            let incoming = input.scalars[d] + down.scalars[d];
            let outgoing = output.scalars[d] + up.scalars[d];
            near(top.scalar_in[d], down.scalars[d]);
            near(top.scalar_out[d], up.scalars[d]);
            near(b.inflow * VOLUME, incoming);
            near(b.outflow * VOLUME, outgoing);
            near(b.before * VOLUME, before.scalars[d]);
            near(b.after * VOLUME, after.scalars[d]);
            // Only the lower no-slip wall contributes a diffusive flux.
            let distance = 0.5 * Y[1];
            let trace = [0., 60. * NU / (0.075 * distance * distance)][d];
            let mut wall = 0.;
            for k in 0..NZ {
                for i in 0..NX {
                    let q = f.turbulence()[d][cell(i, 0, k)];
                    wall += DT * DX * DZ * NU * (trace - q) / distance;
                }
            }
            near(b.wall * VOLUME, wall);
            let source = VOLUME * (b.production - b.destruction + b.cross_diffusion);
            near(
                after.scalars[d],
                before.scalars[d] + source + wall + incoming - outgoing,
            );
        }
        before = after;
        fluxes = exchange(&f);
    }
}
