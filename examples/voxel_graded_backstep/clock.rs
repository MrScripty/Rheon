//! Stream the exact accepted intervals from a prior run or a three-column
//! table. A replay makes one attempt per row and retains all stability checks.
use super::{Result, positive};
use std::io::{BufRead, Read};

pub(super) const BUDGETS: &str = "step,time,dt,attempts,div_max,momentum_cfl,scalar_cfl,inlet,outlet,net_rate,k_defect,omega_defect,work_residual";
const SHORT: &str = "step,time,dt";
// Enough for all 13 columns even with full decimal notation for tiny f64s.
const MAX_ROW: u64 = 8192;

pub(super) struct Replay<'a> {
    input: &'a mut dyn BufRead,
    row: String,
    full: bool,
}

impl<'a> Replay<'a> {
    pub(super) fn new(input: &'a mut dyn BufRead) -> Result<Self> {
        let mut replay = Self {
            input,
            row: String::new(),
            full: false,
        };
        replay.full = match replay.line()? {
            SHORT => false,
            BUDGETS => true,
            _ => return Err("expected step,time,dt or the graded budgets.csv header".into()),
        };
        Ok(replay)
    }

    fn line(&mut self) -> Result<&str> {
        self.row.clear();
        let n = (&mut self.input)
            .take(MAX_ROW + 1)
            .read_line(&mut self.row)?;
        if n == 0 {
            return Err("unexpected end of clock file".into());
        }
        if n as u64 > MAX_ROW {
            return Err("clock row exceeds 8192 bytes".into());
        }
        Ok(self.row.lines().next().unwrap_or_default())
    }

    pub(super) fn interval(&mut self, step: u64, start: f64, end: f64, dt_max: f64) -> Result<f64> {
        let full = self.full;
        let mut fields = self.line()?.split(',');
        let mut next = || fields.next().ok_or("truncated clock row");
        let index = next()?.parse::<u64>()?;
        let time = next()?.parse::<f64>()?;
        let dt = next()?.parse::<f64>()?;
        if index != step
            || !positive(dt)
            || dt > dt_max
            || !time.is_finite()
            || time <= start
            || time != start + dt
            || time > end
        {
            return Err(format!("invalid replay interval at step {step} from {start} s").into());
        }
        // Extra diagnostics never set the clock. Validate the full row so
        // a truncated or malformed budgets file cannot pass as a schedule.
        if full {
            if next()?.parse::<u32>()? == 0 {
                return Err("expected a positive attempt count".into());
            }
            for _ in 0..9 {
                if !next()?.parse::<f64>()?.is_finite() {
                    return Err("nonfinite replay diagnostic".into());
                }
            }
        }
        if fields.next().is_some() {
            return Err("extra field in clock row".into());
        }
        Ok(dt)
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        if !self.input.fill_buf()?.is_empty() {
            return Err("extra clock rows after the final sample".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_second(csv: &str) -> Result<()> {
        let mut input = csv.as_bytes();
        let mut clock = Replay::new(&mut input)?;
        let mut time = 0.;
        let mut step = 0;
        while time < 1. {
            step += 1;
            time += clock.interval(step, time, 1., 0.75)?;
        }
        clock.finish()
    }

    #[test]
    fn clock_requires_complete_exact_intervals_and_a_final_endpoint() -> Result<()> {
        one_second("step,time,dt\r\n1,0.75,0.75\r\n2,1,0.25")?;
        for rows in [
            "",
            "1,0.5,0.5\n",
            "1,0.5,0.5\n2,1",
            "1,0.5,0.5,x\n2,1,0.5",
            "1,0.5,0.5\n1,1,0.5",
            "2,0.5,0.5\n3,1,0.5",
            "1,0.5,0.5\n2,0.5,1e-300\n3,1,0.5",
            "1,0.5,0.5\n2,1,0.5\n3,1.5,0.5",
            "1,0.5,0.5\n2,1,0.5\n\n",
            "1,0.5,0.5\n2,1.125,0.625",
            "1,0.5,0.5\n2,1,0.4999999999999999",
            "1,1,1",
            "1,0.5,0",
            "1,0.5,-0.5",
            "1,0.5,NaN",
            "1,inf,inf",
            "1,NaN,0.5",
        ] {
            assert!(one_second(&format!("{SHORT}\n{rows}")).is_err(), "{rows:?}");
        }
        Ok(())
    }

    #[test]
    fn clock_rejects_wrong_headers_malformed_budgets_and_oversized_rows() {
        for header in ["step,time,dt,attempts", "step,t,dt", "step,time,dt "] {
            assert!(one_second(&format!("{header}\n1,0.5,0.5\n2,1,0.5")).is_err());
        }
        for row in [
            "1,0.5,0.5",
            "1,0.5,0.5,0,0,0,0,1,1,0,0,0,0",
            "1,0.5,0.5,1,0,0,0,1,1,0,0,0,NaN",
        ] {
            let csv = format!("{BUDGETS}\n{row}\n2,1,0.5,1,0,0,0,1,1,0,0,0,0");
            assert!(one_second(&csv).is_err());
        }
        let padding = "0".repeat(MAX_ROW as usize);
        let csv = format!("{SHORT}\n1,0.5,0.5{padding}\n2,1,0.5");
        assert!(one_second(&csv).is_err());
    }
}
