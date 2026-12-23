//! Classify wall fragments by physical bracket face and proximity to its
//! boundary. Internal triangle seams are never geometric edges.
use super::Result;
use rheon::CutCellWall;

// Each outline segment extrudes into one rectangular side between the caps.
// Coordinates are in metres, before the X translation.
const SIDES: [(&str, usize, f64, [f64; 2]); 6] = [
    ("x-low", 0, 0.21, [0.21, 0.79]),
    ("x-notch", 0, 0.42, [0.42, 0.79]),
    ("x-high", 0, 0.79, [0.21, 0.42]),
    ("y-low", 1, 0.21, [0.21, 0.79]),
    ("y-notch", 1, 0.42, [0.42, 0.79]),
    ("y-high", 1, 0.79, [0.21, 0.42]),
];

// Roundoff in unit-box coordinates, including the shift and clipped centroid.
const TOL: f64 = 64. * f64::EPSILON;

pub(super) fn classify(
    wall: &CutCellWall,
    offset: f64,
    h: f64,
) -> Result<(&'static str, &'static str)> {
    let mut p = wall.centroid_m;
    p[0] -= offset;
    let [x, y, z] = p;
    let area = wall.area_vector_m2;
    if !h.is_finite()
        || h <= 0.
        || !p.into_iter().all(f64::is_finite)
        || !area.into_iter().all(f64::is_finite)
        || area.iter().filter(|&&a| a != 0.).count() != 1
    {
        return Err("invalid axis-aligned wall patch or grid spacing".into());
    }
    let (face, distance) = if area[2] != 0. {
        let (face, plane) = if area[2] > 0. {
            ("z-high", 0.72)
        } else {
            ("z-low", 0.28)
        };
        if (z - plane).abs() > TOL
            || x.min(y) < 0.21 - TOL
            || x.max(y) > 0.79 + TOL
            || x.min(y) > 0.42 + TOL
        {
            return Err("patch outside bracket cap".into());
        }
        // Clamping to the segment is essential at the reentrant corner.
        // Below both notch planes the nearest notch point is the vertex.
        let distance = SIDES
            .into_iter()
            .map(|(_, d, at, [lo, hi])| {
                let s = p[1 - d];
                (p[d] - at).hypot(s - s.clamp(lo, hi))
            })
            .fold(f64::INFINITY, f64::min);
        (face, distance)
    } else {
        let &(face, d, _, [lo, hi]) = SIDES
            .iter()
            .find(|&&(_, d, at, _)| {
                area[d] != 0. && (area[d] < 0.) == (at == 0.21) && (p[d] - at).abs() <= TOL
            })
            .ok_or("patch off bracket side plane")?;
        let s = p[1 - d];
        let distance = (s - lo).min(hi - s).min(z - 0.28).min(0.72 - z);
        if distance < -TOL {
            return Err("patch beyond bracket side boundary".into());
        }
        (face, distance)
    };
    let region = if distance <= h + TOL { "edge" } else { "flat" };
    Ok((face, region))
}

#[cfg(test)]
mod tests {
    use super::super::exact;
    use super::*;
    use crate::fixture;
    use std::collections::BTreeMap;

    #[test]
    fn finite_edges_exclude_notch_extensions_and_triangle_seams() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let mut wall = owner.state().cut_cell_geometry().unwrap().walls()[0];
        let h = 1. / 32.;
        let offset = -0.5 * h;
        wall.area_vector_m2 = [0., 0., -1.];
        for (x, y, expected) in [
            (0.315, 0.315, "flat"), // Cap triangle seam.
            (0.42, 0.31, "flat"),
            (0.31, 0.42, "flat"),
            (0.42 - 0.75 * h, 0.42 - 0.75 * h, "flat"),
            (0.42 - 0.6 * h, 0.42 - 0.8 * h, "edge"),
            (0.42 - 0.2 * h, 0.42 - 0.8 * h, "edge"),
            (0.42 - h, 0.62, "edge"),
            (0.5, 0.42 - h, "edge"),
        ] {
            wall.centroid_m = [x + offset, y, 0.28];
            assert_eq!(classify(&wall, offset, h)?, ("z-low", expected));
        }
        wall.centroid_m = [0.52 + offset, 0.52, 0.28];
        assert_eq!(
            classify(&wall, offset, h).unwrap_err().to_string(),
            "patch outside bracket cap"
        );

        wall.area_vector_m2 = [1., 0., 0.];
        for (y, z, expected) in [
            (0.42 + h, 0.5, "edge"),
            (0.42 + 1.01 * h, 0.5, "flat"),
            (0.60, 0.72 - h, "edge"),
            (0.60, 0.28 + 1.01 * h, "flat"),
        ] {
            wall.centroid_m = [0.42 + offset, y, z];
            assert_eq!(classify(&wall, offset, h)?, ("x-notch", expected));
        }
        wall.area_vector_m2[0] = -1.;
        assert_eq!(
            classify(&wall, offset, h).unwrap_err().to_string(),
            "patch off bracket side plane"
        );
        wall.area_vector_m2[0] = 1.;
        wall.centroid_m[1] = 0.31;
        assert_eq!(
            classify(&wall, offset, h).unwrap_err().to_string(),
            "patch beyond bracket side boundary"
        );
        Ok(())
    }

    #[test]
    fn shifted_mesh_fragments_cover_both_regions_on_all_eight_faces() -> Result<()> {
        let h = 1. / 32.;
        for shift in [-0.5, 0., 0.28] {
            let owner = fixture(32, shift)?;
            let mut areas = BTreeMap::new();
            for wall in owner.state().cut_cell_geometry().unwrap().walls() {
                let key = classify(wall, shift * h, h)?;
                let (axis, sign) = match key.0 {
                    "x-low" => (0, -1.),
                    "x-notch" | "x-high" => (0, 1.),
                    "y-low" => (1, -1.),
                    "y-notch" | "y-high" => (1, 1.),
                    "z-low" => (2, -1.),
                    "z-high" => (2, 1.),
                    face => panic!("unrecognized face {face}"),
                };
                let area: f64 = wall.area_vector_m2.iter().map(|x| x.abs()).sum();
                assert_eq!(wall.area_vector_m2[axis], sign * area);
                *areas.entry(key).or_insert(0.) += area;
            }
            assert_eq!(areas.len(), 16);
            for (face, expected) in [
                ("x-low", 0.58 * 0.44),
                ("y-low", 0.58 * 0.44),
                ("x-notch", 0.37 * 0.44),
                ("y-notch", 0.37 * 0.44),
                ("x-high", 0.21 * 0.44),
                ("y-high", 0.21 * 0.44),
                ("z-low", 0.58 * 0.58 - 0.37 * 0.37),
                ("z-high", 0.58 * 0.58 - 0.37 * 0.37),
            ] {
                let flat = areas[&(face, "flat")];
                let edge = areas[&(face, "edge")];
                assert!(flat > 0. && edge > 0.);
                assert!((flat + edge - expected).abs() < 1e-12);
            }
        }
        Ok(())
    }

    // Eleven-point Gauss-Legendre rule on [0,1]. The wall shear polynomial
    // has total degree at most 20. Mapping a square to each mesh triangle
    // introduces one further degree through the Jacobian factor 1-u.
    fn nodes() -> impl Iterator<Item = (f64, f64)> {
        std::iter::once((0.5, 0.2729250867779006 / 2.)).chain(
            [
                (0.26954315595234496, 0.26280454451024665),
                (0.5190961292068118, 0.23319376459199048),
                (0.7301520055740494, 0.18629021092773426),
                (0.8870625997680953, 0.1255803694649046),
                (0.978228658146057, 0.05566856711617366),
            ]
            .into_iter()
            .flat_map(|(x, w)| [((1. - x) / 2., w / 2.), ((1. + x) / 2., w / 2.)]),
        )
    }

    #[test]
    fn signed_forces_regroup_to_analytic_surface_integral() -> Result<()> {
        let h = 1. / 32.;
        for shift in [-0.25, 0.5] {
            let offset = shift * h;
            let owner = fixture(32, shift)?;
            let cut = owner.state().cut_cell_geometry().unwrap();
            let mesh = cut.source_mesh();
            let mut wall = cut.walls()[0];
            let mut groups = BTreeMap::new();
            for tri in mesh.triangles() {
                let [a, b, c] = tri.map(|i| mesh.vertices()[i]);
                let ab = [0, 1, 2].map(|i| b[i] - a[i]);
                let ac = [0, 1, 2].map(|i| c[i] - a[i]);
                wall.area_vector_m2 = [0, 1, 2].map(|i| {
                    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                    ab[j] * ac[k] - ab[k] * ac[j]
                });
                let jac = wall
                    .area_vector_m2
                    .map(|v| v * v)
                    .iter()
                    .sum::<f64>()
                    .sqrt();
                for (u, w) in nodes() {
                    for (v, t) in nodes() {
                        wall.centroid_m =
                            [0, 1, 2].map(|i| a[i] + u * ab[i] + (1. - u) * v * ac[i]);
                        let key = classify(&wall, offset, h)?;
                        let force = groups.entry(key).or_insert([0.; 3]);
                        for (f, tau) in force.iter_mut().zip(exact::shear_pa(&wall, offset)) {
                            *f += tau * jac * (1. - u) * w * t;
                        }
                    }
                }
            }
            // Quadrature is exact over whole triangles. A piecewise region
            // indicator need not be integrated exactly by the same nodes.
            for (d, expected) in exact::shear_force_n(offset).into_iter().enumerate() {
                let total: f64 = groups.values().map(|f| f[d]).sum();
                assert!((total - expected).abs() < 1e-16, "{total} vs {expected}");
            }
        }
        Ok(())
    }
}
