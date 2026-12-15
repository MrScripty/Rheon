//! Three-axis tests with a constant stress, including edges and corners.
use super::{super::validation::bracket, Axis, RefinedCutCells, State};
use crate::voxel_material::{MomentumTransport, PressureBackend};

fn points([nx, ny, nz]: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..nz).flat_map(move |k| (0..ny).flat_map(move |j| (0..nx).map(move |i| [i, j, k])))
}

fn exact(state: &State, a: Axis, p: [usize; 3], gradient: [[f64; 3]; 3]) -> f64 {
    let x = state.geometry().face_position(a, p).unwrap();
    let d = a.index();
    let g = gradient[d];
    0.125 + g[0] * x[0] + g[1] * x[1] + g[2] * x[2]
}

fn check(gradient: [[f64; 3]; 3], backend: PressureBackend) {
    let (parent, _) = bracket(24, backend, MomentumTransport::Centered);
    let mut flow = RefinedCutCells::new(parent, 2, 1 << 30).unwrap();
    let block = flow.block();
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    for state in [&mut flow.parent.candidate, &mut flow.child.candidate] {
        for axis in Axis::ALL {
            for p in points(state.grid.face_counts(axis)) {
                let i = state.grid.face_unchecked(axis, p);
                state.velocity[axis.index()][i] = exact(state, axis, p, gradient);
            }
            state
                .periodic
                .copy_seam(&state.grid, axis, &mut state.velocity[axis.index()]);
        }
    }
    let (_, _, report) = RefinedCutCells::diffuse_pair(
        &mut flow.parent,
        &mut flow.child,
        block,
        Default::default(),
        0.001,
        &mut |_| false,
    )
    .unwrap();
    // The block lies several stencil widths from the exterior periodic
    // discontinuity. Check only the fluid layers away from the cut wall.
    let mut largest = 0_f64;
    for (s, low, high, inner) in [
        (&flow.parent.candidate, block.lower(), block.upper(), false),
        (&flow.child.candidate, [0; 3], block.fine_counts(), true),
    ] {
        for axis in Axis::ALL {
            let a = axis.index();
            let mut found = 0;
            for p in points(s.grid.face_counts(axis)) {
                let near = if inner {
                    (0..3).any(|d| {
                        p[d] <= usize::from(a == d) || p[d] + 1 >= high[d] + usize::from(a == d)
                    })
                } else {
                    (0..3).all(|d| p[d] + 1 >= low[d] && p[d] <= high[d] + usize::from(a == d))
                        && (0..3).any(|d| p[d] < low[d] + usize::from(a == d) || p[d] >= high[d])
                };
                if near {
                    let u = s.velocity(axis)[s.grid.face_unchecked(axis, p)];
                    let diff = (u - exact(s, axis, p, gradient)).abs();
                    assert!(diff < 1e-13, "{inner} {axis:?} {p:?} changed by {diff}");
                    largest = largest.max(diff);
                    found += 1;
                }
            }
            assert!(found > 100);
        }
    }
    // For each strain pair, the flat dual strips occupy a 3H/4
    // border around the rectangular interface. Count crossings once.
    let mut power = 0.;
    let h = 1. / 24.;
    let width = block.fine_counts().map(|n| n as f64 * h * 0.5);
    for (a, b, c) in [(0, 1, 2), (0, 2, 1), (1, 2, 0)] {
        let area = 2. * 0.75 * h * (width[a] + width[b]) + 0.75 * h * h;
        power += 0.001 * width[c] * area * (gradient[a][b] + gradient[b][a]).powi(2);
    }
    eprintln!(
        "affine {backend:?} peak change={largest:e}, interface dissipation={} vs {power}",
        report.shear_dissipation_w
    );
    assert!((report.shear_dissipation_w - power).abs() < 1e-14);
}

const STRAIN: [[f64; 3]; 3] = [
    [0.5, 0.25, -0.125],
    [0.75, -0.375, 0.375],
    [0.375, 0.125, -0.125],
];
const SPIN: [[f64; 3]; 3] = [[0., -0.375, 0.25], [0.375, 0., -0.5], [-0.25, 0.5, 0.]];

#[test]
fn constant_stress_and_rigid_rotation_at_all_block_edges() {
    for g in [STRAIN, SPIN] {
        check(g, PressureBackend::Multigrid);
    }
}

#[test]
#[ignore = "requires CUDA and a device"]
fn constant_stress_at_all_block_edges_on_cuda() {
    check(STRAIN, PressureBackend::CudaMultigrid);
}
