//! Opening rates are positive along +X except inlet_outward (outward normal)
//! and backflow (positive magnitude). Scalar terms are interval changes of
//! the wet-volume means. Wall forces act on the wall, scalar fluxes enter
//! the fluid. Projection pressure includes the isotropic turbulent stress.
use super::{Axis, Case, File, NU, NZ, OUTSIDE, OpenSstSimulation, Result, Write};
use rheon::voxel_material::{AlignedWallLoad, OpenMomentum, VoxelMaterialStepReport};
use std::{collections::BTreeMap, io::BufWriter};

pub(super) struct History {
    steps: BufWriter<File>,
    fields: BufWriter<File>,
    walls: BufWriter<File>,
    imposed: f64,
    scalar_in: [f64; 2],
    volume: f64,
}

// Numerical agreement between two sums of the same discrete contributions.
// These checks do not bound the physical error of the flow solution.
fn check(name: &str, measured: f64, expected: f64) -> Result<()> {
    if !measured.is_finite()
        || !expected.is_finite()
        || (measured - expected).abs() > 1e-10 * (1. + expected.abs())
    {
        return Err(
            format!("{name} balance failed, measured {measured}, expected {expected}").into(),
        );
    }
    Ok(())
}

impl History {
    pub(super) fn new(case: &Case) -> Result<Self> {
        let output = |name: &str| File::create_new(case.dir.join(name)).map(BufWriter::new);
        let mut meta = output("metadata.csv")?;
        writeln!(
            meta,
            "x_per_h,n,downstream_h,dt_max,samples,mode,backend,rho,nu,h,u_ref,nz,dz"
        )?;
        let backend = if case.backend.is_cuda() { "cuda" } else { "mg" };
        let n = case.inlet.n;
        writeln!(
            meta,
            "{},{n},{},{},{},{},{backend},1,{NU},1,1,{NZ},{}",
            case.x_per_h,
            case.downstream,
            case.limit,
            case.samples,
            case.mode,
            1. / NZ as f64
        )?;
        meta.flush()?;
        let mut steps = output("steps.csv")?;
        let mut fields = output("fields.csv")?;
        let mut walls = output("walls.csv")?;
        write!(
            steps,
            "step,time,dt,attempts,div_max,courant,imposed,inlet,outlet,backflow,pressure_x,pressure_y,shear_x,shear_y,closure_x,closure_y,closure_z,inlet_outward,panel_pressure_x,panel_pressure_y,panel_shear_x,panel_shear_y,floor_pressure_y,roof_pressure_y,floor_shear_x,roof_shear_x,work,molecular,uncapped,work_residual"
        )?;
        for q in ["k", "omega"] {
            write!(
                steps,
                ",{q}_before,{q}_after,{q}_in,{q}_out,{q}_wall,{q}_gain,{q}_sink,{q}_cross,{q}_defect,{q}_panel,{q}_imposed"
            )?;
        }
        writeln!(steps)?;
        writeln!(fields, "step,time,i,j,x,y,u,v,k,omega,p")?;
        writeln!(
            walls,
            "step,time,wall,i,j,x,y,p,p_cell,shear_x,shear_y,k_flux,omega_flux"
        )?;
        let mut scalar_in = [0.; 2];
        for row in &case.inlet.rows {
            scalar_in[0] += row.u * row.sst.k / n as f64;
            scalar_in[1] += row.u * row.sst.omega / n as f64;
        }
        Ok(Self {
            steps,
            fields,
            walls,
            imposed: case.inlet.imposed_flux(),
            scalar_in,
            volume: 4. * 8. + case.downstream as f64 * 9.,
        })
    }

    pub(super) fn record(
        &mut self,
        flow: &OpenSstSimulation,
        step: &VoxelMaterialStepReport,
        audit: &OpenMomentum,
        loads: &[AlignedWallLoad],
        snapshot: bool,
    ) -> Result<()> {
        let state = flow.state();
        let grid = state.geometry();
        let [nx, ny, _] = grid.counts();
        let [lip, height] = state.backward_step_cells().ok_or("missing step geometry")?;
        let [dx, dy, dz] = grid.spacing();
        let dt = step.dt;
        let report = flow.report().ok_or("missing SST report")?;
        let force = step.solid_load.ok_or("missing step load")?;
        let [px, py, _] = force.pressure.force_n;
        let [sx, sy, _] = force.viscosity.force_n;
        let [low, high] = step.transport.open_exchange[0];
        let inlet = (low.volume_in_m3[1] - low.volume_out_m3[1]) / dt;
        let outlet = (high.volume_out_m3[1] - high.volume_in_m3[1]) / dt;
        let backflow = high.volume_in_m3[1] / dt;
        check("inlet rate", inlet, self.imposed)?;
        check("net outlet rate", outlet, inlet)?;
        for closure in audit.closure_ns {
            check("momentum closure", closure, 0.)?;
        }

        let mut pressure = [0.; 2];
        let mut shear = [0.; 2];
        let mut end_pressure = [0.; 2];
        let mut end_shear = [0.; 2];
        let mut scalar = [0.; 2];
        let mut traces = BTreeMap::new();
        if loads.len() != (2 * nx + height) * NZ {
            return Err("incorrect wall panel count".into());
        }
        for panel in loads {
            let [i, j, z] = panel.face;
            let (wall, area) = match (panel.axis, panel.high) {
                (Axis::X, true) if i == lip && j < height => ("riser", dy * dz),
                (Axis::Y, true) if i < lip && j == height => ("plateau", dx * dz),
                (Axis::Y, true) if i >= lip && i < nx && j == 0 => ("floor", dx * dz),
                (Axis::Y, false) if i < nx && j == ny => ("roof", dx * dz),
                _ => return Err("unexpected wall panel".into()),
            };
            if panel.axis == Axis::X || j == height {
                let d = usize::from(panel.axis == Axis::Y);
                pressure[d] -= area * panel.pressure_pa;
                shear[1 - d] += area * panel.shear_pa[1 - d];
            } else {
                // The momentum operator uses the adjacent pressure, while
                // the wall trace also includes extrapolated surface pressure.
                let side = usize::from(!panel.high);
                let sign = if panel.high { -1. } else { 1. };
                end_pressure[side] += sign * area * panel.cell_pressure_pa;
                end_shear[side] += area * panel.shear_pa[0];
            }
            scalar[0] += area * panel.k_flux;
            scalar[1] += area * panel.omega_flux;
            if snapshot {
                let (mask, mean) = traces.entry((wall, i, j)).or_insert((0_u8, [0.; 6]));
                if z >= NZ || *mask & (1 << z) != 0 {
                    return Err("invalid or duplicate spanwise wall sample".into());
                }
                *mask |= 1 << z;
                let values = [
                    panel.pressure_pa,
                    panel.cell_pressure_pa,
                    panel.shear_pa[0],
                    panel.shear_pa[1],
                    panel.k_flux,
                    panel.omega_flux,
                ];
                for (avg, value) in mean.iter_mut().zip(values) {
                    *avg += value / NZ as f64;
                }
            }
        }
        for d in 0..2 {
            check("step pressure", pressure[d], force.pressure.force_n[d])?;
            check("step shear", shear[d], force.viscosity.force_n[d])?;
            check(
                "exterior pressure",
                end_pressure[d] * dt,
                -audit.pressure_ns[1][d],
            )?;
            check(
                "exterior shear",
                end_shear[d],
                step.viscosity.domain_wall_force_n[1][d][0],
            )?;
        }
        let work = report.bulk_work;
        let molecular = report.molecular_bulk_work;
        let uncapped = report.strain_production;
        let residual = work - molecular - uncapped;
        check("modeled strain work", work - molecular, uncapped)?;
        let [cx, cy, cz] = audit.closure_ns;
        let [ppx, ppy] = pressure;
        let [psx, psy] = shear;
        let [fp, rp] = end_pressure;
        let [fs, rs] = end_shear;
        let (id, t) = (state.generation(), state.time());
        let mut row = format!(
            "{id},{t},{dt},{},{},{},{},{inlet},{outlet},{backflow},{px},{py},{sx},{sy},{cx},{cy},{cz},{},{ppx},{ppy},{psx},{psy},{fp},{rp},{fs},{rs},{work},{molecular},{uncapped},{residual}",
            step.attempts,
            step.projection.actual_divergence_max,
            report.courant,
            self.imposed,
            -inlet
        );
        for (a, q) in [report.k, report.omega].into_iter().enumerate() {
            use std::fmt::Write;
            let panel = dt * scalar[a] / self.volume;
            let imposed =
                dt * (self.scalar_in[a] + backflow * [OUTSIDE.k, OUTSIDE.omega][a]) / self.volume;
            check("wall scalar flux", panel, q.wall)?;
            check("incoming scalar flux", imposed, q.inflow)?;
            write!(
                row,
                ",{},{},{},{},{},{},{},{},{},{panel},{imposed}",
                q.before,
                q.after,
                q.inflow,
                q.outflow,
                q.wall,
                q.production,
                q.destruction,
                q.cross_diffusion,
                q.defect
            )?;
        }
        writeln!(self.steps, "{row}")?;
        if snapshot {
            self.steps.flush()?;
            for ((wall, i, j), (mask, [p, cell, sx, sy, k, omega])) in traces {
                if mask != (1 << NZ) - 1 {
                    return Err("missing spanwise wall sample".into());
                }
                let axis = if wall == "riser" { Axis::X } else { Axis::Y };
                let [x, y, _] = grid.face_position(axis, [i, j, 0]).unwrap();
                writeln!(
                    self.walls,
                    "{id},{t},{wall},{i},{j},{x},{y},{p},{cell},{sx},{sy},{k},{omega}"
                )?;
            }
            self.walls.flush()?;
            self.fields(flow, lip, height)?;
        }
        Ok(())
    }

    fn fields(&mut self, flow: &OpenSstSimulation, lip: usize, height: usize) -> Result<()> {
        let state = flow.state();
        let grid = state.geometry();
        let [nx, ny, _] = grid.counts();
        let pressure = state.pressure().ok_or("missing pressure")?;
        let (k, omega) = flow.fields();
        let (id, t) = (state.generation(), state.time());
        for i in 0..nx {
            let floor = if i < lip { height } else { 0 };
            for j in floor..ny {
                let [x, y, _] = grid.cell_position([i, j, 0]).unwrap();
                let mut mean = [0.; 5];
                for z in 0..NZ {
                    let c = grid.cell_index([i, j, z]).unwrap();
                    let face = |a, x, y| state.velocity(a)[grid.face_index(a, [x, y, z]).unwrap()];
                    let u = 0.5 * (face(Axis::X, i, j) + face(Axis::X, i + 1, j));
                    let v = 0.5 * (face(Axis::Y, i, j) + face(Axis::Y, i, j + 1));
                    for (m, value) in mean.iter_mut().zip([u, v, k[c], omega[c], pressure[c]]) {
                        *m += value / NZ as f64;
                    }
                }
                let [u, v, k, omega, p] = mean;
                writeln!(
                    self.fields,
                    "{id},{t},{i},{j},{x},{y},{u},{v},{k},{omega},{p}"
                )?;
            }
        }
        self.fields.flush()?;
        Ok(())
    }
}
