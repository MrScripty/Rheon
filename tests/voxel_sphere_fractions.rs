//! Sphere initialization has geometric constraints independent of the timestepper.
use rheon::{
    GridGeometry,
    voxel_material::{VoxelMaterialError as Error, sphere_fractions},
};
use std::f64::consts::PI;

fn gas_volume(g: &GridGeometry, center: [f64; 3], r: f64) -> f64 {
    let f = sphere_fractions(g, center, r, g.cell_len() * 8).unwrap();
    assert!(f.iter().all(|v| (0.0..=1.0).contains(v)));
    f.iter().sum::<f64>() * g.cell_volume()
}

#[test]
fn off_center_sphere_closes_analytic_swept_caps_on_unequal_cells() {
    let g = GridGeometry::new([14, 19, 10], [0.14, 0.11, 0.21], [-1.; 3]).unwrap();
    let r = 0.37;
    let exact = 4. * PI * r * r * r / 3.;
    let center = [-0.21, -0.16, 0.08];
    assert!((gas_volume(&g, center, r) - exact).abs() < 1e-12);
    for axis in 0..3 {
        for height in [0.03, 0.22, 0.37, 0.59] {
            let mut clipped = center;
            clipped[axis] = g.origin()[axis] + height - r;
            let cap = PI * height * height * (r - height / 3.);
            let actual = gas_volume(&g, clipped, r);
            assert!(
                (actual - cap).abs() < 1e-12,
                "axis={axis} height={height} got {actual} vs {cap}"
            );
        }
    }
}

#[test]
fn subvoxel_bubble_survives_and_tangent_cells_remain_pure() {
    let g = GridGeometry::new([8; 3], [0.25; 3], [0.; 3]).unwrap();
    let f = sphere_fractions(&g, [0.875; 3], 0.0125, 4096).unwrap();
    let v = 4. * PI * 0.05_f64.powi(3) / 3.;
    assert_eq!(f.iter().filter(|&&a| a > 0.).count(), 1);
    assert!((f[g.cell_index([3; 3]).unwrap()] - v).abs() < 1e-15);
    let f = sphere_fractions(&g, [1.; 3], 0.5, 4096).unwrap();
    assert_eq!(f[g.cell_index([6, 4, 4]).unwrap()], 0.);
    assert_eq!(f[g.cell_index([4; 3]).unwrap()], 1.);
    assert_eq!(gas_volume(&g, [5.; 3], 0.5), 0.);
    assert_eq!(gas_volume(&g, [1.; 3], 5.), 8.);
}

#[test]
fn same_lab_charge_is_locally_conservative_at_all_three_spacings() {
    let volume = 228. / 12_f64.powi(3);
    let radius = (3. * volume / (4. * PI)).cbrt();
    let center = [0.75, 5.5 / 12., 0.75];
    let solve = |m: usize| {
        let g = GridGeometry::at_cell_density(
            [18, 22, 18].map(|n| (n * m) as u64),
            (12 * m) as u32,
            [0.; 3],
        )
        .unwrap();
        let f = sphere_fractions(&g, center, radius, g.cell_len() * 8).unwrap();
        let mut parent = vec![0.; 18 * 22 * 18];
        for (id, &a) in f.iter().enumerate() {
            let i = id % (18 * m) / m;
            let j = id / (18 * m) % (22 * m) / m;
            let k = id / (18 * 22 * m * m * m);
            if j >= 11 {
                assert_eq!(a, 0.);
            }
            parent[i + 18 * (j + 22 * k)] += a / (m * m * m) as f64;
        }
        assert!((parent.iter().sum::<f64>() - 228.).abs() < 1e-10);
        parent
    };
    let coarse = solve(1);
    for m in [2, 3] {
        let max = solve(m)
            .iter()
            .zip(&coarse)
            .map(|(v, u)| (v - u).abs())
            .fold(0_f64, f64::max);
        assert!(max < 1e-11, "m={m} worst difference={max}");
    }
}

#[test]
fn rejects_invalid_geometry_and_insufficient_memory() {
    let g = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    for radius in [0., -1., f64::NAN, f64::INFINITY] {
        assert_eq!(
            sphere_fractions(&g, [0.5; 3], radius, 4096),
            Err(Error::InvalidSettings)
        );
    }
    assert_eq!(
        sphere_fractions(&g, [f64::NAN, 0., 0.], 0.25, 4096),
        Err(Error::InvalidSettings)
    );
    assert_eq!(
        sphere_fractions(&g, [0.5; 3], 0.25, 4095),
        Err(Error::BufferLimit {
            required: 4096,
            limit: 4095
        })
    );
}
