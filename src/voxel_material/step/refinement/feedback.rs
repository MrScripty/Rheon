//! Pressure-aware restriction of a homogeneous, stationary MAC predictor.
use super::{
    Axis, Error, Interface, Simulation, Stage, State, WallBlock, checked, divide, multiply,
    pressure::Iterations, sum,
};
use crate::voxel_material::MomentumTransport;

fn left(state: &State, face: [usize; 3], d: usize) -> usize {
    let mut p = face;
    p[d] = state.periodic.previous(d, p[d], state.grid.counts()[d]);
    state.grid.cell_unchecked(p)
}

fn gradient_step(
    state: &State,
    pressure: &[f64],
    face: [usize; 3],
    d: usize,
    scale: f64,
) -> Result<f64, Error> {
    let jump = checked(pressure[state.grid.cell_unchecked(face)] - pressure[left(state, face, d)])?;
    multiply(scale, jump)
}

// Move each sample to the parent centre using the hydrostatic gradient
// before averaging. On a cut cell the wet samples need not be symmetric.
fn pressure_at_parent(
    child: &State,
    pressure: &[f64],
    base: [usize; 3],
    head: [f64; 3],
) -> Result<f64, Error> {
    let mut samples = [0.; 8];
    let mut count = 0;
    for k in 0..8 {
        let p = std::array::from_fn(|d| base[d] + ((k >> d) & 1));
        let i = child.grid.cell_unchecked(p);
        if !child.solid_index(i) {
            let mut value = pressure[i];
            for (d, h) in head.iter().enumerate() {
                value += if k & (1 << d) == 0 { *h } else { -*h };
            }
            samples[count] = checked(value)?;
            count += 1;
        }
    }
    divide(sum(samples[..count].iter().copied())?, count as f64)
}

struct FinePredictor<'a> {
    state: &'a State,
    velocity: [&'a [f64]; 3],
    pressure: Option<&'a [f64]>,
    subtract_gradient: bool,
}

pub(super) fn restrict(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    dt: f64,
    passes: u8,
    iterations: Iterations,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<f64, Error> {
    let fine = FinePredictor {
        state: &child.state,
        velocity: child.candidate.velocity.each_ref().map(Vec::as_slice),
        pressure: child.state.pressure(),
        subtract_gradient: child.momentum_transport() != MomentumTransport::Incremental,
    };
    let mut maximum = transfer(parent, fine, block, dt, parent.config.gravity, cancelled)?;
    for _ in 0..passes {
        maximum = maximum.max(exchange(
            parent,
            child,
            block,
            dt,
            Pass::Interior,
            iterations,
            cancelled,
        )?);
    }
    if iterations.matched() {
        super::pressure::matched::prepare(parent)?;
    }
    let moment = iterations.returns_moments();
    if moment {
        maximum = maximum.max(super::pressure::transpose::apply(
            parent, child, block, iterations, true,
        )?);
    }
    for pass in 0..iterations.count {
        maximum = maximum.max(exchange(
            parent,
            child,
            block,
            dt,
            Pass::Pressure(pass),
            iterations,
            cancelled,
        )?);
        if moment {
            maximum = maximum.max(super::pressure::transpose::apply(
                parent, child, block, iterations, false,
            )?);
        }
        if iterations.matched() {
            maximum = maximum.max(super::pressure::matched::apply(parent, block, cancelled)?);
        }
    }
    Ok(maximum)
}

enum Pass {
    InitialInterior,
    InitialVelocity,
    Interior,
    Pressure(u8),
}

pub(super) fn initialize(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    passes: u8,
    balanced: bool,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<(), Error> {
    // Both interior predictors already vanish, so a preliminary
    // restriction is unnecessary. Unit time scales the potential only.
    // Initial moment balancing uses equal weights for every method.
    let initial = Iterations {
        balanced,
        ..Iterations::mean(0)
    };
    for _ in 0..passes {
        exchange(
            parent,
            child,
            block,
            1.,
            Pass::InitialInterior,
            initial,
            cancelled,
        )?;
    }
    exchange(
        parent,
        child,
        block,
        1.,
        Pass::InitialVelocity,
        initial,
        cancelled,
    )?;
    Ok(())
}

// Project both predictors in scratch when the accepted pressure is
// missing or stale. Only the final step commits time and loads.
fn exchange(
    parent: &mut Simulation,
    child: &mut Simulation,
    block: WallBlock,
    dt: f64,
    pass: Pass,
    iterations: Iterations,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<f64, Error> {
    let incremental = parent.momentum_transport() == MomentumTransport::Incremental;
    let initial = matches!(pass, Pass::InitialInterior | Pass::InitialVelocity);
    let outer = parent.projection.project_with_face_pressure(
        &parent.candidate,
        parent.candidate.velocity.each_ref().map(Vec::as_slice),
        dt,
        parent.config.pressure,
        initial,
        || cancelled(Stage::Projection),
    )?;
    parent.transport.close_flux_from(
        &parent.candidate,
        Axis::ALL.map(|axis| outer.velocity(axis)),
        parent.config.pressure.divergence_limit,
        || cancelled(Stage::Transport),
    )?;
    // Initial offsets are seeded once per attempt. Interior refresh
    // uses the same offsets until the first pressure update.
    let offsets = iterations.offsets(child.transport.pressure_scratch());
    super::Interface {
        block,
        parent: &parent.candidate,
        flux: &parent.transport,
    }
    .impose_offsets(&mut child.candidate, offsets, iterations.balanced)?;
    let inner = child.projection.project_with_face_pressure(
        &child.candidate,
        child.candidate.velocity.each_ref().map(Vec::as_slice),
        dt,
        child.config.pressure,
        initial,
        || cancelled(Stage::Projection),
    )?;
    if let Pass::InitialVelocity = pass {
        for axis in Axis::ALL {
            parent.candidate.velocity[axis.index()].copy_from_slice(outer.velocity(axis));
            child.candidate.velocity[axis.index()].copy_from_slice(inner.velocity(axis));
        }
        super::Interface {
            block,
            parent: &parent.candidate,
            flux: &parent.transport,
        }
        .check(&child.candidate, true)?;
        return Ok(0.);
    }
    if let Pass::Pressure(index) = pass {
        // Freeze the restricted interior predictor while matching the
        // force on the shared normals. Both solves use interval pressure.
        if iterations.matched() {
            super::pressure::matched::update(
                &parent.state,
                block,
                parent.transport.matched_scratch()?,
                Axis::ALL.map(|axis| outer.velocity(axis)),
                cancelled,
            )?;
        }
        parent.candidate.pressure.copy_from_slice(outer.pressure());
        child.candidate.pressure.copy_from_slice(inner.pressure());
        if incremental {
            for grid in [&mut *parent, &mut *child] {
                super::super::restore_pressure(
                    &mut grid.candidate,
                    &grid.state,
                    grid.pressure_backend,
                )?;
            }
        }
        return super::pressure::update(parent, child, block, dt, index, iterations.subfaces);
    }
    let pressure = if incremental {
        child.candidate.pressure.copy_from_slice(inner.pressure());
        super::super::restore_pressure(&mut child.candidate, &child.state, child.pressure_backend)?;
        child.candidate.pressure.as_slice()
    } else {
        inner.pressure()
    };
    let projected = FinePredictor {
        state: &child.candidate,
        velocity: Axis::ALL.map(|axis| inner.velocity(axis)),
        pressure: Some(pressure),
        subtract_gradient: false,
    };
    let gravity = if initial {
        [0.; 3]
    } else {
        parent.config.gravity
    };
    transfer(parent, projected, block, dt, gravity, cancelled)
}

// Rq sums four open-area fluxes. G includes dt/rho. Transfer the
// pressure-balanced predictor as Rq(u* - Gf pf) + Gc(Rp pf - pc).
// Omit Gf pf for a projected velocity or an incremental predictor.
// At startup pf is provisional and pc is absent. Only gradients enter
// the projection, so the gauges can differ.
fn transfer(
    parent: &mut Simulation,
    child: FinePredictor<'_>,
    block: WallBlock,
    dt: f64,
    gravity: [f64; 3],
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<f64, Error> {
    let incremental = parent.momentum_transport() == MomentumTransport::Incremental;
    let outer = &parent.state;
    let inner = child.state;
    let pf = child.pressure;
    let pc = outer.pressure().filter(|_| incremental);
    let rho = outer.materials.density(outer.liquid_fraction()[0]);
    let spacing = outer.grid.spacing();
    let mut head = [0.; 3];
    for d in 0..3 {
        head[d] = multiply(0.25 * spacing[d], multiply(rho, gravity[d])?)?;
    }
    let cells = || {
        (block.low[2]..block.high[2]).flat_map(|z| {
            (block.low[1]..block.high[1])
                .flat_map(move |y| (block.low[0]..block.high[0]).map(move |x| [x, y, z]))
        })
    };
    // The pressure destination is unused until project_trial overwrites it.
    let potential = &mut parent.candidate.pressure;
    for (n, p) in cells().enumerate() {
        if n % 4096 == 0 && cancelled(Stage::Projection) {
            return Err(Error::Cancelled);
        }
        let i = outer.grid.cell_unchecked(p);
        if outer.solid_index(i) {
            continue;
        }
        let mapped = if let Some(pressure) = pf {
            let base = std::array::from_fn(|d| 2 * (p[d] - block.low[d]));
            pressure_at_parent(inner, pressure, base, head)?
        } else {
            0.
        };
        potential[i] = checked(mapped - pc.map_or(0., |v| v[i]))?;
    }

    let mut maximum = 0_f64;
    for axis in Axis::ALL {
        let d = axis.index();
        let scale = divide(dt, multiply(rho, spacing[d])?)?;
        let velocity = &mut parent.candidate.velocity[d];
        for (n, p) in cells().enumerate() {
            if n % 4096 == 0 && cancelled(Stage::Projection) {
                return Err(Error::Cancelled);
            }
            // Only faces with two covered neighbours participate. The
            // coarse predictor still owns every artificial boundary.
            if (p[d] == block.low[d] && block.low[d] != 0) || !outer.interior_face(axis, p) {
                continue;
            }
            let i = outer.grid.face_unchecked(axis, p);
            let mut rates = [0.; 4];
            for (q, rate) in block.children(axis, p).into_iter().zip(&mut rates) {
                let j = inner.grid.face_unchecked(axis, q);
                let area = Interface::open_area(inner, axis, j)?;
                if area == 0. {
                    continue;
                }
                let mut u = child.velocity[d][j];
                if child.subtract_gradient
                    && let Some(pressure) = pf
                {
                    u = checked(u - gradient_step(inner, pressure, q, d, 2. * scale)?)?;
                }
                *rate = multiply(area, u)?;
            }
            let restricted = divide(
                sum(rates.into_iter())?,
                Interface::open_area(outer, axis, i)?,
            )?;
            let next = checked(restricted + gradient_step(outer, potential, p, d, scale)?)?;
            maximum = maximum.max(checked(next - velocity[i])?.abs());
            velocity[i] = next;
        }
        outer.periodic.copy_seam(&outer.grid, axis, velocity);
    }
    Ok(maximum)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::super::{super::validation::bracket, RefinedCutCells};
    use super::*;
    use crate::voxel_material::PressureBackend::{self, CudaMultigrid, Multigrid};

    fn scene(backend: PressureBackend, padding: usize) -> RefinedCutCells {
        let (outer, _) = bracket(16, backend, MomentumTransport::Incremental);
        let mut flow = RefinedCutCells::new(outer, padding, 1 << 30).unwrap();
        flow.enable_two_way();
        flow
    }

    fn compare(a: &RefinedCutCells, b: &RefinedCutCells, tolerance: f64) {
        for (s, t) in [(a.coarse(), b.coarse()), (a.fine(), b.fine())] {
            assert_eq!(s.geometry(), t.geometry());
            assert_eq!(s.time(), t.time());
            let close = |x: &[f64], y: &[f64]| {
                assert!(x.iter().zip(y).all(|(u, v)| (u - v).abs() < tolerance));
            };
            close(s.pressure().unwrap(), t.pressure().unwrap());
            for axis in Axis::ALL {
                close(s.velocity(axis), t.velocity(axis));
            }
        }
    }

    #[test]
    fn independent_pressure_gauges_and_partial_periodic_seams() {
        let mut shifted = scene(Multigrid, 3);
        let mut baseline = scene(Multigrid, 3);
        assert_eq!(shifted.fine().periodic_axes(), [true, true, false]);
        for flow in [&mut shifted, &mut baseline] {
            flow.step(0.002, |_| false).unwrap();
        }
        // Use unrelated additive constants on all wet cells.
        for (grid, bias) in [(&mut shifted.parent, 3.), (&mut shifted.child, -7.)] {
            for i in 0..grid.state.pressure.len() {
                if !grid.state.solid_index(i) {
                    grid.state.pressure[i] += bias;
                }
            }
        }
        for flow in [&mut shifted, &mut baseline] {
            flow.step(0.001, |_| false).unwrap();
        }
        compare(&shifted, &baseline, 1e-9);
    }

    #[test]
    #[ignore = "CPU/CUDA bracket with repeated short steps, in release mode"]
    fn repeated_short_steps_keep_original_pressure_and_volume_gates() {
        let mut host = scene(Multigrid, 2);
        let mut device = scene(CudaMultigrid, 2);
        for step in 1..=12 {
            let dt = if (6..=9).contains(&step) {
                0.0002
            } else {
                0.002
            };
            for run in [&mut host, &mut device] {
                let report = run.step(dt, |_| false).unwrap();
                assert_eq!(report.fine.dt, dt);
                assert_eq!(
                    report.refresh_passes,
                    if matches!(step, 6 | 10) { 2 } else { 0 }
                );
                assert!(report.interface_flux_error_m3_s < 1e-16);
            }
            compare(&host, &device, 1e-8);
        }
    }

    #[test]
    fn unforced_rest_skips_initial_exchange() {
        let (mut outer, _) = bracket(16, Multigrid, MomentumTransport::Incremental);
        outer.config.gravity = [0.; 3];
        let mut flow = RefinedCutCells::new(outer, 2, 0).unwrap();
        flow.enable_two_way();
        let r = flow.step(0.002, |_| false).unwrap();
        assert_eq!(r.startup_passes, 0);
        assert_eq!(r.feedback_max_m_s, Some(0.));
        for grid in [flow.coarse(), flow.fine()] {
            for axis in Axis::ALL {
                assert!(grid.velocity(axis).iter().all(|&u| u == 0.));
            }
        }
    }

    // The bracket fixture has unit density and acceleration. Integrate
    // the change from rest once over the non-overlapping fluid volume.
    fn initial_reaction(flow: &RefinedCutCells) -> f64 {
        let mut reaction = 0.;
        for (state, outer) in [(flow.coarse(), true), (flow.fine(), false)] {
            let grid = state.geometry();
            let u = state.velocity(Axis::X);
            let cut = state.cut_cell_geometry().unwrap();
            for (i, volume) in cut.fluid_volumes().iter().enumerate() {
                let p = crate::voxel_material::coordinate(grid, i);
                if outer && flow.block().contains(p) {
                    continue;
                }
                let left = grid.face_index(Axis::X, p).unwrap();
                reaction += volume * (1. - 0.5 * (u[left] + u[left + 1]) / state.time());
            }
        }
        reaction
    }

    #[test]
    #[ignore = "compare coupled, one-way and uniform bracket impulses in release mode"]
    fn pressure_feedback_reduces_bracket_impulse_error() {
        let mut one = RefinedCutCells::new(
            bracket(16, Multigrid, MomentumTransport::Incremental).0,
            2,
            0,
        )
        .unwrap();
        let mut two = scene(Multigrid, 2);
        let (mut uniform, _) = bracket(32, Multigrid, MomentumTransport::Incremental);
        let mut impulse = [0.; 3];
        let dt = 0.0625 / 16.;
        for step in 0..16 {
            let reports = [
                one.step(dt, |_| false).unwrap().fine,
                two.step(dt, |_| false).unwrap().fine,
                uniform.step(dt, |_| false).unwrap(),
            ];
            if step == 0 {
                let [base, coupled, reference] = reports.map(|r| {
                    let load = r.solid_load.unwrap();
                    assert_eq!(load.viscosity.force_n, [0.; 3]);
                    load.pressure.force_n[0]
                });
                let old_gap = (base - initial_reaction(&one)).abs();
                let new_gap = (coupled - initial_reaction(&two)).abs();
                assert!(new_gap < 0.1 * old_gap, "{new_gap} vs {old_gap}");
                assert!((coupled - reference).abs() < 0.1 * (base - reference).abs());
            }
            for (value, r) in impulse.iter_mut().zip(reports) {
                assert_eq!(r.dt, dt);
                *value += dt * r.solid_load.unwrap().pressure.force_n[0];
            }
        }
        let [baseline, coupled, reference] = impulse;
        assert!((coupled - reference).abs() < (baseline - reference).abs());
        assert!((coupled / reference - 1.).abs() < 0.01, "{impulse:?}");
    }

    #[test]
    #[ignore = "requires CUDA hardware and the cuda feature"]
    fn two_way_cuda_matches_host_through_growth_and_whole_coverage() {
        let mut cpu = scene(Multigrid, 2);
        let mut gpu = scene(CudaMultigrid, 2);
        for flow in [&mut cpu, &mut gpu] {
            flow.enable_adaptive_growth(3, 1e-12).unwrap();
        }
        for step in 1..=4 {
            for flow in [&mut cpu, &mut gpu] {
                if step == 4 {
                    flow.enable_adaptive_growth(4, 1e-12).unwrap();
                }
                let dt = if step == 2 { 0.001 } else { 0.002 };
                let r = flow.step(dt, |_| false).unwrap();
                // A simultaneous growth and dt change uses one pair
                // of passes. A full child bypasses both exchanges.
                assert_eq!(r.refresh_passes, if matches!(step, 2 | 3) { 2 } else { 0 });
                assert_eq!(
                    r.transfer_divergence_s_inv.is_some(),
                    step == 2 || step == 4
                );
                assert_eq!(
                    r.transfer_momentum_change_ns.is_some(),
                    step == 2 || step == 4
                );
                if let Some(delta) = r.transfer_momentum_change_ns {
                    assert!(delta[0].abs() < 1e-15 && delta[1].abs() < 1e-15);
                }
                assert_eq!(r.startup_passes, if step == 1 { 2 } else { 0 });
                assert_eq!(r.feedback_max_m_s.is_some(), step < 4);
                assert!(r.interface_flux_error_m3_s < 1e-16);
            }
            compare(&cpu, &gpu, 1e-8);
        }
        assert_eq!(gpu.block().fine_counts(), [32; 3]);
    }
}
