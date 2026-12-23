//! Streamwise impulse on unit-density fluid, in N·s. The plate is the
//! only no-slip wall. Both pressure openings are at zero gauge pressure.
use rheon::{
    Axis,
    voxel_material::{OpenMomentum, OpenSstSimulation, VoxelMaterialStepReport},
};

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Impulse {
    pub change: f64,
    pub transport: f64,
    pub pressure: f64,
    pub normal: f64,
    pub shear: f64,
    pub constrained_shear: f64,
    pub dual: f64,
    pub dual_shift: f64,
}

impl Impulse {
    /// Whole-box balance using the flux and force reports.
    pub fn residual(self) -> f64 {
        self.change - (self.transport + self.pressure + self.normal + self.shear)
    }

    /// Staggered balance. The inlet half-cell carries momentum but its
    /// prescribed speed cannot respond to the shear included in the load.
    pub fn closure(self) -> f64 {
        self.change
            - (self.dual + self.pressure + self.normal + self.shear - self.constrained_shear)
    }
}

impl std::ops::AddAssign for Impulse {
    fn add_assign(&mut self, rhs: Self) {
        self.change += rhs.change;
        self.transport += rhs.transport;
        self.pressure += rhs.pressure;
        self.normal += rhs.normal;
        self.shear += rhs.shear;
        self.constrained_shear += rhs.constrained_shear;
        self.dual += rhs.dual;
        self.dual_shift += rhs.dual_shift;
    }
}

// Trapezoidal weights include both X half-cells. Compensate the sum
// because the change can be much smaller than the momentum in the box.
fn momentum(flow: &OpenSstSimulation) -> f64 {
    let state = flow.state();
    let grid = state.geometry();
    let nx = grid.counts()[0];
    let (mut sum, mut correction) = (0., 0.);
    for row in state.velocity(Axis::X).chunks_exact(nx + 1) {
        let ends = 0.5 * (row[0] + row[nx]);
        let increment = (ends + row[1..nx].iter().sum::<f64>()) - correction;
        let next = sum + increment;
        correction = (next - sum) - increment;
        sum = next;
    }
    grid.cell_volume() * sum
}

pub(super) struct Before {
    momentum: f64,
    constrained_force: f64,
    dual_shift_rate: f64,
}

impl Before {
    pub fn measure(flow: &OpenSstSimulation, nu: f64) -> Self {
        let state = flow.state();
        let g = state.geometry();
        let [_, ny, nz] = g.counts();
        let [dx, dy, dz] = g.spacing();
        let mut edge = 0.;
        let mut shift = 0.;
        for z in 0..nz {
            let inlet = |j| state.velocity(Axis::X)[g.face_index(Axis::X, [0, j, z]).unwrap()];
            edge += inlet(0);
            // With forward flow the shared link carries the prescribed u
            // at the midpoint between the first two X faces. Continuity
            // in column zero and summation by parts leave just v times
            // the inlet jumps. The top term cancels the omitted half-tile.
            for j in 1..ny {
                let v = state.velocity(Axis::Y)[g.face_index(Axis::Y, [0, j, z]).unwrap()];
                shift += v * (inlet(j) - inlet(j - 1));
            }
        }
        Self {
            momentum: momentum(flow),
            constrained_force: -nu * dx * dz * edge / dy,
            dual_shift_rate: 0.5 * dx * dz * shift,
        }
    }

    pub fn finish(
        self,
        flow: &OpenSstSimulation,
        step: &VoxelMaterialStepReport,
        audit: &OpenMomentum,
    ) -> Impulse {
        let state = flow.state();
        let grid = state.geometry();
        let [_, dy, dz] = grid.spacing();
        let pressure = state.pressure().expect("accepted interval pressure");
        let inlet: f64 = pressure
            .chunks_exact(grid.counts()[0])
            .map(|row| row[0])
            .sum();
        let dt = step.dt;
        Impulse {
            change: momentum(flow) - self.momentum,
            transport: step
                .transport
                .open_exchange
                .iter()
                .flatten()
                .map(|face| face.momentum_in_kg_m_s[0] - face.momentum_out_kg_m_s[0])
                .sum(),
            pressure: dt * dy * dz * inlet,
            shear: -dt * step.viscosity.domain_wall_force_n[1][0][0],
            constrained_shear: dt * self.constrained_force,
            dual_shift: dt * self.dual_shift_rate,
            // Only the solver sees the post-advection strain and each
            // Runge–Kutta stage's actual staggered transfer.
            normal: audit.viscosity_ns[0][0],
            dual: audit.dual_exterior_ns[0],
        }
    }
}
