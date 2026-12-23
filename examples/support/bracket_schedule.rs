//! Match the accepted clock across bracket runs without bypassing stability limits.
use super::bracket_traction::{STRIP_COLUMN, subdivisions};
use std::{error::Error, fs::File, io::Read, path::Path};

const LEGACY: &str = "step,time_s,dt_s,pressure_x_n,viscous_x_n,reaction_x_n,expanded";
pub const HEADER: &str =
    "step,time_s,dt_s,pressure_x_n,viscous_x_n,reaction_x_n,expanded,transfer_x_ns";
pub const OPEN: &str = "step,time_s,dt_s,pressure_x_n,viscous_x_n,inlet_net_m3,outlet_out_m3,outlet_backflow_m3,expanded";
const MAX_STEPS: usize = 4096;
const MAX_ROWS: usize = 8 * MAX_STEPS;
const MAX_BYTES: usize = 256 * MAX_ROWS;

struct Interval {
    time: f64,
    dt: f64,
}

pub struct Schedule {
    pub end: f64,
    steps: usize,
    replay: Option<Vec<Interval>>,
}

impl Schedule {
    pub fn new(
        steps: Option<usize>,
        end: f64,
        path: Option<&Path>,
    ) -> Result<Self, Box<dyn Error>> {
        if steps.is_some() && path.is_some() {
            return Err("choose either --steps or --schedule".into());
        }
        let steps = steps.unwrap_or(32);
        if !(1..=MAX_STEPS).contains(&steps) {
            return Err("use 1 to 4096 nominal intervals".into());
        }
        if !end.is_finite() || end <= 0. || (path.is_none() && end / steps as f64 == 0.) {
            return Err(
                "use a finite positive --end-time in seconds with representable intervals".into(),
            );
        }
        let replay = if let Some(path) = path {
            let mut csv = String::new();
            File::open(path)?
                .take(MAX_BYTES as u64 + 1)
                .read_to_string(&mut csv)?;
            Some(parse(&csv, end)?)
        } else {
            None
        };
        Ok(Self { end, steps, replay })
    }

    pub fn request(&self, count: usize, time: f64) -> Result<f64, Box<dyn Error>> {
        if let Some(rows) = &self.replay {
            return Ok(rows.get(count).ok_or("schedule exhausted")?.dt);
        }
        if count >= 8 * self.steps {
            return Err("step budget exhausted".into());
        }
        let cap = self.end / self.steps as f64;
        // Fold a few ulps into the final interval to avoid a near-zero pressure solve.
        let remaining = self.end - time;
        Ok(
            if remaining <= cap + 16. * self.steps as f64 * f64::EPSILON * self.end {
                remaining
            } else {
                cap
            },
        )
    }

    // Check before writing any force samples from this step. A smaller accepted
    // step changes the pressure history even if a later step catches up.
    pub fn check(&self, count: usize, time: f64, dt: f64) -> Result<(), Box<dyn Error>> {
        if let Some(rows) = &self.replay {
            let expected = rows.get(count).ok_or("schedule exhausted")?;
            if dt != expected.dt || time != expected.time {
                return Err(format!(
                    "schedule mismatch at step {}. Requested dt={:e} s and endpoint={:e} s, accepted dt={dt:e} s and endpoint={time:e} s",
                    count + 1, expected.dt, expected.time
                ).into());
            }
        }
        Ok(())
    }
}

fn parse(csv: &str, end: f64) -> Result<Vec<Interval>, Box<dyn Error>> {
    if csv.len() > MAX_BYTES {
        return Err("schedule exceeds 8 MiB".into());
    }
    let mut lines = csv.lines();
    let header_line = lines.next().ok_or("missing bracket history CSV header")?;
    let (header, strips) = match (header_line, header_line.strip_suffix(STRIP_COLUMN)) {
        (name @ (HEADER | LEGACY | OPEN), None) => (name, false),
        (_, Some(name @ (HEADER | OPEN))) => (name, true),
        _ => return Err("expected a Rheon bracket history CSV header".into()),
    };
    let mut rows = Vec::new();
    let mut previous = 0.;
    let mut split = None;
    for line in lines {
        if rows.len() == MAX_ROWS {
            return Err("schedule exceeds 32768 intervals".into());
        }
        let step = rows.len() + 1;
        let row = if strips {
            let (row, value) = line.rsplit_once(',').ok_or("missing wall strip count")?;
            let n = subdivisions(value).ok_or("invalid wall strip count")?;
            if *split.get_or_insert(n) != n {
                return Err("changing wall strip count in schedule".into());
            }
            row
        } else {
            line
        };
        let interval = parse_row(row, step, previous, header, strips)
            .ok_or_else(|| format!("invalid bracket schedule at step {step}"))?;
        previous = interval.time;
        rows.push(interval);
    }
    if rows.is_empty() || previous != end {
        return Err(format!("schedule must reach exactly {end:e} s, got {previous:e} s").into());
    }
    Ok(rows)
}

fn parse_row(
    line: &str,
    step: usize,
    previous: f64,
    header: &str,
    strips: bool,
) -> Option<Interval> {
    let mut fields = line.split(',');
    if fields.next()?.parse::<usize>().ok()? != step {
        return None;
    }
    let number = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite());
    let time = number(fields.next()?)?;
    let dt = number(fields.next()?)?;
    // The writer round-trips both fields. Repeat the solver's addition
    // exactly, since subtracting adjacent endpoints can change dt.
    if dt <= 0. || time <= previous || previous + dt != time {
        return None;
    }
    let force = number(fields.next()?)? + number(fields.next()?)?;
    let expanded = |flag: &str| match flag {
        "0" => Some(false),
        "1" if !strips => Some(true),
        _ => None,
    };
    if header == OPEN {
        let inlet = number(fields.next()?)?;
        let out = number(fields.next()?)?;
        let backflow = number(fields.next()?)?;
        expanded(fields.next()?)?;
        if !force.is_finite()
            || inlet < 0.
            || out < 0.
            || backflow < 0.
            || !(inlet - (out - backflow)).is_finite()
            || fields.next().is_some()
        {
            return None;
        }
        return Some(Interval { time, dt });
    }
    let gap = force - number(fields.next()?)?;
    let expanded = expanded(fields.next()?)?;
    let jump = if header == HEADER {
        number(fields.next()?)?
    } else {
        0.
    };
    if fields.next().is_some() || (!expanded && jump != 0.) || !(gap - jump / dt).is_finite() {
        return None;
    }
    Some(Interval { time, dt })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_history_versions_preserve_every_accepted_dt() {
        for (header, tail) in [(LEGACY, ""), (HEADER, ",0")] {
            let csv = format!(
                "{header}\r\n1,0.1,0.1,1,0,0,0{tail}\r\n2,0.30000000000000004,0.2,1,0,1,1{tail}\r\n"
            );
            let end = 0.1 + 0.2;
            let run = Schedule {
                end,
                steps: 32,
                replay: Some(parse(&csv, end).unwrap()),
            };
            assert_eq!(run.request(0, 0.).unwrap(), 0.1);
            assert_eq!(run.request(1, 0.1).unwrap(), 0.2);
            assert_ne!(end - 0.1, 0.2);
            assert!(run.request(2, end).is_err());
            run.check(1, end, 0.2).unwrap();
            assert!(run.check(1, end, 0.2_f64.next_down()).is_err());
            assert!(run.check(1, end.next_up(), 0.2).is_err());
        }
    }

    #[test]
    fn strip_clocks_require_a_constant_subdivision_count_and_no_growth() {
        for (base, fields) in [(HEADER, "0,0,0"), (OPEN, "1,1,0,0")] {
            let csv = format!(
                "{base},wall_strips\n1,0.1,0.1,1,0,{fields},8\n2,0.30000000000000004,0.2,1,0,{fields},"
            );
            let end = 0.1 + 0.2;
            let rows = parse(&format!("{csv}8"), end).unwrap();
            assert_eq!(rows[1].dt, 0.2);
            for last in ["", "1", "4", "33", "8,8", "invalid"] {
                assert!(parse(&format!("{csv}{last}"), end).is_err());
            }
        }
        for line in [
            format!("{HEADER},wall_strips\n1,1,1,0,0,0,1,0,8"),
            format!("{OPEN},wall_strips\n1,1,1,0,0,1,1,0,1,8"),
            format!("{LEGACY},wall_strips\n1,1,1,0,0,0,0,8"),
        ] {
            assert!(parse(&line, 1.).is_err());
        }
    }

    #[test]
    fn rejects_missing_or_invalid_history_data() {
        let first = format!("{HEADER}\n1,1,1,0,0,0,0,0\n");
        assert!(parse("", 2.).is_err());
        assert!(parse(HEADER, 2.).is_err());
        assert!(parse(&first, 2.).is_err());
        for row in [
            "3,2,1,0,0,0,0,0",
            "2,2,0.999,0,0,0,0,0",
            "2,1,0,0,0,0,0,0",
            "2,2,1,0,NaN,0,0,0",
            "2,2,1,0,0,inf,0,0",
            "2,2,1,0,0,0,2,0",
            "2,2,1,0,0,0,0,1",
            "2,2,1,0,0,0,1",
            "2,2,1,0,0,0,1,0,0",
        ] {
            assert!(parse(&format!("{first}{row}"), 2.).is_err(), "{row}");
        }
    }

    #[test]
    fn open_history_accepts_backflow_and_validates_volumes() {
        let prefix = format!("{OPEN}\n1,0.5,0.5,-2,1,");
        let rows = parse(&format!("{prefix}1,1.25,0.25,1"), 0.5).unwrap();
        assert_eq!(rows[0].dt, 0.5);
        for tail in [
            "-1,1,0,1",
            "1,-1,0,1",
            "1,1,-1,0",
            "1,NaN,0,1",
            "1,1,0",
            "1,1,0,2",
            "1,1,0,1,0",
        ] {
            assert!(parse(&format!("{prefix}{tail}"), 0.5).is_err());
        }
    }

    #[test]
    fn nominal_intervals_allow_stability_caps_and_hit_the_endpoint() {
        for end in [0., -1., f64::INFINITY, f64::NAN] {
            assert!(Schedule::new(None, end, None).is_err());
        }
        let run = Schedule::new(Some(10), 1., None).unwrap();
        run.check(0, 0.05, 0.05).unwrap();
        let mut time = 0.;
        for i in 0..10 {
            time += run.request(i, time).unwrap();
        }
        assert_eq!(time, 1.);
        assert!(run.request(80, 0.99).is_err());
    }
}
