use super::SstLayer;
use crate::voxel_material::{SstInflow, VoxelMaterialError, compensated, finite, finite_product};

/// Transfer piecewise-constant layer averages between two partitions in metres.
///
/// Each partition lists every face, in strictly increasing order, with identical
/// endpoints. Each input layer lies between two consecutive source faces.
/// Velocity may reverse, k must be nonnegative and omega strictly positive.
/// Overlap lengths preserve the separate depth integrals of u, k and omega.
/// The work is linear in the combined number of source and target layers.
///
/// # Errors
/// Returns an error for invalid geometry, a mismatched layer count, invalid
/// fields, allocation failure, unrepresentable arithmetic or an integral
/// mismatch larger than the roundoff allowance.
pub fn remap(
    source_faces: &[f64],
    input: &[SstLayer],
    target_faces: &[f64],
) -> Result<Vec<SstLayer>, VoxelMaterialError> {
    transfer(source_faces, input, target_faces, None)
}

// When constructing an inlet, also integrate scalar fluxes over the same
// overlaps. A coarse cell's volume averages generally lose u-scalar covariance.
pub(in crate::voxel_material) fn transfer(
    source_faces: &[f64],
    input: &[SstLayer],
    target_faces: &[f64],
    mut inlet: Option<&mut [SstInflow]>,
) -> Result<Vec<SstLayer>, VoxelMaterialError> {
    for faces in [source_faces, target_faces] {
        if faces.len() < 2
            || faces.windows(2).any(|p| {
                let width = p[1] - p[0];
                !width.is_finite() || width <= 0.
            })
        {
            return Err(VoxelMaterialError::InvalidSettings);
        }
    }
    if input.len() != source_faces.len() - 1
        || inlet
            .as_ref()
            .is_some_and(|r| r.len() != target_faces.len() - 1)
    {
        return Err(VoxelMaterialError::LengthMismatch);
    }
    if source_faces.first() != target_faces.first() || source_faces.last() != target_faces.last() {
        return Err(VoxelMaterialError::GeometryMismatch);
    }
    if input.iter().any(|q| {
        !q.u.is_finite()
            || (inlet.is_some() && q.u < 0.)
            || !q.k.is_finite()
            || q.k < 0.
            || !q.omega.is_finite()
            || q.omega <= 0.
    }) {
        return Err(VoxelMaterialError::InvalidSettings);
    }

    let mut output = Vec::new();
    output
        .try_reserve_exact(target_faces.len() - 1)
        .map_err(|_| VoxelMaterialError::AllocationFailed)?;
    let mut first = 0;
    for (j, bounds) in target_faces.windows(2).enumerate() {
        let (lo, hi) = (bounds[0], bounds[1]);
        let mut last = first;
        while source_faces[last + 1] < hi {
            last += 1;
        }
        let average = |field: fn(&SstLayer) -> f64, speed: Option<f64>| {
            if first == last {
                return Ok(field(&input[first]));
            }
            let mut min = field(&input[first]);
            let mut max = min;
            let terms = (first..=last).map(|i| {
                let value = field(&input[i]);
                min = min.min(value);
                max = max.max(value);
                let overlap = hi.min(source_faces[i + 1]) - lo.max(source_faces[i]);
                let weight = if speed.is_some() {
                    finite_product(input[i].u, overlap)?
                } else {
                    overlap
                };
                finite_product(value, weight)
            });
            let integral = compensated(terms, finite)?;
            let measure = finite_product(speed.unwrap_or(1.), hi - lo)?;
            let mean = finite(integral / measure)?;
            if mean == 0. && integral != 0. {
                return Err(VoxelMaterialError::ArithmeticFailure);
            }
            // The exact mean is a convex combination. Remove last-bit
            // overshoot and keep constant profiles exactly constant.
            Ok(mean.clamp(min, max))
        };
        let layer = SstLayer {
            u: average(|q| q.u, None)?,
            k: average(|q| q.k, None)?,
            omega: average(|q| q.omega, None)?,
        };
        if let Some(rows) = inlet.as_deref_mut() {
            // No transport occurs on a stagnant panel. Retain its volume
            // means as the reservoir without dividing by zero discharge.
            rows[j] = if layer.u == 0. {
                SstInflow {
                    k: layer.k,
                    omega: layer.omega,
                }
            } else {
                SstInflow {
                    k: average(|q| q.k, Some(layer.u))?,
                    omega: average(|q| q.omega, Some(layer.u))?,
                }
            };
        }
        output.push(layer);
        // A split donor stays current. A shared face ends both intervals.
        first = last + usize::from(source_faces[last + 1] == hi);
    }

    let check = |stage, field: fn(&SstLayer) -> f64| {
        let integral = |faces: &[f64], values: &[SstLayer], absolute: bool| {
            let terms = faces.windows(2).zip(values).map(|(p, layer)| {
                let x = field(layer);
                finite_product(if absolute { x.abs() } else { x }, p[1] - p[0])
            });
            compensated(terms, finite)
        };
        let before = integral(source_faces, input, false)?;
        let after = integral(target_faces, &output, false)?;
        // Cancellation in a reversing flow can make the net flux nearly zero.
        let scale = integral(source_faces, input, true)?;
        balance(stage, before, after, scale)
    };
    check("SST remap velocity", |q| q.u)?;
    check("SST remap k", |q| q.k)?;
    check("SST remap omega", |q| q.omega)?;
    if let Some(rows) = inlet {
        let flux = |stage, field: fn(&SstLayer) -> f64, incoming: fn(&SstInflow) -> f64| {
            let source = source_faces
                .windows(2)
                .zip(input)
                .map(|(p, q)| finite_product(finite_product(q.u, field(q))?, p[1] - p[0]));
            let target = target_faces
                .windows(2)
                .zip(&output)
                .zip(rows.iter())
                .map(|((p, q), r)| finite_product(finite_product(q.u, incoming(r))?, p[1] - p[0]));
            let before = compensated(source, finite)?;
            balance(stage, before, compensated(target, finite)?, before)
        };
        flux("SST inlet k flux", |q| q.k, |r| r.k)?;
        flux("SST inlet omega flux", |q| q.omega, |r| r.omega)?;
    }
    Ok(output)
}

fn balance(
    stage: &'static str,
    before: f64,
    after: f64,
    scale: f64,
) -> Result<(), VoxelMaterialError> {
    let actual = finite((after - before).abs())?;
    let budget = 64. * f64::EPSILON * scale;
    if actual > budget {
        return Err(VoxelMaterialError::Balance {
            stage,
            actual,
            budget,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(u: f64, k: f64, omega: f64) -> SstLayer {
        SstLayer { u, k, omega }
    }

    #[test]
    fn unequal_overlaps_integrate_reversing_velocity_and_both_scalars() {
        let source = [-1., 0., 0.5, 2.];
        let values = [layer(-2., 0., 2.), layer(4., 2., 6.), layer(0., 6., 8.)];
        let target = [-1., -0.5, 0.25, 1., 2.];
        assert_eq!(
            remap(&source, &values, &target).unwrap(),
            [
                values[0],
                layer(0., 2. / 3., 10. / 3.),
                layer(4. / 3., 14. / 3., 22. / 3.),
                values[2],
            ]
        );
    }

    #[test]
    fn resolving_a_thin_wall_layer_preserves_constants_and_the_original_partition() {
        let near = 1e-8;
        let source = [0., near, 1.];
        let values = [layer(0., 0., 1e12), layer(1., 0.002, 10.)];
        let fine = [0., near / 2., near, 1e-6, 0.25, 1.];
        let split = remap(&source, &values, &fine).unwrap();
        assert_eq!(
            split,
            [values[0], values[0], values[1], values[1], values[1]]
        );
        assert_eq!(remap(&fine, &split, &source).unwrap(), values);
        let coarse = remap(&source, &values, &[0., 1.]).unwrap()[0];
        assert!((coarse.omega - (10_000. + (1. - near) * 10.)).abs() < 1e-10);
    }

    #[test]
    fn cancellation_keeps_the_small_net_flux() {
        let values = [-1e16, 1., 1e16].map(|u| layer(u, 0., 1.));
        let mean = remap(&[0., 1., 2., 3.], &values, &[0., 3.]).unwrap();
        assert_eq!(mean, [layer(1. / 3., 0., 1.)]);
    }

    #[test]
    fn rejects_invalid_partitions_and_mismatched_counts() {
        let faces = [0., 1.];
        let values = [layer(0., 0., 1.)];
        for invalid in [
            &[][..],
            &[0.],
            &[0., 0., 1.],
            &[0., 2., 1.],
            &[0., f64::NAN, 1.],
            &[0., f64::INFINITY],
        ] {
            let error = Err(VoxelMaterialError::InvalidSettings);
            assert_eq!(remap(invalid, &values, &faces), error);
            assert_eq!(remap(&faces, &values, invalid), error);
        }
        for target in [[-1., 1.], [0., 1_f64.next_up()]] {
            assert_eq!(
                remap(&faces, &values, &target),
                Err(VoxelMaterialError::GeometryMismatch)
            );
        }
        assert_eq!(
            remap(&faces, &[], &faces),
            Err(VoxelMaterialError::LengthMismatch)
        );
    }

    #[test]
    fn rejects_invalid_fields_even_when_faces_coincide() {
        let faces = [0., 2.];
        for q in [
            layer(f64::NAN, 0., 1.),
            layer(0., -1., 1.),
            layer(0., f64::INFINITY, 1.),
            layer(0., 0., 0.),
            layer(0., 0., f64::NAN),
        ] {
            assert_eq!(
                remap(&faces, &[q], &faces),
                Err(VoxelMaterialError::InvalidSettings)
            );
        }
        let huge = layer(f64::MAX, 0., 1.);
        assert_eq!(
            remap(&faces, &[huge], &faces),
            Err(VoxelMaterialError::ArithmeticFailure)
        );
    }
}
