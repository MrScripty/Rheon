//! Share a donor's inventory when geometric sweeps overlap.
//!
//! A sheet may leave through its normal face in one interval. A uniform
//! current parallel to the sheet must not reserve the same water a
//! second time. Split each request by the absolute normal component
//! (the largest is one). Serve the normal parts first and share the
//! remainder in proportion to the other parts. Equal slopes get equal
//! weights and the factors vary continuously through a tie.

pub(in crate::voxel_material::transport) struct Export {
    water: bool,
    scale: [f64; 3],
}

impl Export {
    /// Each offer contains the Cartesian axis, volume and water trace.
    /// Use the same volume units for the offers and available phase.
    pub fn fit(
        normal: [f64; 3],
        water: bool,
        available: f64,
        offers: impl Iterator<Item = (usize, f64, f64)>,
    ) -> Self {
        let weight = normal.map(f64::abs);
        let mut first = 0.;
        let mut second = 0.;
        for (d, volume, trace) in offers {
            let amount = volume * if water { trace } else { 1. - trace };
            first += amount * weight[d];
            second += amount * (1. - weight[d]);
        }
        let scale = if first > available {
            weight.map(|w| (available / first) * w)
        } else if second > available - first {
            let b = (available - first) / second;
            weight.map(|w| w + b * (1. - w))
        } else {
            [1.; 3]
        };
        Self { water, scale }
    }

    pub fn trace(&self, d: usize, trace: f64) -> f64 {
        let scale = self.scale[d];
        if scale >= 1. {
            trace
        } else if self.water {
            trace * scale
        } else {
            1. - (1. - trace) * scale
        }
    }
}
