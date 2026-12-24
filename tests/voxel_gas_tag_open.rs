//! Tag transfer through openings and periodic seams on the public PLIC path.
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        GeometricTank, Inflow, MaterialPair, OpenFace, VoxelMaterialConfig as Config,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
    },
};

// One cubic metre. Each plug displacement at SPEED sweeps 1/8 of a cell.
const H: f64 = 0.125;
const SPEED: f64 = 0.25;
const DT: f64 = 0.0625;
const FLOW: f64 = SPEED * DT;
const MIX: Inflow = Inflow {
    liquid_fraction: 0.25,
    temperature_kelvin: 293.15,
};
const PRESSURE: OpenFace = OpenFace::Pressure {
    pressure_pa: 0.,
    inflow: MIX,
};

fn tank(water: &[f64], physics: Physics<'_>) -> GeometricTank {
    GeometricTank::new(simulation(water, physics)).unwrap()
}

fn simulation(water: &[f64], physics: Physics<'_>) -> Simulation {
    let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
    let config = Config {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-14,
            divergence_limit: 1e-8,
            max_iterations: 1600,
        },
        memory_limit: 64 << 20,
        gravity: [0.; 3],
    };
    Simulation::new_with_physics(grid, MaterialPair::water_air(), water, config, physics).unwrap()
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-11, "{actual} vs {expected}");
}

fn check_balance(flow: &GeometricTank, expected: f64) {
    let tag = flow.tagged_gas_fraction().unwrap();
    let report = flow.gas_tag_report().unwrap();
    assert_eq!(tag.len(), 8 * 8 * 8);
    for (&t, &f) in tag.iter().zip(flow.state().liquid_fraction()) {
        assert!((0.0..=1. - f).contains(&t), "tag {t}, water {f}");
    }
    close(tag.iter().sum::<f64>() * H.powi(3), expected);
    close(report.volume_m3, expected);
    assert!((0.0..=report.budget_m3).contains(&report.balance_error_m3));
    assert!(report.balance_error_m3 < 1e-12);
}

#[test]
fn plug_transfers_tag_on_the_gas_sweeps_in_all_six_directions() {
    check_plug(false);
    check_plug(true);
}

fn check_plug(substeps: bool) {
    let water = [0.5, 1., 0.625, 0., 0., 0.5, 1., 0.75];
    let tags = [0.375, 0., 0.09375, 0.5, 1., 0.125, 0., 0.1875];
    // The swept slabs at stations 0 and 5 are water, the slab at 2 is
    // gas. At 7 the one-step pressure half-cell exports 1/4 of the
    // local 1/4-cell gas inventory. With substeps the exit is all gas.
    // The inlet supplies 1/4 gas of which 3/8 is tagged.
    let (last, exit_gas) = if substeps {
        (24., FLOW)
    } else {
        (36., FLOW * 0.5)
    };
    let expected = [99., 0., 16., 120., 240., 64., 0., last].map(|t| t / 256.);
    let incoming = FLOW * 0.25 * 0.375;
    let outgoing = exit_gas * 0.75;
    for (axis, stride) in [1, 8, 64].into_iter().enumerate() {
        for entry in 0..2 {
            let station = |cell: usize| {
                let p = cell / stride % 8;
                if entry == 0 { p } else { 7 - p }
            };
            let f: Vec<_> = (0..512).map(|i| water[station(i)]).collect();
            let t: Vec<_> = (0..512).map(|i| tags[station(i)]).collect();
            let mut physics = Physics::default();
            physics.open_boundaries.0[axis][entry] = Some(OpenFace::VelocityInlet {
                speed_m_s: SPEED,
                inflow: Inflow {
                    liquid_fraction: 0.75,
                    ..MIX
                },
            });
            physics.open_boundaries.0[axis][1 - entry] = Some(PRESSURE);
            let mut reservoir = [[0.; 2]; 3];
            reservoir[axis][entry] = 0.375;
            reservoir[axis][1 - entry] = 1.;
            let mut flow = if substeps {
                GeometricTank::with_interface_substeps(simulation(&f, physics)).unwrap()
            } else {
                tank(&f, physics)
            };
            flow.enable_gas_tag(&t, reservoir).unwrap();
            let step = flow.step(DT, |_| false).unwrap();
            assert_eq!(step.dt, DT);
            close(
                step.transport.open_exchange[axis][1 - entry].volume_out_m3[1],
                exit_gas,
            );
            for (i, &value) in flow.tagged_gas_fraction().unwrap().iter().enumerate() {
                close(value, expected[station(i)]);
            }
            let tag = flow.gas_tag_report().unwrap();
            close(tag.volume_in_m3[axis][entry], incoming);
            close(tag.volume_out_m3[axis][1 - entry], outgoing);
            close(tag.volume_in_m3.iter().flatten().sum(), incoming);
            close(tag.volume_out_m3.iter().flatten().sum(), outgoing);
            check_balance(&flow, H * tags.iter().sum::<f64>() + incoming - outgoing);
        }
    }
}

#[test]
fn reversing_flow_switches_pressure_reservoirs_and_exports_the_previous_inflow() {
    let mut physics = Physics::default();
    physics.open_boundaries.0[2] = [Some(PRESSURE); 2];
    let gas = 1. - MIX.liquid_fraction;
    let original = 0.25;
    let [low, high] = [0.125, 0.875];
    let mut flow = tank(&[MIX.liquid_fraction; 512], physics);
    flow.enable_gas_tag(&[gas * original; 512], [[0.; 2], [0.; 2], [low, high]])
        .unwrap();
    let mut force =
        [Axis::X, Axis::Y, Axis::Z].map(|a| vec![0.; flow.state().geometry().face_len(a)]);
    let mut advance = |flow: &mut GeometricTank, a: f64| {
        force[2].fill(a);
        let step = flow
            .step_forced(DT, force.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        assert_eq!(step.step.dt, DT);
        flow.gas_tag_report().unwrap()
    };
    // Forcing follows transport. The three intervals start at 0, +U, -U.
    let rest = advance(&mut flow, SPEED / DT);
    assert_eq!(rest.volume_in_m3, [[0.; 2]; 3]);
    assert_eq!(rest.volume_out_m3, [[0.; 2]; 3]);
    let forward = advance(&mut flow, -2. * SPEED / DT);
    close(forward.volume_in_m3[2][0], FLOW * gas * low);
    close(forward.volume_out_m3[2][1], FLOW * gas * original);
    let first_layer = original + (low - original) / 8.;
    let after_forward = gas * (original + FLOW * (low - original));
    check_balance(&flow, after_forward);
    let back = advance(&mut flow, 0.);
    close(back.volume_in_m3[2][1], FLOW * gas * high);
    close(back.volume_out_m3[2][0], FLOW * gas * first_layer);
    assert_eq!(back.volume_in_m3[2][0], 0.);
    assert_eq!(back.volume_out_m3[2][1], 0.);
    check_balance(&flow, after_forward + FLOW * gas * (high - first_layer));
}

#[test]
fn periodic_tag_crosses_once_without_changing_the_flow() {
    let mut physics = Physics::default();
    physics.periodic_axes[0] = true;
    let f: Vec<_> = (0..512)
        .map(|i| match i % 8 {
            6 => 1.,
            7 => 0.625,
            _ => 0.,
        })
        .collect();
    let mut flow = tank(&f, physics);
    let mut plain = tank(&f, physics);
    let mut initial = [0.; 512];
    for row in initial.as_chunks_mut::<8>().0 {
        row[7] = 0.375 * 0.75;
    }
    flow.enable_gas_tag(&initial, [[0.; 2]; 3]).unwrap();
    let force = [Axis::X, Axis::Y, Axis::Z].map(|a| {
        vec![if a == Axis::X { SPEED / DT } else { 0. }; flow.state().geometry().face_len(a)]
    });
    for _ in 0..2 {
        for run in [&mut flow, &mut plain] {
            run.step_forced(DT, force.each_ref().map(Vec::as_slice), |_| false)
                .unwrap();
        }
        assert_eq!(
            flow.state().liquid_fraction(),
            plain.state().liquid_fraction()
        );
        assert_eq!(flow.state().pressure(), plain.state().pressure());
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            assert_eq!(flow.state().velocity(axis), plain.state().velocity(axis));
        }
        check_balance(&flow, H * 0.375 * 0.75);
        let tag = flow.gas_tag_report().unwrap();
        assert_eq!(tag.volume_in_m3, [[0.; 2]; 3]);
        assert_eq!(tag.volume_out_m3, [[0.; 2]; 3]);
    }
    // A gas-only eighth of station 7 crosses the seam on step two.
    for row in flow.tagged_gas_fraction().unwrap().as_chunks::<8>().0 {
        close(row[0], 0.125 * 0.75);
        close(row[7], 0.25 * 0.75);
        assert_eq!(&row[1..7], &[0.; 6]);
    }
}

#[test]
fn complementary_origins_partition_the_gas_and_boundary_transfers_around_a_box() {
    let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
    let solid = SolidBox::new(&grid, [3, 2, 2], [5, 5, 4]).unwrap();
    let mut physics = Physics {
        solid_box: Some(solid),
        ..Physics::default()
    };
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: SPEED,
            inflow: MIX,
        }),
        Some(PRESSURE),
    ];
    let is_solid = |i: usize| solid.contains_cell([i % 8, i / 8 % 8, i / 64]);
    let water: Vec<_> = (0..512)
        .map(|i| match i % 8 {
            0 | 1 => 1.,
            2 => 0.5,
            _ => 0.,
        })
        .collect();
    // Tag the lower half of the initial gas in A, the upper half in B.
    // Reservoir gas is independently partitioned between these same runs.
    let make = |upper: bool, inlet, outlet| {
        let mut flow = tank(&water, physics);
        let tags: Vec<_> = water
            .iter()
            .enumerate()
            .map(|(i, &f)| {
                if !is_solid(i) && (i / 8 % 8 >= 4) == upper {
                    1. - f
                } else {
                    0.
                }
            })
            .collect();
        flow.enable_gas_tag(&tags, [[inlet, outlet], [0.; 2], [0.; 2]])
            .unwrap();
        flow
    };
    let mut a = make(false, 0.375, 0.25);
    let mut b = make(true, 0.625, 0.75);
    for _ in 0..20 {
        let step = a.step(DT, |_| false).unwrap();
        let other = b.step(DT, |_| false).unwrap();
        assert_eq!(step.dt, other.dt);
        assert_eq!(a.state().liquid_fraction(), b.state().liquid_fraction());
        let ta = a.tagged_gas_fraction().unwrap();
        let tb = b.tagged_gas_fraction().unwrap();
        for (cell, &f) in a.state().liquid_fraction().iter().enumerate() {
            let gas = if is_solid(cell) { 0. } else { 1. - f };
            assert!((0.0..=gas).contains(&ta[cell]) && (0.0..=gas).contains(&tb[cell]));
            close(ta[cell] + tb[cell], gas);
        }
        let ra = a.gas_tag_report().unwrap();
        let rb = b.gas_tag_report().unwrap();
        close(ra.volume_m3 + rb.volume_m3, step.transport.phase_volumes[1]);
        for (side, exchange) in step.transport.open_exchange[0].iter().enumerate() {
            close(
                ra.volume_in_m3[0][side] + rb.volume_in_m3[0][side],
                exchange.volume_in_m3[1],
            );
            close(
                ra.volume_out_m3[0][side] + rb.volume_out_m3[0][side],
                exchange.volume_out_m3[1],
            );
        }
    }
    assert!(
        a.state()
            .liquid_fraction()
            .iter()
            .enumerate()
            .any(|(i, &f)| i % 8 >= 4 && f > 0.5)
    );
}
