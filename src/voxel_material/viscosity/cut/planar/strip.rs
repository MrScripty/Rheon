//! Independent wall-normal strips on staggered tangential velocities.
//! Every parent velocity has its original physical dual mass. The two
//! half-footprints meeting at its face need not share a triangulation.
use super::super::sample;
use super::{Axis, Cell, CutCellGeometry, Error, State, Stencil, TOL, coordinate, multiply};
use crate::GridGeometry;
use crate::voxel_material::{check_limit, face_mass};

mod selection;
pub use selection::WallStripFootprint;

#[cfg(test)]
#[derive(Debug)]
pub(in crate::voxel_material::viscosity) struct Column<const N: usize> {
    /// Tangential face coordinates on the wet side of the wall.
    pub origin: Cell,
    /// Indices in that velocity component, from wall to outer fluid.
    pub faces: [usize; N],
    pub mass_kg: [f64; N],
    /// Wet fraction of the first layer. The remaining layers are full.
    pub wet: f64,
    /// Wall indices for the low and high cells along the tangent.
    /// Adjacent columns share one side, hence half of each patch area.
    pub patches: [Vec<usize>; 2],
}

#[derive(Clone, Copy, Debug)]
pub(in crate::voxel_material::viscosity) struct Line {
    pub n: usize,
    pub t: usize,
    pub sign: f64,
    /// Tangential velocities from the wall through the unsplit parent.
    pub faces: [usize; 4],
    /// Normal velocities on each crossing, in increasing tangential order.
    pub normal: [[usize; 2]; 3],
    pub mass_kg: [f64; 4],
    pub wet: f64,
    /// Adjacent wall cells in the same low/high order as the normal pairs.
    pub cells: [usize; 2],
}

#[derive(Default, Debug)]
pub(in crate::voxel_material::viscosity) struct Layout {
    pub lines: Vec<Line>,
    pub conflicts: usize,
    pub bytes: usize,
    excluded: Vec<usize>,
}

// Reserve once per vector, charging all simultaneously live capacities.
pub(in crate::voxel_material::viscosity) fn buffer<T>(
    count: usize,
    live: &mut usize,
    limit: usize,
) -> Result<Vec<T>, Error> {
    let total = |n: usize| {
        n.checked_mul(size_of::<T>())
            .and_then(|bytes| bytes.checked_add(*live))
            .ok_or(Error::CapacityOverflow)
    };
    check_limit(total(count)?, limit)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(count)
        .map_err(|_| Error::AllocationFailed)?;
    let actual = total(result.capacity())?;
    check_limit(actual, limit)?;
    *live = actual;
    Ok(result)
}

fn pieces_of<'a>(cut: &CutCellGeometry, pieces: &'a [usize], cell: usize) -> &'a [usize] {
    let first = pieces.partition_point(|&id| cut.walls()[id].cell < cell);
    let rest = &pieces[first..];
    &rest[..rest.partition_point(|&id| cut.walls()[id].cell == cell)]
}

struct Plane<'a> {
    state: &'a State,
    cut: &'a CutCellGeometry,
    normal: Axis,
    step: isize,
    pieces: &'a [usize],
}

fn shifted(mut p: Cell, d: usize, step: isize) -> Option<Cell> {
    p[d] = p[d].checked_add_signed(step)?;
    Some(p)
}

impl Plane<'_> {
    // A single cell may contain pieces from both triangles making up a
    // rectangle. Reject a second surface, including a grid-aligned edge.
    fn covers(&self, cell: usize, level: f64, wet: f64) -> bool {
        let ids = pieces_of(self.cut, self.pieces, cell);
        if ids.is_empty() {
            return false;
        }
        let grid = self.cut.geometry();
        let h = grid.spacing();
        let n = self.normal.index();
        let a = (n + 1) % 3;
        let b = (n + 2) % 3;
        let mut area = 0.;
        for &id in ids {
            let wall = &self.cut.walls()[id];
            let v = wall.area_vector_m2;
            if v[a] != 0.
                || v[b] != 0.
                || v[n] * self.step as f64 <= 0.
                || (wall.centroid_m[n] - level).abs() > TOL * h[n]
            {
                return false;
            }
            area += v[n].abs();
        }
        (area / (h[a] * h[b]) - 1.).abs() <= TOL
            && (self.cut.fluid_volumes()[cell] / grid.cell_volume() - wet).abs() <= TOL
    }

    // Each full layer must remain unobstructed across both tangents.
    // A second grid-aligned wall can occupy a cell with unit wet volume.
    fn full(&self, cell: usize) -> bool {
        pieces_of(self.cut, self.pieces, cell).is_empty()
            && self.cut.fluid_volumes()[cell] == self.cut.geometry().cell_volume()
    }

    fn open(&self, axis: Axis, p: Cell) -> Option<()> {
        let grid = self.cut.geometry();
        let h = grid.spacing();
        let d = axis.index();
        let area = h[(d + 1) % 3] * h[(d + 2) % 3];
        let aperture = self.cut.open_areas(axis)[grid.face_index(axis, p)?];
        (self.state.interior_face(axis, p) && (aperture / area - 1.).abs() <= TOL).then_some(())
    }

    fn supported(&self, cell: usize, ids: &[usize], last: isize) -> Option<(f64, bool)> {
        let grid = self.cut.geometry();
        let n = self.normal.index();
        let inner = coordinate(grid, cell);
        let phase = self.state.liquid_fraction[cell];
        let wet = self.cut.fluid_volumes()[cell] / grid.cell_volume();
        let level = self.cut.walls()[ids[0]].centroid_m[n];
        if self.state.materials.viscosity(phase) == 0. || !self.covers(cell, level, wet) {
            return None;
        }
        let outer = grid.cell_position(shifted(inner, n, last * self.step)?)?;
        let mut normal = [0.; 3];
        normal[n] = self.step as f64;
        for &id in ids {
            let wall = &self.cut.walls()[id];
            let anchor = sample(self.cut, wall, normal).ok()?;
            Stencil::new(self.state, self.cut, wall, anchor)?;
            let mesh = self.cut.source_mesh();
            if mesh.policy() == crate::MeshPolicy::TwoSidedSurface
                && !mesh.visible_from_wall(wall.centroid_m, outer, (outer[n] - level).abs())
            {
                return None;
            }
        }
        let mut margin = true;
        for layer in 0..=last {
            let p = shifted(inner, n, layer * self.step)?;
            if layer > 0 {
                let i = grid.cell_index(p)?;
                if !self.full(i) || self.state.liquid_fraction[i] != phase {
                    return None;
                }
                let link = if self.step > 0 { p } else { shifted(p, n, 1)? };
                self.open(self.normal, link)?;
            }
            for d in [(n + 1) % 3, (n + 2) % 3] {
                for side in [-1, 1] {
                    let q = shifted(p, d, side)?;
                    let i = grid.cell_index(q)?;
                    if self.state.liquid_fraction[i] != phase {
                        return None;
                    }
                    if layer == 0 {
                        // Store the extra lateral clearance separately. The
                        // planar stencil still requires every side aperture,
                        // and each primary face still needs two complete,
                        // coplanar footprints with matching fluid depths.
                        margin &= self.covers(i, level, wet);
                    } else {
                        self.full(i).then_some(())?;
                        self.open(Axis::ALL[d], if side > 0 { q } else { p })?;
                    }
                }
            }
        }
        Some((wet, margin))
    }
}

#[derive(Clone, Copy)]
struct Footprint {
    cell: usize,
    normal: Axis,
    step: isize,
    wet: f64,
    margin: bool,
}

// Index only wall cells. All triangle pieces in an eligible footprint
// must share a signed normal, so evaluate that orientation just once.
fn footprints(
    state: &State,
    cut: &CutCellGeometry,
    last: isize,
    edges: bool,
    limit: usize,
) -> Result<(Vec<usize>, Vec<Footprint>), Error> {
    let walls = cut.walls();
    let mut live = 0;
    let mut pieces = buffer(walls.len(), &mut live, limit)?;
    pieces.extend(0..walls.len());
    pieces.sort_unstable_by_key(|&id| (walls[id].cell, id));
    let groups = pieces.chunk_by(|&a, &b| walls[a].cell == walls[b].cell);
    let mut supported = buffer(groups.clone().count(), &mut live, limit)?;
    for ids in groups {
        let wall = &walls[ids[0]];
        let v = wall.area_vector_m2;
        let Some(n) = v.iter().position(|&a| a != 0.) else {
            continue;
        };
        let normal = Axis::ALL[n];
        let step = if v[n] > 0. { 1 } else { -1 };
        let plane = Plane {
            state,
            cut,
            normal,
            step,
            pieces: &pieces,
        };
        if let Some((wet, margin)) = plane.supported(wall.cell, ids, last)
            && (edges || margin)
        {
            supported.push(Footprint {
                cell: wall.cell,
                normal,
                step,
                wet,
                margin,
            });
        }
    }
    Ok((pieces, supported))
}

struct Pair {
    wall: Footprint,
    margin: bool,
    tangent: Axis,
    cells: [usize; 2],
}

fn pairs<'a>(
    grid: &'a GridGeometry,
    supported: &'a [Footprint],
) -> impl Iterator<Item = Pair> + 'a {
    supported.iter().copied().flat_map(move |wall| {
        let origin = coordinate(grid, wall.cell);
        Axis::ALL.into_iter().filter_map(move |tangent| {
            if tangent == wall.normal {
                return None;
            }
            // Do not wrap to the opposite periodic seam.
            let lo = grid.cell_index(shifted(origin, tangent.index(), -1)?)?;
            let left = supported[supported.binary_search_by_key(&lo, |q| q.cell).ok()?];
            if left.normal != wall.normal
                || left.step != wall.step
                || (left.wet - wall.wet).abs() > TOL
            {
                return None;
            }
            Some(Pair {
                wall,
                margin: wall.margin && left.margin,
                tangent,
                cells: [lo, wall.cell],
            })
        })
    })
}

impl Pair {
    fn primary<const N: usize>(&self, state: &State) -> Result<([usize; N], [f64; N]), Error> {
        let grid = state.geometry();
        let origin = coordinate(grid, self.wall.cell);
        let rho = state
            .materials
            .density(state.liquid_fraction[self.wall.cell]);
        let full_mass = multiply(grid.cell_volume(), rho)?;
        let mut faces = [0; N];
        let mut mass_kg = [0.; N];
        for layer in 0..N {
            let p = shifted(
                origin,
                self.wall.normal.index(),
                layer as isize * self.wall.step,
            )
            .ok_or(Error::GeometryMismatch)?;
            faces[layer] = grid
                .face_index(self.tangent, p)
                .ok_or(Error::GeometryMismatch)?;
            mass_kg[layer] = face_mass(state, &state.liquid_fraction, self.tangent, p)?;
            let expected = if layer == 0 { self.wall.wet } else { 1. };
            if mass_kg[layer] <= 0. || (mass_kg[layer] / full_mass - expected).abs() > TOL {
                return Err(Error::GeometryMismatch);
            }
        }
        Ok((faces, mass_kg))
    }

    fn line(&self, state: &State) -> Result<Line, Error> {
        let grid = state.geometry();
        let (faces, mass_kg) = self.primary(state)?;
        let axis = self.wall.normal;
        let n = axis.index();
        let step = self.wall.step;
        let mut normal = [[0; 2]; 3];
        for (i, crossing) in normal.iter_mut().enumerate() {
            // The crossing is on the high side of a positive step,
            // the low side of a negative step. Tangent order never flips.
            let distance = step * i as isize + isize::from(step > 0);
            for (face, cell) in crossing.iter_mut().zip(self.cells) {
                let p =
                    shifted(coordinate(grid, cell), n, distance).ok_or(Error::GeometryMismatch)?;
                *face = grid.face_index(axis, p).ok_or(Error::GeometryMismatch)?;
                if !state.interior_face(axis, p)
                    || face_mass(state, &state.liquid_fraction, axis, p)? <= 0.
                {
                    return Err(Error::GeometryMismatch);
                }
            }
        }
        Ok(Line {
            n,
            t: self.tangent.index(),
            sign: step as f64,
            faces,
            normal,
            mass_kg,
            wet: self.wall.wet,
            cells: self.cells,
        })
    }
}

// Each index belongs to a resident f64 velocity vector. Three keys per
// index therefore fit in usize even on targets with a 32-bit address space.
fn face_key(axis: usize, face: usize) -> usize {
    3 * face + axis
}

fn discard_conflicts(lines: &mut Vec<Line>, limit: usize) -> Result<usize, Error> {
    let count = lines.len();
    let mut live = lines.capacity() * size_of::<Line>();
    let mut keys = buffer(
        count.checked_mul(10).ok_or(Error::CapacityOverflow)?,
        &mut live,
        limit,
    )?;
    for line in lines.iter() {
        keys.extend(line.faces.map(|face| face_key(line.t, face)));
    }
    let boundary = keys.len();
    for line in lines.iter() {
        keys.extend(line.normal.iter().flatten().map(|&i| face_key(line.n, i)));
    }
    let (primary, normal) = keys.split_at_mut(boundary);
    primary.sort_unstable();
    normal.sort_unstable();

    // Keep the original ownership lists throughout filtering. Discard
    // every participant, including one touching an already rejected line.
    // A repeated mixed row necessarily shares a primary face or exchanges
    // primary and normal roles. Normal-only samples may be shared.
    lines.retain(|line| {
        line.faces.iter().all(|&face| {
            let key = face_key(line.t, face);
            let first = primary.partition_point(|&k| k < key);
            primary.get(first + 1) != Some(&key) && normal.binary_search(&key).is_err()
        }) && line
            .normal
            .iter()
            .flatten()
            .all(|&i| primary.binary_search(&face_key(line.n, i)).is_err())
    });
    Ok(count - lines.len())
}

/// Build one layout for the current stationary geometry and phase field.
/// The limit covers peak additional vector storage, excluding the borrowed state.
pub(in crate::voxel_material::viscosity) fn layout(
    state: &State,
    edges: bool,
    limit: usize,
) -> Result<Layout, Error> {
    let Some(cut) = state.cut_cell_geometry() else {
        return Ok(Layout::default());
    };
    if state.solid_frame().is_some() {
        return Ok(Layout::default());
    }
    let (pieces, supported) = footprints(state, cut, 3, edges, limit)?;
    drop(pieces);
    let mut live = supported.capacity() * size_of::<Footprint>();
    let count = pairs(state.geometry(), &supported).count();
    let mut lines = buffer(count, &mut live, limit)?;
    for pair in pairs(state.geometry(), &supported) {
        lines.push(pair.line(state)?);
    }
    drop(supported);
    let conflicts = discard_conflicts(&mut lines, limit)?;
    if lines.is_empty() {
        lines = Vec::new();
    }
    let bytes = lines.capacity() * size_of::<Line>();
    Ok(Layout {
        lines,
        conflicts,
        bytes,
        excluded: Vec::new(),
    })
}

/// Single-orientation experiment before the multi-axis exclusion pass.
#[cfg(test)]
pub(in crate::voxel_material::viscosity) fn columns<const N: usize>(
    state: &State,
    normal: Axis,
    step: isize,
    tangent: Axis,
) -> Result<Vec<Column<N>>, Error> {
    if !(4..=7).contains(&N) || normal == tangent || !matches!(step, -1 | 1) {
        return Err(Error::GeometryMismatch);
    }
    let Some(cut) = state.cut_cell_geometry() else {
        return Ok(Vec::new());
    };
    if state.solid_frame().is_some() {
        return Ok(Vec::new());
    }
    let (pieces, supported) = footprints(state, cut, (N - 1) as isize, false, usize::MAX)?;
    pairs(state.geometry(), &supported)
        .filter(|p| p.wall.normal == normal && p.wall.step == step && p.tangent == tangent)
        .map(|p| {
            let (faces, mass_kg) = p.primary(state)?;
            Ok(Column {
                origin: coordinate(state.geometry(), p.wall.cell),
                faces,
                mass_kg,
                wet: p.wall.wet,
                patches: p.cells.map(|i| pieces_of(cut, &pieces, i).to_vec()),
            })
        })
        .collect()
}

pub(in crate::voxel_material::viscosity::cut) mod regions;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod coverage;
