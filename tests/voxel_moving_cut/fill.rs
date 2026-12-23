//! Independent initial water volumes from rectangular intersections.
use super::*;
use std::array;

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 2e-12, "got {got}, expected {want}");
}

#[test]
fn a_filled_cut_reports_available_liquid_and_resets_the_inventory() {
    let lo = [1.25, 2.25, 2.5];
    let hi = [4.75, 4.5, 5.75];
    let mut tank = setup(
        &cut(lo, hi),
        &[0.; 512],
        Physics::default(),
        config(),
        PressureBackend::Cpu,
    );
    let level = 3.625;
    tank.initialize_liquid_half_space([0., 2., 0.], 2. * level * H)
        .unwrap();
    let wet = tank.state().cut_cell_geometry().unwrap().fluid_volumes();
    for (i, (&v, &f)) in wet.iter().zip(tank.state().liquid_fraction()).enumerate() {
        let p = [i % 8, i / 8 % 8, i / 64].map(|j| j as f64);
        let solid_water: f64 = (0..3)
            .map(|d| {
                let cap = if d == 1 { level } else { hi[d] };
                ((p[d] + 1.).min(cap) - p[d].max(lo[d])).max(0.)
            })
            .product();
        near(
            v * f / H.powi(3),
            (level - p[1]).clamp(0., 1.) - solid_water,
        );
        if v == 0. {
            assert_eq!(f, 0.);
        }
    }
    let displaced = (hi[0] - lo[0]) * (level - lo[1]) * (hi[2] - lo[2]);
    let step = tank.step(0.01, REST, |_| false).unwrap();
    near(
        step.transport.phase_volumes[0] / H.powi(3),
        64. * level - displaced,
    );
    assert!(step.cumulative_phase_errors_m3.iter().all(|v| *v < 1e-13));
    let accepted = tank.state().liquid_fraction().to_vec();
    assert_eq!(
        tank.initialize_liquid_half_space([1., 0., 0.], 0.),
        Err(Error::InvalidSettings)
    );
    assert_eq!(tank.state().liquid_fraction(), accepted);
}

const ORIGIN: [f64; 3] = [32768., -8192., 0.375];
const SPACING: [f64; 3] = [H, H / 2., 2. * H];
const CELL: usize = 2 + 8 * (2 + 8 * 2);

fn plate(prism: bool) -> MovingCutTank {
    let grid = GridGeometry::new([8; 3], SPACING, ORIGIN).unwrap();
    let base = box_mesh([1.5, 2.25, 1.5], [4.5, 2.75, 4.5]);
    let vertices = base
        .vertices()
        .iter()
        .map(|v| array::from_fn(|d| ORIGIN[d] + SPACING[d] * v[d] / H))
        .collect();
    let mesh =
        CollisionMesh::new(vertices, base.triangles().to_vec(), MeshPolicy::ConvexSolid).unwrap();
    let build = if prism {
        MovingCutTank::new_with_fragmented_prism
    } else {
        MovingCutTank::new_with_fragmented_shell
    };
    build(
        grid,
        MaterialPair::water_air(),
        &[0.; 512],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        &mesh,
    )
    .unwrap()
}

#[test]
fn a_surface_inside_a_plate_keeps_both_pockets_pure() {
    for prism in [false, true] {
        let mut tank = plate(prism);
        let initial_bytes = tank.allocated_bytes();
        let level = ORIGIN[1] + 2.5 * SPACING[1];
        tank.initialize_liquid_half_space([0., 1., 0.], level)
            .unwrap();
        let mut count = 0;
        for f in tank.fragments().filter(|p| p.cell == CELL) {
            count += 1;
            near(f.liquid_fraction, f64::from(f.centroid_m[1] < level));
            near(f.volume_m3 / H.powi(3), 0.25);
        }
        assert_eq!(count, 2);
        near(tank.state().liquid_fraction()[CELL], 0.5);
        assert_eq!(tank.allocated_bytes(), initial_bytes);
        assert_eq!(tank.state().generation(), 0);
    }
}

#[test]
fn a_world_plane_clips_both_pockets_at_anisotropic_spacing() {
    // In the chosen voxel this is x+y+z <= 1. The lower quarter
    // contains the unit simplex minus one of side 3/4. The upper
    // quarter contains a simplex of side 1/4. Neither centroid is wet.
    let offset = ORIGIN[0] + 2. * ORIGIN[1] + 0.5 * ORIGIN[2] + 7. * H;
    let lower = (1. - 0.75_f64.powi(3)) / 6.;
    let upper = 0.25_f64.powi(3) / 6.;
    for prism in [false, true] {
        let mut tank = plate(prism);
        for scale in [1., 2_f64.powi(500), -2_f64.powi(-500)] {
            let normal = [1., 2., 0.5].map(|v| v * scale);
            tank.initialize_liquid_half_space(normal, scale * offset)
                .unwrap();
            let selected = |full, water| if scale > 0. { water } else { full - water };
            let mut count = 0;
            for f in tank.fragments().filter(|p| p.cell == CELL) {
                count += 1;
                let low = f.centroid_m[1] < ORIGIN[1] + 2.5 * SPACING[1];
                let want = selected(0.25, if low { lower } else { upper });
                near(f.volume_m3 * f.liquid_fraction / H.powi(3), want);
            }
            assert_eq!(count, 2);
            near(
                tank.state().liquid_fraction()[CELL],
                selected(1., 2. * (lower + upper)),
            );
            // A full cube with the same x+y+z minimum has exactly 1/6
            // of its volume on the selected side of the positive plane.
            near(tank.state().liquid_fraction()[6], selected(1., 1. / 6.));
        }
    }
}

#[test]
fn a_common_level_subtracts_two_solid_volumes_with_opposite_windings() {
    let sheet = box_mesh([1., 2.25, 1.], [3., 2.75, 5.]);
    let block = box_mesh([4.5, 2., 1.5], [6.5, 5., 4.5]);
    let back = block
        .triangles()
        .iter()
        .map(|&[a, b, c]| [a, c, b])
        .collect();
    let block =
        CollisionMesh::new(block.vertices().to_vec(), back, MeshPolicy::TwoSidedSurface).unwrap();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid(),
        MaterialPair::water_air(),
        &[0.; 512],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        &[&block, &sheet],
    )
    .unwrap();
    tank.initialize_liquid_half_space([0., 1., 0.], 2.5 * H)
        .unwrap();
    // Half a voxel in each column through the block, a quarter in
    // each column through the sheet, would otherwise count as water.
    let water = 64. * 2.5 - 2. * 3. * 0.5 - 2. * 4. * 0.25;
    let fluid = 512. - 2. * 3. * 3. - 2. * 4. * 0.5;
    let expected = [water, fluid - water];
    let report = tank.step_bodies(0.01, &[REST; 2], |_| false).unwrap();
    for (v, want) in report.transport.phase_volumes.into_iter().zip(expected) {
        near(v / H.powi(3), want);
    }
    assert!(report.cumulative_phase_errors_m3.iter().all(|e| *e < 1e-13));
}

#[test]
fn malformed_or_late_fills_preserve_the_initialized_state() {
    let mut tank = plate(false);
    tank.initialize_liquid_half_space([0., 1., 0.], ORIGIN[1] + 2.5 * SPACING[1])
        .unwrap();
    let original = tank.state().liquid_fraction().to_vec();
    let parts = tank.fragments().collect::<Vec<_>>();
    for (normal, offset) in [
        ([0.; 3], 0.),
        ([1., f64::INFINITY, 0.], 1.),
        ([1., 0., 0.], f64::NAN),
    ] {
        assert_eq!(
            tank.initialize_liquid_half_space(normal, offset),
            Err(Error::InvalidSettings)
        );
        assert_eq!(tank.state().liquid_fraction(), original);
        assert_eq!(tank.fragments().collect::<Vec<_>>(), parts);
    }
    tank.enable_gas_tag(&[0.; 512], [[0.; 2]; 3]).unwrap();
    assert_eq!(
        tank.initialize_liquid_half_space([0., 1., 0.], 0.),
        Err(Error::InvalidSettings)
    );
    assert_eq!(tank.state().liquid_fraction(), original);
}
