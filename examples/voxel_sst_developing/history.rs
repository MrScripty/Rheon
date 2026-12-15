//! Keep one row per accepted interval. Field snapshots use the endpoint
//! velocity and the last interval's modified pressure.
use super::{Axis, BufWriter, File, OpenSstSimulation, Path, Result, Write, common::NZ, output};
use rheon::voxel_material::{OpenMomentum, VoxelMaterialStepReport};

pub(super) struct History {
    steps: BufWriter<File>,
    fields: BufWriter<File>,
}

impl History {
    pub(super) fn new(dir: &Path) -> Result<Self> {
        let mut steps = output(dir, "steps.csv")?;
        let mut fields = output(dir, "fields.csv")?;
        write!(
            steps,
            "step,time,dt,attempts,div_max,courant,backflow,work,molecular,uncapped"
        )?;
        for q in ["k", "omega"] {
            write!(
                steps,
                ",{q}_before,{q}_after,{q}_in,{q}_out,{q}_wall,{q}_gain,{q}_sink,{q}_cross,{q}_defect"
            )?;
        }
        writeln!(
            steps,
            ",change,transport,dual,pressure,normal,shear,constrained,residual,closure"
        )?;
        writeln!(fields, "step,time,i,j,u,v,k,omega,p")?;
        Ok(Self { steps, fields })
    }

    pub(super) fn step(
        &mut self,
        flow: &OpenSstSimulation,
        step: &VoxelMaterialStepReport,
        audit: &OpenMomentum,
    ) -> Result<()> {
        let state = flow.state();
        let r = flow.report().ok_or("missing scalar report")?;
        let backflow = [0, 1]
            .map(|d| step.transport.open_exchange[d][1].volume_in_m3[1])
            .into_iter()
            .sum::<f64>();
        write!(
            self.steps,
            "{},{},{},{},{},{},{backflow},{},{},{}",
            state.generation(),
            state.time(),
            step.dt,
            step.attempts,
            step.projection.actual_divergence_max,
            r.courant,
            r.bulk_work,
            r.molecular_bulk_work,
            r.strain_production
        )?;
        for s in [r.k, r.omega] {
            write!(
                self.steps,
                ",{},{},{},{},{},{},{},{},{}",
                s.before,
                s.after,
                s.inflow,
                s.outflow,
                s.wall,
                s.production,
                s.destruction,
                s.cross_diffusion,
                s.defect
            )?;
        }
        writeln!(
            self.steps,
            ",{},{},{},{},{},{},{},{},{}",
            audit.momentum_after_ns[0] - audit.momentum_before_ns[0],
            audit.transport_ns[0],
            audit.dual_exterior_ns[0],
            audit.pressure_ns[0][0],
            audit.viscosity_ns[0][0],
            audit.wall_shear_ns[0],
            audit.constrained_shear_ns[0],
            audit.residual_ns[0],
            audit.closure_ns[0]
        )?;
        Ok(())
    }

    pub(super) fn snapshot(&mut self, flow: &OpenSstSimulation) -> Result<()> {
        self.steps.flush()?;
        let state = flow.state();
        let g = state.geometry();
        let [nx, ny, _] = g.counts();
        let pressure = state.pressure().ok_or("missing pressure")?;
        let (k, omega) = flow.fields();
        for i in 0..nx {
            for j in 0..ny {
                let mut mean = [0.; 5];
                for z in 0..NZ {
                    let c = g.cell_index([i, j, z]).unwrap();
                    let face = |a, x, y| state.velocity(a)[g.face_index(a, [x, y, z]).unwrap()];
                    let u = 0.5 * (face(Axis::X, i, j) + face(Axis::X, i + 1, j));
                    let v = 0.5 * (face(Axis::Y, i, j) + face(Axis::Y, i, j + 1));
                    for (m, value) in mean.iter_mut().zip([u, v, k[c], omega[c], pressure[c]]) {
                        *m += value / NZ as f64;
                    }
                }
                let [u, v, k, omega, p] = mean;
                writeln!(
                    self.fields,
                    "{},{},{i},{j},{u},{v},{k},{omega},{p}",
                    state.generation(),
                    state.time()
                )?;
            }
        }
        self.fields.flush()?;
        Ok(())
    }
}
