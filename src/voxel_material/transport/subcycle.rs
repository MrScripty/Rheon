//! Bounded local integration of donor transport. The divergence-free volume
//! rates stay fixed during scalar transport. Their time-averaged phase flux
//! then defines a single set of dual mass rates for the momentum update.
use super::{COURANT_LIMIT, MomentumFluxes, momentum_product, scalar};
use crate::voxel_material::{
    VoxelMaterialError, VoxelMaterialState, check_limit, checked, coordinate, divide, face_mass,
    multiply,
};
use crate::{Axis, CutCellGeometry};

type Result<T> = std::result::Result<T, VoxelMaterialError>;

pub(crate) const MAX_STEPS: usize = 8;

pub(crate) fn small(volume: f64, full: f64) -> bool {
    volume > 0.0 && volume < 0.5 * full
}

fn steps_for(courant: f64) -> Result<usize> {
    let limit = MAX_STEPS as f64 * COURANT_LIMIT;
    if courant > limit {
        return Err(VoxelMaterialError::Courant {
            actual: courant,
            limit,
        });
    }
    Ok(((courant / COURANT_LIMIT).ceil() as usize).max(1))
}

struct Cell {
    index: u32,
    next: f64,
}

struct Face {
    position: [u16; 3],
    axis: Axis,
    next: f64,
}

pub(crate) struct LocalTransport {
    cells: Vec<Cell>,
    faces: Vec<Face>,
}

// The required clear outer layer makes every incident face interior.
// Emit a shared face once from its positive cell if both cells are small.
fn visit(cut: &CutCellGeometry, mut cell: impl FnMut(u32), mut face: impl FnMut(Axis, [usize; 3])) {
    let grid = cut.geometry();
    let full = grid.cell_volume();
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        if !small(volume, full) {
            continue;
        }
        cell(i as u32);
        let p = coordinate(grid, i);
        for axis in Axis::ALL {
            let mut high = p;
            high[axis.index()] += 1;
            let open = |q| cut.open_areas(axis)[grid.face_unchecked(axis, q)] > 0.0;
            if open(p) {
                face(axis, p);
            }
            if open(high) && !small(cut.fluid_volumes()[grid.cell_unchecked(high)], full) {
                face(axis, high);
            }
        }
    }
}

pub(super) fn local_face(state: &VoxelMaterialState, axis: Axis, p: [usize; 3]) -> bool {
    let d = axis.index();
    let grid = state.geometry();
    if p[d] == 0 || p[d] == grid.counts()[d] {
        return false;
    }
    let mut low = p;
    low[d] -= 1;
    [low, p]
        .into_iter()
        .any(|q| small(state.wet_volume(grid.cell_unchecked(q)), grid.cell_volume()))
}

impl LocalTransport {
    fn counts(cut: &CutCellGeometry) -> (usize, usize) {
        let mut cells = 0;
        let mut faces = 0;
        visit(cut, |_| cells += 1, |_, _| faces += 1);
        (cells, faces)
    }

    // The supported cell count bounds both lists and their packed coordinates.
    pub(crate) fn minimum_payload(cut: &CutCellGeometry) -> usize {
        let (nc, nf) = Self::counts(cut);
        nc * size_of::<Cell>() + nf * size_of::<Face>()
    }

    pub(crate) fn new(cut: &CutCellGeometry, limit: usize) -> Result<Self> {
        let (nc, nf) = Self::counts(cut);
        check_limit(nc * size_of::<Cell>() + nf * size_of::<Face>(), limit)?;
        let mut cells = Vec::new();
        let mut faces = Vec::new();
        cells
            .try_reserve_exact(nc)
            .map_err(|_| VoxelMaterialError::AllocationFailed)?;
        faces
            .try_reserve_exact(nf)
            .map_err(|_| VoxelMaterialError::AllocationFailed)?;
        visit(
            cut,
            |index| cells.push(Cell { index, next: 0.0 }),
            |axis, p| {
                faces.push(Face {
                    axis,
                    position: p.map(|v| v as u16),
                    next: 0.0,
                })
            },
        );
        let value = Self { cells, faces };
        check_limit(value.allocated_bytes(), limit)?;
        Ok(value)
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.cells.capacity() * size_of::<Cell>() + self.faces.capacity() * size_of::<Face>()
    }

    // At the start of every substep all cells read the same time level.
    // Ordinary cells retain the original donor trace for the whole interval.
    pub(super) fn phase(
        &mut self,
        state: &VoxelMaterialState,
        q: &[Vec<f64>; 3],
        dt: f64,
        current: &mut [f64],
        mean: &mut [f64],
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<usize> {
        let grid = state.geometry();
        let mut max_c = 0.0_f64;
        for node in &self.cells {
            let i = node.index as usize;
            let p = coordinate(grid, i);
            let mut rates = [0.0; 2];
            for axis in Axis::ALL {
                let d = axis.index();
                let mut high = p;
                high[d] += 1;
                for flux in [
                    -q[d][grid.face_unchecked(axis, p)],
                    q[d][grid.face_unchecked(axis, high)],
                ] {
                    let r = &mut rates[usize::from(flux > 0.0)];
                    *r = checked(*r + flux.abs())?;
                }
            }
            max_c = max_c.max(divide(
                multiply(dt, rates[0].max(rates[1]))?,
                state.wet_volume(i),
            )?);
        }
        let steps = steps_for(max_c)?;
        if steps == 1 {
            return Ok(1);
        }
        let subdt = divide(dt, steps as f64)?;
        current.copy_from_slice(state.liquid_fraction());
        mean.copy_from_slice(state.liquid_fraction());
        for k in 0..steps {
            if cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            for node in &mut self.cells {
                let i = node.index as usize;
                let p = coordinate(grid, i);
                let value = current[i];
                let mut change = 0.0;
                for axis in Axis::ALL {
                    let d = axis.index();
                    let mut high = p;
                    high[d] += 1;
                    for (face, sign) in [(p, 1.0), (high, -1.0)] {
                        let rate = sign * q[d][grid.face_unchecked(axis, face)];
                        if rate <= 0.0 {
                            continue;
                        }
                        let mut donor = face;
                        if face == p {
                            donor[d] -= 1;
                        }
                        let weight = divide(multiply(subdt, rate)?, state.wet_volume(i))?;
                        change = scalar(
                            change + weight * (current[grid.cell_unchecked(donor)] - value),
                        )?;
                    }
                }
                node.next = scalar(value + change)?;
                if !(0.0..=1.0).contains(&node.next) {
                    return Err(VoxelMaterialError::InvalidFraction { cell: i });
                }
                mean[i] = scalar(mean[i] + (value - mean[i]) / (k + 1) as f64)?;
            }
            for node in &self.cells {
                current[node.index as usize] = node.next;
            }
        }
        Ok(steps)
    }
}

impl MomentumFluxes<'_> {
    // With a fixed time-averaged mass rate, dual masses vary linearly
    // between the audited endpoints. Bound every substep using the smaller
    // mass. Return the greatest Courant number actually used for the bound.
    pub(super) fn local_momentum(
        &self,
        local: &mut LocalTransport,
        state: &VoxelMaterialState,
        fraction: &[f64],
        dt: f64,
        [current, mean]: [&mut [Vec<f64>; 3]; 2],
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<(usize, f64)> {
        let mut max_c = 0.0_f64;
        for face in &local.faces {
            let p = face.position.map(usize::from);
            let old = face_mass(state, state.liquid_fraction(), face.axis, p)?;
            let new = face_mass(state, fraction, face.axis, p)?;
            let mut outflow = 0.0;
            for normal in Axis::ALL {
                for high in [false, true] {
                    let flux = self.dual_flux(state.periodic, face.axis, p, normal, high)?;
                    let signed = if high { flux } else { -flux };
                    outflow = checked(outflow + signed.max(0.0))?;
                }
            }
            max_c = max_c.max(divide(multiply(dt, outflow)?, old.min(new))?);
        }
        let steps = steps_for(max_c)?;
        if steps == 1 {
            return Ok((1, 0.0));
        }
        let subdt = divide(dt, steps as f64)?;
        for d in 0..3 {
            current[d].copy_from_slice(&state.velocity[d]);
            mean[d].copy_from_slice(&state.velocity[d]);
        }
        for k in 0..steps {
            if cancel() {
                return Err(VoxelMaterialError::Cancelled);
            }
            for face in &mut local.faces {
                let p = face.position.map(usize::from);
                let d = face.axis.index();
                let index = self.grid.face_unchecked(face.axis, p);
                let old = face_mass(state, state.liquid_fraction(), face.axis, p)?;
                let new = face_mass(state, fraction, face.axis, p)?;
                let mass_at = |step: usize| {
                    let t = step as f64 / steps as f64;
                    checked((1.0 - t) * old + t * new)
                };
                let mut net = 0.0;
                for normal in Axis::ALL {
                    for high in [false, true] {
                        let flux = self.dual_flux(state.periodic, face.axis, p, normal, high)?;
                        if flux == 0.0 {
                            continue;
                        }
                        let signed = if high { flux } else { -flux };
                        let donor = self.momentum_donor(
                            state,
                            face.axis,
                            p,
                            (normal, high),
                            flux,
                            &current[d],
                        );
                        net = checked(net + momentum_product(signed, donor)?)?;
                    }
                }
                let speed = current[d][index];
                let momentum =
                    checked(multiply(mass_at(k)?, speed)? - momentum_product(subdt, net)?)?;
                face.next = divide(momentum, mass_at(k + 1)?)?;
                mean[d][index] =
                    checked(mean[d][index] + (speed - mean[d][index]) / (k + 1) as f64)?;
            }
            for face in &local.faces {
                let index = self
                    .grid
                    .face_unchecked(face.axis, face.position.map(usize::from));
                current[face.axis.index()][index] = face.next;
            }
        }
        Ok((steps, max_c / steps as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CollisionMesh, GridGeometry, MeshPolicy,
        solid_mask::OccupiedSolid,
        voxel_material::{
            MaterialPair, MaterialProperties, MomentumTransport, faces, flux_tree::FluxTree,
            transport::TransportWorkspace,
        },
    };

    const LIMIT: usize = 4 << 20;

    fn contraction() -> (VoxelMaterialState, TransportWorkspace) {
        let grid = GridGeometry::new([8; 3], [1.0; 3], [0.0; 3]).unwrap();
        let lo = [3.0, 2.0, 2.0];
        let hi = [5.0, 3.875, 5.0];
        let vertices = (0..8)
            .map(|i| std::array::from_fn(|d| if i & (1 << d) == 0 { lo[d] } else { hi[d] }))
            .collect();
        let triangles = vec![
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
            [0, 1, 5],
            [0, 5, 4],
            [1, 3, 7],
            [1, 7, 5],
            [3, 2, 6],
            [3, 6, 7],
            [2, 0, 4],
            [2, 4, 6],
        ];
        let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
        let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
        let material = MaterialProperties::new(1.0, 0.0).unwrap();
        let mut fraction = vec![0.0; grid.cell_len()];
        fraction[grid.cell_unchecked([3, 3, 3])] = 1.0;
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            MaterialPair::new(material, material),
            &fraction,
            [true, false, false],
            Some(OccupiedSolid::Cut(cut.clone())),
            LIMIT,
        )
        .unwrap();
        // The two short cells have 1/8 m³ each. A constant 1/8 m³/s
        // periodic flux passes through the contraction without divergence.
        for x in 0..=8 {
            let i = grid.face_unchecked(Axis::X, [x, 3, 3]);
            state.velocity[0][i] = 0.125 / cut.open_areas(Axis::X)[i];
        }
        let mut workspace =
            TransportWorkspace::new(&grid, LIMIT, None, MomentumTransport::DonorCell).unwrap();
        workspace.flux_tree = Some(
            FluxTree::new(
                &grid,
                state.solid().unwrap(),
                grid.cell_len() - cut.occupied_count(),
                Default::default(),
                LIMIT,
            )
            .unwrap(),
        );
        workspace.local = Some(LocalTransport::new(&cut, LIMIT).unwrap());
        (state, workspace)
    }

    #[test]
    fn pulse_crosses_two_small_cells_and_a_slow_neighbor_with_one_shared_integral() {
        let (state, mut workspace) = contraction();
        let grid = state.geometry();
        let mut fraction = vec![0.0; grid.cell_len()];
        let mut velocity = faces(grid).unwrap();
        let report = workspace
            .advect(&state, 1.0, 1e-10, &mut fraction, &mut velocity, || false)
            .unwrap();
        assert_eq!((report.phase_substeps, report.momentum_substeps), (2, 2));
        assert_eq!(report.volume_courant, 0.5);
        assert_eq!(report.mass_courant, 0.5);
        // Two half steps give (1,0) -> (1/2,1/2) -> (1/4,1/2).
        // Only the second substep carries liquid into the full cell.
        for (x, expected) in [(3, 0.25), (4, 0.5), (5, 0.03125)] {
            assert_eq!(fraction[grid.cell_unchecked([x, 3, 3])], expected);
        }
        assert_eq!(report.phase_volumes[0], 0.125);
        let index = |x| grid.face_unchecked(Axis::X, [x, 3, 3]);
        // At the entrance M=(1+1/8)/2. After the first half step
        // u3=1-(1-1/8)/9. The next step transports that trace to u4.
        let expected = 1.0 - 0.5 * (1.0 - 0.125) / 9.0;
        assert!((velocity[0][index(4)] - expected).abs() < 1e-14);
        let momentum = |u: &[f64]| {
            (0..8)
                .map(|x| {
                    let mass = match x {
                        3 | 5 => 0.5625,
                        4 => 0.125,
                        _ => 1.0,
                    };
                    mass * u[index(x)]
                })
                .sum::<f64>()
        };
        assert!((momentum(&velocity[0]) - momentum(state.velocity(Axis::X))).abs() < 1e-14);
        assert_eq!(velocity[0][index(8)], velocity[0][index(0)]);
    }

    #[test]
    fn excessive_local_work_rejects_then_reuses_the_workspace() {
        let (state, mut workspace) = contraction();
        let mut f = vec![0.0; state.geometry().cell_len()];
        let mut u = faces(state.geometry()).unwrap();
        let result = workspace.advect(&state, 4.125, 1e-10, &mut f, &mut u, || false);
        assert!(matches!(
            result,
            Err(VoxelMaterialError::Courant {
                actual: 4.125,
                limit: 4.0
            })
        ));
        let report = workspace
            .advect(&state, 4.0, 1e-10, &mut f, &mut u, || false)
            .unwrap();
        assert_eq!(report.phase_substeps, 8);
        assert_eq!(report.momentum_substeps, 8);
        assert_eq!(report.phase_volumes[0], 0.125);
        assert!(f.iter().all(|x| (0.0..=1.0).contains(x)));
    }
}
