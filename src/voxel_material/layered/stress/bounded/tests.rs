use super::{Edge, Error, Line, Mesh, N};
use crate::GridGeometry;
use crate::voxel_material::layered::Ledge;

#[test]
fn graded_line_recovers_mixed_tractions_when_full_newton_steps_cycle() -> Result<(), Error> {
    // Five fluid layers above a ledge. With dt = 1/2, both no-slip walls
    // add 2ν/h to the local mass coefficient h/dt.
    let m = Mesh {
        grid: GridGeometry::new([4, 6, 1], [1.; 3], [0.; 3]).unwrap(),
        y: vec![0., 1. / 32., 1. / 16., 1. / 8., 1. / 4., 1. / 2., 1.],
        h: vec![1. / 32., 1. / 32., 1. / 16., 1. / 8., 1. / 4., 1. / 2.],
        nx: 4,
        ny: 6,
        nz: 1,
        dx: 1.,
        dz: 1.,
        nu: 1. / 256.,
        rho: 1.,
        free_lid: false,
        developed: false,
        step: Some(Ledge { lip: 2, height: 1 }),
        top: None,
    };
    let lo = m.floor(1);
    let mut line = Line {
        diag: [0.; N],
        rhs: [0.; N],
        out: [0.; N],
        link: [0.; N],
        tmp: [0.; N],
        edge: [Edge::default(); N],
    };
    line.out[0] = 42.;
    let diag = [5. / 16., 1. / 8., 1. / 4., 1. / 2., 65. / 64.];
    let target = [1., 1., 7., -11., -11.].map(|v| v / 8.);
    let spacing = [3., 6., 12., 24.].map(|v| v / 64.);
    let eddy = [0.125, 0.25, 0.25, 0.125];
    let cross = [0.25, -0.125, -0.25, 0.5];
    let correction = [1., -2., 1., 1.].map(|v| v / 64.);
    let bound = [0.0625, 0.125, 0.125, 0.0625];

    // The target strains are [1/4, 63/8, -49/4, 1/2]. Modeled tractions
    // after limiting are [3, 8, -8, 4]/64. Add νs exactly, with wall
    // losses already on the diagonal. No solver branches enter this RHS.
    let traction = [0., 98., 319., -354., 132., 0.].map(|v| v / 2048.);
    let source: [f64; 5] =
        std::array::from_fn(|i| diag[i] * target[i] + traction[i] - traction[i + 1]);
    line.diag[lo..m.ny].copy_from_slice(&diag);
    line.rhs[lo..m.ny].copy_from_slice(&source);
    for i in 0..4 {
        let j = lo + i;
        let mu = m.nu + eddy[i];
        line.edge[j] = Edge {
            mu,
            cross: cross[i],
            correction: correction[i],
            bound: bound[i],
            ..Edge::default()
        };
        line.link[j] = mu / spacing[i];
        let offset = mu * cross[i] + correction[i];
        line.rhs[j] += offset;
        line.rhs[j + 1] -= offset;
    }
    line.solve(lo, m.ny)?;
    let raw = |u: &[f64], i: usize| {
        let strain = (u[i + 1] - u[i]) / spacing[i] + cross[i];
        (strain, eddy[i] * strain + correction[i])
    };
    // The initial solution gives (-, free, -, -). Undamped iterations
    // alternate (+, +, -, +) and (-, +, -, +) on this column.
    let initial = &line.out[lo..m.ny];
    assert!(raw(initial, 0).1 < -bound[0]);
    assert!(raw(initial, 1).1.abs() < bound[1]);
    assert!(raw(initial, 2).1 < -bound[2]);
    assert!(raw(initial, 3).1 < -bound[3]);
    line.limit_shear(&m, lo)?;
    assert_eq!(line.out[0], 42.);
    let u = &line.out[lo..m.ny];
    let mut flux = [0.; 6];
    for i in 0..4 {
        let (strain, stress) = raw(u, i);
        flux[i + 1] = m.nu * strain + stress.clamp(-bound[i], bound[i]);
    }
    for i in 0..5 {
        let residual = diag[i] * u[i] + flux[i] - flux[i + 1] - source[i];
        assert!(residual.abs() < 2e-14, "layer {i} residual {residual:e}");
        assert!((u[i] - target[i]).abs() < 2e-14, "layer {i} U = {}", u[i]);
    }
    Ok(())
}
