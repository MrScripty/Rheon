//! Reciprocity of the aperture flux and reconstructed solid pressure force.
use super::*;
use rheon::voxel_material::{AdaptiveCutCells, RefinedCutCells, TemporalTolerance};

fn flow(cut: &CutCellGeometry, pressure: [f64; 2], g: f64, limit: usize) -> Simulation {
    let mut open = OpenBoundaries::default();
    open.0[0] = pressure.map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 300.,
            },
        })
    });
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [g, 0., 0.],
            ..config(limit)
        },
        Physics {
            periodic_axes: [false, true, false],
            open_boundaries: open,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        cut,
    )
    .unwrap()
}

#[test]
fn affine_pressure_is_recovered_from_the_predictor_impulses() {
    let cut = prism(LOW, HIGH);
    let grid = cut.geometry();
    let gradient = [1.1, -0.43, 0.61];
    let pressure = |p| {
        let x = grid.cell_position(p).unwrap();
        0.73 + (0..3).map(|d| x[d] * gradient[d]).sum::<f64>()
    };
    // Apply a discrete pressure gradient across all open links, including
    // a periodic jump and the two half-spacing reservoir connections.
    for (index, axis) in AXES.into_iter().enumerate() {
        let mut sim = flow(&cut, [0.; 2], 0., LIMIT);
        sim.enable_cut_pressure_response(axis, |_| true, || false)
            .unwrap();
        let mut response = 0.;
        for (d, a) in AXES.into_iter().enumerate() {
            let weights = sim.cut_pressure_impulse_weights(a).unwrap();
            let [nx, ny, nz] = grid.face_counts(a);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let mut hi = [i, j, k];
                        let mut lo = hi;
                        let face = grid.face_index(a, hi).unwrap();
                        if cut.open_areas(a)[face] == 0. || (d == 1 && j == 16) {
                            assert_eq!(weights[face], 0.);
                            continue;
                        }
                        let delta = match (d, hi[d]) {
                            (2, 0 | 16) => 0.,
                            (0, 0) => 2. * pressure(hi),
                            (0, 16) => {
                                lo[d] = 15;
                                -2. * pressure(lo)
                            }
                            _ => {
                                lo[d] = (hi[d] + 15) % 16;
                                hi[d] %= 16;
                                pressure(hi) - pressure(lo)
                            }
                        };
                        response += weights[face] * delta / (RHO * H[d]);
                    }
                }
            }
        }
        let exact = -cut.solid_volume_m3() * gradient[index];
        assert!(
            (response - exact).abs() < 1e-10,
            "axis {axis:?} response {response} exact {exact}"
        );
    }
}

#[test]
fn prescribed_pressures_and_acceleration_are_separate_sources() {
    let cut = prism(LOW, HIGH);
    let g = 0.8;
    let boundary = [2., 2. + RHO * g * 16. * H[0]];
    let test = |p, gravity| {
        let mut sim = flow(&cut, p, gravity, LIMIT);
        sim.enable_cut_pressure_response(Axis::X, |w| w.area_vector_m2[0] < 0., || false)
            .unwrap();
        let step = sim.step(DT, |_| false).unwrap();
        let r = step.pressure_response.unwrap();
        assert_eq!(r.prior_n, [0.; 3]);
        assert_eq!(r.inlet_n, [0.; 3]);
        assert_eq!(r.transport_n, [0.; 3]);
        assert_eq!(r.viscosity_n, [0.; 3]);
        assert!(r.residual_n.abs() < 1e-10);
        r
    };
    let combined = test(boundary, g);
    let p = test(boundary, 0.);
    let a = test([0.; 2], g);
    let area = (HIGH[1] - LOW[1]) * H[1] * (HIGH[2] - LOW[2]) * H[2];
    let expected = (boundary[0] + RHO * g * LOW[0] * H[0]) * area;
    assert!((combined.force_n - expected).abs() < 1e-10);
    assert!((combined.prescribed_n - p.force_n).abs() < 1e-10);
    assert!((combined.forcing_n[0] - a.force_n).abs() < 1e-10);
    assert!(a.force_n.abs() > 1e-4);
    assert_eq!(a.prescribed_n, 0.);
}

#[test]
fn cancelled_and_shortened_intervals_have_no_effect_on_the_accepted_response() {
    let cut = prism(LOW, HIGH);
    let build = || {
        let mut s = ramped(&cut, PressureBackend::Multigrid);
        s.enable_cut_pressure_response(Axis::X, |w| w.area_vector_m2[0] < 0., || false)
            .unwrap();
        s
    };
    let mut probed = build();
    let mut direct = build();
    let mut plain = ramped(&cut, PressureBackend::Multigrid);
    let mut last = None;
    for dt in [DT, 1., DT] {
        assert!(matches!(
            probed.step(dt, |s| s == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(probed.last_report().and_then(|v| v.pressure_response), last);
        let (r, _, loads) = probed.step_with_open_wall_loads(dt, |_| false).unwrap();
        let bare = plain.step(r.dt, |_| false).unwrap();
        let baseline = direct.step(r.dt, |_| false).unwrap();
        assert!(bare.pressure_response.is_none());
        assert_eq!(r.pressure_response, baseline.pressure_response);
        assert_eq!(bare.solid_load, r.solid_load);
        same_state(&plain, &probed);
        if dt == 1. {
            assert!(r.attempts > 1);
        }
        let a = r.pressure_response.unwrap();
        assert!(a.residual_n.abs() < 1e-9, "{a:?}");
        assert!(a.strip_n.iter().any(|x| x.abs() > 1e-12));
        let pressure = cut
            .walls()
            .iter()
            .zip(loads)
            .filter(|(w, _)| w.area_vector_m2[0] < 0.)
            .map(|(w, l)| -w.area_vector_m2[0] * l.pressure_pa)
            .sum::<f64>();
        assert!((pressure - a.force_n).abs() < 1e-12);
        last = Some(a);
    }
}

#[test]
fn setup_is_bounded_cancellable_and_never_lost_during_regridding() {
    let cut = prism(LOW, HIGH);
    let mut s = flow(&cut, [0.; 2], 0., LIMIT);
    let base = s.allocated_bytes();
    assert!(s.cut_pressure_impulse_weights(Axis::X).is_none());
    let mut count = 0;
    assert_eq!(
        s.enable_cut_pressure_response(
            Axis::X,
            |_| true,
            || {
                count += 1;
                count >= 3
            }
        ),
        Err(Error::Cancelled)
    );
    assert_eq!(
        s.enable_cut_pressure_response(Axis::X, |_| false, || false),
        Err(Error::UnsupportedPressureResponse)
    );
    assert_eq!(s.allocated_bytes(), base);
    s.enable_cut_pressure_response(Axis::X, |_| true, || false)
        .unwrap();
    let total = s.allocated_bytes();
    assert_eq!(
        s.enable_cut_pressure_response(Axis::X, |_| true, || false),
        Err(Error::UnsupportedPressureResponse)
    );
    assert!(
        total
            >= base
                + AXES
                    .iter()
                    .map(|&a| cut.geometry().face_len(a) * size_of::<f64>())
                    .sum::<usize>()
    );
    let mut short = flow(&cut, [0.; 2], 0., total - 1);
    assert!(
        matches!(short.enable_cut_pressure_response(Axis::X, |_|true, ||false),Err(Error::BufferLimit{required,limit}) if required==total && limit==total-1)
    );
    assert_eq!(short.allocated_bytes(), base);
    assert!(short.cut_pressure_impulse_weights(Axis::X).is_none());
    let mut exact = flow(&cut, [0.; 2], 0., total);
    exact
        .enable_cut_pressure_response(Axis::X, |_| true, || false)
        .unwrap();
    let tolerance = TemporalTolerance {
        phase_m3: 1.,
        speed_m_s: 1.,
        force_n: 1.,
        torque_n_m: 1.,
    };
    assert!(matches!(
        AdaptiveCutCells::new(s, tolerance),
        Err(Error::UnsupportedAdaptiveModel)
    ));
    assert!(matches!(
        RefinedCutCells::new(exact, 2, 0),
        Err(Error::UnsupportedWallRefinement)
    ));
}

#[path = "response/traction.rs"]
mod traction;
