use super::*;
use crate::voxel_material::moving::fragments::Budget;

// A thin plate lies entirely inside one Y layer. Swapping the viscous
// liquid and inviscid gas has no effect on any cell-averaged fraction.
fn plate(liquid_above: bool) -> (State, Fragments) {
    let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
    let mesh = cuboid([0.25, 3.375 * H, 0.25], [0.75, 3.625 * H, 0.75]);
    let cut =
        CutCellGeometry::from_fragmented_shell(&grid, &mesh, Default::default(), LIMIT).unwrap();
    assert_eq!(cut.split_count(), 16);
    let fraction: [f64; 512] =
        std::array::from_fn(|i| if cut.has_split_cell(i) { 0.5 } else { 0. });
    let materials = MaterialPair::new(
        MaterialProperties::new(RHO, MU).unwrap(),
        MaterialProperties::new(1., 0.).unwrap(),
    );
    let state = State::new_with_solid(
        grid,
        materials,
        &fraction,
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap();
    let mut data = Fragments::initial(
        &state,
        &mut Budget {
            used: 0,
            limit: LIMIT,
        },
    )
    .unwrap();
    for (c, f) in data.geometry.cells().iter().zip(&mut data.fraction) {
        assert!(c.is_split);
        assert_eq!(c.parts, 2);
        for (p, a) in f[..c.parts].iter_mut().enumerate() {
            near(c.volume_m3[p], 0.375 * H.powi(3));
            *a = f64::from((c.centroid_m[p][1] > 3.5 * H) == liquid_above);
        }
    }
    (state, data)
}

#[test]
fn divided_plate_shear_acts_on_the_wetted_side_only() {
    for above in [true, false] {
        let (mut state, data) = plate(above);
        let speed = 0.5;
        let wall = RigidWallVelocity {
            translation_m_s: [speed, 0., 0.],
            ..REST
        };
        let mut ws = Workspace::new(state.geometry(), LIMIT).unwrap();
        let report = ws
            .apply_rigid_wall(&mut state, Walls(&[wall]), Some(&data), DT, || false)
            .unwrap();
        // Only the liquid side has nonzero viscosity. Its layer inside the
        // divided voxels is 0.375 voxels thick, with the speed in its middle.
        let distance = 0.1875 * H;
        let area = 0.25;
        let shear = report.cut_wall_shear.unwrap();
        let stress = shear.peak_magnitude_pa;
        let share = stress / (MU * speed / distance);
        assert!((0.9..1.).contains(&share), "{share}");
        let y = shear.y_plus.unwrap();
        near(y.defined_area_m2, area);
        near(y.total_area_m2, 2. * area + 4. * 0.5 * 0.25 * H);
        let mean = distance * (stress * RHO).sqrt() / MU;
        assert!((y.mean / mean - 1.).abs() < 0.05);
        let mean = shear.mean_magnitude_pa * y.total_area_m2;
        assert!((mean / (stress * area) - 1.).abs() < 0.05);
        near(
            shear.peak_centroid_m[1],
            if above { 3.625 * H } else { 3.375 * H },
        );
        let force = report.wall_reaction.force_n[0];
        assert!((-force / mean - 1.).abs() < 0.05);
        near(report.prescribed_work_j, -DT * force * speed);
        assert!(report.identity_error <= report.arithmetic_budget);
        assert!(report.work_error <= report.work_budget);
    }
}
