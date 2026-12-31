//! First trial of a step around bodies that must not move far. A thin blade can
//! pass a whole voxel in the requested time in every step. The same trials would
//! then fail each time, and each costs almost as much as the step.

/// Steps in a row with a refused pose before the trials get shorter. A single
/// unresolved pose says nothing about the next step.
const STEPS: u32 = 2;
/// Largest ratio between consecutive trials then.
const GROWTH: f64 = 1.3;

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Pace {
    /// Steps in a row with a refused pose. Keeps its value while the trials
    /// are shorter than requested.
    count: u32,
    /// Longest duration known to work since then.
    dt: f64,
}

impl Pace {
    /// Whether refused poses keep the steps short.
    pub(super) fn limited(self) -> bool {
        self.count >= STEPS
    }

    /// First trial of a step of up to `max_dt`.
    pub(super) fn first(self, max_dt: f64) -> f64 {
        if !self.limited() {
            max_dt
        } else {
            max_dt.min(GROWTH * self.dt)
        }
    }

    /// After a step that took `dt` instead of up to `max_dt`.
    pub(super) fn accept(&mut self, max_dt: f64, dt: f64, refused: bool) {
        if refused {
            self.count = self.count.saturating_add(1);
            self.dt = dt;
        } else if self.count < STEPS {
            self.count = 0;
        } else if dt > self.dt {
            // A shorter request, as for the last step of a run, changes nothing.
            self.dt = dt;
            if dt == max_dt {
                self.count = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_repeated_refusals_shorten_the_first_trial() {
        let mut pace = Pace::default();
        assert_eq!(pace.first(1.), 1.);
        pace.accept(1., 0.5, true);
        assert_eq!(pace.first(1.), 1.);
        pace.accept(1., 1., false);
        pace.accept(1., 0.5, true);
        assert_eq!(pace.first(1.), 1.);
        pace.accept(1., 0.5, true);
        assert_eq!(pace.first(1.), 0.65);
        assert!(pace.limited());
        // A short request does not count.
        pace.accept(0.1, 0.1, false);
        assert_eq!(pace.first(1.), 0.65);
        // The trials grow until the whole request passes again.
        let mut steps = 0;
        while pace.first(1.) < 1. {
            pace.accept(1., pace.first(1.), false);
            steps += 1;
        }
        assert_eq!(steps, 2);
        pace.accept(1., 1., false);
        pace.accept(1., 0.5, true);
        assert_eq!(pace.first(1.), 1.);
    }
}
