pub fn upward_crossing_periods(samples: impl IntoIterator<Item = f64>, sample_dt: f64) -> Vec<f64> {
    let mut last_crossing = None;
    let mut periods = Vec::new();
    let mut samples = samples.into_iter();
    let Some(mut before) = samples.next() else {
        return periods;
    };
    for (segment, after) in samples.enumerate() {
        if before < 0.0 && after >= 0.0 {
            let crossing = (segment as f64 - before / (after - before)) * sample_dt;
            if let Some(previous) = last_crossing {
                periods.push(crossing - previous);
            }
            last_crossing = Some(crossing);
        }
        before = after;
    }
    periods
}
