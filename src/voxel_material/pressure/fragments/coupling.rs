//! Free rigid bodies in the endpoint pressure solve.
//!
//! Columns of G hold the outward volume flux of the body per unit of each
//! velocity component. The body then receives the pressure impulse
//! −dt Gᵀp, and M (V − V₀) = −dt Gᵀp. Substitution adds G M⁻¹ Gᵀ to the
//! symmetric pressure graph. This term has rank six at most, so the
//! multigrid preconditioner of the graph itself remains effective.
//!
//! Local pressure jumps j = H⁻ᵀ(s − Eᵀp) also push on the body. With
//! h = H⁻¹ZᵀG the reduced columns are G̃ = PᵀG − E h, and S = M + hᵀh
//! replaces M. All added mass is therefore implicit. A light body needs
//! neither relaxation nor repeated pressure solves.
//!
//! A divided voxel and all voxels that share its jumps touch the same body.
//! Every free body therefore adds a term of its own.
use super::graph::Row;
use super::reduction::Elimination;
use super::{Budget, Error, FragmentInput, MAX_PARTS, Parts, checked, divide, multiply, sum};
use crate::cut_cell::fragments::FragmentGeometry;
#[cfg(any(
    test,
    all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
))]
use crate::operator::LowRank;
use crate::operator::{OperatorError, PressureElimination};
use crate::voxel_material::{
    RigidWallVelocity, VoxelMaterialState as State,
    stretch::{Stretch, real_wall},
};
use crate::{CutCellGeometry, CutCellWall};

/// Linear velocity followed by angular velocity about the pivot.
pub(in crate::voxel_material) type Motion = [f64; 6];
pub(in crate::voxel_material) type Inertia = [Motion; 6];

/// Velocity unknowns of one body. The mass matrix is in world axes about
/// the pivot at the end pose. Fixed components keep their initial value.
pub(in crate::voxel_material) struct FreeWall {
    pub id: usize,
    pub inertia: Inertia,
    pub free: [bool; 6],
    /// Input: velocity after every impulse except the end pressure.
    /// Output: velocity satisfying the coupled momentum balance.
    pub velocity: RigidWallVelocity,
    /// Output: force and moment of the end pressure about the pivot.
    pub reaction: Motion,
}

fn motion(wall: RigidWallVelocity) -> Motion {
    let [a, b, c] = wall.translation_m_s;
    let [d, e, f] = wall.angular_velocity_rad_s;
    [a, b, c, d, e, f]
}

/// Force and moment about the pivot that a unit pressure exerts on an area.
/// Any other force at a point has the same form.
pub(in crate::voxel_material) fn column(
    point: [f64; 3],
    area: [f64; 3],
    pivot: [f64; 3],
) -> Result<Motion, Error> {
    let r: [f64; 3] = std::array::from_fn(|d| point[d] - pivot[d]);
    let moment = |a: usize, b: usize| checked(multiply(r[a], area[b])? - multiply(r[b], area[a])?);
    Ok([
        area[0],
        area[1],
        area[2],
        moment(1, 2)?,
        moment(2, 0)?,
        moment(0, 1)?,
    ])
}

fn dot(a: &Motion, b: &Motion) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Cholesky factor of the free block. Fixed rows are replaced by identity.
#[derive(Clone, Copy)]
pub(in crate::voxel_material) struct Factor {
    lower: Inertia,
    free: [bool; 6],
}

impl Factor {
    pub fn new(mut a: Inertia, free: [bool; 6]) -> Result<Self, Error> {
        for i in 0..6 {
            for j in 0..6 {
                if !free[i] || !free[j] {
                    a[i][j] = f64::from(u8::from(i == j));
                }
            }
        }
        let mut lower = [[0.; 6]; 6];
        for i in 0..6 {
            for j in 0..=i {
                let v = checked(a[i][j] - (0..j).map(|k| lower[i][k] * lower[j][k]).sum::<f64>())?;
                lower[i][j] = if i == j {
                    if v <= 0. {
                        return Err(Error::InvalidSolidMotion);
                    }
                    v.sqrt()
                } else {
                    divide(v, lower[j][j])?
                };
            }
        }
        Ok(Self { lower, free })
    }

    /// Apply the inverse of the lower factor alone.
    fn forward(&self, mut x: Motion) -> Motion {
        for (v, free) in x.iter_mut().zip(self.free) {
            if !free {
                *v = 0.;
            }
        }
        let l = &self.lower;
        for i in 0..6 {
            let known: f64 = (0..i).map(|j| l[i][j] * x[j]).sum();
            x[i] = (x[i] - known) / l[i][i];
        }
        x
    }

    pub fn solve(&self, x: Motion) -> Motion {
        let mut x = self.forward(x);
        let l = &self.lower;
        for i in (0..6).rev() {
            let known: f64 = (i + 1..6).map(|j| l[j][i] * x[j]).sum();
            x[i] = (x[i] - known) / l[i][i];
        }
        x
    }
}

/// Reduced coupling columns of all free bodies.
pub(super) struct Coupling<'a> {
    inner: Option<&'a Elimination<'a>>,
    bodies: Vec<Columns>,
}

/// Reduced columns of one body on a sparse, ascending list of cells.
struct Columns {
    cells: Vec<(usize, Motion)>,
    factor: Factor,
}

/// Outward flux columns of the separately resolved parts, in row order.
pub(super) struct PartColumns(Vec<[Motion; MAX_PARTS]>);

impl PartColumns {
    /// Columns of each body.
    pub(super) fn of(
        input: FragmentInput<'_>,
        rows: &[Row],
        bodies: &[FreeWall],
        budget: &mut Budget,
    ) -> Result<Vec<Self>, Error> {
        let bodies = bodies.iter();
        bodies
            .map(|body| Self::new(input, rows, body.id, body.velocity.pivot_m, budget))
            .collect()
    }

    fn new(
        input: FragmentInput<'_>,
        rows: &[Row],
        id: usize,
        pivot: [f64; 3],
        budget: &mut Budget,
    ) -> Result<Self, Error> {
        let mut parts = budget.array::<[Motion; MAX_PARTS]>(rows.len())?;
        let cut = input.next;
        for wall in cut.walls() {
            let Ok(i) = rows.binary_search_by_key(&wall.owner.cell, |r| r.cell) else {
                continue;
            };
            if cut.cut().cell_body(wall.owner.cell) != Some(id) {
                continue;
            }
            let add = column(wall.centroid_m, wall.area_vector_m2, pivot)?;
            for (x, v) in parts[i][wall.owner.part].iter_mut().zip(add) {
                *x = checked(*x + v)?;
            }
        }
        Ok(Self(parts))
    }

    /// Flux of a velocity change, for the balance of each part.
    pub(super) fn add_source(&self, rows: &mut [Row], change: &Motion) -> Result<(), Error> {
        for (row, parts) in rows.iter_mut().zip(&self.0) {
            for (part, g) in parts.iter().enumerate() {
                if row.volume[part] > 0. {
                    row.add_source(part, dot(g, change))?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn part(&self, row: usize) -> &[Motion; MAX_PARTS] {
        &self.0[row]
    }
}

impl<'a> Coupling<'a> {
    /// `local` holds h of each body, one entry per jump in elimination order.
    pub(super) fn new(
        cut: &CutCellGeometry,
        inner: Option<&'a Elimination<'a>>,
        local: &[Vec<Motion>],
        bodies: &[FreeWall],
        budget: &mut Budget,
    ) -> Result<Self, Error> {
        let bodies = bodies.iter().zip(local);
        let bodies = bodies.map(|(body, local)| Columns::new(cut, inner, local, body, budget));
        Ok(Self {
            inner,
            bodies: bodies.collect::<Result<_, _>>()?,
        })
    }

    /// Velocity change of each body caused by the pressures `p` over `dt`
    /// seconds.
    pub(super) fn response(&self, p: &[f64], dt: f64) -> Result<Vec<Motion>, Error> {
        self.bodies.iter().map(|b| b.response(p, dt)).collect()
    }

    /// Velocity change of each body caused by the jumps alone, before the
    /// cell solve.
    pub(super) fn local_response(
        &self,
        local: &[Vec<Motion>],
        source: impl Iterator<Item = f64> + Clone,
        dt: f64,
    ) -> Result<Vec<Motion>, Error> {
        let bodies = self.bodies.iter().zip(local);
        bodies
            .map(|(body, local)| body.local_response(local, source.clone(), dt))
            .collect()
    }
}

impl Columns {
    fn new(
        cut: &CutCellGeometry,
        inner: Option<&Elimination<'_>>,
        local: &[Motion],
        body: &FreeWall,
        budget: &mut Budget,
    ) -> Result<Self, Error> {
        let pivot = body.velocity.pivot_m;
        let extra = inner.map_or(0, Elimination::coupled_cells);
        let count = cut
            .walls()
            .len()
            .checked_add(extra)
            .ok_or(Error::CapacityOverflow)?;
        let mut cells = budget.array::<(usize, Motion)>(count)?;
        cells.clear();
        for (i, wall) in cut.walls().iter().enumerate() {
            if cut.wall_body(i) == Some(body.id) {
                let CutCellWall {
                    cell,
                    centroid_m,
                    area_vector_m2,
                    ..
                } = *wall;
                cells.push((cell, column(centroid_m, area_vector_m2, pivot)?));
            }
        }
        let mut inertia = body.inertia;
        if let Some(elimination) = inner {
            elimination.couple(local, |cell, g| cells.push((cell, g)))?;
            for h in local {
                for i in 0..6 {
                    for j in 0..6 {
                        inertia[i][j] = checked(inertia[i][j] + h[i] * h[j])?;
                    }
                }
            }
        }
        // A stable sort keeps the summation order independent of threads.
        cells.sort_by_key(|&(cell, _)| cell);
        cells.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            if same {
                for (a, b) in kept.1.iter_mut().zip(next.1) {
                    *a += b;
                }
            }
            same
        });
        Ok(Self {
            cells,
            factor: Factor::new(inertia, body.free)?,
        })
    }

    fn response(&self, p: &[f64], dt: f64) -> Result<Motion, Error> {
        let mut impulse = self.load(p);
        for v in &mut impulse {
            *v = multiply(-dt, *v)?;
        }
        Ok(self.factor.solve(impulse))
    }

    fn local_response(
        &self,
        local: &[Motion],
        source: impl Iterator<Item = f64>,
        dt: f64,
    ) -> Result<Motion, Error> {
        let mut impulse = [0.; 6];
        for (h, s) in local.iter().zip(source) {
            for (v, h) in impulse.iter_mut().zip(h) {
                *v = checked(*v - dt * h * s)?;
            }
        }
        Ok(self.factor.solve(impulse))
    }

    fn load(&self, p: &[f64]) -> Motion {
        let mut total = [0.; 6];
        for (cell, g) in &self.cells {
            for (t, g) in total.iter_mut().zip(g) {
                *t += g * p[*cell];
            }
        }
        total
    }
}

impl PressureElimination for Coupling<'_> {
    fn subtract(&self, pressure: &[f64], out: &mut [f64]) -> Result<(), OperatorError> {
        if let Some(inner) = self.inner {
            inner.subtract(pressure, out)?;
        }
        for body in &self.bodies {
            let velocity = body.factor.solve(body.load(pressure));
            for (cell, g) in &body.cells {
                out[*cell] += dot(g, &velocity);
                if !out[*cell].is_finite() {
                    return Err(OperatorError::ArithmeticFailure);
                }
            }
        }
        Ok(())
    }

    #[cfg(any(
        test,
        all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
    ))]
    fn columns(&self, out: &mut LowRank) -> Result<(), OperatorError> {
        if let Some(inner) = self.inner {
            inner.columns(out)?;
        }
        // G̃ S⁻¹ G̃ᵀ with S = L Lᵀ has the columns G̃ L⁻ᵀ.
        for body in &self.bodies {
            for i in (0..6).filter(|&i| body.factor.free[i]) {
                let column = body.cells.iter();
                out.push(
                    1.,
                    column.map(|(cell, g)| ([*cell, usize::MAX], body.factor.forward(*g)[i])),
                )?;
            }
        }
        Ok(())
    }

    fn scaled_residual(&self, residual: &[f64], dt: f64) -> f64 {
        self.inner
            .map_or(0., |inner| inner.scaled_residual(residual, dt))
    }
}

impl FreeWall {
    pub(in crate::voxel_material) fn advance(&mut self, change: &Motion) -> Result<(), Error> {
        let [a, b, c, d, e, f] = *change;
        for (v, x) in self.velocity.translation_m_s.iter_mut().zip([a, b, c]) {
            *v = flush(checked(*v + x)?);
        }
        for (v, x) in (self.velocity.angular_velocity_rad_s.iter_mut()).zip([d, e, f]) {
            *v = flush(checked(*v + x)?);
        }
        Ok(())
    }

    /// Sum the recovered pressures over the wetted surface. The momentum
    /// of the body must change by exactly this impulse on every free axis.
    pub(super) fn measure(
        &mut self,
        cut: &CutCellGeometry,
        rows: &[Row],
        parts: &PartColumns,
        p: &[f64],
        jumps: &[Parts],
    ) -> Result<(), Error> {
        let pivot = self.velocity.pivot_m;
        let mut total = [0.; 6];
        for (i, wall) in cut.walls().iter().enumerate() {
            if cut.wall_body(i) != Some(self.id)
                || rows.binary_search_by_key(&wall.cell, |r| r.cell).is_ok()
            {
                continue;
            }
            let g = column(wall.centroid_m, wall.area_vector_m2, pivot)?;
            for (t, g) in total.iter_mut().zip(g) {
                *t = checked(*t - g * p[wall.cell])?;
            }
        }
        for (i, values) in jumps.iter().enumerate() {
            for (g, p) in parts.part(i).iter().zip(values) {
                for (t, g) in total.iter_mut().zip(g) {
                    *t = checked(*t - g * p)?;
                }
            }
        }
        self.reaction = total;
        Ok(())
    }

    pub(super) fn motion(&self) -> Motion {
        motion(self.velocity)
    }
}

// The rigid map admits zero or normal components only.
fn flush(v: f64) -> f64 {
    if v.is_subnormal() { 0. } else { v }
}

pub(super) fn difference(a: Motion, b: Motion) -> Motion {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Hydrostatic part of the wall pressure missing from the cell value.
/// The pressure solve samples p at cell centres. On its own that makes
/// buoyancy jump as a wall crosses a cell. Adding ρ g·(x − x_cell) over each
/// patch recovers the displaced weight of a uniform fluid exactly.
pub(in crate::voxel_material) fn hydrostatic_defect(
    state: &State,
    fragments: Option<FragmentInput<'_>>,
    id: usize,
    pivot: [f64; 3],
    gravity: [f64; 3],
) -> Result<Motion, Error> {
    let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
    let grid = state.geometry();
    let mut total = [0.; 6];
    // The first moment of a linear head about the patch centroid also
    // turns the body. Split patches carry no second moments, so omit it.
    let mut add = |wall: &CutCellWall, rho: f64, spread: bool| -> Result<(), Error> {
        let wall = state.real_wall(wall);
        let (x, area) = (wall.centroid_m, wall.area_vector_m2);
        let spread = spread.then(|| wall.covariance_m2());
        let p = crate::voxel_material::coordinate(grid, wall.cell);
        let center = [0, 1, 2].map(|d| state.middle_m(d, p[d]));
        let head = sum((0..3).map(|d| gravity[d] * (x[d] - center[d])))?;
        let g = column(x, area, pivot)?;
        for (t, g) in total.iter_mut().zip(g) {
            *t = checked(*t - rho * head * g)?;
        }
        if let Some(spread) = spread {
            let arm = spread.map(|row| (0..3).map(|d| row[d] * gravity[d]).sum::<f64>());
            for d in 0..3 {
                let (a, b) = ((d + 1) % 3, (d + 2) % 3);
                total[3 + d] = checked(total[3 + d] - rho * (arm[a] * area[b] - arm[b] * area[a]))?;
            }
        }
        Ok(())
    };
    let split = |cell: usize| {
        let cells = fragments?.next.cells();
        cells.binary_search_by_key(&cell, |c| c.cell).ok()
    };
    for (i, wall) in cut.walls().iter().enumerate() {
        if cut.wall_body(i) == Some(id) && split(wall.cell).is_none() {
            let rho = state.density(wall.cell).ok_or(Error::GeometryMismatch)?;
            add(wall, rho, true)?;
        }
    }
    for (parts, wall) in fragments
        .iter()
        .flat_map(|parts| parts.next.walls().iter().map(move |wall| (parts, wall)))
    {
        let owner = wall.owner;
        if let Some(i) = split(owner.cell)
            && cut.cell_body(owner.cell) == Some(id)
        {
            let rho = state.materials().density(parts.fractions[i][owner.part]);
            add(&wall.shear_point(), rho, false)?;
        }
    }
    Ok(total)
}

/// Load of a pressure field on every body about its own pivot. `parts`
/// holds the pressures of separately resolved pockets.
pub(in crate::voxel_material) fn pressure_loads(
    cut: &CutCellGeometry,
    stretch: Option<&Stretch>,
    pressure: &[f64],
    parts: Option<(&FragmentGeometry, &[Parts])>,
    walls: &[RigidWallVelocity],
) -> Result<Vec<Motion>, Error> {
    let mut total = vec![[0.; 6]; walls.len()];
    let mut add = |id: Option<usize>, wall: &CutCellWall, p: f64| -> Result<(), Error> {
        let wall = real_wall(cut.geometry(), stretch, wall);
        let (x, area) = (wall.centroid_m, wall.area_vector_m2);
        let id = id.filter(|&id| id < walls.len());
        let id = id.ok_or(Error::InvalidSolidMotion)?;
        let g = column(x, area, walls[id].pivot_m)?;
        for (t, g) in total[id].iter_mut().zip(g) {
            *t = checked(*t - g * p)?;
        }
        Ok(())
    };
    let split = |cell: usize| {
        let cells = parts?.0.cells();
        cells.binary_search_by_key(&cell, |c| c.cell).ok()
    };
    for (i, wall) in cut.walls().iter().enumerate() {
        if split(wall.cell).is_none() {
            let p = pressure[wall.cell];
            add(cut.wall_body(i), wall, p)?;
        }
    }
    if let Some((geometry, pressure)) = parts {
        for wall in geometry.walls() {
            let owner = wall.owner;
            if let Some(i) = split(owner.cell) {
                let body = cut.cell_body(owner.cell);
                let p = pressure[i][owner.part];
                add(body, &wall.shear_point(), p)?;
            }
        }
    }
    Ok(total)
}
