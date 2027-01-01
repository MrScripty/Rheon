//! Nested boxes of cubes. Each box halves the spacing of the one around it.
use super::FlowError;
use crate::voxel_material::MAX_VOXEL_AXIS_CELLS;

/// A box in cells of its parent, high end exclusive. An end may also be that
/// of the tank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlowBox {
    /// Zero for the tank itself, or one more than the index of another box
    /// that comes earlier in the list.
    pub parent: usize,
    pub low: [usize; 3],
    pub high: [usize; 3],
}

/// What lies beyond one end of the tank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowEnd {
    /// The stream enters. Only possible at the low end of X.
    Inlet,
    /// Fluid leaves or enters freely.
    Outlet,
    /// A wall without friction, or a mirror plane.
    Slip,
}

/// A tank with boxes of smaller cubes inside of each other.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowGrid {
    pub origin_m: [f64; 3],
    /// Width of the largest cubes.
    pub spacing_m: f64,
    pub counts: [usize; 3],
    /// Boxes with the same parent keep two of its cells between them.
    pub boxes: Vec<FlowBox>,
    /// Low and high end of each axis.
    pub ends: [[FlowEnd; 2]; 3],
}

/// A stream along X between walls.
const STREAM: [[FlowEnd; 2]; 3] = [
    [FlowEnd::Inlet, FlowEnd::Outlet],
    [FlowEnd::Slip; 2],
    [FlowEnd::Slip; 2],
];

/// Cells of each box between its ends and the body or the next box.
const MARGIN: f64 = 8.;
/// Cells of the smallest box that go on top of that for each box.
const EXTRA: f64 = 4.;

impl FlowGrid {
    /// Cubes of width `finest_m` around a body, which `boxes` steps double
    /// towards the ends of the tank. Bounds are `[low, high]` for each axis.
    /// All boxes reach further downstream by `wake_m`. The low ends of the
    /// tank are exact. The high ends move out to a whole number of cubes.
    pub fn around(
        body_m: [[f64; 2]; 3],
        tank_m: [[f64; 2]; 3],
        finest_m: f64,
        boxes: u32,
        wake_m: f64,
    ) -> Result<Self, FlowError> {
        let bounds = body_m.iter().chain(&tank_m);
        if !bounds.flatten().all(|v| v.is_finite())
            || tank_m.iter().any(|[a, b]| b <= a)
            || !(finest_m.is_normal() && finest_m > 0.)
            || boxes > 12
            || !(0. ..f64::INFINITY).contains(&wake_m)
        {
            return Err(FlowError::InvalidGrid);
        }
        let spacing_m = finest_m * f64::from(1u32 << boxes);
        // Rounding must not add a layer to a tank that already fits.
        let counts = tank_m.map(|[a, b]| ((b - a) / spacing_m - 1e-6).ceil().max(1.));
        if counts.iter().any(|&n| n > MAX_VOXEL_AXIS_CELLS as f64) {
            return Err(FlowError::InvalidGrid);
        }
        let mut grid = Self {
            origin_m: tank_m.map(|[a, _]| a),
            spacing_m,
            counts: counts.map(|n| n as usize),
            boxes: Vec::new(),
            ends: STREAM,
        };
        for parent in 0..boxes as usize {
            let margin = MARGIN * 0.5 * grid.patches()?[parent].h + EXTRA * finest_m;
            let region = std::array::from_fn(|d| {
                let wake = if d == 0 { wake_m } else { 0. };
                [body_m[d][0] - margin, body_m[d][1] + margin + wake]
            });
            grid.refine(parent, region)?;
        }
        grid.patches()?;
        Ok(grid)
    }

    /// Add a box of half the spacing for a region of the tank or of a box.
    /// Returns its number, which another box can have as its parent. The
    /// region grows to whole cells. An end closer than two cells to that of
    /// the parent moves there, which is only possible at walls of the tank.
    /// A body may pass through the ends of a box.
    pub fn refine(&mut self, parent: usize, region_m: [[f64; 2]; 3]) -> Result<usize, FlowError> {
        let patches = self.patches()?;
        let p = patches.get(parent).ok_or(FlowError::InvalidGrid)?;
        let n = p.shape.n;
        let end = |d: usize, x: f64| ((x - p.origin[d]) / p.h).clamp(0., n[d] as f64);
        let low: [usize; 3] = std::array::from_fn(|d| match end(d, region_m[d][0]) as usize {
            0 | 1 => 0,
            low => low,
        });
        let high: [usize; 3] = std::array::from_fn(|d| {
            let high = end(d, region_m[d][1]).ceil() as usize;
            if high + 1 >= n[d] { n[d] } else { high }
        });
        self.boxes.push(FlowBox { parent, low, high });
        if let Err(e) = self.patches() {
            self.boxes.pop();
            return Err(e);
        }
        Ok(self.boxes.len())
    }

    /// Cells of all boxes, also those under finer ones.
    pub fn cell_count(&self) -> usize {
        let sizes = self.boxes.iter().map(|b| {
            let n: [usize; 3] = std::array::from_fn(|d| 2 * (b.high[d] - b.low[d]));
            n.iter().product::<usize>()
        });
        self.counts.iter().product::<usize>() + sizes.sum::<usize>()
    }

    pub(super) fn patches(&self) -> Result<Vec<Patch>, FlowError> {
        let fits = |n: [usize; 3]| n.iter().all(|n| (1..=MAX_VOXEL_AXIS_CELLS).contains(n));
        let finite = self.origin_m.iter().all(|v| v.is_finite());
        let inlets = self.ends.as_flattened().iter().enumerate();
        let inlets = inlets
            .filter(|(k, e)| *k > 0 && **e == FlowEnd::Inlet)
            .count();
        if !fits(self.counts)
            || inlets > 0
            || !finite
            || !(self.spacing_m.is_normal() && self.spacing_m > 0.)
        {
            return Err(FlowError::InvalidGrid);
        }
        let mut patches = vec![Patch {
            shape: Shape::new(self.counts),
            h: self.spacing_m,
            origin: self.origin_m,
            ends: self.ends.map(|e| {
                e.map(|e| match e {
                    FlowEnd::Inlet => End::Inlet,
                    FlowEnd::Outlet => End::Outlet,
                    FlowEnd::Slip => End::Slip,
                })
            }),
            parent: 0,
            low: [0; 3],
            high: self.counts,
        }];
        for (k, b) in self.boxes.iter().enumerate() {
            let p = patches.get(b.parent).ok_or(FlowError::InvalidGrid)?;
            let inside = (0..3).all(|d| {
                let n = p.shape.n[d];
                let wall = p.ends[d].map(|e| e != End::Parent);
                (b.low[d] >= 2 || b.low[d] == 0 && wall[0])
                    && (b.high[d] + 2 <= n || b.high[d] == n && wall[1])
                    && b.low[d] < b.high[d]
            });
            let apart = self.boxes[..k]
                .iter()
                .filter(|o| o.parent == b.parent)
                .all(|o| (0..3).any(|d| b.low[d] >= o.high[d] + 2 || o.low[d] >= b.high[d] + 2));
            if !inside || !apart {
                return Err(FlowError::InvalidGrid);
            }
            let n = std::array::from_fn(|d| 2 * (b.high[d] - b.low[d]));
            if !fits(n) {
                return Err(FlowError::InvalidGrid);
            }
            let ends = std::array::from_fn(|d| {
                let keep = [
                    b.low[d] == 0 && p.ends[d][0] != End::Parent,
                    b.high[d] == p.shape.n[d] && p.ends[d][1] != End::Parent,
                ];
                [0, 1].map(|s| if keep[s] { p.ends[d][s] } else { End::Parent })
            });
            let next = Patch {
                shape: Shape::new(n),
                h: 0.5 * p.h,
                origin: std::array::from_fn(|d| p.origin[d] + b.low[d] as f64 * p.h),
                ends,
                parent: b.parent,
                low: b.low,
                high: b.high,
            };
            patches.push(next);
        }
        Ok(patches)
    }
}

/// Layers around each box that hold values from outside of it.
pub(super) const PAD: usize = 2;

/// Layout shared by all fields of a box. Face `i` of an axis is the low side
/// of cell `i`, so that one index serves cells and faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape {
    pub n: [usize; 3],
    pub m: [usize; 3],
    pub stride: [usize; 3],
}

impl Shape {
    pub fn new(n: [usize; 3]) -> Self {
        let m = n.map(|n| n + 2 * PAD + 1);
        Self {
            n,
            m,
            stride: [1, m[0], m[0] * m[1]],
        }
    }

    pub fn len(&self) -> usize {
        self.m.iter().product()
    }

    pub fn cells(&self) -> usize {
        self.n.iter().product()
    }

    pub fn plane(&self) -> usize {
        self.stride[2]
    }

    /// Index of a cell that may lie up to [PAD] outside.
    pub fn at(&self, p: [isize; 3]) -> usize {
        let q = p.map(|p| (p + PAD as isize) as usize);
        q[0] + self.m[0] * (q[1] + self.m[1] * q[2])
    }

    pub fn cell(&self, p: [usize; 3]) -> usize {
        self.at(p.map(|p| p as isize))
    }
}

/// Where the neighbor of a box end comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum End {
    Inlet,
    Outlet,
    Slip,
    /// The box around this one.
    Parent,
}

#[derive(Clone, Debug)]
pub(super) struct Patch {
    pub shape: Shape,
    pub h: f64,
    pub origin: [f64; 3],
    pub ends: [[End; 2]; 3],
    /// Number of the box around this one, and its cells that this one covers.
    pub parent: usize,
    pub low: [usize; 3],
    pub high: [usize; 3],
}

/// Two parent values and their weights for one fine index.
pub(super) type Blend = [(isize, f64); 2];

impl Patch {
    /// How to find a value of the parent at fine index `i` along one axis.
    pub fn blend(&self, axis: usize, i: isize, face: bool) -> Blend {
        let c = self.low[axis] as isize + i.div_euclid(2);
        let odd = i.rem_euclid(2) == 1;
        match (face, odd) {
            (true, false) => [(c, 1.), (c, 0.)],
            (true, true) => [(c, 0.5), (c + 1, 0.5)],
            (false, false) => [(c, 0.75), (c - 1, 0.25)],
            (false, true) => [(c, 0.75), (c + 1, 0.25)],
        }
    }
}
