//! Plane means use arithmetic interpolation of each component to the cell
//! centre. Kinetic energy retains the actual staggered velocities.
use super::Result;
use rheon::{
    Axis,
    voxel_material::{VoxelMaterialState, VoxelMaterialStepReport},
};

pub(super) type Moments = [f64; 7];

pub(super) struct Snapshot {
    pub moments: Vec<Moments>,
    pub kinetic: f64,
    pub bulk: f64,
}

impl Snapshot {
    pub fn read(state: &VoxelMaterialState, volume: f64) -> Result<Self> {
        let [nx, ny, nz] = state.geometry().counts();
        let [u, v, w] = [Axis::X, Axis::Y, Axis::Z].map(|a| state.velocity(a));
        let mut moments = vec![[0.; 7]; ny];
        let mut kinetic = 0.;
        for k in 0..nz {
            for (j, m) in moments.iter_mut().enumerate() {
                let x = (j + ny * k) * (nx + 1);
                let y = (j + (ny + 1) * k) * nx;
                let z = (j + ny * k) * nx;
                if u[x + nx] != u[x] {
                    return Err("X seam mismatch".into());
                }
                for i in 0..nx {
                    if (k == 0 && w[z + i] != w[z + i + nx * ny * nz])
                        || (j == 0 && (v[y + i] != 0. || v[y + ny * nx + i] != 0.))
                    {
                        return Err("Channel seam or wall mismatch".into());
                    }
                    let (a, b, c) = (u[x + i], v[y + i], w[z + i]);
                    kinetic += a * a + b * b + c * c;
                    let p = (a + u[x + i + 1]) * 0.5;
                    let q = (b + v[y + i + nx]) * 0.5;
                    let r = (c + w[z + i + nx * ny]) * 0.5;
                    for (acc, val) in m.iter_mut().zip([p, q, r, p * p, q * q, r * r, p * q]) {
                        *acc += val;
                    }
                }
            }
        }
        if !kinetic.is_finite() || !moments.iter().flatten().all(|m| m.is_finite()) {
            return Err("Nonfinite velocity moment".into());
        }
        for m in moments.iter_mut().flatten() {
            *m /= (nx * nz) as f64
        }
        let bulk = moments.iter().map(|m| m[0]).sum::<f64>() / ny as f64;
        Ok(Self {
            moments,
            kinetic: 0.5 * volume * kinetic / (nx * ny * nz) as f64,
            bulk,
        })
    }
}

pub(super) struct Window {
    pub volume: f64,
    pub nu_mean: f64,
    pub nu_peak: f64,
    layers: Option<Layers>,
    pub drive_impulse: f64,
    pub moments: Vec<Moments>,
    pub wall: [f64; 2],
    pub gravity: f64,
    pub dissipation: f64,
    pub explicit: f64,
    pub advection: f64,
    pub projection: f64,
    pub max_div: f64,
    pub max_impulse_defect: f64,
    pub max_courant: f64,
    pub steps: usize,
    pub retries: usize,
    pub dt_min: f64,
    pub dt_max: f64,
    pub iterations: usize,
    pub elapsed: f64,
}

impl Window {
    pub fn new(ny: usize, volume: f64) -> Self {
        Self {
            volume,
            nu_mean: 0.,
            nu_peak: 0.,
            layers: None,
            drive_impulse: 0.,
            moments: vec![[0.; 7]; ny],
            wall: [0.; 2],
            gravity: 0.,
            dissipation: 0.,
            explicit: 0.,
            advection: 0.,
            projection: 0.,
            max_div: 0.,
            max_impulse_defect: 0.,
            max_courant: 0.,
            steps: 0,
            retries: 0,
            dt_min: f64::INFINITY,
            dt_max: 0.,
            iterations: 0,
            elapsed: 0.,
        }
    }
    pub fn add(
        &mut self,
        before: &Snapshot,
        after: &Snapshot,
        step: &VoxelMaterialStepReport,
        driving: Option<(f64, f64)>,
    ) -> Result<()> {
        let dt = step.dt;
        let v = &step.viscosity;
        let wall = v.domain_wall_force_n[1].map(|f| f[0]);
        // Pressure fluctuations have zero net X impulse on the periodic axis.
        let (drive, body) =
            driving.unwrap_or((self.volume * dt, self.volume * dt * (after.bulk - 0.5 * dt)));
        self.drive_impulse += drive;
        let impulse = drive - dt * (wall[0] + wall[1]);
        let defect = (self.volume * (after.bulk - before.bulk) - impulse).abs();
        if defect > 1e-9 * self.volume * (1. + before.bulk.abs())
            || v.identity_error > v.arithmetic_budget
            || v.work_error.abs() > v.work_budget
        {
            return Err(format!(
                "Channel momentum or viscosity defect at step {} (X {} N s)",
                step.generation, defect
            )
            .into());
        }
        self.max_impulse_defect = self.max_impulse_defect.max(defect);
        for (total, value) in self.wall.iter_mut().zip(wall) {
            *total += dt * value / (self.volume * 0.5)
        }
        self.gravity += body;
        self.dissipation += v.dissipation * dt;
        self.explicit += v.explicit_correction_j;
        self.advection += before.kinetic - v.kinetic_before;
        self.projection += v.kinetic_after + body - after.kinetic;
        for (j, plane) in self.moments.iter_mut().enumerate() {
            for (d, m) in plane.iter_mut().enumerate() {
                *m += 0.5 * dt * (before.moments[j][d] + after.moments[j][d]);
            }
        }
        self.steps += 1;
        self.retries += step.attempts - 1;
        self.iterations += step.projection.pressure.iterations;
        self.elapsed += dt;
        self.dt_min = self.dt_min.min(dt);
        self.dt_max = self.dt_max.max(dt);
        self.max_div = self.max_div.max(step.projection.actual_divergence_max);
        self.max_courant = self.max_courant.max(
            step.transport
                .volume_courant
                .max(step.transport.mass_courant),
        );
        Ok(())
    }
}

pub(super) const LAYER_HEADER: &str = concat!(
    ",layer_start,layer_end,molecular_pa,modeled_pa,advective_pa,pressure_delta,",
    "max_layer_defect,max_residual_l2,max_work_defect_j,device_bytes"
);

struct Layers {
    rows: Vec<[f64; 6]>,
    defect: f64,
    residual: f64,
    work: f64,
    bytes: usize,
}

impl Window {
    pub fn layer(&self, j: usize) -> String {
        let Some(l) = &self.layers else {
            return String::new();
        };
        let [u0, u1, m, e, a, p] = l.rows[j];
        format!(
            ",{u0},{u1},{},{},{},{p},{},{},{},{}",
            m / self.elapsed,
            e / self.elapsed,
            a / self.elapsed,
            l.defect,
            l.residual,
            l.work,
            l.bytes
        )
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn add_device(
        &mut self,
        before: &mut Snapshot,
        flow: &rheon::voxel_material::ResidentChannel,
        s: &rheon::voxel_material::ResidentStep,
    ) {
        let dt = s.dt;
        let l = self.layers.get_or_insert_with(|| Layers {
            rows: before
                .moments
                .iter()
                .map(|r| [r[0], 0., 0., 0., 0., 0.])
                .collect(),
            defect: 0.,
            residual: 0.,
            work: 0.,
            bytes: flow.device_bytes(),
        });
        for (j, p) in flow.planes().iter().enumerate() {
            let row = &mut l.rows[j];
            row[1] = p.moments[0];
            row[2] += dt * p.molecular_pa;
            row[3] += dt * p.modeled_pa;
            row[4] += dt * p.advective_pa;
            row[5] += p.pressure_delta;
            for d in 0..7 {
                self.moments[j][d] += 0.5 * dt * (before.moments[j][d] + p.moments[d]);
            }
            before.moments[j] = p.moments;
        }
        l.defect = l.defect.max(s.max_layer_defect);
        l.residual = l.residual.max(s.pressure_residual_l2);
        l.work = l.work.max(s.work_defect_j);
        before.bulk = s.bulk;
        before.kinetic = s.kinetic_j;
        self.drive_impulse += s.drive_impulse_ns;
        self.max_impulse_defect = self.max_impulse_defect.max(s.impulse_defect_ns);
        for (total, value) in self.wall.iter_mut().zip(s.wall_pa) {
            *total += dt * value
        }
        self.gravity += s.drive_work_j;
        self.dissipation += s.dissipation_j;
        self.explicit += s.explicit_j;
        self.advection += s.advection_loss_j;
        self.projection += s.projection_loss_j;
        self.steps += 1;
        self.retries += s.attempts - 1;
        self.iterations += 1;
        self.elapsed += dt;
        self.dt_min = self.dt_min.min(dt);
        self.dt_max = self.dt_max.max(dt);
        self.max_div = self.max_div.max(s.max_divergence);
        self.max_courant = self.max_courant.max(s.courant);
        self.nu_mean += dt * s.nu_t_mean;
        self.nu_peak = self.nu_peak.max(s.nu_t_peak);
    }
}
