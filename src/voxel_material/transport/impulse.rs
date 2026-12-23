//! Account for the advective impulses seen by active staggered masses.
//! Interior transfers cancel in pairs. Only exterior fluxes and links
//! to constrained velocities survive in the domain-integrated balance.
use super::{
    CenteredSamples, MomentumStage, VoxelMaterialError as Error, checked, face_mass,
    momentum_product, stages::Update,
};
use crate::Axis;
use crate::voxel_material::WallBlock;

// Final RK quadrature weights, distinct from the coefficients that update
// a stage destination before it becomes the next stage's source.
pub(super) fn stage_interval(stage: MomentumStage<'_>, dt: f64) -> f64 {
    use MomentumStage::*;
    dt * match stage {
        Donor => 1.,
        LimitedFirst | LimitedFinal(_) => 0.5,
        CenteredFirst | CenteredSecond(_) => 1. / 6.,
        CenteredFinal(_) => 2. / 3.,
    }
}

#[derive(Default)]
pub(in crate::voxel_material) struct DualImpulse {
    pub exterior: [f64; 3],
    pub blocked: [f64; 3],
}

impl DualImpulse {
    pub(super) fn accumulate(
        &mut self,
        update: &Update<'_>,
        dt: f64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let mut impulse = CompositeImpulse {
            exterior: self.exterior,
            blocked: self.blocked,
            ..CompositeImpulse::default()
        };
        impulse.region(update, None, dt, cancel)?;
        self.exterior = impulse.exterior;
        self.blocked = impulse.blocked;
        Ok(())
    }
}

/// Signed impulses on the uncovered parent plus the whole child, in N·s.
#[derive(Default, Debug, Clone, Copy)]
pub(in crate::voxel_material) struct CompositeImpulse {
    pub exterior: [f64; 3],
    /// Subset of exterior on shared half-tiles ending at a prescribed
    /// physical velocity. Excludes ordinary links within each grid.
    pub constrained: [f64; 3],
    pub blocked: [f64; 3],
    /// Net imbalance at artificial interfaces across the two levels.
    pub interface: [f64; 3],
    /// Part of the child's impulse supplied through artificial interfaces.
    pub into_fine: [f64; 3],
}

// Fraction of a native control volume retained in the composite. Physical
// open ends already have half mass in the native update. On a shared plane
// the native coarse normal row is replaced entirely in reflux::Pair::normal.
fn coarse_fraction(block: WallBlock, d: usize, p: [usize; 3], paired: bool) -> f64 {
    let lo = block.lower();
    let hi = block.upper();
    if p[d] < lo[d] || p[d] > hi[d] || (0..3).any(|b| b != d && !(lo[b]..hi[b]).contains(&p[b])) {
        1.
    } else if !paired && lo[d] != 0 && (p[d] == lo[d] || p[d] == hi[d]) {
        0.5
    } else {
        0.
    }
}

impl CompositeImpulse {
    pub(super) fn exchange(&mut self, d: usize, total: f64, fine: f64) -> Result<(), Error> {
        self.interface[d] = checked(self.interface[d] + total)?;
        self.into_fine[d] = checked(self.into_fine[d] + fine)?;
        Ok(())
    }

    pub(super) fn constrained_end(&mut self, d: usize, impulse: f64) -> Result<(), Error> {
        self.exterior[d] = checked(self.exterior[d] + impulse)?;
        self.constrained[d] = checked(self.constrained[d] + impulse)?;
        // Reclassify the fine-side transfer already included by the native
        // stage and its replacement. No coarse unknown takes the opposite.
        self.exchange(d, -impulse, -impulse)
    }

    // An unmasked level is either the whole physical grid or the fine
    // grid. Only the latter has artificial ends marked by interface_phase.
    pub(super) fn region(
        &mut self,
        update: &Update<'_>,
        parent: Option<(WallBlock, bool)>,
        dt: f64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        if parent.is_some_and(|(block, _)| block.lower() == [0; 3]) {
            return Ok(());
        }
        let interval = stage_interval(update.stage, dt);
        let state = update.state;
        let grid = state.geometry();
        let n = grid.counts();
        for axis in Axis::ALL {
            let d = axis.index();
            let share =
                |p| parent.map_or(1., |(block, paired)| coarse_fraction(block, d, p, paired));
            let mut dims = grid.face_counts(axis);
            dims[d] -= usize::from(state.periodic.0[d]);
            for k in 0..dims[2] {
                if cancel() {
                    return Err(Error::Cancelled);
                }
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let p = [i, j, k];
                        let active = state.face_active(axis, p);
                        let weight = if active { share(p) } else { 0. };
                        // Physical ends and tangential traces on a fine
                        // artificial plane have no neighboring dual volume.
                        if weight > 0. {
                            for normal in Axis::ALL {
                                let b = normal.index();
                                if state.periodic.0[b] {
                                    continue;
                                }
                                for upper in [false, true] {
                                    if p[b] == usize::from(upper) * (dims[b] - 1) {
                                        let rate = incoming(update, axis, p, normal, upper)?;
                                        let impulse = momentum_product(interval * weight, rate)?;
                                        if state.interface_phase[b].is_some() {
                                            self.exchange(d, impulse, impulse)?;
                                        } else {
                                            self.exterior[d] = checked(self.exterior[d] + impulse)?;
                                        }
                                    }
                                }
                            }
                        }
                        // Internal impulses cancel wherever both dual volumes
                        // have the same retained fraction. Visit each remaining
                        // link once, from its lower-weight or constrained end.
                        if weight == 1. {
                            continue;
                        }
                        for normal in Axis::ALL {
                            for upper in [false, true] {
                                let Some(q) = update
                                    .fluxes
                                    .momentum_neighbor(state, axis, p, normal, upper)
                                else {
                                    continue;
                                };
                                let retained = share(q) - weight;
                                if retained <= 0. || !state.face_active(axis, q) {
                                    continue;
                                }
                                let rate = incoming(update, axis, q, normal, !upper)?;
                                let impulse = momentum_product(interval * retained, rate)?;
                                if active {
                                    self.exchange(d, impulse, 0.)?;
                                } else if state.periodic.0[d] || (p[d] != 0 && p[d] != n[d]) {
                                    self.blocked[d] = checked(self.blocked[d] + impulse)?;
                                } else if state.interface_phase[d].is_some() {
                                    self.exchange(d, impulse, impulse)?;
                                } else {
                                    self.exterior[d] = checked(self.exterior[d] + impulse)?;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn incoming(
    update: &Update<'_>,
    component: Axis,
    p: [usize; 3],
    normal: Axis,
    upper: bool,
) -> Result<f64, Error> {
    use MomentumStage::*;
    let state = update.state;
    let flux = update
        .fluxes
        .dual_flux(state.periodic, component, p, normal, upper)?;
    if flux == 0. {
        return Ok(0.);
    }
    let velocity = match update.stage {
        LimitedFinal(v) | CenteredSecond(v) | CenteredFinal(v) => v,
        _ => &state.velocity,
    };
    let speed = update.fluxes.face_speed(
        state,
        component,
        p,
        (normal, upper, flux),
        update.stage,
        CenteredSamples {
            velocity: &velocity[component.index()],
            new_fraction: Some(update.fraction),
            old_mass: face_mass(state, state.liquid_fraction(), component, p)?,
            new_mass: face_mass(state, update.fraction, component, p)?,
        },
    )?;
    momentum_product(if upper { -flux } else { flux }, speed)
}

#[cfg(test)]
mod tests {
    use super::{CompositeImpulse, WallBlock};
    use crate::voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, VoxelMaterialState as State,
        transport::{TransportStep, TransportTarget, TransportWorkspace},
    };
    use crate::{CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy};

    const LIMIT: usize = 8 << 20;
    const DT: f64 = 1. / 128.;
    const W: f64 = 0.25;
    const U: f64 = 0.5;
    const RHO: f64 = 3.;

    struct Layer {
        state: State,
        output: State,
        work: TransportWorkspace,
    }

    impl Layer {
        fn new(grid: GridGeometry, fine: bool) -> Self {
            let fluid = MaterialProperties::new(RHO, 0.).unwrap();
            let new = || {
                State::new_with_periodic_axes(
                    grid.clone(),
                    MaterialPair::new(fluid, fluid),
                    &vec![1.; grid.cell_len()],
                    [true, true, !fine],
                    LIMIT,
                )
                .unwrap()
            };
            let mut state = new();
            if fine {
                state.interface_phase[2] = Some(1.);
            }
            state.velocity[2].fill(W);
            let work =
                TransportWorkspace::new(&grid, LIMIT, None, MomentumTransport::DonorCell).unwrap();
            Self {
                state,
                output: new(),
                work,
            }
        }

        fn prepare(&mut self) -> TransportStep<'_> {
            self.work
                .prepare(
                    &self.state,
                    DT,
                    1e-12,
                    TransportTarget {
                        fraction: &mut self.output.liquid_fraction,
                        velocity: &mut self.output.velocity,
                        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                        gpu: None,
                    },
                    || false,
                )
                .unwrap()
        }
    }

    fn slab() -> (WallBlock, Layer, Layer) {
        // Obtain a slab partition, then test its interface in uniform fluid,
        // with no solid, projection or viscous effects on the pulse.
        let grid = GridGeometry::new([8, 8, 16], [0.125, 0.125, 0.0625], [0.; 3]).unwrap();
        let mesh = CollisionMesh::new(
            vec![
                [0.375; 3],
                [0.625, 0.375, 0.375],
                [0.375, 0.625, 0.375],
                [0.375, 0.375, 0.625],
            ],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            MeshPolicy::ConvexSolid,
        )
        .unwrap();
        let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
        let block = WallBlock::around(&cut, 2).unwrap();
        let fine_grid = GridGeometry::new(
            block.fine_counts().map(|n| n as u64),
            grid.spacing().map(|h| h / 2.),
            [0.; 3],
        )
        .unwrap();
        (block, Layer::new(grid, false), Layer::new(fine_grid, true))
    }

    #[test]
    fn donor_pulse_has_one_shared_transfer_or_an_independent_deficit() {
        let (block, mut coarse, mut fine) = slab();
        let [nx, ny, _] = coarse.state.grid.face_counts(crate::Axis::X);
        let layer = nx * ny;
        // One coarse layer of X momentum enters at speed W through 1 m².
        let z = block.lower()[2] - 1;
        coarse.state.velocity[0][z * layer..(z + 1) * layer].fill(U);
        let expected = RHO * W * U * DT;
        let mut paired = CompositeImpulse::default();
        coarse
            .prepare()
            .paired_audited(
                fine.prepare(),
                block,
                Default::default(),
                || false,
                Some(&mut paired),
            )
            .unwrap();
        assert_eq!(paired.exterior, [0.; 3]);
        assert_eq!(paired.blocked, [0.; 3]);
        assert_eq!(paired.interface, [0.; 3]);
        assert_eq!(paired.into_fine, [expected, 0., 0.]);
        let mut independent = CompositeImpulse::default();
        coarse
            .prepare()
            .finish_region(block, Default::default(), || false, &mut independent)
            .unwrap();
        fine.prepare()
            .finish_region(block, true, || false, &mut independent)
            .unwrap();
        assert_eq!(independent.interface, [-expected, 0., 0.]);
        assert_eq!(independent.into_fine, [0.; 3]);
    }

    #[test]
    fn prescribed_endpoint_owns_one_fine_half_tile() {
        use crate::Axis;
        use crate::voxel_material::{Inflow, OpenFace};
        let (block, mut coarse, mut fine) = slab();
        let inflow = Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 300.,
        };
        for level in [&mut coarse, &mut fine] {
            level.state.periodic.0[0] = false;
            level.state.open.0[0] = [
                Some(OpenFace::VelocityInlet {
                    speed_m_s: U,
                    inflow,
                }),
                Some(OpenFace::Pressure {
                    pressure_pa: 0.,
                    inflow,
                }),
            ];
            level.state.velocity[0].fill(U);
        }
        // A divergence-free circulation near the upper interface changes
        // just the outgoing donor trace at the first free X velocity.
        let grid = fine.state.geometry().clone();
        let [_, ny, nz] = grid.counts();
        let [dx, _, dz] = grid.spacing();
        let delta = 0.125;
        for y in 0..ny {
            for (offset, sign) in [(0, 1.), (1, -1.)] {
                let u = grid.face_unchecked(Axis::X, [1, y, nz - 1 - offset]);
                fine.state.velocity[0][u] += sign * delta;
                let w = grid.face_unchecked(Axis::Z, [offset, y, nz - 1]);
                fine.state.velocity[2][w] += sign * delta * dz / dx;
            }
        }
        let mut audit = CompositeImpulse::default();
        coarse
            .prepare()
            .paired_audited(
                fine.prepare(),
                block,
                Default::default(),
                || false,
                Some(&mut audit),
            )
            .unwrap();
        // One of the two halves of that sample connects to the prescribed
        // parent inlet. The other crosses the artificial plane in a pair.
        let expected = -RHO * W * delta * DT * dx * 0.5;
        assert_eq!(audit.constrained, [expected, 0., 0.]);
        assert_eq!(audit.exterior[0], expected);
        assert_eq!(audit.interface, [0.; 3]);
    }
}
