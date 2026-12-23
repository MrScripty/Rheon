//! Immutable per-column resolution and storage for both profile buffers.
use super::{Error, Layout, Line, Resolution, State, WallStripFootprint, area, buffer, multiply};

pub(super) enum Choice<'a> {
    Uniform,
    Selected(&'a mut dyn FnMut(WallStripFootprint) -> bool),
    Graded {
        reduced: usize,
        refine: &'a mut dyn FnMut(WallStripFootprint) -> bool,
    },
}

pub(super) struct ProfilePlan {
    pub(super) requested_split: usize,
    pub(super) base: Resolution,
    // Empty for the original fixed-stride profiles. Otherwise one
    // subdivision count per independent line in the original sweep order.
    splits: Vec<u8>,
    pub(super) reduced: usize,
    pub(super) longest: usize,
    pub(super) scalars: usize,
}

impl ProfilePlan {
    pub(super) fn new(
        s: &State,
        layout: &mut Layout,
        base: Resolution,
        choice: Choice<'_>,
        rho: f64,
        limit: usize,
    ) -> Result<(Self, usize), Error> {
        let mut plan = Self {
            requested_split: base.split,
            base,
            splits: Vec::new(),
            reduced: 0,
            longest: 0,
            scalars: 0,
        };
        let mut bytes = layout.bytes;
        match choice {
            Choice::Uniform => {}
            Choice::Selected(retain) => {
                layout.select(s.geometry(), limit, retain)?;
                bytes = layout.bytes;
            }
            Choice::Graded { reduced, refine } => {
                plan.splits = buffer(layout.lines.len(), &mut bytes, limit)?;
                for line in &layout.lines {
                    let fine = refine(WallStripFootprint::new(s.geometry(), line)?);
                    plan.reduced += usize::from(!fine);
                    // Public setup admits only 2..=32 subdivisions.
                    let split = if fine { base.split } else { reduced };
                    plan.splits.push(split as u8);
                }
                // Match the uniform layout, including its padded history,
                // when the selector assigns one resolution everywhere.
                if plan.reduced == 0 || plan.reduced == layout.lines.len() {
                    if plan.reduced != 0 {
                        plan.base.split = reduced;
                    }
                    plan.splits = Vec::new();
                    bytes = layout.bytes;
                }
            }
        }
        plan.size(&layout.lines, s.grid.spacing(), rho)?;
        Ok((plan, bytes))
    }

    pub(super) fn resolution(&self, i: usize) -> Resolution {
        let mut resolution = self.base;
        if !self.splits.is_empty() {
            resolution.split = usize::from(self.splits[i]);
        }
        resolution
    }

    fn size(&mut self, lines: &[Line], h: [f64; 3], rho: f64) -> Result<(), Error> {
        if let Some(depth) = self.base.depth_m {
            let mut max_m = f64::INFINITY;
            for line in lines {
                let mass_per_m = multiply(area(h, line.n), rho)?;
                let available = line.mass_kg[..3].iter().map(|mass| mass / mass_per_m).sum();
                max_m = max_m.min(available);
            }
            if !depth.is_normal() || depth <= 0. || depth > max_m * (1. + 32. * f64::EPSILON) {
                return Err(Error::InvalidWallStripDepth { max_m });
            }
            for (i, line) in lines.iter().enumerate() {
                let parents = self.resolution(i).parents(line, h, rho)?;
                let inner = parents[..3].iter().map(|p| p.len()).sum();
                self.longest = self.longest.max(inner);
                self.scalars = self
                    .scalars
                    .checked_add(inner)
                    .ok_or(Error::CapacityOverflow)?;
            }
        } else {
            self.longest = 3 * self.base.split;
        }
        if self.splits.is_empty() {
            self.scalars = lines
                .len()
                .checked_mul(self.longest)
                .ok_or(Error::CapacityOverflow)?;
        }
        Ok(())
    }

    // Endpoint shear needs random access to each wall-adjacent layer.
    // For compact profiles put those values first, then store each
    // column's remaining inner layers in sweep order without padding.
    pub(super) fn first_stride(&self) -> usize {
        if self.splits.is_empty() {
            self.longest
        } else {
            1
        }
    }

    pub(super) fn prefix_len(&self) -> usize {
        self.splits.len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Axis, Strip, WallStrips, Workspace, partition};
    use super::Error;
    use crate::voxel_material::viscosity::cut::reconstruction::alignment::empty_plate;

    const LIMIT: usize = 32 << 20;
    const FINE: usize = 16;
    const REDUCED: usize = 4;

    #[test]
    fn minimum_splits_only_the_refined_part_of_a_cut_parent_on_both_grades() {
        let s = empty_plate(32, 0.875);
        let depth = 1. / 512.;
        let build = |minimum, limit| {
            WallStrips::graded_to_depth_with_minimum(
                &s,
                FINE,
                REDUCED,
                depth,
                minimum,
                limit,
                |p| p.tangent == Axis::X,
            )
        };
        let (base, _, _, _) = build(1, LIMIT).unwrap();
        let (mixed, accepted, trial, bytes) = build(REDUCED, LIMIT).unwrap();
        assert_eq!(accepted.minimum, REDUCED);
        assert_eq!(trial.minimum, REDUCED);
        assert_eq!(base.profile_scalars(), 4 * base.columns());
        let mut cut = [0_usize; 2];
        // The transition is inside every first parent. Y walls cut the
        // cell at 1/8 or 7/8. X and Z walls are exactly grid aligned.
        for (i, line) in mixed.layout.lines.iter().enumerate() {
            let resolution = mixed.plan.resolution(i);
            let parents = resolution.parents(line, s.grid.spacing(), 2.).unwrap();
            let count = if line.n == Axis::Y.index() {
                cut[usize::from(resolution.split == FINE)] += 1;
                REDUCED
            } else {
                1
            };
            assert_eq!(parents.map(|p| p.len()), [count + 1, 1, 1, 1]);
            assert_eq!(parents[0].layer(count).0, parents[0].depth - depth);
            let width = depth / count as f64;
            for layer in 0..count {
                assert_eq!(parents[0].layer(layer).0, width);
            }
            for cell in line.cells {
                let c = accepted
                    .contacts(cell)
                    .iter()
                    .find(|c| c.line == i)
                    .unwrap();
                assert_eq!(c.distance, 0.5 * width);
            }
        }
        assert!(cut.into_iter().all(|count| count > 0));
        let affected = cut.iter().sum::<usize>();
        assert!(affected < mixed.columns());
        let slots = base.profile_scalars() + (REDUCED - 1) * affected;
        assert_eq!(mixed.profile_scalars(), slots);
        assert_eq!(accepted.deviations.len(), slots);
        assert_eq!(trial.deviations.len(), slots);
        assert_eq!(build(REDUCED, bytes).unwrap().3, bytes);
        assert!(matches!(
            build(REDUCED, bytes - 1),
            Err(Error::BufferLimit { required, .. }) if required == bytes
        ));
    }

    #[test]
    fn minimum_respects_wet_roundoff_and_leaves_later_parents_unchanged() {
        let s = empty_plate(16, 0.);
        let h = 1. / 16.;
        let (wall, _, _, _) = WallStrips::graded_to_depth_with_minimum(
            &s,
            FINE,
            REDUCED,
            h / 64.,
            REDUCED,
            LIMIT,
            |_| true,
        )
        .unwrap();
        let mut line = wall.layout.lines[0];
        let mut resolution = wall.plan.resolution(0);
        for (eps, count) in [(0., 1), (128., 1), (129., REDUCED)] {
            line.wet = 1. - eps * f64::EPSILON;
            line.mass_kg[0] = line.mass_kg[1] * line.wet;
            let p = resolution.parents(&line, s.grid.spacing(), 2.).unwrap();
            assert_eq!(p[0].len(), count + 1);
        }
        // A short refined segment in parent two retains a single layer.
        // Enough natural layers in parent one must not be coarsened.
        for (wet, expected) in [(0.125, REDUCED), (0.5, FINE / 2)] {
            line.wet = wet;
            line.mass_kg[0] = line.mass_kg[1] * wet;
            resolution.depth_m = Some((wet + 1. / 64.) * h);
            let p = resolution.parents(&line, s.grid.spacing(), 2.).unwrap();
            assert_eq!(p.map(|v| v.len()), [expected, 2, 1, 1]);
            assert_eq!(p[1].layer(0).0, h / 64.);
            assert_eq!(p[1].layer(1).0, h * 63. / 64.);
        }
        // The original half-width can be normal while subdivision
        // makes the wall sample distance too small to represent normally.
        resolution.depth_m = Some(2. * f64::MIN_POSITIVE);
        assert!(matches!(
            resolution.parents(&line, s.grid.spacing(), 2.),
            Err(Error::ArithmeticFailure)
        ));
        resolution.minimum = 1;
        assert!(resolution.parents(&line, s.grid.spacing(), 2.).is_ok());
    }

    #[test]
    fn constant_grades_keep_the_uniform_payload_and_requested_upper_count() {
        let s = empty_plate(32, 0.);
        let depth = 1. / 32.;
        for split in [FINE, REDUCED] {
            let (uniform, _, _, bytes) =
                WallStrips::to_depth(&s, true, split, depth, LIMIT).unwrap();
            let (graded, accepted, trial, used) =
                WallStrips::graded_to_depth(&s, FINE, REDUCED, depth, bytes, |_| split == FINE)
                    .unwrap();
            assert_eq!(bytes, used);
            assert_eq!(accepted.split, FINE);
            assert_eq!(trial.split, FINE);
            assert_eq!(graded.profile_scalars(), uniform.profile_scalars());
            assert_eq!(graded.profile_scalars(), accepted.deviations.len());
            assert_eq!(graded.profile_scalars(), trial.deviations.len());
            assert_eq!(graded.plan.splits.capacity(), 0);
        }
    }

    #[test]
    fn graded_storage_charges_one_count_and_two_exact_mode_arrays() {
        let s = empty_plate(32, 0.);
        let depth = 1. / 32.;
        let build = |limit| {
            WallStrips::graded_to_depth(&s, FINE, REDUCED, depth, limit, |p| p.tangent == Axis::X)
        };
        let (mixed, accepted, trial, bytes) = build(LIMIT).unwrap();
        let (uniform, _, _, full) = WallStrips::to_depth(&s, true, FINE, depth, LIMIT).unwrap();
        // The depth spans one Y volume or half an X/Z volume. The latter
        // needs one extra remainder before the two ordinary inner parents.
        let mut expected = 0;
        for line in &mixed.layout.lines {
            let split = if line.t == 0 { FINE } else { REDUCED };
            expected += if line.n == 1 {
                split + 2
            } else {
                split / 2 + 3
            };
        }
        assert_eq!(mixed.profile_scalars(), expected);
        assert_eq!(accepted.deviations.len(), expected);
        assert_eq!(trial.deviations.len(), expected);
        assert_eq!(uniform.profile_scalars(), mixed.columns() * (FINE + 2));
        let saved = 2 * size_of::<f64>() * (uniform.profile_scalars() - expected);
        assert_eq!(bytes + saved, full + mixed.columns());
        assert_eq!(build(bytes).unwrap().3, bytes);
        assert!(matches!(
            build(bytes - 1),
            Err(Error::BufferLimit { required, .. }) if required == bytes
        ));
    }

    #[test]
    fn packed_history_matches_independent_columns_with_different_initial_modes() {
        let mut start = empty_plate(16, 0.);
        let mut trial = empty_plate(16, 0.);
        let h = 1. / 16.;
        let dt = 1. / 4096.;
        let (mut wall, mut accepted, next, _) =
            WallStrips::graded_to_depth(&start, FINE, REDUCED, h, LIMIT, |p| p.positive).unwrap();
        // One zero-mean perturbation per column, spanning the first slot
        // and the start of its variable-length tail. All MAC speeds are zero.
        let seed = |i: usize| (i + 1) as f64 / 1024.;
        let count = |sign: f64| if sign > 0. { FINE } else { REDUCED };
        let mut offset = wall.columns();
        for (i, line) in wall.layout.lines.iter().enumerate() {
            accepted.deviations[i] = seed(i);
            accepted.deviations[offset] = -seed(i);
            offset += count(line.sign) + 1;
        }
        assert_eq!(offset, accepted.deviations.len());
        start.strips = Some(accepted);
        trial.strips = Some(next);
        trial.planar_wall_traction = true;
        let mut ws = Workspace::new(start.geometry(), LIMIT).unwrap();
        let report = wall
            .apply(&mut ws, &start, &mut trial, dt, || false, |_, _, _, _| {})
            .unwrap();
        assert!(report.kinetic_before > 0.);
        assert!(report.identity_error <= report.arithmetic_budget);

        let mut reference = Strip {
            layers: Vec::with_capacity(FINE + 3),
            depth: [0.; 4],
            rho: 2.,
            mu: 0.02,
        };
        let saved = &trial.strips.as_ref().unwrap().deviations;
        offset = wall.columns();
        for (i, line) in wall.layout.lines.iter().enumerate() {
            let split = count(line.sign);
            let parents = partition([2. * h * h * h; 4], 2. * h * h, 1., split, Some(h)).unwrap();
            reference.reset(parents).unwrap();
            reference.layers[0].deviation = seed(i);
            reference.layers[1].deviation = -seed(i);
            let expected = reference.radau([0.; 4], [0.; 4], dt).unwrap();
            assert_eq!(wall.impulse[i], expected.impulse);
            assert_eq!(
                line.faces.map(|f| trial.velocity[line.t][f]),
                expected.means
            );
            assert_eq!(saved[i], reference.layers[0].deviation);
            for layer in &reference.layers[1..split + 2] {
                assert_eq!(saved[offset], layer.deviation);
                offset += 1;
            }
        }
        assert_eq!(offset, saved.len());
    }
}
