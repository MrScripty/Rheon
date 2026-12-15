use super::*;
use crate::voxel_material::{
    MaterialProperties, SstInflow,
    layered::{Duct, Ledge, Profile},
};

fn flow(nz: usize, free_lid: bool, step: bool) -> LayeredSstSimulation {
    let q = SstInflow {
        k: 0.002,
        omega: 4.,
    };
    let d = Duct {
        nx: 5,
        nz,
        dx: 0.37,
        dz: 0.21,
        y: &[0., 0.06, 0.18, 0.19, 0.38, 1.],
        fluid: MaterialProperties::new(2., 1e-5).unwrap(),
        backflow: q,
        free_lid,
        developed: false,
    };
    let initial = Profile {
        u: &vec![0.; 5 * nz],
        v: &vec![0.; 6 * nz],
        w: &vec![0.; 5 * nz],
        scalars: &vec![q; 5 * nz],
        pressure_drop_per_m: 0.,
    };
    if step {
        LayeredSstSimulation::new_with_backward_step(
            d,
            initial,
            Ledge { lip: 2, height: 2 },
            1 << 20,
        )
    } else {
        LayeredSstSimulation::new(d, initial, 1 << 20)
    }
    .unwrap()
}

fn stress(m: &Mesh, p: [usize; 3], a: usize) -> [f64; 3] {
    let cell = m.grid.cell_unchecked(p);
    // A nonsymmetric test input can detect swapped cross derivatives.
    std::array::from_fn(|d| {
        ((31 * cell + 11 * a + 7 * d) as f64).sin() * m.h[p[1]] * m.dx * m.dz * m.rho
    })
}

#[test]
fn every_entry_of_scattered_force_matches_the_gradient_transpose() {
    for (nz, lid, step) in [
        (1, false, true),
        (4, false, true),
        (4, true, true),
        (4, false, false),
    ] {
        let mut f = flow(nz, lid, step);
        let m = &f.mesh;
        let mut scatter = Scatter {
            m,
            forces: &mut f.next.velocity,
            wall: [Total::default(); 3],
        };
        let wet: Vec<_> = (0..nz)
            .flat_map(|k| (0..m.ny).flat_map(move |j| (0..m.nx).map(move |i| [i, j, k])))
            .filter(|&p| !m.solid(p))
            .collect();
        for &p in &wet {
            for a in Axis::ALL {
                scatter.row(a, p, stress(m, p, a.index()));
            }
        }
        // One unit velocity at a time, including fixed normals. Differentiate
        // using the same closure call as the actual next coefficient freeze.
        for a in Axis::ALL {
            let d = a.index();
            let [nx, ny, _] = m.grid.face_counts(a);
            for face in 0..nx * ny * nz {
                f.current.velocity[d][face] = 1.;
                m.restore_span(&mut f.current.velocity);
                let stencil = Stencil::new(m, &f.current).unwrap();
                let mut expected = 0.;
                for &p in &wet {
                    let g = stencil.point(p).velocity_gradient;
                    for (r, row) in g.iter().enumerate() {
                        for (sigma, derivative) in stress(m, p, r).iter().zip(row) {
                            expected -= sigma * derivative;
                        }
                    }
                }
                let actual = scatter.forces[d][face];
                assert!(
                    (actual - expected).abs() < 1e-14,
                    "{a:?} {face} {nz} {lid} {step}: {actual} vs {expected}"
                );
                f.current.velocity[d][face] = 0.;
            }
        }
    }
}

#[test]
fn nonfinite_trial_scratch_does_not_reach_the_diagnostic() {
    let mut f = flow(4, false, true);
    let initial = f.quadratic_balance(|| false).unwrap();
    assert_eq!(initial.force_l1_n, 0.);
    assert_eq!(initial.min_scale, 1.);
    for v in &mut f.next.velocity {
        v.fill(f64::NAN);
    }
    assert_eq!(initial, f.quadratic_balance(|| false).unwrap());
    f.current.velocity[0][6 * 2 + 3] = f64::MAX;
    assert_eq!(f.quadratic_balance(|| false), Err(Error::ArithmeticFailure));
}
