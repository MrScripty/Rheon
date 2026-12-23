//! LeVeque deformation with the sphere and time law from Cifani §2.4.3
//! <https://ris.utwente.nl/ws/portalfiles/portal/16818240/PCifani_phd_thesis.pdf#page=40>.
//! Prescribed fluxes isolate interface transport from projection, momentum and
//! buoyancy. We use coarser grids and bound the sum of outgoing Courant numbers.
use super::super::{MomentumTransport, PhaseScheme, TransportTarget, TransportWorkspace, faces};
use super::{Axis, State, WallPlanes, coordinate};
use crate::{GridGeometry, voxel_material::MaterialPair};
use std::f64::consts::PI;

const RADIUS: f64 = 0.15;
const CENTER: f64 = 0.35;
const LIMIT: usize = 128 << 20;

// Integrate vertical chords at the midpoints of an independent 32×32
// quadrature in each horizontal cell. Use the same cell averages as the
// exact return target, so initialization error does not count as transport.
fn sphere([x, y, z]: [f64; 3], h: f64) -> f64 {
    let r = ((x - CENTER).powi(2) + (y - CENTER).powi(2) + (z - CENTER).powi(2)).sqrt();
    if (r - RADIUS).abs() >= 0.5 * 3_f64.sqrt() * h {
        return f64::from(r < RADIUS);
    }
    let mut depth = 0.;
    let offset = |i| h * ((f64::from(i) + 0.5) / 32. - 0.5) - CENTER;
    let lo = z - CENTER - 0.5 * h;
    for i in 0..32 {
        for j in 0..32 {
            let dz = (RADIUS.powi(2) - (x + offset(i)).powi(2) - (y + offset(j)).powi(2))
                .max(0.)
                .sqrt();
            depth += (dz.min(lo + h) - (-dz).max(lo)).max(0.);
        }
    }
    (depth / (1024. * h)).min(1.)
}

fn reverse_sphere(n: usize, scheme: PhaseScheme) -> f64 {
    let h = 1. / n as f64;
    let grid = GridGeometry::new([n as u64; 3], [h; 3], [0.; 3]).unwrap();
    let initial: Vec<_> = (0..grid.cell_len())
        .map(|id| sphere(grid.cell_position(coordinate(&grid, id)).unwrap(), h))
        .collect();
    let volume = initial.iter().sum::<f64>() * grid.cell_volume();
    assert!((volume - 4. * PI * RADIUS.powi(3) / 3.).abs() < 1e-5);
    let mut state = State::new(grid.clone(), MaterialPair::water_air(), &initial, LIMIT).unwrap();
    let mut work =
        TransportWorkspace::new(&grid, LIMIT, None, MomentumTransport::DonorCell).unwrap();
    work.phase_scheme = scheme;
    if scheme == PhaseScheme::Plic {
        work.wall_planes = WallPlanes::new(&state, 0, LIMIT).unwrap();
    }

    // The area average of sin(2πx) is Δsin²(πx)/(πh). Using the same edge
    // samples for all components gives discrete divergence proportional to
    // (2 − 1 − 1). Both exterior normal velocities are exactly zero.
    let edge: Vec<_> = (0..n)
        .map(|i| (PI * h * i as f64).sin().powi(2))
        .chain([0.])
        .collect();
    let mean = |i: usize| (edge[i + 1] - edge[i]) / (PI * h);
    for id in 0..grid.cell_len() {
        let p = coordinate(&grid, id);
        for axis in Axis::ALL {
            let d = axis.index();
            let v = [2., -1., -1.][d] * edge[p[d]] * mean(p[(d + 1) % 3]) * mean(p[(d + 2) % 3]);
            state.velocity[d][grid.face_unchecked(axis, p)] = v;
        }
    }

    // Integrating cos(πt/T) exactly gives an autonomous flow for T/π
    // followed by its inverse. Use equal increments in this flow time.
    let half = 5 * n;
    let dt = 3. / (PI * half as f64);
    let mut next = vec![0.; grid.cell_len()];
    let mut velocity = faces(&grid).unwrap();
    let mut max_drift = 0_f64;
    let mut max_c = 0_f64;
    let mut error = [0.; 2];
    for (leg, distance) in error.iter_mut().enumerate() {
        if leg == 1 {
            for v in state.velocity.iter_mut().flatten() {
                *v = -*v;
            }
        }
        for _ in 0..half {
            let target = TransportTarget {
                fraction: &mut next,
                velocity: &mut velocity,
                #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                gpu: None,
            };
            let report = work
                .prepare(&state, dt, 1e-9, target, || false)
                .unwrap()
                .report;
            max_c = max_c.max(report.volume_courant);
            max_drift = max_drift.max((report.phase_volumes[0] - volume).abs());
            work.wall_planes.commit();
            std::mem::swap(&mut state.liquid_fraction, &mut next);
        }
        *distance = initial
            .iter()
            .zip(state.liquid_fraction())
            .map(|(a, b)| (a - b).abs())
            .sum::<f64>()
            * grid.cell_volume();
    }
    let [stretch, returned] = error.map(|e| e / volume);
    eprintln!(
        "n={n} scheme={scheme:?} C={max_c} drift={max_drift:e} stretch={stretch} L1={} relative={returned}",
        error[1]
    );
    assert!(max_c <= 0.5 && max_drift < 1e-12);
    assert!(stretch > 1.);
    returned
}

#[test]
#[ignore = "3D sphere deformation, run with --release --ignored"]
fn reversing_deformation_reduces_shape_error_under_refinement() {
    let coarse = reverse_sphere(16, PhaseScheme::Plic);
    let fine = reverse_sphere(32, PhaseScheme::Plic);
    let donor = reverse_sphere(32, PhaseScheme::Donor);
    assert!(fine < coarse && fine < donor);
}
