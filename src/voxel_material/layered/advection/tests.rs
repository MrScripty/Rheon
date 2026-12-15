use super::*;
use crate::{
    GridGeometry,
    voxel_material::{
        SstInflow,
        layered::{Inlet, TopOpening},
    },
};

mod ledge;

pub(super) fn fixture() -> (Mesh, Inlet, Velocity) {
    let mesh = Mesh {
        grid: GridGeometry::new([5, 4, 4], [0.25, 0.25, 0.125], [0.; 3]).unwrap(),
        h: vec![0.0625, 0.125, 0.3125, 0.5],
        y: vec![0., 0.0625, 0.1875, 0.5, 1.],
        nx: 5,
        ny: 4,
        nz: 4,
        dx: 0.25,
        dz: 0.125,
        nu: 0.01,
        rho: 1.75,
        free_lid: false,
        developed: false,
        top: None,
        step: None,
    };
    let backflow = SstInflow { k: 0., omega: 1. };
    let inlet = Inlet {
        v: vec![0.; (mesh.ny + 1) * mesh.nz],
        w: vec![0.; mesh.ny * mesh.nz],
        scalars: vec![backflow; mesh.ny * mesh.nz],
        backflow,
    };
    let old = Axis::ALL.map(|a| vec![0.; mesh.grid.face_len(a)]);
    (mesh, inlet, old)
}

pub(super) fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= 2e-14, "{actual} != {expected}");
}

// Integrate changes directly over primal cells. Half the cell mass
// belongs to each face, including fixed faces whose changes are zero.
pub(super) fn check_balance(m: &Mesh, old: &Velocity, new: &Velocity, r: AdvectionReport) {
    let mut momentum = [0.; 3];
    let mut energy = 0.;
    for k in 0..m.nz {
        for j in 0..m.ny {
            let mass = 0.5 * m.rho * m.dx * m.dz * (m.y[j + 1] - m.y[j]);
            for i in 0..m.nx {
                if m.solid([i, j, k]) {
                    continue;
                }
                for a in Axis::ALL {
                    let d = a.index();
                    for side in 0..2 {
                        let mut p = [i, j, k];
                        p[d] += side;
                        let f = m.grid.face_unchecked(a, p);
                        let before = old[d][f];
                        let after = new[d][f];
                        momentum[d] += mass * (after - before);
                        energy += 0.5 * mass * (after * after - before * before);
                    }
                }
            }
        }
    }
    for (change, exchange) in momentum.into_iter().zip(r.impulse) {
        close(change, exchange);
    }
    close(
        energy,
        r.kinetic_transport_j + r.divergence_work_j - r.donor_dissipation_j
            + r.reconstruction_work_j
            + r.explicit_increment_j
            - r.rk_mixing_loss_j,
    );
}

#[test]
fn uniform_flow_preserved_at_half_outlet_volume_limit() {
    let (m, mut inlet, mut old) = fixture();
    let mut new = old.clone();
    old[0].fill(0.75);
    old[2].fill(-0.25);
    inlet.w.fill(-0.25);
    // The outlet U volume exports 2U/dx + |W|/dz = 8 per second.
    let result = advect(
        &m,
        inlet.tangents(),
        &old,
        (&mut new).into(),
        0.125,
        &mut || false,
    )
    .unwrap();
    assert_eq!(
        result,
        AdvectionReport {
            courant: 1.,
            ..Default::default()
        }
    );
    assert_eq!(new, old);
    assert_eq!(
        advect(
            &m,
            inlet.tangents(),
            &old,
            (&mut new).into(),
            0.25,
            &mut || false
        ),
        Err(Error::Courant {
            actual: 2.,
            limit: 1.
        })
    );
    assert_eq!(
        advect(
            &m,
            inlet.tangents(),
            &old,
            (&mut new).into(),
            0.125,
            &mut || true
        ),
        Err(Error::Cancelled)
    );
}

#[test]
fn inlet_v_uses_both_physical_half_areas() {
    let (m, mut inlet, mut old) = fixture();
    let mut new = old.clone();
    let dt = 0.0625;
    for k in 0..m.nz {
        for i in 0..=m.nx {
            old[0][m.grid.face_unchecked(Axis::X, [i, 0, k])] = 0.5;
            old[0][m.grid.face_unchecked(Axis::X, [i, 1, k])] = 1.5;
        }
        inlet.v[1 + (m.ny + 1) * k] = 2.;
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
    // The upper half area is twice the lower half area.
    let average = (0.5 + 2. * 1.5) / 3.;
    let mass = m.rho * dt * 0.09375 * m.dz * (m.nz as f64) * average;
    close(r.impulse[1], mass * 2.);
    close(r.kinetic_transport_j, 0.5 * mass * 4.);
    close(r.donor_dissipation_j, r.kinetic_transport_j);
    for k in 0..m.nz {
        close(
            new[1][m.grid.face_unchecked(Axis::Y, [0, 1, k])],
            dt / m.dx * average * 2.,
        );
    }
    check_balance(&m, &old, &new, r);
}

#[test]
fn reversed_outlet_carries_normal_speed_and_no_tangential_momentum() {
    let (m, mut inlet, mut old) = fixture();
    let mut new = old.clone();
    let dt = 0.03125;
    old[0].fill(0.5);
    old[2].fill(1.);
    inlet.w.fill(1.);
    for k in 0..m.nz {
        // Route the lower layer's excess flux into its twice as tall neighbor.
        old[0][m.grid.face_unchecked(Axis::X, [m.nx, 0, k])] = -0.5;
        old[0][m.grid.face_unchecked(Axis::X, [m.nx, 1, k])] = 1.;
        old[1][m.grid.face_unchecked(Axis::Y, [m.nx - 1, 1, k])] = 0.25;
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
    let scale = m.rho * dt * m.dz * (m.nz as f64);
    close(r.divergence_work_j, 0.);
    close(r.impulse[0], scale * 0.125 * (0.5 * 0.5 - 1.));
    close(r.impulse[1], -scale * 0.25 * 0.5 * (0.125 - 0.5 * 0.0625));
    close(r.impulse[2], -scale * 0.5 * 0.0625);
    for k in 0..=m.nz {
        close(
            new[2][m.grid.face_unchecked(Axis::Z, [m.nx - 1, 0, k])],
            1. - dt * 0.5 / m.dx,
        );
    }
    check_balance(&m, &old, &new, r);
}

#[test]
fn spanwise_transport_wraps_and_preserves_the_frozen_inlet() {
    let (m, mut inlet, mut old) = fixture();
    let mut new = old.clone();
    let dt = 0.03125;
    old[2].fill(1.);
    inlet.w.fill(1.);
    let speeds = [0.25, 1., 0.75, 0.5];
    for (plane, speed) in old[0].chunks_mut((m.nx + 1) * m.ny).zip(speeds) {
        plane.fill(speed);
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
    for k in 0..m.nz {
        let incoming = speeds[(k + m.nz - 1) % m.nz];
        for i in 0..=m.nx {
            let change = if i == 0 {
                0.
            } else {
                dt / m.dz * (incoming - speeds[k])
            };
            close(
                new[0][m.grid.face_unchecked(Axis::X, [i, 0, k])],
                speeds[k] + change,
            );
        }
    }
    assert_eq!(r.impulse, [0.; 3]);
    assert!(r.donor_dissipation_j > r.explicit_increment_j);
    check_balance(&m, &old, &new, r);
}

#[test]
fn divergence_work_and_constraint_exchange_close_before_projection() {
    let (m, inlet, mut old) = fixture();
    let mut new = old.clone();
    let dt = 0.03125;
    for (j, row) in old[1].chunks_exact_mut(m.nx).enumerate() {
        row.fill([0., -0.5, 0.75, 0.25, 0.][j % (m.ny + 1)]);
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
    let scale = m.rho * dt * m.dx * m.dz * (m.nx * m.nz) as f64;
    // At the two links to prescribed V the outward speeds are 1/4 and
    // 1/8. Across the three free rows the net speeds are 3/8, 3/8, −3/8.
    close(r.impulse[1], scale * (0.25 * 0.5 - 0.125 * 0.25));
    assert_eq!(r.top_impulse, [0.; 3]);
    assert_eq!(r.top_kinetic_transport_j, 0.);
    close(
        r.divergence_work_j,
        -0.5 * scale * 0.375 * (0.25 + 0.5625 - 0.0625),
    );
    check_balance(&m, &old, &new, r);
}

#[test]
fn inlet_trace_advects_the_open_top_v_half_cell() {
    let (mut m, mut inlet, mut old) = fixture();
    m.top = Some(TopOpening {
        backflow: inlet.backflow,
        tangential: None,
    });
    let mut new = old.clone();
    old[0].fill(0.75);
    let dt = 0.03125;
    let profile = [0.5, 1., -0.5, -0.25];
    for (k, v) in profile.into_iter().enumerate() {
        inlet.v[m.ny + (m.ny + 1) * k] = v;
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
    // Each entering V sample owns only the top half of the last layer.
    let mass = m.rho * dt * 0.75 * m.dz * 0.5 * m.h[m.ny - 1];
    close(r.impulse[1], mass * 0.75);
    close(r.kinetic_transport_j, 0.5 * mass * 1.5625);
    close(r.donor_dissipation_j, r.kinetic_transport_j);
    assert_eq!(r.top_impulse, [0.; 3]);
    assert_eq!(r.top_kinetic_transport_j, 0.);
    for (k, v) in profile.into_iter().enumerate() {
        close(
            new[1][m.grid.face_unchecked(Axis::Y, [0, m.ny, k])],
            dt * 0.75 * v / m.dx,
        );
    }
    check_balance(&m, &old, &new, r);
}

#[test]
fn mixed_top_donors_match_the_half_outlet_and_periodic_seam() {
    let (mut m, mut inlet, mut old) = fixture();
    m.top = Some(TopOpening {
        backflow: inlet.backflow,
        tangential: Some([2., -1.]),
    });
    let mut new = old.clone();
    let dt = 0.03125;
    old[0].fill(0.5);
    old[2].fill(0.25);
    inlet.w.fill(0.25);
    let normal = [-0.5, 0.25, 1., -0.25];
    for (k, v) in normal.into_iter().enumerate() {
        inlet.v[m.ny + (m.ny + 1) * k] = v;
        for i in 0..m.nx {
            old[1][m.grid.face_unchecked(Axis::Y, [i, m.ny, k])] = v;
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
    // X transport cancels exactly. Across the four span panels the U
    // donor sees 3/4 incoming and 5/4 outgoing. The W donor sees 1/2
    // incoming and 1 outgoing after staggering. U excludes half of the
    // first X panel because the inlet is prescribed.
    let scale = m.rho * dt * m.dx * m.dz;
    let nx = m.nx as f64;
    let x = nx - 0.5;
    close(r.top_impulse[0], scale * x * (0.75 * 2. - 1.25 * 0.5));
    close(r.top_impulse[1], -scale * nx * 1.375);
    close(r.top_impulse[2], scale * nx * (-0.5 - 0.25));
    let twice_energy = x * (0.75 * 4. - 1.25 * 0.25) - nx * 0.875 + nx * (0.5 - 0.0625);
    close(r.top_kinetic_transport_j, 0.5 * scale * twice_energy);
    assert_eq!(r.impulse, r.top_impulse);
    close(r.kinetic_transport_j, r.top_kinetic_transport_j);

    let j = m.ny - 1;
    let h = m.h[j];
    let w_rate = [-0.375, -0.125, 0.625, 0.375];
    for (k, v) in normal.into_iter().enumerate() {
        let u_donor = if v < 0. { 2. } else { 0.5 };
        let w_donor = if w_rate[k] < 0. { -1. } else { 0.25 };
        let prev = normal[(k + m.nz - 1) % m.nz];
        let net_y = v * v * if v < 0. { 0.5 } else { 1. };
        for i in [0, m.nx - 1] {
            let fid = |a, j| m.grid.face_unchecked(a, [i, j, k]);
            close(
                new[1][fid(Axis::Y, m.ny)],
                v + dt * 0.25 * (prev - v) / m.dz - 2. * dt * net_y / h,
            );
            close(new[2][fid(Axis::Z, j)], 0.25 - dt * w_rate[k] * w_donor / h);
        }
        close(
            new[0][m.grid.face_unchecked(Axis::X, [m.nx, j, k])],
            0.5 - dt * v * u_donor / h,
        );
    }
    assert_eq!(new[2][..m.nx * m.ny], new[2][m.nx * m.ny * m.nz..]);
    check_balance(&m, &old, &new, r);
}

#[test]
fn open_top_extrapolates_on_both_reversed_pressure_sections() {
    let (mut m, mut inlet, mut old) = fixture();
    m.top = Some(TopOpening {
        backflow: inlet.backflow,
        tangential: None,
    });
    let mut new = old.clone();
    let dt = 0.03125;
    old[0].fill(0.5);
    old[2].fill(0.25);
    inlet.w.fill(0.25);
    for k in 0..m.nz {
        inlet.v[m.ny + (m.ny + 1) * k] = -0.5;
        for i in 0..m.nx {
            old[1][m.grid.face_unchecked(Axis::Y, [i, m.ny, k])] = -0.5;
        }
        for j in 0..m.ny {
            old[0][m.grid.face_unchecked(Axis::X, [m.nx, j, k])] = -0.5;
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
    let scale = m.rho * dt * m.nz as f64 * m.dz;
    let nx = m.nx as f64;
    // All free interior U faces carry +1/2, but the outlet half-panel
    // carries −1/2. Each top donor sees an inward normal speed of 1/2.
    close(r.top_impulse[0], scale * m.dx * 0.25 * (nx - 1.5));
    close(r.top_impulse[1], -scale * m.dx * 0.25 * nx);
    close(r.top_impulse[2], scale * m.dx * 0.125 * nx);
    let h = m.h[m.ny - 1];
    // Both X openings import the same V and W. Only the top half layer
    // has a nonzero V, whereas W occupies the full depth.
    close(r.impulse[1] - r.top_impulse[1], -scale * 0.25 * h);
    close(r.impulse[2] - r.top_impulse[2], scale * 0.25 * m.y[m.ny]);
    let w = m.grid.face_unchecked(Axis::Z, [m.nx - 1, m.ny - 1, 0]);
    close(new[2][w], 0.25 * (1. + dt / m.dx + 0.5 * dt / h));
    check_balance(&m, &old, &new, r);
}
