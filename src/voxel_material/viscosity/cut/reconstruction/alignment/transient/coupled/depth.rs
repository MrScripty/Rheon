//! Compare matching geometry, timestep, parent forcing and split count.
//! The baseline refines three parents. A fixed depth can cut the first one.
use super::*;

// Exact integral of G(x) across one tangential interval. The polynomial
// and all its derivatives used here vanish outside the plate footprint.
fn window_integral(center: f64, width: f64) -> f64 {
    let primitive = |x: f64| {
        let r = ((x - 0.5) / HALF).clamp(-1., 1.);
        HALF * (r - 4. * r.powi(3) / 3. + 6. * r.powi(5) / 5. - 4. * r.powi(7) / 7.
            + r.powi(9) / 9.)
    };
    primitive(center + 0.5 * width) - primitive(center - 0.5 * width)
}

// The exact tangential field has only an X component and is supported
// over the planar top. Integrate U F'(s) G(x) G(z) on the wet part of
// each X dual box. At a side edge the wet volume also includes fluid
// outside the plate footprint, where u=0. Keep the pointwise source
// and normal velocity unchanged, with flat initial sublayer profiles.
pub(super) fn wet_average(state: &mut VoxelMaterialState, faces: &mut [Face]) {
    let g = &state.grid;
    let [nx, ny, _] = g.face_counts(Axis::X);
    let [dx, dy, dz] = g.spacing();
    let primitive = |y: f64| {
        let s = ((y - TOP) / HEIGHT).clamp(0., 1.);
        HEIGHT * s.powi(2) * (1. - s).powi(4)
    };
    let mut total = 0.;
    let mut change = 0.;
    let mut first = 0.;
    for f in faces {
        let k = f.index;
        let [x, y, z] = g
            .face_position(Axis::X, [k % nx, k / nx % ny, k / (nx * ny)])
            .unwrap();
        let integral = SPEED
            * window_integral(x, dx)
            * window_integral(z, dz)
            * (primitive(y + 0.5 * dy) - primitive(y - 0.5 * dy));
        let u = integral / (f.mass / RHO);
        total += f.mass * u;
        if k / nx % ny == ny / 2 {
            first += f.mass * u;
        }
        change += f.mass * (u - f.initial).abs();
        f.initial = u;
        state.velocity[0][k] = u;
    }
    // Integrate each horizontal window independently over its support.
    // F(1) = F(0) = 0, so the total initial X momentum must vanish.
    let y = g.cell_position([0, ny / 2, 0]).unwrap()[1] + 0.5 * dy;
    let exact = RHO * SPEED * (HALF * 256. / 315.).powi(2) * primitive(y);
    assert!(exact > 0. && (first - exact).abs() < 1e-14);
    assert!(total.abs() < 1e-14 && change > 1e-7);
    state.periodic.copy_seam(g, Axis::X, &mut state.velocity[0]);
}

const DEPTHS: [Option<f64>; 4] = [None, Some(1. / 256.), Some(1. / 128.), Some(1. / 64.)];

fn compare(n: usize, wet: f64, steps: usize) {
    let mut full_impulse = 0.;
    for depth in DEPTHS {
        let ramp = startup_at(n, wet, 32, steps, true, depth);
        let impulse = startup_at(n, wet, 32, 4 * steps, false, depth);
        let point = compact_at(n, wet, steps, depth, false);
        let average = compact_at(n, wet, steps, depth, true);
        // Regression envelopes for the experiments, including the deliberately
        // short strip. The old three-parent controls keep their original limits.
        assert!(ramp[0].abs() < 0.05 && ramp[1].abs() < 0.12);
        assert!(ramp[2].abs() < 0.27 && ramp[3].abs() < 0.16);
        assert!(impulse[0].abs() < 0.24 && impulse[2].abs() < 0.14);
        if depth.is_none() {
            full_impulse = impulse[0];
        } else if n == 32 && depth == Some(1. / 128.) {
            // Recover the known transition effect when the partition
            // ends inside the first wet volume of this coarse grid.
            assert!(full_impulse - impulse[0] > 0.06);
        }
        assert!((point.0 - average.0).abs() > 1e-7);
        // The source and wall operator are linear and identical in both
        // runs. Only the profiles just before the final kick differ.
        assert!(((point.2 - point.3) - (average.2 - average.3)).abs() < 1e-11);
        for (load, velocity, endpoint, pre) in [point, average] {
            assert!(load.abs() < 0.3 && velocity < 0.04);
            assert!((-0.2..1.4).contains(&endpoint));
            // For the shallowest wet fraction the first point sample is
            // below the plane, so the refined contacts get no source.
            if wet < 0.5 {
                assert!((endpoint - pre).abs() < 0.1);
            } else {
                assert!(endpoint - pre > 0.4);
            }
        }
    }
}

#[test]
fn finite_plate_depth_inside_first_cell() {
    compare(32, 0.88, 8);
}

#[test]
#[ignore = "3D plate study with three fixed depths and two initial velocity representations"]
fn finite_plate_depth_sweep() {
    // One independent fixture per resolution and alignment. Each line
    // identifies the case, so no particular output order is required.
    eprintln!(
        "COUPLED case,n,wet,split,steps,start_pa_s,hold_pa_s,end_pa,start_rel,hold_rel,end_rel,loss_j,damping_j,work_error_j,depth_m_or_zero,ramp_end_pa,ramp_end_rel,momentum_error_ns,force_impulse_ns"
    );
    eprintln!(
        "COMPACT n,wet,steps,impulse_rel,velocity_l2_rel,depth_m_or_zero,wet_average,end_rel,impulse_ns,end_n,momentum_error_ns,work_error_j,loss_j,damping_j,pre_kick_rel,pre_kick_n"
    );
    std::thread::scope(|scope| {
        for n in [64, 96, 128] {
            for wet in [0.16, 0.88, 1.] {
                scope.spawn(move || compare(n, wet, 24));
            }
        }
    });
}
