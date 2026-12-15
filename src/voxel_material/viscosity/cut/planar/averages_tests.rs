//! A single interior panel of a translated plate isolates the wall rule
//! from advection, pressure, bulk viscosity and the plate edges.
use super::super::{
    MaterialViscosityWorkspace, endpoint_shear, reconstruction::alignment::empty_plate,
};
use super::{Axis, CutCellGeometry, CutWallStencil, State, coordinate};
use crate::{
    GridGeometry,
    solid_mask::OccupiedSolid,
    voxel_material::{MaterialPair, MaterialProperties, viscosity::Region},
};

const LIMIT: usize = 8 << 20;
const MU: f64 = 0.02;
const H: [f64; 3] = [1. / 16., 1. / 32., 1. / 16.];
const CENTRE: [usize; 3] = [8, 12, 8];

fn plate(offset: f64) -> State {
    let aligned = empty_plate(16, 0.);
    let mesh = aligned.cut_cell_geometry().unwrap().source_mesh();
    let grid = GridGeometry::new([16, 32, 16], H, H.map(|h| -offset * h)).unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, mesh, LIMIT).unwrap();
    let fluid = MaterialProperties::new(2., MU).unwrap();
    let mut state = State::new_with_solid(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap();
    state.planar_wall_traction = true;
    state.averaged_wall_traction = true;
    state
}

fn near(got: f64, expected: f64) {
    assert!((got - expected).abs() < 2e-13, "{got:e} vs {expected:e}");
}

fn check_panel(state: &mut State, normal: usize, sign: f64, wet: f64, curved: bool) {
    let cut = state.cut_cell_geometry().unwrap().clone();
    let grid = cut.geometry();
    let (lo, hi) = cut.source_mesh().bounds();
    let plane = if sign > 0. { hi[normal] } else { lo[normal] };
    let h = H[normal];
    let mut slopes = [-3., 2., -1.];
    slopes[normal] = 0.;
    for (d, axis) in Axis::ALL.into_iter().enumerate() {
        state.velocity[d].fill(0.);
        if d == normal {
            continue;
        }
        let curvature = if curved { [7., -5., 9.][d] } else { 0. };
        for j in 0..grid.counts()[normal] {
            let mut p = CENTRE;
            p[normal] = j;
            let s = sign * (grid.cell_position(p).unwrap()[normal] - plane);
            let a = (s - h / 2.).max(0.);
            let b = (s + h / 2.).max(0.);
            if b == 0. {
                continue;
            }
            // Average A*s+B*s² over the actual wet interval [a,b].
            // The nominal centre can be inside the solid.
            let speed = slopes[d] * (a + b) / 2. + curvature * (a * a + a * b + b * b) / 3.;
            for side in 0..2 {
                p[d] = CENTRE[d] + side;
                assert!(state.face_active(axis, p));
                state.velocity[d][grid.face_unchecked(axis, p)] = speed;
            }
        }
    }

    let distance = h * (0.5 + wet * (1. - wet) / 2.);
    let mut work = MaterialViscosityWorkspace::new(grid, LIMIT).unwrap();
    let mut area = 0.;
    for wall in cut.walls() {
        let mut p = coordinate(grid, wall.cell);
        p[normal] = CENTRE[normal];
        if p != CENTRE || sign * wall.area_vector_m2[normal] <= 0. {
            continue;
        }
        area += sign * wall.area_vector_m2[normal];
        let (shear, sample) = endpoint_shear(state, &cut, wall).unwrap();
        let sample = sample.unwrap();
        if wet == 1. {
            assert_eq!(sample.stencil, CutWallStencil::PlanarExtrapolation);
        } else {
            let CutWallStencil::PlanarBlend { cut_weight } = sample.stencil else {
                panic!("missed wet layer at fraction {wet}");
            };
            near(cut_weight, wet);
        }
        near(sample.distance, distance);
        for (tau, slope) in shear.into_iter().zip(slopes) {
            near(tau, MU * slope);
        }
        work.cut_shear(state, &cut, wall).unwrap();
    }
    near(area, grid.cell_volume() / h);
    let mut power = 0.;
    for (d, slope) in slopes.into_iter().enumerate() {
        let force = area * MU * slope;
        near(work.wall_reaction.force_n[d], force);
        near(work.ku[d].iter().sum(), force);
        power += work.ku[d]
            .iter()
            .zip(&state.velocity[d])
            .map(|(k, u)| k * u)
            .sum::<f64>();
    }
    near(power, work.dissipation);
    assert!(power > 0.);
    if !curved {
        let squared_slope = slopes.into_iter().map(|x| x * x).sum::<f64>();
        near(power, MU * area * distance * squared_slope);
    }
    let bound = work.spectral_bound();
    assert!(bound.is_finite() && bound > 0.);
    let dt = 0.875 / bound;
    let (report, _, _) = work
        .advance_viscosity(state, dt, bound, Region::Whole, || false)
        .unwrap();
    assert!(report.kinetic_after < report.kinetic_before);
    assert!(2. * report.explicit_correction_j <= dt * dt * bound * power);
}

fn sweep(curved: bool) {
    for offset in [0., 1. / 1024., 0.25, 0.5] {
        let mut state = plate(offset);
        for normal in 0..3 {
            check_panel(&mut state, normal, 1., 1. - offset, curved);
            check_panel(
                &mut state,
                normal,
                -1.,
                if offset == 0. { 1. } else { offset },
                curved,
            );
        }
    }
}

#[test]
fn linear_wet_face_means_recover_signed_load_and_dissipative_distance() {
    sweep(false);
}

#[test]
fn quadratic_wet_face_means_change_speeds_but_preserve_the_exact_wall_slope() {
    sweep(true);
}

#[test]
fn partial_panel_at_the_plate_edge_keeps_the_full_cell_fallback() {
    let mut state = plate(0.25);
    let cut = state.cut_cell_geometry().unwrap().clone();
    let grid = cut.geometry();
    // Top panel clipped by the low X edge. The first clear layer is
    // 1.25 cells above the plate, with a signed speed of −0.25 m/s.
    let wall = cut
        .walls()
        .iter()
        .find(|wall| wall.area_vector_m2[1] > 0. && coordinate(grid, wall.cell) == [4, 16, 8])
        .unwrap();
    for x in 1..grid.counts()[0] {
        state.velocity[0][grid.face_unchecked(Axis::X, [x, 17, 8])] = -0.25;
    }
    let (shear, point) = endpoint_shear(&state, &cut, wall).unwrap();
    assert_eq!(point.unwrap().stencil, CutWallStencil::FullCell);
    near(shear[0], -0.25 * MU / (1.25 * H[1]));
    assert_eq!(shear[1..], [0.; 2]);
}
