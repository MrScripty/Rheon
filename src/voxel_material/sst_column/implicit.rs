//! Implicit diffusion along a finite-volume column with one shared
//! conductance per interior face.
use crate::voxel_material::{VoxelMaterialError as Error, checked, divide, finite};

// A stiff face can transmit nearly the entire source to the next row.
// Preserve the small remainder when a later source cancels the large one.
#[derive(Default)]
struct Source {
    sum: f64,
    correction: f64,
}

impl Source {
    fn add(&mut self, x: f64) {
        let next = self.sum + x;
        self.correction += if self.sum.abs() >= x.abs() {
            (self.sum - next) + x
        } else {
            (x - next) + self.sum
        };
        self.sum = next;
    }
}

/// Solve `a[i] u[i] + Σ g[i,j] (u[i] − u[j]) = rhs[i]`. The local
/// diagonal a includes mass, sinks and boundary conductance. Only interior
/// faces go in g. A Dirichlet trace contributes to both a and rhs.
/// Both output and scratch are disposable on failure. Scratch needs one
/// entry per interior face.
pub(in crate::voxel_material) fn solve(
    diagonal: &[f64],
    interior: &[f64],
    rhs: &[f64],
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), Error> {
    let n = diagonal.len();
    if n == 0
        || rhs.len() != n
        || out.len() != n
        || interior.len() != n - 1
        || scratch.len() < n - 1
    {
        return Err(Error::LengthMismatch);
    }
    let mut series = 0.;
    let mut source = Source::default();
    for i in 0..n {
        if checked(diagonal[i])? < 0. {
            return Err(Error::ArithmeticFailure);
        }
        let a = checked(diagonal[i] + series)?;
        source.add(finite(rhs[i])?);
        let b = finite(source.sum + source.correction)?;
        let Some(&g) = interior.get(i) else {
            // A column with neither mass, sink nor fixed end is singular.
            if a == 0. {
                return Err(Error::ArithmeticFailure);
            }
            out[i] = finite(b / a)?;
            break;
        };
        if checked(g)? <= 0. {
            return Err(Error::ArithmeticFailure);
        }
        // Eliminate (a + g) u[i] = b + g u[i+1]. The next row gains
        // a*g/(a+g) in series. Scaling avoids both overflow in a*g and
        // cancellation in g - g²/(a+g) when g dominates the local mass.
        let scale = a.max(g);
        let ratio = divide(a.min(g), scale)?;
        let denominator = 1. + ratio;
        series = divide(a.min(g), denominator)?;
        let small = divide(ratio, denominator)?;
        // Only the linear solution and source can have subnormal tails.
        out[i] = finite(if b.abs() <= scale {
            (b / scale) / denominator
        } else {
            (b / denominator) / scale
        })?;
        if g >= a {
            scratch[i] = 1. - small;
            source.add(-small * b);
        } else {
            scratch[i] = small;
            source.sum = small * b;
            source.correction = 0.;
        }
    }
    for i in (0..n - 1).rev() {
        out[i] = finite(scratch[i].mul_add(out[i + 1], out[i]))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 2e-13,
            "{actual:e} vs {expected:e}"
        );
    }

    #[test]
    fn signed_velocity_preserves_total_momentum_on_nonuniform_masses() {
        let mass = [1., 0.5, 0., 2., 0.];
        let rhs = [-2.1875, -2.0625, -78., 81.125, 1.375];
        let mut u = [0.; 5];
        solve(&mass, &[0.125, 4., 64., 0.5], &rhs, &mut u, &mut [0.; 4]).unwrap();
        for (value, exact) in u.into_iter().zip([-2., -0.5, 0., 1.25, 4.]) {
            close(value, exact);
        }
        // Internal face impulses occur once with each sign.
        close(
            mass.iter().zip(u).map(|(m, v)| m * v).sum(),
            rhs.iter().sum(),
        );
    }

    #[test]
    fn steady_diffusion_matches_resistances_in_series_on_stretched_layers() {
        // The near-wall face loses the entire left boundary conductance
        // if its Schur complement is formed by subtracting adjacent pivots.
        let faces = [1e24, 4., 0.25, 1e18];
        let mut u = [0.; 5];
        solve(
            &[2., 0., 0., 0., 1.],
            &faces,
            &[2., 0., 0., 0., 0.],
            &mut u,
            &mut [0.; 4],
        )
        .unwrap();
        let flux = 1. / (0.5 + faces.iter().map(|g| 1. / g).sum::<f64>() + 1.);
        let mut resistance = 0.5;
        for (i, &g) in faces.iter().enumerate() {
            close(u[i], 1. - flux * resistance);
            resistance += 1. / g;
        }
        close(u[4], flux);
        assert!(u.windows(2).all(|p| p[0] >= p[1] && p[1] > 0.));
    }

    #[test]
    fn equal_opposite_fluxes_keep_the_antisymmetric_mode_across_a_stiff_face() {
        let g = 2.0_f64.powi(80);
        let mut u = [0.; 2];
        solve(&[1., 1.], &[g], &[1., -1.], &mut u, &mut [0.]).unwrap();
        let amplitude = 1. / (1. + 2. * g);
        close(u[0] / amplitude, 1.);
        close(u[1] / amplitude, -1.);
    }

    #[test]
    fn one_cell_and_a_decaying_nonnegative_source_need_no_extra_storage() {
        let mut one = [0.];
        solve(&[2.], &[], &[-1.], &mut one, &mut []).unwrap();
        assert_eq!(one, [-0.5]);
        let mut rhs = [0.; 256];
        rhs[0] = 1.;
        let mut u = [0.; 256];
        solve(&[1.; 256], &[0.001; 255], &rhs, &mut u, &mut [0.; 255]).unwrap();
        assert!(u.windows(2).all(|p| p[0] >= p[1] && p[1] >= 0.));
        close(u.iter().sum(), 1.);
    }

    #[test]
    fn invalid_coefficients_singular_columns_and_nonfinite_results_fail() {
        let check = |a: &[f64], g: &[f64], b: &[f64]| solve(a, g, b, &mut [0.; 2], &mut [0.]);
        for a in [[0., 0.], [1., -1.], [1., f64::INFINITY]] {
            assert_eq!(check(&a, &[1.], &[0.; 2]), Err(Error::ArithmeticFailure));
        }
        for g in [0., -1., f64::NAN, f64::from_bits(1)] {
            assert_eq!(
                check(&[1.; 2], &[g], &[0.; 2]),
                Err(Error::ArithmeticFailure)
            );
        }
        assert_eq!(check(&[1.; 2], &[], &[0.; 2]), Err(Error::LengthMismatch));
        assert_eq!(
            check(&[1.; 2], &[1.], &[0., f64::NAN]),
            Err(Error::ArithmeticFailure)
        );
        assert_eq!(
            solve(&[0.5], &[], &[f64::MAX], &mut [0.], &mut []),
            Err(Error::ArithmeticFailure)
        );
    }
}
