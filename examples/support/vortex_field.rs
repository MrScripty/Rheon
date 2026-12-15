//! Exact MAC averages and an independent physical-cell quadrature for
//! the periodic, translating, planar Taylor–Green solution.
use super::{Axis, Result, State, WallBlock};
use std::f64::consts::{PI, TAU};

pub const VOLUME: f64 = 0.25;
pub const SPEED: f64 = 0.25;
pub const NU: f64 = 1. / 256.;
pub const END: f64 = 1. / 16.;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

pub fn amplitude(t: f64) -> f64 {
    0.5 * (-2. * TAU.powi(2) * NU * t).exp()
}

// Each face is constant in z. Its other tangential direction averages
// one sine or cosine over a width h. The mean normal speeds give exactly
// zero discrete divergence on either level, up to rounding.
pub fn field(h: f64, time: f64) -> impl Fn(Axis, [f64; 3]) -> f64 {
    translated(h, time, SPEED)
}

pub fn translated(h: f64, time: f64, speed: f64) -> impl Fn(Axis, [f64; 3]) -> f64 {
    let a = amplitude(time) * (PI * h).sin() / (PI * h);
    move |axis, [x, y, _]| {
        let x = TAU * (x - speed * time) + 0.37;
        let y = TAU * y + 0.23;
        match axis {
            Axis::X => speed + a * x.sin() * y.cos(),
            Axis::Y => -a * x.cos() * y.sin(),
            Axis::Z => 0.,
        }
    }
}

// Construct a coarse mean from the same pair of exact fine averages.
// In a tile carrying counterflow the mean can be far smaller than either
// value. Using identical fine coordinates avoids cancellation of unrelated
// rounding errors in the initial tile compatibility test.
pub fn coarse_seed(n: usize, speed: f64) -> impl Fn(Axis, [f64; 3]) -> f64 {
    let h = 1. / n as f64;
    let fine = translated(h, 0., speed);
    move |axis, p| {
        let tangent = match axis {
            Axis::X => 1,
            Axis::Y => 0,
            Axis::Z => return 0.,
        };
        let value = |s: f64| {
            let mut q = p;
            q[tangent] = ((p[tangent] / h).round() + s * 0.5) * h;
            fine(axis, q)
        };
        0.5 * value(-1.) + 0.5 * value(1.)
    }
}

#[derive(Clone, Copy, Default)]
struct Sum {
    value: f64,
    carry: f64,
}
impl Sum {
    fn add(&mut self, x: f64) {
        let y = x - self.carry;
        let t = self.value + y;
        self.carry = (t - self.value) - y;
        self.value = t;
    }
}

#[derive(Default)]
pub struct Sample {
    energy: Sum,
    momentum: [Sum; 3],
    square: Sum,
    pub maximum: f64,
    interface: Sum,
    pub interface_max: f64,
    area: Sum,
    volume: Sum,
}

impl Sample {
    pub fn energy(&self) -> f64 {
        self.energy.value
    }
    pub fn momentum(&self) -> [f64; 3] {
        self.momentum.map(|s| s.value)
    }
    pub fn rms(&self) -> f64 {
        (self.square.value / VOLUME).sqrt()
    }
    pub fn interface_rms(&self) -> f64 {
        if self.area.value == 0. {
            0.
        } else {
            (self.interface.value / self.area.value).sqrt()
        }
    }
    pub fn check(&self, nested: bool) -> Result<()> {
        let expected_area = if nested { 2. * VOLUME } else { 0. };
        if (self.area.value - expected_area).abs() > 1e-13
            || (self.volume.value - VOLUME).abs() > 1e-13
        {
            return Err("incomplete nonoverlapping vortex quadrature".into());
        }
        Ok(())
    }

    // Sum by cell rather than by unique face. Each cell owns half of
    // both adjacent normal samples, also at seams and on artificial ends.
    pub fn region(&mut self, state: &State, covered: Option<WallBlock>) -> Result<()> {
        self.visit(state, covered, |_, _, _, _| {})
    }

    pub fn visit(
        &mut self,
        state: &State,
        covered: Option<WallBlock>,
        mut observe: impl FnMut(usize, usize, f64, f64),
    ) -> Result<()> {
        let grid = state.geometry();
        let [nx, ny, nz] = grid.counts();
        let exact = field(grid.spacing()[0], state.time());
        let dv = grid.cell_volume();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    if covered.is_some_and(|b| (b.lower()[0]..b.upper()[0]).contains(&i)) {
                        continue;
                    }
                    self.volume.add(dv);
                    for (d, axis) in AXES.into_iter().enumerate() {
                        for side in [0, 1] {
                            let mut p = [i, j, k];
                            p[d] += side;
                            let u = state.velocity(axis)[grid.face_index(axis, p).ok_or("face")?];
                            let err =
                                (u - exact(axis, grid.face_position(axis, p).ok_or("position")?))
                                    .abs();
                            self.energy.add(0.25 * dv * u * u);
                            self.momentum[d].add(0.5 * dv * u);
                            self.square.add(0.5 * dv * err * err);
                            observe(i, d, err, 0.5 * dv);
                            self.maximum = self.maximum.max(err);
                            if d == 0 && state.refinement_axes()[0] && (p[0] == 0 || p[0] == nx) {
                                let area = dv / grid.spacing()[0];
                                self.area.add(area);
                                self.interface.add(area * err * err);
                                self.interface_max = self.interface_max.max(err);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

// Independent of the viscous energy report. On the uniform periodic
// grid count each pressure gradient exactly once, including wrapped links.
pub fn pressure(state: &State, dt: f64) -> Result<(f64, f64)> {
    let grid = state.geometry();
    let n = grid.counts();
    let p = state.pressure().ok_or("no accepted pressure")?;
    let mut work = Sum::default();
    let mut loss = Sum::default();
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let q = [i, j, k];
                let high = p[grid.cell_index(q).ok_or("cell")?];
                for (d, axis) in AXES.into_iter().enumerate() {
                    let mut lo = q;
                    lo[d] = (lo[d] + n[d] - 1) % n[d];
                    let du =
                        dt * (p[grid.cell_index(lo).ok_or("low cell")?] - high) / grid.spacing()[d];
                    let u =
                        state.velocity(axis)[grid.face_index(axis, q).ok_or("gradient face")?];
                    work.add(grid.cell_volume() * du * u);
                    loss.add(0.5 * grid.cell_volume() * du * du);
                }
            }
        }
    }
    Ok((work.value, loss.value))
}
