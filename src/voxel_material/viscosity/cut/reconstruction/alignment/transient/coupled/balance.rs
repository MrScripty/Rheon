//! Body-force work is exact for a uniform kick to each MAC mean.
//! Its zero-mean sublayers contribute no cross term to that work.
use super::*;

// Millions of identical kicks on the finer grids can accumulate more
// rounding error than the wall impulse being checked. Sum the audit
// independently of the solver and keep its absolute tolerance fixed.
#[derive(Clone, Copy, Default)]
pub(super) struct Momentum {
    sum: f64,
    carry: f64,
}

impl Momentum {
    pub fn add(&mut self, value: f64) {
        let y = value - self.carry;
        let next = self.sum + y;
        self.carry = (next - self.sum) - y;
        self.sum = next;
    }

    pub fn total(self) -> f64 {
        self.sum
    }
}

#[derive(Default)]
pub(super) struct Balance {
    expected: [Momentum; 3],
    energy: f64,
    pub impulse: [f64; 3],
    pub loss: f64,
    pub damping: f64,
    pub work_error: f64,
    pub source_work: f64,
    pub reset_work: f64,
    pub kick_work: f64,
    pub correction: f64,
}

impl Balance {
    pub fn kick(&mut self, d: usize, mass: f64, u: &mut f64, du: f64) {
        self.expected[d].add(mass * du);
        let work = mass * du * (*u + 0.5 * du);
        self.kick_work += work;
        self.energy += work;
        *u += du;
    }

    pub fn initial(faces: &[Vec<Face>; 3]) -> Self {
        let mut b = Self::default();
        for (d, row) in faces.iter().enumerate() {
            for f in row {
                b.expected[d].add(f.mass * f.initial);
                b.energy += 0.5 * f.mass * f.initial.powi(2);
            }
        }
        b
    }

    pub fn advance(&mut self, dt: f64, r: &ViscosityReport, normal: [f64; 3]) {
        for (d, f) in normal.into_iter().enumerate() {
            let wall = dt * r.wall_reaction.force_n[d];
            self.impulse[d] += wall;
            self.expected[d].add(dt * (f + r.constrained_solid_shear_n[d]) - wall);
        }
        self.check_energy(r.kinetic_before);
        // These stationary plates have no other prescribed work. The
        // stage impulse and its removal cancel in momentum, and generally
        // act at different velocities in the energy balance.
        let strip_work = r.strip_source_work_j + r.strip_reset_work_j;
        assert!((r.prescribed_work_j - strip_work).abs() <= r.arithmetic_budget);
        self.source_work += r.strip_source_work_j;
        self.reset_work += r.strip_reset_work_j;
        self.correction += r.explicit_correction_j;
        self.energy += strip_work;
        self.loss += dt * r.dissipation;
        self.damping += r.implicit_damping_j;
        self.energy += r.explicit_correction_j - dt * r.dissipation - r.implicit_damping_j;
        self.check_energy(r.kinetic_after);
    }

    pub fn check_energy(&mut self, measured: f64) {
        let error = (self.energy - measured).abs();
        assert!(error < 1e-12, "work error {error} J");
        self.work_error = self.work_error.max(error);
    }

    pub fn finish<const N: usize>(&self, actual: [f64; N]) -> f64 {
        let residual = actual
            .into_iter()
            .zip(self.expected.map(Momentum::total))
            .map(|(a, b)| (a - b).abs())
            .fold(0., f64::max);
        assert!(residual < 1e-12, "momentum residual {residual:e} N s");
        residual
    }
}

// Track all X masses once. Only the upper fluid receives the prescribed
// acceleration. A wet cell with one blocked X face contributes a separate
// normal reaction at its free X face, -2 mu V u / dx².
pub(super) struct UpperFluid {
    active: Vec<(usize, f64, bool)>,
    normal: Vec<(usize, f64)>,
}

impl UpperFluid {
    pub fn new(s: &VoxelMaterialState, ramp: bool) -> Self {
        let g = &s.grid;
        let [nx, ny, nz] = g.counts();
        let wet = s.cut_cell_geometry().unwrap().fluid_volumes();
        let (rho, mu) = if ramp { (1., 0.001) } else { (RHO, MU) };
        let mut active = Vec::new();
        let mut normal = Vec::new();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    if !s.face_active(Axis::X, p) {
                        continue;
                    }
                    let f = g.face_unchecked(Axis::X, p);
                    let lo = [(i + nx - 1) % nx, j, k];
                    let hi = [(i + 1) % nx, j, k];
                    let a = wet[g.cell_unchecked(lo)];
                    let b = wet[g.cell_unchecked(p)];
                    active.push((f, 0.5 * rho * (a + b), j >= ny / 2));
                    for (q, v) in [(lo, a), (hi, b)] {
                        if !s.face_active(Axis::X, q) {
                            normal.push((f, -2. * mu * v / g.spacing()[0].powi(2)));
                        }
                    }
                }
            }
        }
        Self { active, normal }
    }

    pub fn accelerate(&self, s: &mut VoxelMaterialState, du: f64, b: &mut Balance) {
        if du == 0. {
            return;
        }
        for &(i, m, upper) in &self.active {
            if upper {
                b.kick(0, m, &mut s.velocity[0][i], du);
            }
        }
        s.periodic.copy_seam(&s.grid, Axis::X, &mut s.velocity[0]);
    }

    pub fn normal(&self, s: &VoxelMaterialState) -> [f64; 3] {
        [
            self.normal.iter().map(|&(i, k)| k * s.velocity[0][i]).sum(),
            0.,
            0.,
        ]
    }

    pub fn momentum(&self, s: &VoxelMaterialState) -> [f64; 1] {
        [self
            .active
            .iter()
            .map(|&(i, m, _)| m * s.velocity[0][i])
            .sum()]
    }
}
