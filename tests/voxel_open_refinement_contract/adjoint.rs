//! Pressure impulses on the shared mean and the four fine half cells.
use super::*;

const RHO: f64 = 2.;
// Below the cut-cell diffusion limit on this offset body.
const STEP: f64 = 0.001;

fn inlet(backend: PressureBackend) -> RefinedCutCells {
    // The outlet fixes both pressure references. Offset the body to
    // prevent cancellation of the net transverse impulse by symmetry.
    let cut = octahedron([8, 12, 12], [0.5, 5. / 12., 0.5]);
    let parent = simulation(&cut, 1., channel(1.), backend, false, [0.; 3]);
    let flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
    assert_eq!(flow.fine().refinement_axes(), [false, true, true]);
    flow
}

#[track_caller]
fn close(actual: f64, expected: f64, tol: f64) {
    assert!(
        (actual - expected).abs() < tol,
        "{actual:e} vs {expected:e}"
    );
}

fn mean(x: [f64; 4]) -> f64 {
    x.iter().sum::<f64>() / 4.
}

struct Tile {
    d: usize,
    sign: f64,
    face: [usize; 3],
    children: [[usize; 3]; 4],
    edge: bool,
}

fn tiles(flow: &RefinedCutCells, mut visit: impl FnMut(Tile)) {
    let lo = flow.block().lower();
    let hi = flow.block().upper();
    for d in [1, 2] {
        let t = 3 - d;
        for (plane, sign) in [(lo[d], -1.), (hi[d], 1.)] {
            for i in lo[0]..hi[0] {
                for j in lo[t]..hi[t] {
                    let mut face = [i, plane, plane];
                    face[t] = j;
                    let children = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| {
                        let mut q = std::array::from_fn(|k| 2 * (face[k] - lo[k]));
                        q[0] += x;
                        q[t] += y;
                        q
                    });
                    visit(Tile {
                        d,
                        sign,
                        face,
                        children,
                        edge: j == lo[t] || j + 1 == hi[t],
                    });
                }
            }
        }
    }
}

// Recover the unprojected coarse speed from a zero-pass run. The
// restriction only changes faces strictly inside the block.
fn predictor(reference: &State, tile: &Tile) -> f64 {
    let g = reference.geometry();
    let pressure = |p| reference.pressure().unwrap()[g.cell_index(p).unwrap()];
    let mut left = tile.face;
    left[tile.d] -= 1;
    let axis = AXES[tile.d];
    let u = reference.velocity(axis)[g.face_index(axis, tile.face).unwrap()];
    u + STEP * (pressure(tile.face) - pressure(left)) / (RHO * g.spacing()[tile.d])
}

#[derive(Default)]
struct Audit {
    area: f64,
    rate_gap: f64,
    mean_squared: f64,
    mean_peak: f64,
    squared: f64,
    peak: f64,
    impulse: [f64; 3],
    mean_work: f64,
    applied: f64,
    residual: f64,
    covariance: f64,
}

impl Audit {
    fn measure(
        &mut self,
        flow: &RefinedCutCells,
        reference: &State,
        initial: &[Vec<f64>; 3],
        tile: &Tile,
    ) -> [f64; 4] {
        let fine = flow.fine();
        let coarse = flow.coarse();
        let inner = fine.geometry();
        let outer = coarse.geometry();
        let d = tile.d;
        let axis = AXES[d];
        let index = tile.children.map(|q| inner.face_index(axis, q).unwrap());
        let u = index.map(|k| fine.velocity(axis)[k]);
        let old = index.map(|k| initial[d][k]);
        let p = tile.children.map(|mut q| {
            q[d] -= usize::from(tile.sign > 0.);
            fine.pressure().unwrap()[inner.cell_index(q).unwrap()]
        });
        let face = outer.face_index(axis, tile.face).unwrap();
        let area = coarse.cut_cell_geometry().unwrap().open_areas(axis)[face];
        let child_area = index.map(|k| fine.cut_cell_geometry().unwrap().open_areas(axis)[k]);
        let rate: f64 = u.into_iter().zip(child_area).map(|(v, a)| v * a).sum();
        self.rate_gap = self
            .rate_gap
            .max((rate - area * coarse.velocity(axis)[face]).abs());

        let mut outside = tile.face;
        outside[d] -= usize::from(tile.sign < 0.);
        let exterior = coarse.pressure().unwrap()[outer.cell_index(outside).unwrap()];
        let mass = RHO * (outer.cell_volume() + 4. * inner.cell_volume()) / 2.;
        let target = tile.sign * STEP * area * (mean(p) - exterior);
        let missing = target - mass * (coarse.velocity(axis)[face] - predictor(reference, tile));
        self.impulse[d] += missing;
        self.mean_work += missing * mean(u);
        self.mean_squared += area * (missing / mass).powi(2);
        self.mean_peak = self.mean_peak.max((missing / mass).abs());
        self.area += area;

        // Local viscosity leaves the initial fine deviations unchanged
        // until projection. Each fine half owns only its own inertia.
        let half = RHO * inner.cell_volume() / 2.;
        let mut net = 0.;
        let residual = std::array::from_fn(|k| {
            let w = u[k] - mean(u);
            let applied = half * (w - (old[k] - mean(old)));
            let pressure = tile.sign * STEP * child_area[k] * (p[k] - mean(p));
            let defect = pressure - applied;
            net += defect;
            self.applied += applied * w;
            self.residual += defect * w;
            self.covariance += pressure * u[k];
            let error = defect / half;
            self.squared += child_area[k] * error * error;
            self.peak = self.peak.max(error.abs());
            error
        });
        close(net, 0., 1e-18);
        residual
    }

    fn check(&self, report: &RefinedStepReport) {
        // The child receives the closed parent flux. The velocity field
        // stores the projection before that conservative flux correction.
        let closure = report.parent_flux_correction_m3_s + report.interface_flux_error_m3_s;
        assert!(self.rate_gap <= closure + 1e-18);
        let s = report.subface_pressure.unwrap();
        assert_eq!(s.trace_work_j, 0.);
        close(s.maximum_m_s, self.peak, 1e-15);
        close(s.rms_m_s, (self.squared / self.area).sqrt(), 1e-15);
        close(s.applied_work_j, self.applied, 1e-18);
        close(s.residual_work_j, self.residual, 1e-18);
        close(s.applied_work_j + s.residual_work_j, self.covariance, 1e-18);
        close(
            report.pressure_residual_max_m_s.unwrap(),
            self.mean_peak,
            1e-14,
        );
        close(
            report.pressure_residual_rms_m_s.unwrap(),
            (self.mean_squared / self.area).sqrt(),
            1e-14,
        );
        for (actual, expected) in report
            .pressure_impulse_residual_ns
            .unwrap()
            .into_iter()
            .zip(self.impulse)
        {
            close(actual, expected, 1e-16);
        }
        close(
            report.pressure_work_residual_j.unwrap(),
            self.mean_work + self.residual,
            1e-17,
        );
    }
}

// Check the update between independent one- and two-pass runs in
// physical space. The two incident tangential links of each subface
// must balance its change, including shared links at a block edge.
fn check_relaxation(first: &State, second: &State, tile: &Tile, residual: [f64; 4]) {
    let g = first.geometry();
    let h = g.spacing();
    let axis = AXES[tile.d];
    let delta = tile.children.map(|q| {
        let i = g.face_index(axis, q).unwrap();
        second.velocity(axis)[i] - first.velocity(axis)[i]
    });
    let remaining = std::array::from_fn::<_, 4, _>(|k| residual[k] - delta[k]);
    for k in 0..4 {
        let mut balance = 0.;
        for (bit, t) in [(1, 0), (2, 3 - tile.d)] {
            balance += 0.5 * (h[tile.d] / h[t]).powi(2) * (remaining[k] - remaining[k ^ bit]);
        }
        let overlap = if tile.edge { 2. } else { 1. };
        close(overlap * (delta[k] - mean(delta)), balance, 1e-13);
    }
}

fn coupled(passes: u8) -> RefinedCutCells {
    let mut flow = inlet(PressureBackend::Multigrid);
    flow.enable_two_way_with_pressure_passes(2, 2, passes);
    if passes != 0 {
        flow.enable_mass_adjoint_subface_pressure().unwrap();
    }
    flow.initialize_coupled_inlet(|_| false).unwrap();
    flow
}

#[test]
fn half_cell_impulse_and_pressure_work_converge_with_passes() {
    let mut reference = coupled(0);
    let initial = AXES.map(|axis| reference.fine().velocity(axis).to_vec());
    let control = reference.step(STEP, |_| false).unwrap();
    assert_eq!(control.fine.dt, STEP);
    let mut second = coupled(2);
    let second_report = second.step(STEP, |_| false).unwrap();
    assert_eq!(second_report.fine.dt, STEP);
    channel_budget(&second_report);
    let mut previous = f64::INFINITY;
    for passes in [1, 4, 12] {
        let mut flow = coupled(passes);
        let report = flow.step(STEP, |_| false).unwrap();
        assert_eq!(report.fine.dt, STEP);
        assert_eq!(report.pressure_passes, passes);
        channel_budget(&report);
        let mut audit = Audit::default();
        tiles(&flow, |tile| {
            let residual = audit.measure(&flow, reference.coarse(), &initial, &tile);
            if passes == 1 {
                check_relaxation(flow.fine(), second.fine(), &tile, residual);
            }
        });
        audit.check(&report);
        let sub = report.subface_pressure.unwrap();
        assert!(sub.free_rms_m_s.is_none());
        if passes == 1 {
            assert!(audit.impulse[1].abs() > 1e-14);
            assert!(audit.residual.abs() > 1e-17);
            assert!(audit.applied.abs() > 1e-17);
        }
        let rms = sub.rms_m_s;
        eprintln!(
            "passes={passes} rms={rms:e} m/s residual work={:e} J",
            audit.residual
        );
        assert!(rms < previous);
        previous = rms;
    }
}

#[test]
fn requires_shared_pressure_passes_and_ordinary_selection_resets_the_method() {
    let mut reset = inlet(PressureBackend::Multigrid);
    let unsupported = Err(Error::UnsupportedWallRefinement);
    assert_eq!(reset.enable_mass_adjoint_subface_pressure(), unsupported);
    reset.enable_two_way_with_independent_advection(2, 2);
    assert_eq!(reset.enable_mass_adjoint_subface_pressure(), unsupported);
    reset.enable_two_way_with_pressure_passes(2, 2, 0);
    assert_eq!(reset.enable_mass_adjoint_subface_pressure(), unsupported);
    reset.enable_two_way_with_pressure_passes(2, 2, 2);
    reset.enable_mass_adjoint_subface_pressure().unwrap();
    let mut control = inlet(PressureBackend::Multigrid);
    control.enable_two_way_with_pressure_passes(2, 2, 2);
    for flow in [&mut reset, &mut control] {
        flow.enable_subface_pressure().unwrap();
        let report = flow.step(STEP, |_| false).unwrap();
        assert!(report.subface_pressure.unwrap().trace_work_j.abs() > 1e-17);
    }
    same(reset.coarse(), control.coarse());
    same(reset.fine(), control.fine());
}

fn balanced_inlet(backend: PressureBackend) -> RefinedCutCells {
    let mut flow = inlet(backend);
    flow.enable_two_way_with_pressure_passes(2, 2, 4);
    flow.enable_mass_adjoint_subface_pressure().unwrap();
    flow.enable_viscous_coupling().unwrap();
    flow.enable_subface_viscosity().unwrap();
    assert_eq!(flow.initialize_balanced_inlet(|_| false).unwrap(), 2);
    let report = flow.step(STEP, |_| false).unwrap();
    channel_budget(&report);
    let sub = report.subface_pressure.unwrap();
    assert_eq!(sub.trace_work_j, 0.);
    assert!(sub.moment_correction_max_m_s.unwrap() > 0.);
    assert!(sub.free_rms_m_s.unwrap() < sub.rms_m_s);
    let mut moments = [0.; 3];
    let fine = flow.fine();
    tiles(&flow, |tile| {
        let axis = AXES[tile.d];
        let center = flow
            .coarse()
            .geometry()
            .face_position(axis, tile.face)
            .unwrap();
        for q in tile.children {
            let pos = fine.geometry().face_position(axis, q).unwrap();
            let i = fine.geometry().face_index(axis, q).unwrap();
            let area = fine.cut_cell_geometry().unwrap().open_areas(axis)[i];
            for t in 0..3 {
                moments[t] += tile.sign * area * fine.velocity(axis)[i] * (pos[t] - center[t]);
            }
        }
    });
    assert!(moments.iter().all(|v| v.abs() < 5e-16), "{moments:?}");
    flow
}

#[test]
fn balanced_mass_adjoint_preserves_flux_moments_with_viscosity() {
    balanced_inlet(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn balanced_mass_adjoint_matches_cuda() {
    let host = balanced_inlet(PressureBackend::Multigrid);
    let device = balanced_inlet(PressureBackend::CudaMultigrid);
    for (a, b) in [
        (host.coarse(), device.coarse()),
        (host.fine(), device.fine()),
    ] {
        assert_eq!(a.geometry(), b.geometry());
        for (x, y) in a.pressure().unwrap().iter().zip(b.pressure().unwrap()) {
            close(*x, *y, 1e-8);
        }
        for axis in AXES {
            for (x, y) in a.velocity(axis).iter().zip(b.velocity(axis)) {
                close(*x, *y, 1e-8);
            }
        }
    }
}
