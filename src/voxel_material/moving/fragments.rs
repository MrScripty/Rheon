//! Stored fields for disconnected parts of a cut cell. Cartesian
//! fields always hold the volume or area average used for visualization.
//! A connected cell is split only for the duration of a trial in which
//! its partner pose needs separate pressure unknowns.
mod remap;
use super::{FluidFragment, FragmentAperture, FragmentConnection};
use crate::{
    CutCellError, CutCellGeometry,
    cut_cell::{
        MAX_PARTS,
        fragments::{FragmentCell, FragmentFace, FragmentGeometry, FragmentLayout, FragmentOwner},
        swept::BodyMotion,
    },
    voxel_material::{
        VoxelMaterialError as Error, VoxelMaterialState as State, check_limit, checked, coordinate,
        pressure::{FragmentFlow, FragmentInput},
        transport::gas_tag::{Mixture, concentration},
    },
};
pub(in crate::voxel_material) use remap::distribute;

use std::ops::Range;

type Result<T> = std::result::Result<T, Error>;

/// Combine concentrations using the gas volumes as weights. Rebuild
/// the Cartesian tag from the displayed gas fraction to preserve both
/// bounds even when the final water fraction rounds to one.
pub(in crate::voxel_material) fn mean_tag(
    c: &FragmentCell,
    water: [f64; MAX_PARTS],
    tagged: [f64; MAX_PARTS],
    liquid: f64,
) -> f64 {
    let mut mix = Mixture::default();
    for ((v, f), t) in c.volume_m3.into_iter().zip(water).zip(tagged) {
        mix.add(v * (1. - f), concentration(t, f));
    }
    (1. - liquid) * mix.mean()
}

/// Retain exactly homogeneous phases in the Cartesian display field.
pub(in crate::voxel_material) fn mean_fraction(
    c: &FragmentCell,
    values: [f64; MAX_PARTS],
) -> Result<f64> {
    let Some(first) = c.volume_m3.iter().position(|&v| v > 0.) else {
        return Ok(0.);
    };
    let mut water = 0.;
    let mut gas = 0.;
    let mut uniform = true;
    for (&f, v) in values.iter().zip(c.volume_m3) {
        if v > 0. {
            if !(0.0..=1.).contains(&f) {
                return Err(Error::InvalidFraction { cell: c.cell });
            }
            water += v * f;
            gas += v * (1. - f);
            uniform &= f == values[first];
        }
    }
    if uniform {
        return Ok(values[first]);
    }
    let value = crate::voxel_material::finite(water / (water + gas))?;
    if !(0.0..=1.).contains(&value) {
        return Err(Error::InvalidFraction { cell: c.cell });
    }
    Ok(value)
}

/// Account for temporary arrays alongside the accepted state. The caller
/// discards this tracker and all trial storage on a failed attempt.
pub(in crate::voxel_material) struct Budget {
    pub used: usize,
    pub limit: usize,
}

impl Budget {
    pub fn remaining(&self) -> usize {
        self.limit - self.used
    }

    pub fn charge(&mut self, n: usize) -> Result<()> {
        self.used = self.used.checked_add(n).ok_or(Error::CapacityOverflow)?;
        check_limit(self.used, self.limit)
    }

    pub fn filled<T: Copy>(&mut self, n: usize, value: T) -> Result<Vec<T>> {
        let bytes = n
            .checked_mul(size_of::<T>())
            .ok_or(Error::CapacityOverflow)?;
        let mut v = Vec::new();
        self.charge(bytes)?;
        v.try_reserve_exact(n)
            .map_err(|_| Error::AllocationFailed)?;
        self.charge((v.capacity() - n) * size_of::<T>())?;
        v.resize(n, value);
        Ok(v)
    }

    pub fn error(&self, e: CutCellError) -> Error {
        match e {
            CutCellError::BufferLimit { required, .. } => {
                self.used
                    .checked_add(required)
                    .map_or(Error::CapacityOverflow, |required| Error::BufferLimit {
                        required,
                        limit: self.limit,
                    })
            }
            CutCellError::AllocationFailed => Error::AllocationFailed,
            CutCellError::CapacityOverflow => Error::CapacityOverflow,
            _ => Error::MovingGeometry(e),
        }
    }

    fn layout(&mut self, poses: &[&CutCellGeometry]) -> Result<FragmentLayout> {
        let layout = FragmentLayout::new(poses, self.remaining()).map_err(|e| self.error(e))?;
        self.charge(layout.allocated_bytes())?;
        Ok(layout)
    }

    fn geometry(
        &mut self,
        layout: &FragmentLayout,
        cut: &CutCellGeometry,
    ) -> Result<FragmentGeometry> {
        let geometry = layout.at(cut, self.remaining());
        self.charged(geometry)
    }

    /// Both poses of a step at once. Each alone may use what is left, and
    /// both together must fit as well.
    fn geometries(
        &mut self,
        layout: &FragmentLayout,
        poses: [&CutCellGeometry; 2],
    ) -> Result<[FragmentGeometry; 2]> {
        let limit = self.remaining();
        let mut found = crate::parallel::map_costly(2, |i| layout.at(poses[i], limit));
        let second = found.pop().ok_or(Error::AllocationFailed)?;
        let first = found.pop().ok_or(Error::AllocationFailed)?;
        Ok([self.charged(first)?, self.charged(second)?])
    }

    fn charged(
        &mut self,
        geometry: std::result::Result<FragmentGeometry, CutCellError>,
    ) -> Result<FragmentGeometry> {
        let geometry = geometry.map_err(|e| self.error(e))?;
        self.charge(geometry.allocated_bytes())?;
        Ok(geometry)
    }
}

pub(in crate::voxel_material) struct Fragments {
    pub geometry: FragmentGeometry,
    pub fraction: Vec<[f64; MAX_PARTS]>,
    pub tag: Option<Vec<[f64; MAX_PARTS]>>,
    pub pressure: Vec<[f64; MAX_PARTS]>,
    pub velocity: Vec<f64>,
}

pub(in crate::voxel_material) struct Interval {
    pub old: Fragments,
    pub next: Fragments,
}

impl Interval {
    pub fn new(
        state: &State,
        end: &CutCellGeometry,
        previous: Option<&Fragments>,
        tags: Option<&[f64]>,
        walls: super::Walls<'_>,
        dt: f64,
        budget: &mut Budget,
    ) -> Result<Option<Self>> {
        let start = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let motion = BodyMotion::for_walls(walls, dt)?;
        let layout = FragmentLayout::with_motion(
            &[start, end],
            &motion[..walls.0.len()],
            budget.remaining(),
        )
        .map_err(|e| budget.error(e))?;
        budget.charge(layout.allocated_bytes())?;
        if previous.is_none() && layout.is_empty() {
            return Ok(None);
        }
        let [first, second] = budget.geometries(&layout, [start, end])?;
        budget.used -= layout.allocated_bytes();
        drop(layout);
        let mut old = Fragments::empty(first, tags.is_some(), budget)?;
        let next = Fragments::empty(second, tags.is_some(), budget)?;
        old.remap(state, previous, tags)?;
        Ok(Some(Self { old, next }))
    }

    pub fn input(&self, scratch_limit: usize) -> FragmentInput<'_> {
        FragmentInput {
            old: &self.old.geometry,
            next: &self.next.geometry,
            fractions: &self.old.fraction,
            velocity_m_s: &self.old.velocity,
            homogeneous: true,
            moving_frame: false,
            scratch_limit,
        }
    }

    pub fn active(&self) -> bool {
        !self.old.geometry.cells().is_empty()
    }

    pub fn work_correction(&self, pressure: &[[f64; MAX_PARTS]], average: &[f64]) -> Result<f64> {
        let mut work = 0.;
        for ((start, end), p) in self
            .old
            .geometry
            .cells()
            .iter()
            .zip(self.next.geometry.cells())
            .zip(pressure)
        {
            for (i, &pressure) in p.iter().enumerate() {
                work += (pressure - average[start.cell]) * (start.volume_m3[i] - end.volume_m3[i]);
            }
        }
        checked(work)
    }
}

impl Fragments {
    pub fn initial(state: &State, budget: &mut Budget) -> Result<Self> {
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let layout = budget.layout(&[cut])?;
        let geometry = budget.geometry(&layout, cut)?;
        budget.used -= layout.allocated_bytes();
        drop(layout);
        let mut data = Self::empty(geometry, false, budget)?;
        data.remap(state, None, None)?;
        Ok(data)
    }

    fn empty(geometry: FragmentGeometry, tagged: bool, budget: &mut Budget) -> Result<Self> {
        let n = geometry.cells().len();
        let m = geometry
            .faces()
            .len()
            .checked_add(geometry.links().len())
            .ok_or(Error::CapacityOverflow)?;
        Ok(Self {
            geometry,
            fraction: budget.filled(n, [0.; MAX_PARTS])?,
            tag: tagged
                .then(|| budget.filled(n, [0.; MAX_PARTS]))
                .transpose()?,
            pressure: budget.filled(n, [0.; MAX_PARTS])?,
            velocity: budget.filled(m, 0.)?,
        })
    }

    pub fn allocated_bytes(&self) -> usize {
        self.geometry.allocated_bytes()
            + size_of::<[f64; MAX_PARTS]>()
                * (self.fraction.capacity()
                    + self.pressure.capacity()
                    + self.tag.as_ref().map_or(0, Vec::capacity))
            + size_of::<f64>() * self.velocity.capacity()
    }

    pub fn input(&self, homogeneous: bool, scratch_limit: usize) -> FragmentInput<'_> {
        FragmentInput {
            old: &self.geometry,
            next: &self.geometry,
            fractions: &self.fraction,
            velocity_m_s: &self.velocity,
            homogeneous,
            moving_frame: false,
            scratch_limit,
        }
    }

    pub fn fragments(&self, available: bool) -> impl Iterator<Item = FluidFragment> + '_ {
        self.geometry
            .cells()
            .iter()
            .enumerate()
            .filter(|(_, c)| c.is_split)
            .flat_map(move |(i, c)| {
                (0..c.parts)
                    .filter(move |&p| c.volume_m3[p] > 0.)
                    .map(move |part| FluidFragment {
                        cell: c.cell,
                        part,
                        volume_m3: c.volume_m3[part],
                        centroid_m: c.centroid_m[part],
                        liquid_fraction: self.fraction[i][part],
                        tagged_gas_fraction: self.tag.as_ref().map(|values| values[i][part]),
                        pressure_pa: available.then_some(self.pressure[i][part]),
                    })
            })
    }

    fn split_index(&self, cell: usize) -> Option<usize> {
        let cells = self.geometry.cells();
        cells
            .binary_search_by_key(&cell, |c| c.cell)
            .ok()
            .filter(|&i| cells[i].is_split)
    }

    fn id(&self, o: FragmentOwner) -> (usize, usize) {
        (
            o.cell,
            if self.split_index(o.cell).is_some() {
                o.part
            } else {
                0
            },
        )
    }

    pub fn apertures(&self) -> impl Iterator<Item = FragmentAperture> + '_ {
        self.geometry
            .faces()
            .iter()
            .enumerate()
            .filter(move |(_, f)| {
                f.area_m2 > 0.
                    && (self.split_index(f.low.cell).is_some()
                        || self.split_index(f.high.cell).is_some())
            })
            .map(move |(i, f)| FragmentAperture {
                axis: f.axis,
                face: f.face,
                low: self.id(f.low),
                high: self.id(f.high),
                area_m2: f.area_m2,
                centroid_m: f.centroid_m,
                velocity_m_s: self.velocity[i],
            })
    }

    pub fn connections(&self) -> impl Iterator<Item = FragmentConnection> + '_ {
        let offset = self.geometry.faces().len();
        self.geometry
            .links()
            .iter()
            .enumerate()
            .filter(move |(_, link)| link.area_m2 > 0. && self.split_index(link.cell).is_some())
            .map(move |(i, link)| FragmentConnection {
                cell: link.cell,
                axis: link.axis,
                low_part: link.parts[0],
                high_part: link.parts[1],
                area_m2: link.area_m2,
                centroid_m: link.centroid_m,
                velocity_m_s: self.velocity[offset + i],
            })
    }

    pub fn sample(&mut self, state: &State) -> Result<()> {
        for (u, f) in self.velocity.iter_mut().zip(self.geometry.faces()) {
            *u = if f.area_m2 > 0. {
                state.velocity(f.axis)[f.face]
            } else {
                0.
            };
        }
        self.sample_links(state)
    }

    /// Keep the difference of each opening from the mean flow through its
    /// face. MAC transport moves the mean. Adding the difference back cannot
    /// change the volume flow from momentum, wall traction and gravity.
    ///
    /// The fluid carries the difference along with it. An opening takes that of
    /// the pocket upstream, which is zero where the flow comes from an
    /// undivided voxel. Without this, a pressure difference would speed up the
    /// flow through a pinhole forever.
    pub fn store_relative_velocity(
        &mut self,
        state: &State,
        patches: &[FragmentFlow],
        dt: f64,
    ) -> Result<()> {
        let grid = state.geometry();
        let faces = self.geometry.faces();
        // Mean speed through some openings of a face.
        let mean = |range: Range<usize>, keep: &dyn Fn(&FragmentFace) -> bool| {
            let mut sum = [0.; 2];
            for i in range.filter(|&i| keep(&faces[i])) {
                sum[0] += faces[i].area_m2;
                sum[1] += faces[i].area_m2 * patches[i].velocity_m_s;
            }
            (sum[0] > 0.).then(|| sum[1] / sum[0])
        };
        let mut start = 0;
        for group in faces.chunk_by(|a, b| a.axis == b.axis && a.face == b.face) {
            let range = start..start + group.len();
            start = range.end;
            let Some(all) = mean(range.clone(), &|_| true) else {
                continue;
            };
            let single = group.iter().filter(|f| f.area_m2 > 0.).count() == 1;
            let mut rate = 0.;
            let mut area = 0.;
            for i in range.clone().filter(|&i| faces[i].area_m2 > 0.) {
                let speed = patches[i].velocity_m_s;
                let mut own = speed - all;
                if !single {
                    let d = faces[i].axis.index();
                    let stride = grid.counts()[..d].iter().product::<usize>();
                    let from = [faces[i].high, faces[i].low][usize::from(speed > 0.)];
                    // The other face of the voxel upstream, unless it is a wall.
                    let p = coordinate(grid, from.cell)[d];
                    let behind = if speed > 0. && p > 0 {
                        Some([from.cell - stride, from.cell])
                    } else if speed < 0. && p + 1 < grid.counts()[d] {
                        Some([from.cell, from.cell + stride])
                    } else {
                        None
                    };
                    let upstream = behind.and_then(|[low, high]| {
                        let owned = self.geometry.face_owners(low, high);
                        let same = |f: &FragmentFace| [f.low.cell, f.high.cell] == [low, high];
                        let part = |f: &FragmentFace| same(f) && (f.low == from || f.high == from);
                        Some(mean(owned.clone(), &part)? - mean(owned, &same)?)
                    });
                    // Implicit in time, so that any step is stable.
                    let width = grid.spacing()[d] * state.width(d, p);
                    let passed = dt * speed.abs() / width;
                    own += passed / (1. + passed) * (upstream.unwrap_or(0.) - own);
                }
                self.velocity[i] = checked(own)?;
                area += faces[i].area_m2;
                rate += faces[i].area_m2 * own;
            }
            for i in range.filter(|&i| faces[i].area_m2 > 0.) {
                self.velocity[i] = checked(self.velocity[i] - rate / area)?;
            }
        }
        Ok(())
    }

    pub fn add_predictor(&mut self, state: &State) -> Result<()> {
        for (u, f) in self.velocity.iter_mut().zip(self.geometry.faces()) {
            if f.area_m2 > 0. {
                *u = checked(*u + state.velocity(f.axis)[f.face])?;
            }
        }
        self.sample_links(state)
    }

    fn sample_links(&mut self, state: &State) -> Result<()> {
        let grid = state.geometry();
        let body = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        for (u, link) in self.velocity[self.geometry.faces().len()..]
            .iter_mut()
            .zip(self.geometry.links())
        {
            *u = 0.;
            if link.area_m2 == 0. {
                continue;
            }
            let axis = link.axis;
            let d = axis.index();
            let mut p = coordinate(grid, link.cell);
            let low = grid.face_unchecked(axis, p);
            p[d] += 1;
            let high = grid.face_unchecked(axis, p);
            let a = body.open_areas(axis);
            let v = state.velocity(axis);
            let area = a[low] + a[high];
            if area > 0. {
                *u = checked((a[low] * v[low] + a[high] * v[high]) / area)?;
            }
        }
        Ok(())
    }

    pub fn publish(&mut self, patches: &[FragmentFlow], pressure: &[[f64; MAX_PARTS]]) {
        for (u, p) in self.velocity.iter_mut().zip(patches) {
            *u = p.velocity_m_s;
        }
        self.pressure.copy_from_slice(pressure);
    }
}
