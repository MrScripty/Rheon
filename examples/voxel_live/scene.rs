//! Fixed recipes for the playground's six voxel scenes. All coordinates use metres.
use rheon::{Axis, GridGeometry};
use std::f64::consts::{PI, TAU};

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Scene {
    Dam { block: bool },
    Retained,
    Spill,
    Air,
    Paddle,
    ForcedPaddle,
}

impl Scene {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Dam { block: true } => "dam3d-block",
            Self::Dam { block: false } => "dam3d-empty",
            Self::Retained => "grid3d-retained-water",
            Self::Spill => "grid3d-spill-return",
            Self::Air => "grid3d-air-only",
            Self::Paddle => "grid3d-paddle",
            Self::ForcedPaddle => "grid3d-paddle-forced",
        }
    }

    pub(super) fn parse(args: &[String]) -> Option<(Self, GridGeometry, u32, f64)> {
        let [name, x, y, z, density, degrees] = args else {
            return None;
        };
        let scene = [
            Self::Dam { block: true },
            Self::Dam { block: false },
            Self::Retained,
            Self::Spill,
            Self::Air,
            Self::Paddle,
            Self::ForcedPaddle,
        ]
        .into_iter()
        .find(|s| s.name() == name)?;
        let number = |s: &str| {
            s.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| s.parse::<u32>().ok())
                .flatten()
        };
        let [nx, ny, nz] = [number(x)?, number(y)?, number(z)?];
        let density = number(density)?;
        let degrees = number(degrees)?;
        if !(30..=120).contains(&degrees) || !(10..=240).contains(&density) {
            return None;
        }
        let valid = match scene {
            Self::Dam { .. } => {
                [nx, ny, nz].iter().all(|v| (8..=256).contains(v))
                    && nx.checked_mul(ny)?.checked_mul(nz)? <= 144 * 72 * 48
            }
            Self::Paddle | Self::ForcedPaddle => {
                matches!(nx, 24 | 48) && (ny, nz, density) == (3 * nx / 8, nx, 5 * nx / 4)
            }
            _ => matches!(nx, 24 | 48) && (ny, nz, density) == (nx / 4, nx / 3, nx),
        };
        if !valid {
            return None;
        }
        let grid =
            GridGeometry::at_cell_density([nx, ny, nz].map(u64::from), density, [0.; 3]).ok()?;
        Some((scene, grid, density, f64::from(degrees).to_radians()))
    }

    pub(super) fn stroke(self) -> Option<f64> {
        match self {
            Self::Spill => Some(0.56),
            Self::Air | Self::Retained => Some(0.24),
            _ => None,
        }
    }

    pub(super) fn piston(self, t: f64) -> Option<f64> {
        self.stroke().map(|length| 0.10 + length * excursion(t))
    }

    pub(super) fn fraction(self, grid: &GridGeometry) -> Vec<f64> {
        let [nx, ny, nz] = grid.counts();
        let h = grid.spacing()[0];
        (0..grid.cell_len())
            .map(|i| {
                let [x, y, z] = coordinate(i, [nx, ny, nz]);
                match self {
                    Self::Dam { .. } => f64::from(x < (nx + 2) / 4 && y < ny.div_ceil(2)),
                    Self::Air => 0.,
                    Self::Paddle | Self::ForcedPaddle => (0.095 / h - y as f64).clamp(0., 1.),
                    Self::Spill | Self::Retained => {
                        // The wet extension behind the piston supplies the prescribed
                        // swept volume. A spanwise perturbation matches the live tank.
                        let front = if self == Self::Spill { 0.60 } else { 0.48 };
                        let dz = 0.15 * (TAU * (z as f64 + 0.5) / nz as f64).cos();
                        (front / h + dz - x as f64).clamp(0., 1.)
                    }
                }
            })
            .collect()
    }
}

pub(super) fn block_bounds([nx, ny, nz]: [usize; 3]) -> ([usize; 3], [usize; 3]) {
    let start = (13 * nx + 12) / 24;
    let end = ((15 * nx + 12) / 24).max(start + 1);
    let gap = (nz + 4) / 8;
    ([start, 0, gap], [end, (ny + 2) / 4, nz - gap])
}

pub(super) fn coordinate(i: usize, [nx, ny, _]: [usize; 3]) -> [usize; 3] {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

fn excursion(t: f64) -> f64 {
    0.5 * (1. - (TAU * t).cos())
}

pub(super) struct Blade {
    sin: f64,
    cos: f64,
    omega: f64,
}

impl Blade {
    pub(super) fn new(t: f64, swing: f64) -> Self {
        let (sin, cos) = (swing * excursion(t)).sin_cos();
        Self {
            sin,
            cos,
            omega: swing * PI * (TAU * t).sin(),
        }
    }
    pub(super) fn covers(&self, [x, y, z]: [f64; 3]) -> bool {
        let (dx, dz) = (x - 0.4, z - 0.4);
        let r = self.cos * dx + self.sin * dz;
        let across = self.cos * dz - self.sin * dx;
        r > 0.04 && r < 0.24 && across.abs() < 0.025 && y > 0.02 && y < 0.16
    }
    pub(super) fn velocity(&self, axis: Axis, [x, _, z]: [f64; 3]) -> f64 {
        match axis {
            Axis::X => -self.omega * (z - 0.4),
            Axis::Y => 0.,
            Axis::Z => self.omega * (x - 0.4),
        }
    }
}
