use super::*;

// At the outer tip a new wet wedge appears only near the end of a
// 1/240 s sweep. One of its apertures connects two newly exposed
// regions. Pressure projection must preserve constant-density scaling
// even when that aperture has no wet donor at the initial pose.
#[test]
fn newly_exposed_wedges_respect_uniform_density_scaling() {
    let h = 1. / 30.;
    let grid = GridGeometry::at_cell_density([10, 7, 13], 30, [7. * h, 0., 10. * h]).unwrap();
    let angle = |t: f64| 120_f64.to_radians() * 0.5 * (1. - (TAU * t).cos());
    let a = angle(0.65625);
    let b = angle(0.65625 + DT);
    let start = blade_at(&grid, a);
    let end = blade_at(&grid, b);
    let wall = RigidWallVelocity {
        angular_velocity_rad_s: [0., (a - b) / DT, 0.],
        ..STILL
    };
    let layout = FragmentLayout::new(&[&start, &end], LIMIT).unwrap();
    let old = layout.at(&start, LIMIT).unwrap();
    let new = layout.at(&end, LIMIT).unwrap();
    let speed = vec![0.; old.faces().len() + old.links().len()];
    assert!(
        old.cells()
            .iter()
            .zip(new.cells())
            .any(|(a, b)| { (0..a.parts).any(|p| a.volume_m3[p] == 0. && b.volume_m3[p] > 0.) })
    );
    let project = |fraction| {
        let mut st = state(&start);
        for (f, v) in st.liquid_fraction.iter_mut().zip(start.fluid_volumes()) {
            if *v > 0. {
                *f = fraction;
            }
        }
        let fractions = vec![blade_values([fraction; 2]); old.cells().len()];
        let data = input(&old, &new, &fractions, &speed);
        let mut ws = MaterialProjectionWorkspace::new(&st, LIMIT).unwrap();
        let out = ws
            .project_fragment_sweep(&st, &end, data, Walls(&[wall]), (DT, SETTINGS), || false)
            .unwrap();
        out.patches
            .into_iter()
            .map(|p| p.velocity_m_s)
            .collect::<Vec<_>>()
    };
    let air = project(0.);
    let water = project(1.);
    let error = air
        .iter()
        .zip(&water)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max);
    assert!(
        error < 1e-8,
        "density scaling changed velocity by {error:e} m/s"
    );
}
