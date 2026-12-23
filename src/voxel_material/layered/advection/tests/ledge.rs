use super::*;
use crate::voxel_material::layered::Ledge;

const STEP: Ledge = Ledge { lip: 2, height: 2 };

#[test]
fn dry_inlet_and_solid_storage_cannot_advect_or_survive_scratch_reuse() {
    let (mut m, mut inlet, mut expected) = fixture();
    m.step = Some(STEP);
    let mut old = expected.clone();
    let mut new = expected.clone();
    for a in Axis::ALL {
        let d = a.index();
        new[d].fill(f64::NAN);
        let [nx, ny, nz] = m.grid.face_counts(a);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let f = m.grid.face_unchecked(a, [i, j, k]);
                    let blocked = match a {
                        Axis::X => i <= STEP.lip && j < STEP.height,
                        Axis::Y => i < STEP.lip && j <= STEP.height,
                        Axis::Z => i < STEP.lip && j < STEP.height,
                    };
                    if blocked {
                        old[d][f] = f64::NAN;
                    } else {
                        let speed = match a {
                            Axis::X if j >= STEP.height => 0.5,
                            Axis::Z => 0.25,
                            _ => 0.,
                        };
                        expected[d][f] = speed;
                        old[d][f] = speed;
                    }
                }
            }
        }
    }
    for span in inlet.w.chunks_exact_mut(m.ny) {
        span[STEP.height..].fill(0.25);
    }
    let r = advect(
        &m,
        inlet.tangents(),
        &old,
        (&mut new).into(),
        0.03125,
        &mut || false,
    )
    .unwrap();
    assert_eq!(new, expected);
    assert_eq!(r.impulse, [0.; 3]);
    assert_eq!(r.kinetic_transport_j, 0.);
    assert_eq!(r.donor_dissipation_j, 0.);
}

#[test]
fn both_exposed_lip_links_transfer_to_constrained_half_cells() {
    let (mut m, inlet, mut old) = fixture();
    m.step = Some(STEP);
    let mut new = old.clone();
    let dt = 0.03125;
    let (u, v) = (-0.75, -0.5);
    let point = |k| [STEP.lip, STEP.height, k];
    for k in 0..m.nz {
        old[0][m.grid.face_unchecked(Axis::X, point(k))] = u;
        old[1][m.grid.face_unchecked(Axis::Y, point(k))] = v;
    }
    let r = advect(
        &m,
        inlet.tangents(),
        &old,
        (&mut new).into(),
        dt,
        &mut || false,
    )
    .unwrap();
    // Only these two links export momentum from the free masses. U goes
    // down toward the riser, V left toward the plateau. The wet exposure
    // of the V link uses the layer above the lip, not the dual height.
    let h = m.h[STEP.height];
    let scale = m.rho * dt * m.dz * m.nz as f64;
    let x = 0.5 * scale * m.dx * v * u;
    let y = 0.5 * scale * h * u * v;
    close(r.impulse[0], x);
    close(r.impulse[1], y);
    close(r.kinetic_transport_j, 0.5 * (x * u + y * v));
    check_balance(&m, &old, &new, r);
}

#[test]
fn turning_flow_balances_each_free_mass_and_preserves_spanwise_speed() {
    let (mut m, mut inlet, mut old) = fixture();
    m.step = Some(STEP);
    let mut new = old.clone();
    let dt = 0.03125;
    let j = STEP.height;
    // Across the first cell past the step, 5/64 m²/s descends from a
    // 5/16 m layer to a 1/8 m layer. The inlet and outlet rates agree.
    for k in 0..m.nz {
        for i in 0..=m.nx {
            let above = if i <= STEP.lip { 0.75 } else { 0.5 };
            old[0][m.grid.face_unchecked(Axis::X, [i, j, k])] = above;
            if i > STEP.lip {
                old[0][m.grid.face_unchecked(Axis::X, [i, j - 1, k])] = 0.625;
            }
        }
        old[1][m.grid.face_unchecked(Axis::Y, [STEP.lip, j, k])] = -0.3125;
        for i in 0..m.nx {
            for y in m.floor(i)..m.ny {
                old[2][m.grid.face_unchecked(Axis::Z, [i, y, k])] = 0.25;
            }
        }
        inlet.w[k * m.ny + j..(k + 1) * m.ny].fill(0.25);
    }
    m.restore_span(&mut old);
    let transport = Transport {
        mesh: &m,
        inlet: inlet.tangents(),
        old: &old,
        dt,
    };
    for a in Axis::ALL {
        let [nx, ny, _] = m.grid.face_counts(a);
        for k in 0..m.nz {
            for y in 0..ny {
                for i in 0..nx {
                    let p = [i, y, k];
                    if transport.fixed(a, p) {
                        continue;
                    }
                    let mut net = 0.;
                    for b in Axis::ALL {
                        let rate =
                            |high| transport.rate(a, p, b, high, transport.neighbor(a, p, b, high));
                        net += rate(true) - rate(false);
                    }
                    assert_eq!(net, 0., "{a:?} mass at {p:?}");
                }
            }
        }
    }
    let r = advect(
        &m,
        inlet.tangents(),
        &old,
        (&mut new).into(),
        dt,
        &mut || false,
    )
    .unwrap();
    let scale = m.rho * dt * m.dz * m.nz as f64;
    let inlet = m.h[j] * 0.75 * 0.75;
    let outlet = m.h[j] * 0.5 * 0.5 + m.h[j - 1] * 0.625 * 0.625;
    let constraint = 0.5 * m.dx * 0.3125 * 0.75;
    close(r.impulse[0], scale * (inlet - outlet - constraint));
    assert_eq!(new[2], old[2]);
    assert_eq!(r.divergence_work_j, 0.);
    check_balance(&m, &old, &new, r);
}
