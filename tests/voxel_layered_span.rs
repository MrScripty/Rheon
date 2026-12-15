//! A single periodic plane must reproduce span-uniform 3D solutions at fixed width.
use rheon::{
    Axis,
    voxel_material::{
        MAX_VOXEL_AXIS_CELLS, MaterialProperties, SstInflow, VoxelMaterialError as Error,
        layered::{
            Duct, LayeredSstSimulation as Flow, Ledge, Profile, ScalarTransport, TopOpening,
            XRegion,
        },
    },
};

const NX: usize = 9;
const NY: usize = 7;
const Y: [f64; NY + 1] = [0., 0.012, 0.044, 0.093, 0.183, 0.29, 0.337, 0.36];
const DX: f64 = 0.12;
const SPAN: f64 = 0.41;
const LIMIT: usize = 4 << 20;
const STEP: Ledge = Ledge { lip: 3, height: 3 };
const REGION: XRegion = XRegion {
    start: 4,
    end: 8,
    top: 4,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Case {
    Straight,
    Step,
    Open,
}

fn duct(nz: usize) -> Duct<'static> {
    Duct {
        nx: NX,
        nz,
        dx: DX,
        dz: SPAN / nz as f64,
        y: &Y,
        fluid: MaterialProperties::new(1.625, 0.0012).unwrap(),
        free_lid: false,
        developed: false,
        backflow: SstInflow {
            k: 0.008,
            omega: 17.,
        },
    }
}

fn flow(case: Case, grid: Duct<'_>, limit: usize) -> Result<Flow, Error> {
    let nz = grid.nz;
    let d = Duct {
        free_lid: case == Case::Open,
        developed: case == Case::Straight,
        ..grid
    };
    let dry = |i, j| case == Case::Step && i < STEP.lip && j < STEP.height;
    let u = |j| {
        if dry(0, j) {
            0.
        } else {
            0.33 + 0.05 * j as f64
        }
    };
    let w = |i, j| {
        if dry(i, j) {
            0.
        } else {
            0.04 * j as f64 - 0.015 * i as f64 - 0.06
        }
    };
    let profile = Profile {
        u: &(0..NY).map(u).collect::<Vec<_>>().repeat(nz),
        v: &vec![0.; (NY + 1) * nz],
        w: &(0..NY).map(|j| w(0, j)).collect::<Vec<_>>().repeat(nz),
        scalars: &(0..NY)
            .map(|j| SstInflow {
                k: 0.004 + 0.001 * j as f64,
                omega: 11. + 0.3 * j as f64,
            })
            .collect::<Vec<_>>()
            .repeat(nz),
        pressure_drop_per_m: 0.032,
    };
    let mut f = match case {
        Case::Straight => Flow::new(d, profile, limit),
        Case::Step => Flow::new_with_backward_step(d, profile, STEP, limit),
        Case::Open => Flow::new_with_pressure_top(
            d,
            profile,
            TopOpening {
                backflow: SstInflow { k: 0.02, omega: 5. },
                tangential: Some([0.15, -0.07]),
            },
            limit,
        ),
    }?;
    // The same XY streamfunction in every plane gives a solenoidal
    // flow. W varies in X and Y, so both XZ and YZ stresses are active.
    let psi = |i: usize, j: usize| {
        let shape = [
            0., 0.001, -0.001, 0., 0.002, 0.001, -0.003, 0.001, 0.002, -0.001,
        ];
        if case == Case::Step && i <= STEP.lip {
            0.
        } else if j == STEP.height || (case == Case::Open && j == NY) {
            shape[i]
        } else {
            0.
        }
    };
    f.initialize_velocity(1e-11, |axis, [i, j, _]| match axis {
        Axis::X => u(j) + (psi(i, j + 1) - psi(i, j)) / (Y[j + 1] - Y[j]),
        Axis::Y => (psi(i, j) - psi(i + 1, j)) / DX,
        Axis::Z => w(i, j),
    })?;
    Ok(f)
}

#[track_caller]
fn near(plane: f64, replicated: f64) {
    assert!(
        (plane - replicated).abs() <= 5e-13 * (1. + replicated.abs()),
        "{plane:e} versus {replicated:e}"
    );
}

#[track_caller]
fn pair<const N: usize>(a: [f64; N], b: [f64; N]) {
    for (x, y) in a.into_iter().zip(b) {
        near(x, y);
    }
}

fn fields(plane: &Flow, full: &Flow, nz: usize) {
    let compare = |a: &[f64], b: &[f64], size, seam| {
        assert_eq!(a.len(), size * (1 + seam));
        assert_eq!(b.len(), size * (nz + seam));
        for row in b.chunks_exact(size) {
            for (&x, &y) in a.iter().zip(row) {
                near(x, y);
            }
        }
        if seam == 1 {
            assert_eq!(&a[..size], &a[size..]);
            assert_eq!(&b[..size], &b[nz * size..]);
        }
    };
    compare(plane.pressure(), full.pressure(), NX * NY, 0);
    for (a, b) in plane.turbulence().into_iter().zip(full.turbulence()) {
        compare(a, b, NX * NY, 0);
    }
    for (axis, size) in [
        (Axis::X, (NX + 1) * NY),
        (Axis::Y, NX * (NY + 1)),
        (Axis::Z, NX * NY),
    ] {
        compare(
            plane.velocity(axis),
            full.velocity(axis),
            size,
            usize::from(axis == Axis::Z),
        );
    }
}

fn conservation(f: &Flow, nz: usize) {
    let r = f.report().unwrap();
    let mut rate = f.inlet_flux(1.).unwrap().volume_m3_s;
    let dz = SPAN / nz as f64;
    for k in 0..nz {
        for j in 0..NY {
            let outlet = NX + (NX + 1) * (j + NY * k);
            rate -= dz * (Y[j + 1] - Y[j]) * f.velocity(Axis::X)[outlet];
        }
        let top = NX * (NY + (NY + 1) * k);
        rate -= DX * dz * f.velocity(Axis::Y)[top..top + NX].iter().sum::<f64>();
    }
    near(rate, 0.);
    near(f.x_balance(REGION).unwrap().residual_ns(), 0.);
    let t = r.turbulence;
    near(t.k.defect, 0.);
    near(t.omega.defect, 0.);
    near(t.bulk_work - t.molecular_bulk_work, t.strain_production);
    assert!(t.strain_production > 0.);
    // The spacing in Z enters stability bounds. Compare only below
    // the range where the outgoing fraction caps reconstruction.
    assert!(t.courant < 0.5 && r.advection.courant < 0.5);
}

fn forces(case: Case, plane: &Flow, full: &Flow) {
    let a = plane.report().unwrap();
    let b = full.report().unwrap();
    near(a.time_s, b.time_s);
    pair(a.advection.impulse, b.advection.impulse);
    pair(a.stress.free_impulse_ns, b.stress.free_impulse_ns);
    for (l, r) in a.stress.wall_force_n.into_iter().zip(b.stress.wall_force_n) {
        pair(l, r);
    }
    near(a.stress.bulk_loss_j, b.stress.bulk_loss_j);
    near(a.stress.wall_loss_j, b.stress.wall_loss_j);
    near(a.stress.end_work_j, b.stress.end_work_j);
    if case == Case::Step {
        let (l, r) = (a.step_load.unwrap(), b.step_load.unwrap());
        pair(l.pressure_reaction_n, r.pressure_reaction_n);
        pair(l.pressure_trace_n, r.pressure_trace_n);
        pair(l.ledge_shear_n, r.ledge_shear_n);
        pair(l.riser_shear_n, r.riser_shear_n);
    }
    if case == Case::Open {
        let (l, r) = (a.top.unwrap(), b.top.unwrap());
        pair(a.advection.top_impulse, b.advection.top_impulse);
        near(l.pressure_impulse_ns, r.pressure_impulse_ns);
        near(l.pressure_work_j, r.pressure_work_j);
        near(l.inflow_m3, r.inflow_m3);
        near(l.outflow_m3, r.outflow_m3);
        pair(l.scalar_in, r.scalar_in);
        pair(l.scalar_out, r.scalar_out);
    }
    let a = plane.x_balance(REGION).unwrap();
    let b = full.x_balance(REGION).unwrap();
    pair(a.advective_ns, b.advective_ns);
    pair(a.pressure_ns, b.pressure_ns);
    pair(a.normal_ns, b.normal_ns);
    near(a.before_ns, b.before_ns);
    near(a.after_ns, b.after_ns);
    near(a.top_volume_m3, b.top_volume_m3);
    near(a.top_advection_ns, b.top_advection_ns);
    near(a.top_centered_ns, b.top_centered_ns);
    near(a.top_molecular_ns, b.top_molecular_ns);
    near(a.top_modeled_ns, b.top_modeled_ns);
    near(a.wall_ns, b.wall_ns);
}

fn replicate(case: Case) {
    for limited in [false, true] {
        let [mut plane, mut full] = [1, 4].map(|nz| {
            let mut f = flow(case, duct(nz), LIMIT).unwrap();
            if limited {
                f.enable_limited_momentum().unwrap();
                f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
            }
            f.enable_x_balance(&[REGION]).unwrap();
            f
        });
        assert!(plane.allocated_bytes() < full.allocated_bytes());
        fields(&plane, &full, 4);
        let initial_w = plane.velocity(Axis::Z).to_vec();
        for dt in [0.00075, 0.001, 0.00125, 0.002] {
            for (f, nz) in [(&mut plane, 1), (&mut full, 4)] {
                let report = f.advance(dt, 1e-10, || false).unwrap();
                if case == Case::Open && report.time_s == dt {
                    let exchange = report.top.unwrap();
                    assert!(exchange.inflow_m3 > 0. && exchange.outflow_m3 > 0.);
                }
                conservation(f, nz);
            }
            fields(&plane, &full, 4);
            forces(case, &plane, &full);
        }
        assert!(
            initial_w
                .iter()
                .zip(plane.velocity(Axis::Z))
                .any(|(a, b)| (a - b).abs() > 1e-5)
        );
    }
}

#[test]
fn graded_channel_retains_three_velocity_components_and_wall_work() {
    replicate(Case::Straight);
}

#[test]
fn step_pressure_reaction_and_shear_cover_the_original_span() {
    replicate(Case::Step);
}

#[test]
fn reversing_upper_opening_preserves_both_volume_and_scalar_transfers() {
    replicate(Case::Open);
}

#[test]
fn one_plane_width_scales_forces_without_restricting_the_time_step() {
    // At the narrow width, including the periodic self-link in the
    // Courant number would export more than one cell of fluid per step.
    let ratio = 262_144.;
    let dt = 0.002;
    for limited in [false, true] {
        let [mut wide, mut narrow] = [SPAN, SPAN / ratio].map(|dz| {
            let mut f = flow(Case::Straight, Duct { dz, ..duct(1) }, LIMIT).unwrap();
            if limited {
                f.enable_limited_momentum().unwrap();
                f.set_scalar_transport(ScalarTransport::LimitedX).unwrap();
            }
            assert!(
                f.velocity(Axis::Z)
                    .iter()
                    .any(|w| dt * w.abs() > SPAN / ratio)
            );
            f
        });
        let a = wide.advance(dt, 1e-10, || false).unwrap();
        let b = narrow.advance(dt, 1e-10, || false).unwrap();
        fields(&wide, &narrow, 1);
        near(a.advection.courant, b.advection.courant);
        near(a.turbulence.courant, b.turbulence.courant);
        near(a.stress.wall_loss_j, b.stress.wall_loss_j * ratio);
        for (l, r) in a.stress.wall_force_n.into_iter().zip(b.stress.wall_force_n) {
            pair(l, r.map(|x| x * ratio));
        }
    }
}

#[test]
fn one_plane_still_checks_its_full_heap_and_both_in_plane_dimensions() {
    for case in [Case::Straight, Case::Open, Case::Step] {
        let size = flow(case, duct(1), LIMIT).unwrap().allocated_bytes();
        assert_eq!(flow(case, duct(1), size).unwrap().allocated_bytes(), size);
        assert!(matches!(
            flow(case, duct(1), size - 1),
            Err(Error::BufferLimit { required, limit }) if required == size && limit == size - 1
        ));
    }
    let over = MAX_VOXEL_AXIS_CELLS + 1;
    for [nx, ny, nz] in [
        [NX, NY, 2],
        [NX, NY, 3],
        [NX, NY, over],
        [1, NY, 1],
        [3, NY, 1],
        [over, NY, 1],
        [NX, 1, 1],
        [NX, 3, 1],
        [NX, over, 1],
    ] {
        let d = Duct {
            nx,
            y: &(0..=ny).map(|j| j as f64 * 0.01).collect::<Vec<_>>(),
            ..duct(nz)
        };
        let profile = Profile {
            u: &vec![0.2; ny * nz],
            v: &vec![0.; (ny + 1) * nz],
            w: &vec![0.; ny * nz],
            scalars: &vec![d.backflow; ny * nz],
            pressure_drop_per_m: 0.,
        };
        assert_eq!(
            Flow::new(d, profile, LIMIT).err(),
            Some(Error::UnsupportedCounts),
            "{nx} × {ny} × {nz}"
        );
    }
}
