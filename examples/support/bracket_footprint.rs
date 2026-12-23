//! Hold the physical footprint of eligible wall strips fixed across grids.
//! The centred cut-bracket.obj has dimensions in hundredths of a metre.
//! A retained column still uses its two original half-cell supports.
use rheon::{Axis, voxel_material::WallStripFootprint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Core {
    All,
    X,
    Y,
    Z,
    Front,
    Inner,
    Tip,
}

/// On targeted faces, either omit the outer pairs or keep them with
/// fewer wall-normal subdivisions. Use one label for both CSV exports.
#[derive(Clone, Copy)]
pub struct Footprint {
    pub core: Core,
    pub outer: Option<usize>,
    pub first: Option<usize>,
}

impl Footprint {
    pub fn label(self) -> String {
        let base = self.core.label();
        match (self.outer, self.first) {
            (Some(split), Some(m)) => format!("{base}#outer={split}#first={m}"),
            (Some(split), None) => format!("{base}#outer={split}"),
            (None, _) => base.to_owned(),
        }
    }
}

const TILES: usize = 32;

// The entire closed tile [k/32, (k+1)/32] must lie inside the interval.
fn inside(k: usize, low: usize, high: usize) -> bool {
    100 * k >= TILES * low && 100 * (k + 1) <= TILES * high
}

impl Core {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        match value {
            "all" => Ok(Self::All),
            "x" => Ok(Self::X),
            "y" => Ok(Self::Y),
            "z" => Ok(Self::Z),
            "front" => Ok(Self::Front),
            "inner" => Ok(Self::Inner),
            "tip" => Ok(Self::Tip),
            _ => Err("expected all, x, y, z, front, inner or tip"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
            Self::Front => "front",
            Self::Inner => "inner",
            Self::Tip => "tip",
        }
    }

    /// Filter intact columns after overlap rejection on the uniform unit cube.
    /// Tile membership comes from Cartesian cell indices, including at seams.
    /// Neither triangulation nor rounding of projected centres enters the test.
    pub fn retain(self, n: u64, pair: WallStripFootprint) -> bool {
        let Ok(n) = usize::try_from(n) else {
            return false;
        };
        if n == 0 || !n.is_multiple_of(TILES) || pair.normal == pair.tangent {
            return false;
        }
        let Some(count) = n.checked_pow(3) else {
            return false;
        };
        if pair.cells.iter().any(|&i| i >= count) {
            return false;
        }
        let cells = pair.cells.map(|i| [i % n, i / n % n, i / (n * n)]);
        let width = n / TILES;
        let tiles = cells.map(|p| p.map(|i| i / width));

        if pair.normal == Axis::Z {
            if !matches!(self, Self::All | Self::Z) {
                return true;
            }
            // The cap is a single L. A tile may straddle the seam of
            // the two source rectangles while remaining entirely on it.
            return tiles.into_iter().all(|[x, y, _]| {
                inside(x, 21, 79) && inside(y, 21, 79) && (inside(x, 21, 42) || inside(y, 21, 42))
            });
        }

        // X and Y have identical profiles. The two positive faces are
        // distinguished by the cell on the positive side of each plane.
        let d = usize::from(pair.normal == Axis::Y);
        let plane = if !pair.positive {
            21
        } else if cells[0][d] == 42 * n / 100 {
            42
        } else {
            79
        };
        let target = match self {
            Self::All => true,
            Self::X => d == 0,
            Self::Y => d == 1,
            Self::Z => false,
            Self::Front => d == 0 && plane == 21,
            Self::Inner => d == 0 && plane == 42,
            Self::Tip => d == 0 && plane == 79,
        };
        let (low, high) = match plane {
            21 => (21, 79),
            42 => (42, 79),
            _ => (21, 42),
        };
        !target
            || tiles
                .into_iter()
                .all(|p| inside(p[1 - d], low, high) && inside(p[2], 28, 72))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Axis::{X, Y, Z};

    const MODES: [Core; 7] = [
        Core::All,
        Core::X,
        Core::Y,
        Core::Z,
        Core::Front,
        Core::Inner,
        Core::Tip,
    ];

    #[test]
    fn labels_have_one_exact_spelling() {
        let graded = Footprint {
            core: Core::Z,
            outer: Some(6),
            first: Some(4),
        };
        assert_eq!(graded.label(), "z#outer=6#first=4");
        assert_eq!(
            Footprint {
                first: None,
                ..graded
            }
            .label(),
            "z#outer=6"
        );
        for (mode, label) in MODES
            .into_iter()
            .zip(["all", "x", "y", "z", "front", "inner", "tip"])
        {
            assert_eq!(Core::parse(label), Ok(mode));
            assert_eq!(mode.label(), label);
        }
        for invalid in ["", "X", "axis", " all", "tip ", "x,y", "0.42"] {
            assert!(Core::parse(invalid).is_err());
        }
    }

    // Tangential coordinates in ascending axis order, low cell first.
    fn column(
        n: usize,
        normal: Axis,
        plane: usize,
        tangent: Axis,
        a: usize,
        b: usize,
    ) -> WallStripFootprint {
        let index = |axis| [X, Y, Z].iter().position(|&v| v == axis).unwrap();
        let positive = !matches!(plane, 21 | 28);
        let level = (plane * n - usize::from(!positive)) / 100;
        let low = match normal {
            X => [level, a, b],
            Y => [a, level, b],
            Z => [a, b, level],
        };
        let mut high = low;
        high[index(tangent)] += 1;
        let cells = [low, high].map(|[x, y, z]| x + n * (y + n * z));
        let centers_m = [low, high].map(|p| {
            let mut center = p.map(|q| (q as f64 + 0.5) / n as f64);
            center[index(normal)] = plane as f64 / 100.;
            center
        });
        WallStripFootprint {
            cells,
            normal,
            positive,
            tangent,
            centers_m,
        }
    }

    #[test]
    fn only_selected_faces_lose_columns_at_partial_tiles() {
        // In every pair the two fine cells fit the real wall, but only
        // one lies in a complete coarser tile. Dropping half is forbidden.
        let cases = [
            (column(128, X, 21, Y, 27, 45), Core::X, Some(Core::Front)),
            (column(128, X, 42, Y, 55, 45), Core::X, Some(Core::Inner)),
            (column(128, X, 79, Y, 51, 45), Core::X, Some(Core::Tip)),
            (column(128, Y, 42, X, 55, 45), Core::Y, None),
            (column(128, Z, 28, X, 51, 60), Core::Z, None),
            (column(128, Z, 72, Y, 60, 51), Core::Z, None),
        ];
        for (pair, axis, face) in cases {
            for mode in MODES {
                let targeted = mode == Core::All || mode == axis || Some(mode) == face;
                assert_eq!(
                    mode.retain(128, pair),
                    !targeted,
                    "{mode:?} {axis:?} {face:?}"
                );
            }
        }
    }

    #[test]
    fn interior_seams_and_caps_are_not_artificial_edges() {
        for mode in MODES {
            // Different complete tiles meet at Y=0.25 m.
            assert!(mode.retain(128, column(128, X, 21, Y, 31, 45)));
            // One tile crosses the Y=0.42 m CAD seam on the left arm.
            assert!(mode.retain(128, column(128, Z, 72, Y, 42, 53)));
            assert!(mode.retain(128, column(128, Z, 28, X, 53, 42)));
        }
    }

    #[test]
    fn retained_pairs_match_rectangular_and_l_shaped_grid_edge_counts() {
        // Count all candidate edges of the tile mask independently of
        // solver eligibility. A W by H rectangle contains (W-1)H horizontal
        // and W(H-1) vertical links. Each cap has 6 long rows of 18 tiles
        // and 12 short rows of 6, with the same counts in the other axis.
        for m in [1, 3, 4] {
            let n = 32 * m;
            for (normal, plane, width) in [
                (X, 21, 18),
                (X, 42, 11),
                (X, 79, 6),
                (Y, 21, 18),
                (Y, 42, 11),
                (Y, 79, 6),
                (Z, 28, 0),
                (Z, 72, 0),
            ] {
                let axes = match normal {
                    X => [Y, Z],
                    Y => [X, Z],
                    Z => [X, Y],
                };
                for (i, tangent) in axes.into_iter().enumerate() {
                    let mut count = 0;
                    for a in 0..n - usize::from(i == 0) {
                        for b in 0..n - usize::from(i == 1) {
                            let pair = column(n, normal, plane, tangent, a, b);
                            count += usize::from(Core::All.retain(n as u64, pair));
                        }
                    }
                    let expected = if normal == Z {
                        6 * m * (18 * m - 1) + 12 * m * (6 * m - 1)
                    } else if i == 0 {
                        (width * m - 1) * 14 * m
                    } else {
                        width * m * (14 * m - 1)
                    };
                    assert_eq!(count, expected, "{n} {normal:?} {plane} {tangent:?}");
                }
            }
        }
    }
}
