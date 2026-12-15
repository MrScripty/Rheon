//! Exact plane invariance in periodic open boxes and sealed free-slip tanks.
//! Only identical planes qualify. Never classify by a velocity tolerance.
use super::{Axis, VoxelMaterialState as State};

fn strides(shape: [usize; 3], axis: usize) -> (usize, usize) {
    let stride = shape[..axis].iter().product();
    (stride, stride * shape[axis])
}

pub(super) fn repeated(data: &[f64], shape: [usize; 3], axis: usize) -> bool {
    let (stride, block) = strides(shape, axis);
    data.chunks_exact(block)
        .all(|planes| planes[stride..] == planes[..block - stride])
}

impl State {
    // A pair of closed free-slip ends admits the constant pressure mode
    // along the normal if all tangential data repeat and normal flow is
    // exactly zero. Test the actual faces, including any applied forcing.
    pub(super) fn tank_spans(&self, velocity: [&[f64]; 3]) -> [bool; 3] {
        if self.solid().is_some()
            || !self.open.is_empty()
            || self.interface_phase.iter().any(Option::is_some)
            || self.periodic.0.contains(&true)
        {
            return [false; 3];
        }
        std::array::from_fn(|d| {
            self.no_slip_walls.0[d] == [false; 2] && self.repeated_planes(velocity, d)
        })
    }

    fn repeated_planes(&self, velocity: [&[f64]; 3], d: usize) -> bool {
        velocity[d].iter().all(|&v| v == 0.)
            && repeated(&self.liquid_fraction, self.grid.counts(), d)
            && Axis::ALL.into_iter().all(|axis| {
                axis.index() == d
                    || repeated(velocity[axis.index()], self.grid.face_counts(axis), d)
            })
    }

    pub(super) fn planar_span(&self, velocity: [&[f64]; 3]) -> Option<usize> {
        self.open.pressure_anchor()?;
        if self.interface_phase.iter().any(Option::is_some) {
            return None;
        }
        // A spanning prism or an empty periodic direction gives identical
        // fluid geometry in each plane. Both flux closure and the pressure
        // correction must preserve that symmetry for exactly planar data.
        let span = self
            .solid_box()
            .and_then(|s| s.spanning_axis())
            .or_else(|| self.backward_step_cells().map(|_| Axis::Z))
            .or_else(|| self.cut_cell_geometry()?.spanning_axis());
        (0..3).find(|&d| {
            (if self.solid().is_some() {
                span == Some(Axis::ALL[d])
            } else {
                self.periodic.0[d]
            }) && self.repeated_planes(velocity, d)
        })
    }
}

// Orthogonal projection onto the constant mode. For a span-invariant
// operator this commutes with the pressure matrix. Scratch is discarded
// unless the full residual passes the original solver settings again.
pub(super) fn average(data: &mut [f64], shape: [usize; 3], axis: usize) {
    let (stride, block) = strides(shape, axis);
    for planes in data.chunks_exact_mut(block) {
        for i in 0..stride {
            let mut mean = planes[i];
            for k in 1..shape[axis] {
                mean += (planes[i + k * stride] - mean) / (k + 1) as f64;
            }
            planes[i] = mean;
        }
        for offset in (stride..block).step_by(stride) {
            planes.copy_within(..stride, offset);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_and_one_ulp_asymmetry_follow_the_selected_stride() {
        let shape = [4, 5, 6];
        for d in 0..3 {
            let mut data = [0.; 120];
            for (i, value) in data.iter_mut().enumerate() {
                let p = [i % 4, (i / 4) % 5, i / 20];
                *value = 1. + p[(d + 1) % 3] as f64;
            }
            assert!(repeated(&data, shape, d));
            data[119] = data[119].next_up();
            assert!(!repeated(&data, shape, d));
            for (i, value) in data.iter_mut().enumerate() {
                let p = [i % 4, (i / 4) % 5, i / 20];
                *value = (p[d] + 8 * p[(d + 1) % 3]) as f64;
            }
            average(&mut data, shape, d);
            for (i, &value) in data.iter().enumerate() {
                let p = [i % 4, (i / 4) % 5, i / 20];
                assert_eq!(
                    value,
                    (shape[d] - 1) as f64 * 0.5 + (8 * p[(d + 1) % 3]) as f64
                );
            }
        }
    }
}
