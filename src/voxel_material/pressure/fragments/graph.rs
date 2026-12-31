//! Only apertures touching partitioned cells are stored individually.
use super::{
    Budget, Error, FragmentFlow, FragmentInput, MAX_PARTS, Parts, Sweep, Views, checked, divide,
    multiply,
};
use crate::cut_cell::fragments::FragmentOwner;
use crate::cut_cell::swept::{BRIEF, BodyMotion, PatchSweep};
use crate::voxel_material::{VoxelMaterialState, coordinate, sum_checked};
use crate::{Axis, CutCellGeometry};

#[derive(Clone, Copy, Default)]
pub(super) struct Port {
    pub cell: usize,
    pub part: usize,
    pub index: Option<usize>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Panel {
    pub ports: [Port; 2],
    pub weight: f64,
    pub cartesian: Option<(Axis, usize)>,
    area: f64,
    speed: f64,
    rho_h: f64,
    /// Real area per area of the lattice. See [State::unscale].
    scale: f64,
}

#[derive(Clone, Default)]
pub(super) struct Row {
    pub cell: usize,
    pub volume: Parts,
    pub degree: Parts,
    pub balance: Parts,
    pub basis: [Parts; MAX_PARTS - 1],
    pub share: Parts,
    pub jumps: usize,
    pub cluster: usize,
    pub local: usize,
    source: Parts,
}

pub(super) struct Graph {
    pub rows: Vec<Row>,
    pub panels: Vec<Panel>,
}

impl Row {
    pub(super) fn add_source(&mut self, part: usize, rate: f64) -> Result<(), Error> {
        self.source[part] = checked(self.source[part] + rate)?;
        Ok(())
    }
}

impl FragmentInput<'_> {
    pub(super) fn check(self, old: &CutCellGeometry, next: &CutCellGeometry) -> Result<(), Error> {
        if !self.old.matches_pose(old) || !self.next.matches_pose(next) {
            return Err(Error::GeometryMismatch);
        }
        if self.old.is_shell() && !self.old.same_planes(self.next) {
            return Err(Error::GeometryMismatch);
        }
        if self.old.cells().len() != self.next.cells().len()
            || self.old.faces().len() != self.next.faces().len()
            || self.old.links().len() != self.next.links().len()
            || self.fractions.len() != self.old.cells().len()
            || self.velocity_m_s.len()
                != self
                    .old
                    .faces()
                    .len()
                    .checked_add(self.old.links().len())
                    .ok_or(Error::CapacityOverflow)?
        {
            return Err(Error::LengthMismatch);
        }
        if self.old.cells().windows(2).any(|p| p[0].cell >= p[1].cell) {
            return Err(Error::GeometryMismatch);
        }
        Ok(())
    }

    fn port(self, owner: FragmentOwner) -> Result<Port, Error> {
        let FragmentOwner { cell, part } = owner;
        let index = self
            .old
            .cells()
            .binary_search_by_key(&cell, |row| row.cell)
            .ok();
        let parts = index.map_or(1, |i| self.old.cells()[i].parts);
        if cell >= self.old.geometry().cell_len() || part >= parts || part >= MAX_PARTS {
            return Err(Error::GeometryMismatch);
        }
        Ok(Port { cell, part, index })
    }

    fn density(self, state: &VoxelMaterialState, p: Port) -> Option<f64> {
        if let Some(i) = p.index {
            (self.old.cells()[i].volume_m3[p.part] > 0.)
                .then(|| state.materials().density(self.fractions[i][p.part]))
        } else {
            state.density(p.cell)
        }
    }
}

impl Graph {
    pub(super) fn new(
        input: FragmentInput<'_>,
        sweep: &Sweep<'_>,
        endpoint: bool,
        budget: &mut Budget,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Self, Error> {
        let mut rows = budget.array::<Row>(input.fractions.len())?;
        let mut panels = budget.array::<Panel>(input.velocity_m_s.len())?;
        for (i, r) in rows.iter_mut().enumerate() {
            if i % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            let a = &input.old.cells()[i];
            let b = &input.next.cells()[i];
            if a.cell != b.cell
                || a.cell >= sweep.state.geometry().cell_len()
                || a.parts != b.parts
                || !(1..=MAX_PARTS).contains(&a.parts)
            {
                return Err(Error::GeometryMismatch);
            }
            r.cell = a.cell;
            for part in 0..MAX_PARTS {
                if [a.volume_m3[part], b.volume_m3[part]]
                    .into_iter()
                    .any(|v| !v.is_finite() || v < 0. || (part >= a.parts && v != 0.))
                {
                    return Err(Error::GeometryMismatch);
                }
                if !(0.0..=1.).contains(&input.fractions[i][part]) {
                    return Err(Error::InvalidFraction { cell: a.cell });
                }
                r.volume[part] = a.volume_m3[part].max(b.volume_m3[part]);
                if !endpoint {
                    r.source[part] = divide(a.volume_m3[part] - b.volume_m3[part], sweep.dt)?;
                }
            }
        }
        if endpoint {
            for (i, wall) in input.next.walls().iter().enumerate() {
                if i % 1024 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let p = input.port(wall.owner)?;
                if let Some(index) = p.index {
                    let q = sum_checked((0..3).map(|d| {
                        multiply(
                            sweep
                                .wall
                                .get(sweep.next.cell_body(wall.owner.cell))?
                                .speed(d, wall.centroid_m)?,
                            wall.area_vector_m2[d],
                        )
                    }))?;
                    let current = &mut rows[index].source[p.part];
                    *current = checked(*current + q)?;
                }
            }
        }
        for r in &mut rows {
            r.balance = r.source;
        }
        let count = input.old.faces().len();
        let grid = sweep.state.geometry();
        let mut patches =
            if !panels.is_empty() && matches!(sweep.apertures, Some(super::Openings::Mesh(_))) {
                let motion = BodyMotion::for_walls(sweep.wall, sweep.dt)?;
                Some(PatchSweep::from_bodies(
                    sweep.old,
                    sweep.next,
                    &motion[..sweep.wall.0.len()],
                    &mut *cancel,
                )?)
            } else {
                None
            };
        // Evaluated patches, starting at the current multiple of the length.
        const AHEAD: usize = 1024;
        let mut ahead = Vec::new().into_iter();
        let total = panels.len();
        for (i, panel) in panels.iter_mut().enumerate() {
            if i % AHEAD == 0
                && let Some(motion) = &mut patches
            {
                // The opening at a body at rest is the same at both poses.
                let still = |i: usize| {
                    let (cells, [old, new]) = if i < count {
                        let [a, b] = [input.old, input.next].map(|x| x.faces()[i]);
                        ([a.low.cell, a.high.cell], [a.area_m2, b.area_m2])
                    } else {
                        let [a, b] = [input.old, input.next].map(|x| x.links()[i - count]);
                        ([a.cell; 2], [a.area_m2, b.area_m2])
                    };
                    let body = cells.into_iter().find_map(|c| sweep.old.cell_body(c));
                    old == new && body.is_some_and(|id| sweep.wall.0[id].is_still())
                };
                let window = |i| {
                    if still(i) {
                        Ok(None)
                    } else {
                        input.old.fixed_patch(i).map(Some)
                    }
                };
                ahead = motion
                    .patches(i..total.min(i + AHEAD), window, &mut *cancel)?
                    .into_iter();
            }
            if i % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            let speed = checked(input.velocity_m_s[i])?;
            // All stages use the same order, including zero-area slots.
            let (owners, old, new, distance) = if i < count {
                let a = input.old.faces()[i];
                let b = input.next.faces()[i];
                if (a.axis, a.face, a.low, a.high) != (b.axis, b.face, b.low, b.high)
                    || a.face >= grid.face_len(a.axis)
                {
                    return Err(Error::GeometryMismatch);
                }
                let d = a.axis.index();
                panel.cartesian = Some((a.axis, a.face));
                ([a.low, a.high], a.area_m2, b.area_m2, grid.spacing()[d])
            } else {
                let a = input.old.links()[i - count];
                let b = input.next.links()[i - count];
                if a.cell != b.cell
                    || a.parts != b.parts
                    || a.parts[0] == a.parts[1]
                    || a.axis != b.axis
                {
                    return Err(Error::GeometryMismatch);
                }
                let distance = match (a.area_m2 > 0., b.area_m2 > 0.) {
                    (true, true) => 0.5 * a.distance_m + 0.5 * b.distance_m,
                    (true, false) => a.distance_m,
                    _ => b.distance_m,
                };
                (
                    a.parts.map(|part| FragmentOwner { cell: a.cell, part }),
                    a.area_m2,
                    b.area_m2,
                    distance,
                )
            };
            panel.ports = [input.port(owners[0])?, input.port(owners[1])?];
            panel.speed = speed;
            let opening = if patches.is_some() {
                ahead.next().ok_or(Error::GeometryMismatch)??
            } else if let Some(super::Openings::Prism(motion)) = &sweep.apertures {
                let opening = if i < count {
                    motion.fragment_face(input.old, input.next, i)
                } else {
                    motion.link(input.old, input.next, i - count)
                }
                .map_err(Error::MovingGeometry)?;
                Some(opening)
            } else {
                None
            };
            if let Some(opening) = opening {
                panel.area = checked(opening.area_m2)?;
                if old == 0. && new == 0. {
                    // A sliver next to a part without volume can stay open
                    // between two poses that both close it. It is too small
                    // to matter, and every shorter interval has it too.
                    let axis = panel
                        .cartesian
                        .map_or_else(|| input.next.links()[i - count].axis, |(axis, _)| axis);
                    let face = grid.cell_volume() / grid.spacing()[axis.index()];
                    if panel.area > BRIEF * face {
                        return Err(Error::MovingGeometry(crate::CutCellError::UnresolvedCell {
                            cell: owners[0].cell,
                        }));
                    }
                    panel.area = 0.;
                    continue;
                }
                if old == 0. {
                    let body = owners.into_iter().find_map(|o| {
                        input
                            .old
                            .cells()
                            .binary_search_by_key(&o.cell, |c| c.cell)
                            .ok()?;
                        sweep
                            .old
                            .cell_body(o.cell)
                            .or_else(|| sweep.next.cell_body(o.cell))
                    });
                    let w = sweep.wall.get(body)?;
                    let axis = panel
                        .cartesian
                        .map_or_else(|| input.next.links()[i - count].axis, |(axis, _)| axis);
                    panel.speed = if panel.area > 0. {
                        sweep.opening_speed(axis.index(), opening, w)?
                    } else {
                        let center = if i < count {
                            input.next.faces()[i].centroid_m
                        } else {
                            input.next.links()[i - count].centroid_m
                        };
                        w.speed(axis.index(), center)?
                    };
                }
            } else {
                // An instantaneous projection uses a single pose, and a body
                // at rest keeps it.
                if old != new {
                    return Err(Error::GeometryMismatch);
                }
                if old == 0. {
                    continue;
                }
                panel.area = old;
            }
            if panel.area <= 0. {
                // Open at one end only, with a mean opening that rounds to
                // zero. Keep the link of the open end.
                panel.area = 0.5 * old + 0.5 * new;
            }
            if distance <= 0. {
                return Err(Error::ArithmeticFailure);
            }
            let rho = match panel.ports.map(|p| input.density(sweep.state, p)) {
                [Some(a), Some(b)] => 0.5 * a + 0.5 * b,
                [Some(v), None] | [None, Some(v)] => v,
                [None, None] => sweep.birth_density(owners, cancel)?,
            };
            panel.rho_h = multiply(rho, distance)?;
            panel.scale = 1.;
            if let Some(stretch) = &sweep.state.stretch {
                // As for undivided faces, solve for the flux per lattice area.
                let (axis, p, length) = match panel.cartesian {
                    Some((axis, face)) => {
                        let [nx, ny, _] = grid.face_counts(axis);
                        let p = [face % nx, face / nx % ny, face / (nx * ny)];
                        (axis, p, stretch.gap(axis.index(), p[axis.index()]))
                    }
                    None => {
                        let axis = input.next.links()[i - count].axis;
                        let p = coordinate(grid, owners[0].cell);
                        (axis, p, stretch.width(axis.index(), p[axis.index()]))
                    }
                };
                panel.scale = stretch.area(axis.index(), p);
                panel.speed *= panel.scale;
                panel.rho_h *= length / panel.scale;
            }
            panel.weight = divide(panel.area, panel.rho_h)?;
            for p in panel.ports {
                if let Some(k) = p.index {
                    let row = &mut rows[k];
                    if row.volume[p.part] == 0. {
                        return Err(Error::GeometryMismatch);
                    }
                    row.degree[p.part] = checked(row.degree[p.part] + panel.weight)?;
                }
            }
            panel.add_balance(&mut rows, multiply(panel.area, panel.speed)?)?;
        }
        Ok(Self { rows, panels })
    }

    fn clear_faces(&self, first: &mut [Vec<f64>; 3], second: &mut [Vec<f64>; 3]) {
        for panel in &self.panels {
            if let Some((axis, i)) = panel.cartesian {
                first[axis.index()][i] = 0.;
                second[axis.index()][i] = 0.;
            }
        }
    }

    pub(super) fn predict(
        &self,
        rates: &mut [Vec<f64>; 3],
        weights: &mut [Vec<f64>; 3],
    ) -> Result<(), Error> {
        self.clear_faces(rates, weights);
        for panel in &self.panels {
            if let Some((axis, i)) = panel.cartesian {
                let d = axis.index();
                rates[d][i] = checked(rates[d][i] + multiply(panel.area, panel.speed)?)?;
                weights[d][i] = checked(weights[d][i] + panel.weight)?;
            }
        }
        Ok(())
    }

    pub(super) fn correct(
        &mut self,
        sweep: &Sweep<'_>,
        views: Views<'_>,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let Views {
            rates,
            velocity,
            solution,
            parts,
            patches,
        } = views;
        self.clear_faces(rates, velocity);
        for r in &mut self.rows {
            r.balance = r.source;
        }
        for (i, (panel, flow)) in self.panels.iter().zip(patches).enumerate() {
            if i % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            if panel.area == 0. {
                continue;
            }
            let [low, high] = panel
                .ports
                .map(|p| p.index.map_or(solution[p.cell], |k| parts[k][p.part]));
            let speed =
                checked(panel.speed + divide(multiply(sweep.dt, low - high)?, panel.rho_h)?)?;
            let q = multiply(panel.area, speed)?;
            *flow = FragmentFlow {
                rate_m3_s: q,
                velocity_m_s: speed / panel.scale,
            };
            panel.add_balance(&mut self.rows, q)?;
            if let Some((axis, f)) = panel.cartesian {
                let d = axis.index();
                rates[d][f] = checked(rates[d][f] + q)?;
            }
        }
        // Geometry emits every patch of one Cartesian face consecutively.
        // The mean must use exactly the areas contributing to the rate,
        // including a wedge that opens only in the last part of the step.
        for group in self.panels.chunk_by(|a, b| a.cartesian == b.cartesian) {
            if let Some((axis, i)) = group[0].cartesian {
                let area = crate::voxel_material::sum(group.iter().map(|p| p.area))?;
                if area > 0. {
                    let d = axis.index();
                    velocity[d][i] = divide(rates[d][i], area)?;
                }
            }
        }
        let mut peak = 0f64;
        for row in &self.rows {
            for (volume, q) in row.volume.into_iter().zip(row.balance) {
                if volume > 0. {
                    peak = peak.max(divide(q.abs(), volume)?);
                } else if q != 0. {
                    return Err(Error::GeometryMismatch);
                }
            }
        }
        Ok(peak)
    }
}

impl Panel {
    fn add_balance(&self, rows: &mut [Row], rate: f64) -> Result<(), Error> {
        for (p, q) in self.ports.into_iter().zip([-rate, rate]) {
            if let Some(i) = p.index {
                let x = &mut rows[i].balance[p.part];
                *x = checked(*x + q)?;
            }
        }
        Ok(())
    }
}
