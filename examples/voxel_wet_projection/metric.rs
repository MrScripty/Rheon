//! Stored velocity v carries mass, while T v carries volume through the
//! physical apertures. Both live on the same set of unblocked links.
use super::{AXES, DT, Fields, RHO, Result, wall::Wall};
use rheon::{CutCellGeometry, voxel_material::CutPressureWeights};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rule {
    Mac,
    Adjoint,
    Prism,
    Spread,
    Force,
    Balanced,
    Diagonal,
    Distributed,
    Sqrt,
}

impl Rule {
    pub fn diagonal(self) -> bool {
        matches!(self, Self::Diagonal | Self::Distributed | Self::Sqrt)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Adjoint => "adjoint",
            Self::Prism => "prism",
            Self::Spread => "spread6",
            Self::Force => "force6",
            Self::Balanced => "balanced6",
            Self::Diagonal => "diagonal6",
            Self::Distributed => "distributed",
            Self::Sqrt => "sqrt",
        }
    }
}

pub(super) struct Metric<'a> {
    pub cut: &'a CutCellGeometry,
    pub rule: Rule,
    pub mass: Fields,
    pub bounds: (f64, f64),
    pub wall: Option<Wall>,
    pub weights: Option<CutPressureWeights<'a>>,
}

pub(super) fn zeros(cut: &CutCellGeometry) -> Fields {
    AXES.map(|a| vec![0.; cut.geometry().face_len(a)])
}

// The cell on the high side of each link gives its flat MAC index
// after adding one plane per row of n cells. Exclude the box walls.
pub(super) fn links(cut: &CutCellGeometry, mut visit: impl FnMut(usize, usize, usize, usize, f64)) {
    let n = cut.geometry().counts()[0];
    let mut stride = 1;
    for (d, axis) in AXES.into_iter().enumerate() {
        let areas = cut.open_areas(axis);
        let slab = n * stride;
        for row in 0..n.pow(3) / slab {
            let mut hi = row * slab + stride;
            let first = hi + row * stride;
            for (j, &area) in areas[first..first + slab - stride].iter().enumerate() {
                if area > 0. {
                    visit(d, first + j, hi - stride, hi, area);
                }
                hi += 1;
            }
        }
        stride = slab;
    }
}

impl<'a> Metric<'a> {
    pub fn new(cut: &'a CutCellGeometry, rule: Rule) -> Result<Self> {
        let wall = match rule {
            Rule::Spread | Rule::Force | Rule::Balanced => Some(Wall::new(cut, rule)?),
            _ => None,
        };
        let weights = if rule.diagonal() {
            let n = cut.geometry().counts()[0];
            let width = match rule {
                Rule::Diagonal => 6,
                Rule::Sqrt => (n - 1).isqrt() + 1,
                _ => 3 * n / 16,
            };
            Some(CutPressureWeights::new(cut, width, super::LIMIT)?)
        } else {
            None
        };
        let wet = cut.fluid_volumes();
        let h = cut.geometry().spacing()[0];
        let mut mass = zeros(cut);
        let mut bounds = (1.0f64, 1.0f64);
        links(cut, |d, f, lo, hi, area| {
            let prism = RHO * h * area;
            let staggered = 0.5 * RHO * (wet[lo] + wet[hi]);
            mass[d][f] = match rule {
                Rule::Mac | Rule::Adjoint => staggered,
                _ => prism,
            };
            if let Some(t) = &weights {
                let scale = t.scale(AXES[d])[f];
                mass[d][f] *= scale;
                bounds.0 = bounds.0.min(scale);
                bounds.1 = bounds.1.max(scale);
            }
            if rule == Rule::Adjoint {
                bounds.0 = bounds.0.min(prism / staggered);
                bounds.1 = bounds.1.max(prism / staggered);
            }
        });
        if let Some(t) = &wall {
            // M 1 = rho h Tᵀ A 1 enforces balance of a linear pressure.
            t.transpose(&mut mass);
            bounds = t.bounds();
        }
        if !bounds.0.is_normal() || bounds.0 <= 0. || !bounds.1.is_finite() || bounds.1 < bounds.0 {
            return Err("invalid pressure form bounds".into());
        }
        let mut positive = true;
        links(cut, |d, f, _, _, _| {
            positive &= mass[d][f].is_normal() && mass[d][f] > 0.;
        });
        if !positive {
            return Err("non-positive mass at an active link".into());
        }
        Ok(Self {
            cut,
            rule,
            mass,
            bounds,
            wall,
            weights,
        })
    }

    pub fn aperture(&self, v: &mut Fields) {
        if let Some(t) = &self.wall {
            t.forward(v);
        } else if let Some(t) = &self.weights {
            for (field, axis) in v.iter_mut().zip(AXES) {
                for (x, &s) in field.iter_mut().zip(t.scale(axis)) {
                    *x *= s;
                }
            }
        }
    }

    pub fn to_stored(&self, v: &mut Fields) {
        if let Some(t) = &self.wall {
            t.inverse(v);
        } else if let Some(t) = &self.weights {
            for (field, axis) in v.iter_mut().zip(AXES) {
                for (x, &s) in field.iter_mut().zip(t.scale(axis)) {
                    *x /= s;
                }
            }
        }
    }

    // Positive increment to subtract from the predictor. With the
    // exception of MAC, pressure acts by the transpose of volume flux.
    // The caller provides zero-initialized storage on inactive faces.
    pub fn correction(&self, pressure: &[f64], stored: &mut Fields) {
        if self.rule == Rule::Mac || self.weights.is_some() {
            let factor = DT / (RHO * self.cut.geometry().spacing()[0]);
            links(self.cut, |d, f, lo, hi, _| {
                stored[d][f] = factor * (pressure[hi] - pressure[lo]);
            });
            return;
        }
        links(self.cut, |d, f, lo, hi, area| {
            stored[d][f] = DT * area * (pressure[hi] - pressure[lo]);
        });
        if let Some(t) = &self.wall {
            t.transpose(stored);
        }
        links(self.cut, |d, f, _, _, _| stored[d][f] /= self.mass[d][f]);
    }
}
