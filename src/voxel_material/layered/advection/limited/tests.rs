//! Independent checks on the two advection stages before projection.
use super::super::tests::{check_balance, close, fixture};
use super::*;
use crate::voxel_material::layered::{Ledge, TopOpening};

#[test]
fn reconstruction_uses_physical_mac_positions_in_both_directions() {
    let (mut m, inlet, mut old) = fixture();
    m.top = Some(TopOpening {
        backflow: inlet.backflow,
        tangential: None,
    });
    for a in Axis::ALL {
        let d = a.index();
        let [nx, ny, _] = m.grid.face_counts(a);
        for j in 0..ny {
            let y = if a == Axis::Y {
                m.y[j]
            } else {
                0.5 * (m.y[j] + m.y[j + 1])
            };
            for i in 0..nx {
                old[d][m.grid.face_unchecked(a, [i, j, 0])] = 1. - 2. * y;
            }
        }
        let t = Transport {
            mesh: &m,
            inlet: inlet.tangents(),
            old: &old,
            dt: 0.01,
        };
        let scale = vec![1.; old[d].len()];
        let stage = Stage {
            field: &old[d],
            scale: &scale,
        };
        for positive in [false, true] {
            // The top V half volume is a valid downstream neighbour.
            let j = if a == Axis::Y { 3 } else { 2 };
            let edge = if positive { j + 1 } else { j };
            let down = if positive { j + 1 } else { j - 1 };
            let y = if a == Axis::Y {
                0.5 * (m.y[edge] + m.y[edge - 1])
            } else {
                m.y[edge]
            };
            let x = stage
                .reconstruct(&t, a, Axis::Y, [2, j, 0], [2, down, 0], positive)
                .unwrap();
            close(x, 1. - 2. * y);
        }
        if a == Axis::Y {
            // A jump in widths above 2:1 activates the reflected-state
            // limit even for affine data. No new minimum is exported.
            let centre = 1. - 2. * m.y[2];
            let state = stage
                .reconstruct(&t, a, Axis::Y, [2, 2, 0], [2, 3, 0], true)
                .unwrap();
            close(state, centre - 2. * (m.y[2] - m.y[1]));
        }
    }
}

#[test]
fn additive_courant_limit_and_extrema_across_the_periodic_seam() {
    let (m, inlet, mut old) = fixture();
    old[0].fill(0.75);
    old[2].fill(0.5);
    let p = [2, 2, 0];
    let f = |p| m.grid.face_unchecked(Axis::Y, p);
    old[1][f([2, 2, m.nz - 1])] = -1.;
    old[1][f([2, 2, 1])] = 1.;
    let t = Transport {
        mesh: &m,
        inlet: inlet.tangents(),
        old: &old,
        dt: 0.125,
    };
    // This V volume exports 3/8 in X plus 4/8 in Z. The remaining
    // 1/8 supplies the reflected mass for all outgoing slopes together.
    let mut scale = vec![1.; old[1].len()];
    scale[f(p)] = t.limiter(Axis::Y, p).unwrap();
    close(scale[f(p)], 1. / 7.);
    let stage = Stage {
        field: &old[1],
        scale: &scale,
    };
    close(
        stage
            .reconstruct(&t, Axis::Y, Axis::Z, p, [2, 2, 1], true)
            .unwrap(),
        0.5 / 7.,
    );
    close(
        stage
            .reconstruct(&t, Axis::Y, Axis::Z, p, [2, 2, m.nz - 1], false)
            .unwrap(),
        -0.5 / 7.,
    );
    let unit = Transport { dt: 1. / 7., ..t };
    close(unit.limiter(Axis::Y, p).unwrap(), 0.);
    let excess = Transport { dt: 0.25, ..t };
    assert_eq!(
        excess.limiter(Axis::Y, p),
        Err(Error::Courant {
            actual: 1.75,
            limit: 1.
        })
    );
    old[1][f([2, 2, 1])] = -0.5;
    let t = Transport {
        mesh: &m,
        inlet: inlet.tangents(),
        old: &old,
        dt: 0.125,
    };
    let stage = Stage {
        field: &old[1],
        scale: &scale,
    };
    close(
        stage
            .reconstruct(&t, Axis::Y, Axis::Z, p, [2, 2, 1], true)
            .unwrap(),
        0.,
    );
}

#[test]
fn reversing_top_uses_stage_donors_and_the_original_half_volume_rates() {
    let (mut m, inlet, mut old) = fixture();
    m.top = Some(TopOpening {
        backflow: inlet.backflow,
        tangential: None,
    });
    let mut new = old.clone();
    let mut work = Limited::new(&m, 0, 1 << 20).unwrap().0;
    let dt = 0.125;
    let area = m.dx * m.dz * (m.nx * m.nz) as f64;
    for w in [0.5, -0.5] {
        for k in 0..m.nz {
            for i in 0..m.nx {
                old[1][m.grid.face_unchecked(Axis::Y, [i, m.ny, k])] = w;
            }
        }
        let r = work
            .advect(
                &m,
                inlet.tangents(),
                &old,
                (&mut new).into(),
                dt,
                &mut || false,
            )
            .unwrap();
        // At the top, outflow loses w² across the full face while
        // inflow returns half of it through the lower dual face.
        let start_change = if w > 0. { w * w } else { 0.5 * w * w };
        let stage = w - dt * start_change / (0.5 * m.h[m.ny - 1]);
        let mass = -dt * m.rho * area * w;
        close(r.top_impulse[1], mass * 0.5 * (w + stage));
        close(
            r.top_kinetic_transport_j,
            0.25 * mass * (w * w + stage * stage),
        );
        check_balance(&m, &old, &new, r);
    }
}

#[test]
fn half_open_lip_has_no_reconstructed_flux_through_solid() {
    let (mut m, inlet, mut old) = fixture();
    m.step = Some(Ledge { lip: 2, height: 2 });
    for a in Axis::ALL {
        let [nx, ny, nz] = m.grid.face_counts(a);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    let s = if m.blocked(a, p) {
                        f64::NAN
                    } else if a == Axis::Y && (j == 0 || j == m.ny) {
                        0.
                    } else {
                        -0.2 - 0.03 * i as f64 - 0.04 * j as f64 + 0.02 * (k % m.nz) as f64
                    };
                    old[a.index()][m.grid.face_unchecked(a, p)] = s;
                }
            }
        }
    }
    let mut new = old.clone();
    let mut work = Limited::new(&m, 0, 1 << 20).unwrap().0;
    let r = work
        .advect(
            &m,
            inlet.tangents(),
            &old,
            (&mut new).into(),
            0.01,
            &mut || false,
        )
        .unwrap();
    for (before, after) in old.iter_mut().zip(&new) {
        for (x, &y) in before.iter_mut().zip(after) {
            if x.is_nan() {
                assert_eq!(y, 0.);
                *x = 0.;
            }
        }
    }
    assert!(r.reconstruction_work_j > 0.);
    check_balance(&m, &old, &new, r);
}
