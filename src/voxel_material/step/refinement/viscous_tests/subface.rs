//! The fine normal deviations carry the kinetic energy of four half cells.
use super::*;

// At z=0 or z=L each tile has zero mean and no exterior acceleration.
// Alternating along x, y or both also exercises the two periodic seams.
fn decay(backend: PressureBackend, high: bool, wave: [usize; 2]) {
    let mut flow = slab(Axis::Z, 16, backend);
    let block = flow.block();
    let fine = &mut flow.child.candidate;
    let [nx, ny, nz] = fine.grid.counts();
    let [hx, hy, hz] = fine.grid.spacing();
    let (plane, neighbour, layer, sign) = if high {
        (nz, nz - 1, nz - 1, 1.)
    } else {
        (0, 1, 0, -1.)
    };
    let u = 0.25;
    let speed = |x: usize, y: usize| {
        if (wave[0] * x + wave[1] * y).is_multiple_of(2) {
            u
        } else {
            -u
        }
    };
    for x in 0..nx {
        for y in 0..ny {
            let i = fine.grid.face_index(Axis::Z, [x, y, plane]).unwrap();
            fine.velocity[2][i] = speed(x, y);
        }
    }
    let before = integral(fine, |_| true);
    let (_, _, report) = RefinedCutCells::diffuse_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        crate::voxel_material::viscosity::InterfaceStrain {
            free_offsets: true,
            ..Default::default()
        },
        DT,
        &mut |_| false,
    )
    .unwrap();

    // One axial row reaches hz into the fine fluid. Each varying
    // transverse direction has two edges, each with jump 2u. The
    // mixed strain spans half a coarse plus half a fine normal cell.
    let area = hx * hy;
    let mass = RHO * area * hz;
    let span = 1.5 * hz;
    let axial = 2. * MU * area / hz;
    let slopes = [2. * wave[0] as f64 / hx, 2. * wave[1] as f64 / hy];
    let mixed = MU * area * span * (slopes[0].powi(2) + slopes[1].powi(2));
    let decay = DT * (axial + mixed) / (0.5 * mass);
    let inward = DT * axial / mass;
    let [tx, ty] = slopes.map(|s| sign * DT * MU * area * s / mass);
    let fine = &flow.child.candidate;
    let coarse = &flow.parent.candidate;
    let coarse_plane = if high {
        block.upper()[2]
    } else {
        block.lower()[2]
    };
    for x in 0..nx {
        for y in 0..ny {
            let w = speed(x, y);
            near(
                velocity(fine, Axis::Z, [x, y, plane]),
                (1. - decay) * w,
                1e-14,
            );
            near(
                velocity(fine, Axis::Z, [x, y, neighbour]),
                inward * w,
                1e-14,
            );
            near(velocity(fine, Axis::X, [x, y, layer]), tx * w, 1e-14);
            near(velocity(fine, Axis::Y, [x, y, layer]), ty * w, 1e-14);
            if x.is_multiple_of(2) && y.is_multiple_of(2) {
                near(
                    velocity(coarse, Axis::Z, [x / 2, y / 2, coarse_plane]),
                    0.,
                    1e-15,
                );
            }
        }
    }
    let outer = integral(coarse, |p| {
        !(block.lower()[2]..block.upper()[2]).contains(&p[2])
    });
    let inner = integral(fine, |_| true);
    for d in 0..3 {
        near(report.impulse_into_fine_ns[d], 0., 1e-16);
        near(outer.momentum[d], 0., 1e-16);
        near(inner.momentum[d], 0., 1e-16);
    }
    let norm = (nx * ny) as f64 * u * u;
    let power = norm * (axial + mixed);
    let quadratic = 0.5 * norm * mass * (0.5 * decay * decay + inward * inward + tx * tx + ty * ty);
    let after = 0.25 * norm * mass - DT * power + quadratic;
    near(report.shear_dissipation_w, norm * mixed, 1e-13);
    near(report.dissipation_w, power, 1e-13);
    near(report.normal_trace_work_j, 0., 1e-18);
    near(report.prescribed_work_j, 0., 1e-18);
    near(report.kinetic_before_j, before.kinetic, 2e-15);
    near(report.kinetic_after_j, after, 2e-15);
    near(inner.kinetic + outer.kinetic, after, 2e-15);
    assert!(after < before.kinetic);
    assert!(report.work_error_w <= report.work_budget_w);
    assert!(report.identity_error_j <= report.arithmetic_budget_j);
    assert!((decay..=1.).contains(&(DT * report.spectral_bound_s_inv)));
}

fn mode_checks(backend: PressureBackend) {
    decay(backend, false, [1, 0]);
    decay(backend, true, [0, 1]);
    decay(backend, false, [1, 1]);
}

#[test]
fn alternating_normal_speeds_decay_on_the_fine_half_masses() {
    mode_checks(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn alternating_normal_speeds_decay_on_the_fine_half_masses_cuda() {
    mode_checks(PressureBackend::CudaMultigrid);
}

#[test]
fn subface_viscosity_requires_both_couplings_after_each_reconfiguration() {
    let mut f = slab(Axis::Z, 16, PressureBackend::Multigrid);
    let rejected = |f: &mut RefinedCutCells| {
        assert!(matches!(
            f.enable_subface_viscosity(),
            Err(Error::UnsupportedWallRefinement)
        ));
    };
    rejected(&mut f);
    f.enable_two_way_with_pressure_passes(2, 2, 2);
    f.enable_subface_pressure().unwrap();
    rejected(&mut f);
    f.enable_viscous_coupling().unwrap();
    f.enable_subface_viscosity().unwrap();
    f.enable_two_way_with_pressure_passes(2, 2, 2);
    f.enable_viscous_coupling().unwrap();
    rejected(&mut f);
    f.enable_subface_pressure().unwrap();
    f.enable_subface_viscosity().unwrap();
}

#[test]
fn cancelled_and_retried_subface_diffusion_uses_only_the_accepted_interval() {
    let mut a = slab(Axis::Z, 16, PressureBackend::Multigrid);
    let mut b = slab(Axis::Z, 16, PressureBackend::Multigrid);
    for flow in [&mut a, &mut b] {
        // Drive nonuniform normal speeds by projecting the flow around the body.
        flow.parent.config.gravity = [1., -0.5, 0.25];
        flow.child.config.gravity = flow.parent.config.gravity;
        flow.enable_two_way_with_pressure_passes(2, 2, 2);
        flow.enable_viscous_coupling().unwrap();
        flow.enable_subface_pressure().unwrap();
        flow.enable_subface_viscosity().unwrap();
        let first = flow.step(1. / 512., |_| false).unwrap();
        assert!(first.subface_pressure.unwrap().applied_work_j > 0.);
    }
    for stop in [Stage::Viscosity, Stage::BeforeCommit] {
        assert!(matches!(a.step(DT, |s| s == stop), Err(Error::Cancelled)));
        compare(&a, &b, 0.);
        assert_eq!(a.last_report().unwrap().fine.generation, 1);
    }
    let r = a.step(0.125, |_| false).unwrap();
    assert!(r.fine.attempts > 1);
    let control = b.step(r.fine.dt, |_| false).unwrap();
    assert_eq!(control.fine.attempts, 1);
    compare(&a, &b, 0.);
    for (x, y) in [(a.coarse(), b.coarse()), (a.fine(), b.fine())] {
        assert_eq!(x.pressure(), y.pressure());
    }
    let actual = r.interface_viscosity.unwrap();
    let expected = control.interface_viscosity.unwrap();
    near(actual.normal_trace_work_j, 0., 1e-18);
    assert_eq!(actual.impulse_into_fine_ns, expected.impulse_into_fine_ns);
    assert_eq!(actual.kinetic_after_j, expected.kinetic_after_j);
    assert_eq!(actual.dissipation_w, expected.dissipation_w);
}
