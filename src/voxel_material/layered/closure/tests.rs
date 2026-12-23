use super::{distance, gradient};
use crate::voxel_material::{
    MaterialProperties, SstInflow, VoxelMaterialError as Error,
    layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile},
};

const STEP: Ledge = Ledge { lip: 2, height: 2 };
const Y: [f64; 6] = [0., 0.12, 0.23, 0.25, 0.31, 0.65];
const REST: SstInflow = SstInflow { k: 0., omega: 1. };

fn duct() -> Duct<'static> {
    Duct {
        nx: 6,
        nz: 4,
        dx: 0.1,
        dz: 0.17,
        y: &Y,
        fluid: MaterialProperties::new(1.5, 0.006).unwrap(),
        free_lid: false,
        developed: false,
        backflow: REST,
    }
}
fn rest() -> Profile<'static> {
    Profile {
        u: &[0.; 20],
        w: &[0.; 20],
        v: &[0.; 24],
        scalars: &[REST; 20],
        pressure_drop_per_m: 0.,
    }
}

#[test]
fn only_a_wet_inlet_and_resolved_walls_are_valid() {
    let build = |d, p, s| Flow::new_with_backward_step(d, p, s, 1 << 20);
    let bad = |d, p, s| assert!(matches!(build(d, p, s), Err(Error::InvalidSettings)));
    for (lip, height) in [
        (0, 1),
        (1, 0),
        (5, 3),
        (4, 4),
        (usize::MAX, 2),
        (2, usize::MAX),
    ] {
        bad(duct(), rest(), Ledge { lip, height });
    }
    bad(
        Duct {
            developed: true,
            ..duct()
        },
        rest(),
        STEP,
    );
    let mut dry = [0.; 20];
    dry[16] = 0.01;
    let mut lip = [0.; 24];
    lip[20] = 0.01;
    bad(duct(), Profile { u: &dry, ..rest() }, STEP);
    bad(duct(), Profile { w: &dry, ..rest() }, STEP);
    bad(duct(), Profile { v: &lip, ..rest() }, STEP);
    for (lip, height) in [(1, 1), (4, 3)] {
        let mut sim = build(duct(), rest(), Ledge { lip, height }).unwrap();
        let r = sim.advance(0.001, 1e-10, || false).unwrap();
        assert_eq!(r.step_load.unwrap().pressure_reaction_n, [0.; 3]);
    }
}

#[test]
fn physical_nearest_point_includes_the_corner_and_only_solid_walls() {
    for free_lid in [false, true] {
        let sim = Flow::new_with_backward_step(Duct { free_lid, ..duct() }, rest(), STEP, 1 << 20)
            .unwrap();
        let m = &sim.mesh;
        for i in 0..m.nx {
            for j in (if i < 2 { 2 } else { 0 })..m.ny {
                let x = (i as f64 + 0.5) * 0.1;
                let y = (Y[j] + Y[j + 1]) * 0.5;
                let to_solid = (x - x.min(0.2)).hypot(y - y.min(0.23));
                let mut expected = to_solid.min(y);
                if !free_lid {
                    expected = expected.min(0.65 - y);
                }
                assert!((distance(m, i, j) - expected).abs() < 1e-15);
            }
        }
    }
}

#[test]
fn gradient_uses_the_correct_normal_trace_on_both_faces() {
    let sim = Flow::new_with_backward_step(duct(), rest(), STEP, 1 << 20).unwrap();
    let m = &sim.mesh;
    for p in [[2, 1, 1], [1, 2, 1]] {
        let at = |[i, j, _]: [usize; 3]| {
            assert!(i >= 2 || j >= 2);
            5. + (i as f64 + 0.5) * 0.1 + (Y[j] + Y[j + 1])
        };
        let wall = [5. + 0.15 + 2. * 0.23, 0., 5. + 0.2 + 0.12 + 0.23];
        for (actual, expected) in gradient(m, p, at, wall).into_iter().zip([1., 2., 0.]) {
            assert!((actual - expected).abs() < 1e-12);
        }
    }
}

#[test]
fn point_uses_wet_step_stencils_and_is_independent_of_trial_storage() {
    let q = SstInflow { k: 0.01, omega: 8. };
    let mut sim = Flow::new_with_backward_step(
        duct(),
        Profile {
            scalars: &[q; 20],
            ..rest()
        },
        STEP,
        1 << 20,
    )
    .unwrap();
    for cell in &mut sim.cells {
        cell.nu_t = -1.;
        cell.strain2 = -2.;
    }
    sim.next.q[0].fill(f64::NAN);
    sim.next.velocity[1].fill(f64::NAN);
    // With a uniform scalar field the only contribution to the normal
    // derivative comes from the half-cell between the wall and its centre.
    for (cell, axis, width) in [([1, 2, 0], 1, 0.02), ([2, 1, 3], 0, 0.1)] {
        let point = sim.sst_point(cell).unwrap();
        assert!((point.wall_distance - 0.5 * width).abs() < 1e-15);
        let omega = super::sst::wall_omega(point.nu, 0.5 * width).unwrap();
        assert!((point.grad_k[axis] * width - q.k).abs() < 1e-15);
        assert!((point.grad_omega[axis] * width - (q.omega - omega)).abs() < 1e-13 * omega);
        assert_eq!(point.velocity_gradient, [[0.; 3]; 3]);
    }
    let corner = sim.sst_point([2, 2, 0]).unwrap();
    assert!((corner.wall_distance - 0.05_f64.hypot(0.01)).abs() < 1e-15);
    assert!(sim.cells.iter().all(|c| c.nu_t == -1. && c.strain2 == -2.));
    assert!(sim.next.q[0].iter().all(|x| x.is_nan()));
    assert!(sim.next.velocity[1].iter().all(|x| x.is_nan()));

    super::evaluate(&sim.mesh, &sim.current, &mut sim.cells, &mut || false).unwrap();
    for k in 0..4 {
        for j in 0..5 {
            for i in 0..6 {
                let cell = [i, j, k];
                let c = sim.cells[sim.mesh.grid.cell_index(cell).unwrap()];
                if i < 2 && j < 2 {
                    assert_eq!(sim.sst_point(cell).unwrap_err(), Error::InvalidSettings);
                    assert_eq!(c.nu_t, -1.);
                    continue;
                }
                let point = sim.sst_point(cell).unwrap();
                let t = super::sst::evaluate(&point).unwrap();
                assert_eq!(c.nu_t, t.nu_t);
                assert_eq!(c.diffusion, [t.k_diffusivity, t.omega_diffusivity]);
                assert_eq!(c.cross, t.cross_diffusion);
                assert_eq!(c.omega_sink, t.omega_destruction / q.omega);
            }
        }
    }
}

#[test]
fn uniform_span_flow_slows_against_both_walls_at_the_base_of_the_riser() {
    use crate::Axis;
    let mut sim = Flow::new_with_backward_step(duct(), rest(), STEP, 1 << 20).unwrap();
    sim.initialize_velocity(0., |a, [i, j, _]| {
        if a == Axis::Z && (i >= 2 || j >= 2) {
            0.8
        } else {
            0.
        }
    })
    .unwrap();
    let dt = 0.01;
    let r = sim.advance(dt, 1e-10, || false).unwrap();
    let load = r.step_load.unwrap();
    let w = |i: usize, j: usize| sim.velocity(Axis::Z)[i + 6 * j];
    let span = 4. * 0.17;
    let riser: f64 = (0..2)
        .map(|j| 0.006 * span * (Y[j + 1] - Y[j]) * w(2, j) / 0.05)
        .sum();
    let ledge: f64 = (0..2).map(|i| 0.006 * span * 0.1 * w(i, 2) / 0.01).sum();
    assert!((load.riser_shear_n[2] - riser).abs() < 1e-14);
    assert!((load.ledge_shear_n[2] - ledge).abs() < 1e-14);
    let wall_force = ledge + riser + r.stress.wall_force_n[0][2] + r.stress.wall_force_n[1][2];
    assert!((r.stress.free_impulse_ns[2] + dt * wall_force).abs() < 1e-14);
    assert!(w(2, 0) < w(3, 0));
    assert!(w(2, 0) < w(2, 1));
}
