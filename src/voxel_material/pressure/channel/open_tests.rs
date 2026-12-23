use super::*;
use crate::voxel_material::{
    Inflow, MaterialPair, MaterialProjectionWorkspace as Workspace, MaterialProperties,
    MomentumTransport, OpenBoundaries, OpenFace, coordinate, span::repeated,
    transport::TransportWorkspace,
};
use crate::{Axis, SolidBox, solid_mask::OccupiedSolid};

const RHO: f64 = 1.72;
const DT: f64 = 0.003;
const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-12,
    absolute_residual: 1e-13,
    divergence_limit: 1e-9,
    max_iterations: 1,
};
const INFLOW: Inflow = Inflow {
    liquid_fraction: 0.,
    temperature_kelvin: 300.,
};

fn state(periodic: [bool; 3], pressure: [[bool; 2]; 3]) -> State {
    let grid = GridGeometry::new([6, 9, 5], [0.37, 0.0125, 0.21], [0.; 3]).unwrap();
    let gas = MaterialProperties::new(RHO, 0.).unwrap();
    let liquid = MaterialProperties::new(950., 0.).unwrap();
    let mut state = State::new_with_periodic_axes(
        grid.clone(),
        MaterialPair::new(liquid, gas),
        &vec![0.; grid.cell_len()],
        periodic,
        usize::MAX,
    )
    .unwrap();
    state.open = OpenBoundaries(std::array::from_fn(|d| {
        std::array::from_fn(|side| {
            pressure[d][side].then_some(OpenFace::Pressure {
                pressure_pa: (2 * d + side) as f64 - 2.25,
                inflow: INFLOW,
            })
        })
    }));
    state.open.validate(periodic).unwrap();
    state
}

fn workspace(state: &State) -> Workspace {
    let mut workspace = Workspace::new(state, usize::MAX).unwrap();
    let used = state.allocated_bytes() + workspace.allocated_bytes();
    let total = workspace.use_open_modes(state, used, usize::MAX).unwrap();
    assert_eq!(total, state.allocated_bytes() + workspace.allocated_bytes());
    workspace
}

// Manufacture a predictor equal to dt/rho times the discrete gradient.
// Include half a cell to each imposed pressure, plus the periodic seam.
// The unique projected state has the original absolute pressure and no flow.
fn gradient(state: &State, pressure: &[f64]) -> [Vec<f64>; 3] {
    let grid = state.geometry();
    let n = grid.counts();
    Axis::ALL.map(|axis| {
        let d = axis.index();
        let mut output = vec![0.; grid.face_len(axis)];
        for i in 0..grid.cell_len() {
            let cell = coordinate(grid, i);
            for side in 0..=1 {
                let mut face = cell;
                face[d] += side;
                let mut other = cell;
                other[d] = (cell[d] + n[d] + 2 * side - 1) % n[d];
                let delta = if (face[d] == 0 || face[d] == n[d]) && !state.periodic_axes()[d] {
                    match state.open.0[d][side] {
                        Some(OpenFace::Pressure { pressure_pa, .. }) => {
                            2. * (pressure_pa - pressure[i])
                        }
                        _ => 0.,
                    }
                } else {
                    pressure[grid.cell_unchecked(other)] - pressure[i]
                };
                let direction = if side == 0 { -1. } else { 1. };
                output[grid.face_unchecked(axis, face)] =
                    direction * DT * delta / (RHO * grid.spacing()[d]);
            }
        }
        output
    })
}

#[test]
fn one_correction_recovers_absolute_pressure_with_mixed_ends_on_each_axis() {
    for normal in 0..3 {
        for ends in [[true, false], [false, true], [true, true]] {
            let mut periodic = [false; 3];
            periodic[(normal + 1) % 3] = true;
            let mut pressure = [[false; 2]; 3];
            pressure[normal] = ends;
            let state = state(periodic, pressure);
            let exact: Vec<_> = (0..state.grid.cell_len())
                .map(|i| {
                    3.2 + (i as f64 * 0.24).cos()
                        + (i as f64 * 0.97).sin()
                        + if coordinate(&state.grid, i)[normal] % 2 == 1 {
                            -1.
                        } else {
                            1.
                        }
                })
                .collect();
            let data = gradient(&state, &exact);
            let mut workspace = workspace(&state);
            let result = workspace
                .project(
                    &state,
                    data.each_ref().map(Vec::as_slice),
                    DT,
                    SETTINGS,
                    || false,
                )
                .unwrap();
            let report = result.report();
            assert_eq!(report.pressure.iterations, 1);
            assert_eq!(
                report.pressure.predicted_divergence_max,
                report.pressure.true_residual_max * DT / state.grid.cell_volume()
            );
            assert!(report.actual_divergence_max < 1e-10);
            for (p, target) in result.pressure().iter().zip(exact) {
                assert!(
                    (p - target).abs() < 1e-9,
                    "axis {normal}, {ends:?}: {p} vs {target}"
                );
            }
            for axis in Axis::ALL {
                assert!(result.velocity(axis).iter().all(|u| u.abs() < 1e-10));
            }
        }
    }
}

#[test]
fn multi_axis_pressure_and_inlet_match_pcg_after_cancellation() {
    let mut state = state([false; 3], [[false, true], [true, true], [true, false]]);
    let mut modal = workspace(&state);
    let mut pcg = Workspace::new(&state, usize::MAX).unwrap();
    // The transient speed of a previously validated inlet can be zero.
    for speed in [0., 0.3] {
        state.open.0[0][0] = Some(OpenFace::VelocityInlet {
            speed_m_s: speed,
            inflow: INFLOW,
        });
        let mut data = state.velocity.clone();
        for k in 0..state.grid.counts()[2] {
            for j in 0..state.grid.counts()[1] {
                data[0][state.grid.face_unchecked(Axis::X, [0, j, k])] = speed;
            }
        }
        let predictor = data.each_ref().map(Vec::as_slice);
        let mut polls = 0;
        let cancelled = modal.project(&state, predictor, DT, SETTINGS, || {
            polls += 1;
            polls == 5
        });
        assert_eq!(cancelled.err(), Some(Error::Cancelled));
        let a = modal
            .project(&state, predictor, DT, SETTINGS, || false)
            .unwrap();
        let b = pcg
            .project(
                &state,
                predictor,
                DT,
                PressureSettings {
                    max_iterations: 2000,
                    ..SETTINGS
                },
                || false,
            )
            .unwrap();
        assert_eq!(a.report().pressure.iterations, 1);
        for (pa, pb) in a.pressure().iter().zip(b.pressure()) {
            assert!((pa - pb).abs() < 1e-9);
        }
        for axis in Axis::ALL {
            for (ua, ub) in a.velocity(axis).iter().zip(b.velocity(axis)) {
                assert!((ua - ub).abs() < 1e-10);
            }
        }
    }
}

#[test]
fn mode_setup_requires_two_workspaces_and_rejects_nonuniform_or_blocked_domains() {
    let mut state = state([false; 3], [[false, true], [false; 2], [false; 2]]);
    let mut workspace = Workspace::new(&state, usize::MAX).unwrap();
    let used = state.allocated_bytes() + workspace.allocated_bytes();
    let bytes = ChannelPressure::from_state(&state, usize::MAX)
        .unwrap()
        .allocated_bytes();
    assert_eq!(
        workspace.use_open_modes(&state, used, used + bytes - 1),
        Err(Error::BufferLimit {
            required: bytes,
            limit: bytes - 1
        })
    );
    assert_eq!(used, state.allocated_bytes() + workspace.allocated_bytes());
    state.liquid_fraction[12] = 1.;
    assert_eq!(
        workspace.use_open_modes(&state, used, usize::MAX),
        Err(Error::InvalidSettings)
    );
    state.liquid_fraction[12] = 0.;
    let mut blocked = State::new_with_solid(
        state.grid.clone(),
        state.materials(),
        state.liquid_fraction(),
        state.periodic_axes(),
        Some(OccupiedSolid::Box(
            SolidBox::new(&state.grid, [1; 3], [3; 3]).unwrap(),
        )),
        usize::MAX,
    )
    .unwrap();
    blocked.open = state.open;
    assert_eq!(
        workspace.use_open_modes(&blocked, used, usize::MAX),
        Err(Error::InvalidSettings)
    );
    let open = state.open;
    state.open = OpenBoundaries::default();
    assert_eq!(
        workspace.use_open_modes(&state, used, usize::MAX),
        Err(Error::OpenPressureRequired)
    );
    state.open = open;
    workspace
        .use_open_modes(&state, used, used + bytes)
        .unwrap();
}

#[test]
fn even_zero_rhs_cannot_reuse_the_inverse_after_the_stencil_changes() {
    let mut state = state([false; 3], [[false, true], [false; 2], [false; 2]]);
    let mut modal = workspace(&state);
    let mut rejects = |s: &State| {
        let result = modal.project_with_face_pressure(
            s,
            s.velocity.each_ref().map(Vec::as_slice),
            DT,
            SETTINGS,
            true,
            || false,
        );
        assert_eq!(
            result.err(),
            Some(Error::Operator(OperatorError::InvalidPressureDomain))
        );
    };
    state.open.0[0].reverse();
    rejects(&state);
    state.open.0[0].reverse();
    state.periodic.0[1] = true;
    rejects(&state);
    state.periodic.0[1] = false;
    state.materials = MaterialPair::water_air();
    rejects(&state);
}

#[test]
fn repeated_open_planes_keep_zero_span_velocity_and_volume_flux() {
    for axis in Axis::ALL {
        let d = axis.index();
        let span = (d + 1) % 3;
        let periodic = std::array::from_fn(|j| j == span);
        let mut ends = [[false; 2]; 3];
        ends[d][1] = true;
        let mut state = state(periodic, ends);
        let grid = &state.grid;
        // A small plane-wise flux defect requires correction at each
        // outlet. Closing at a single root would introduce span flow.
        for i in 0..grid.cell_len() {
            let mut p = coordinate(grid, i);
            if p[d] + 1 == grid.counts()[d] {
                p[d] += 1;
                state.velocity[d][grid.face_unchecked(axis, p)] = 1e-9;
            }
        }
        let mut transport =
            TransportWorkspace::new(grid, usize::MAX, None, MomentumTransport::Centered).unwrap();
        let (change, _, _) = transport.close_flux(&state, 1e-6, || false).unwrap();
        assert!(change > 0.);
        let mut modal = workspace(&state);
        let projected = modal
            .project(
                &state,
                state.velocity.each_ref().map(Vec::as_slice),
                DT,
                SETTINGS,
                || false,
            )
            .unwrap();
        assert!(repeated(projected.pressure(), grid.counts(), span));
        for component in Axis::ALL {
            let flux = (0..grid.face_len(component))
                .map(|i| transport.volume_rates(component, i).0)
                .collect::<Vec<_>>();
            let shape = grid.face_counts(component);
            assert!(repeated(&flux, shape, span));
            assert!(repeated(projected.velocity(component), shape, span));
            if component.index() == span {
                assert!(flux.iter().all(|&q| q == 0.));
                assert!(projected.velocity(component).iter().all(|&v| v == 0.));
            }
        }
        let last = state.velocity[d].last_mut().unwrap();
        *last = last.next_up();
        assert_eq!(
            state.planar_span(state.velocity.each_ref().map(Vec::as_slice)),
            None
        );
    }
}
