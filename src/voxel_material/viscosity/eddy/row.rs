//! Eddy viscosity of many voxels in a row along x at once. Everything but the
//! speeds is the same for the whole row or known per layer, so that the loops
//! have no branches and suit the vector units.
use super::super::{Axis, VoxelMaterialError as Error, VoxelMaterialState as State, checked, wale};
use crate::voxel_material::allocate;

/// Voxels per piece.
pub(super) const LANES: usize = 64;

/// One value per voxel of a piece.
type Lane = [f64; LANES];
/// The same with one more voxel at both ends.
type Halo = [f64; LANES + 2];

/// Weights of the differences to the voxels on both sides of a layer. Between
/// layers of different width a parabola keeps its exact slope.
#[derive(Clone, Copy, Default)]
struct Slope {
    low: f64,
    high: f64,
}

pub(super) struct Rows<'a> {
    state: &'a State,
    cw: f64,
    /// Per axis and layer.
    slope: [Vec<Slope>; 3],
    /// One over the width in metres, per axis and layer.
    inverse: [Vec<f64>; 3],
    /// Cube root of the width in metres, per axis and layer.
    root: [Vec<f64>; 3],
}

impl<'a> Rows<'a> {
    /// Nothing if the state has solids that fill whole voxels. Their faces
    /// need the general gradient.
    pub(super) fn new(state: &'a State, cw: f64) -> Result<Option<Self>, Error> {
        if state.solid().is_some() && state.cut_cell_geometry().is_none() {
            return Ok(None);
        }
        let grid = state.geometry();
        let n = grid.counts();
        let h = grid.spacing();
        let stretch = state.stretch.as_deref();
        let mut slope = [const { Vec::new() }; 3];
        let mut inverse = [const { Vec::new() }; 3];
        let mut root = [const { Vec::new() }; 3];
        for d in 0..3 {
            slope[d]
                .try_reserve_exact(n[d])
                .map_err(|_| Error::AllocationFailed)?;
            inverse[d] = allocate(n[d])?;
            root[d] = allocate(n[d])?;
            for i in 0..n[d] {
                let gap = |side| h[d] * stretch.map_or(1., |s| s.gap(d, i + side));
                let [low, high] = [gap(0), gap(1)];
                let both = low + high;
                slope[d].push(Slope {
                    low: checked(high / low / both)?,
                    high: checked(low / high / both)?,
                });
                let width = h[d] * stretch.map_or(1., |s| s.width(d, i));
                inverse[d][i] = checked(1. / width)?;
                root[d][i] = width.cbrt();
            }
        }
        Ok(Some(Self {
            state,
            cw,
            slope,
            inverse,
            root,
        }))
    }

    /// Kinematic eddy viscosity in m²/s from `first` on along x.
    pub(super) fn viscosity(&self, first: [usize; 3], out: &mut [f64]) -> Result<(), Error> {
        let len = out.len();
        debug_assert!(len <= LANES);
        let [x, j, k] = first;
        let across = self.root[1][j] * self.root[2][k];
        let mut width = [0.; LANES];
        for (width, root) in width.iter_mut().zip(&self.root[0][x..x + len]) {
            *width = root * across;
        }
        let g = self.gradient(first, len);
        let mut lanes = [0.; LANES];
        let regular = kinematic(&g, &width, self.cw, &mut lanes);
        for (i, out) in out.iter_mut().enumerate() {
            *out = if regular[i] {
                lanes[i]
            } else {
                let g = g.each_ref().map(|row| row.each_ref().map(|lane| lane[i]));
                checked(wale::kinematic(g, width[i], self.cw))?
            };
        }
        Ok(())
    }

    /// See [super::gradient].
    fn gradient(&self, [x, j, k]: [usize; 3], len: usize) -> [[Lane; 3]; 3] {
        let mut g = [[[0.; LANES]; 3]; 3];
        for (axis, g) in Axis::ALL.into_iter().zip(&mut g) {
            let own = self.means(axis, [x, j, k], len);
            for (b, g) in g.iter_mut().enumerate() {
                if b == axis.index() {
                    self.along(axis, [x, j, k], &mut g[..len]);
                    continue;
                }
                if b == 0 {
                    let slopes = &self.slope[0][x..x + len];
                    for ((g, own), s) in g.iter_mut().zip(own.windows(3)).zip(slopes) {
                        *g = (own[1] - own[0]) * s.low + (own[2] - own[1]) * s.high;
                    }
                    continue;
                }
                let [low, high] =
                    [false, true].map(|high| self.beside(axis, [x, j, k], len, b, high, &own));
                let s = self.slope[b][[x, j, k][b]];
                for (i, g) in g.iter_mut().enumerate() {
                    let own = own[i + 1];
                    *g = (own - low[i + 1]) * s.low + (high[i + 1] - own) * s.high;
                }
            }
        }
        g
    }

    /// Slope of a speed along its own axis.
    fn along(&self, axis: Axis, p: [usize; 3], out: &mut [f64]) {
        let [low, high] = self.faces(axis, p, out.len());
        let d = axis.index();
        for (out, (low, high)) in out.iter_mut().zip(low.iter().zip(high)) {
            *out = high - low;
        }
        if d == 0 {
            for (out, inverse) in out.iter_mut().zip(&self.inverse[0][p[0]..]) {
                *out *= inverse;
            }
        } else {
            let inverse = self.inverse[d][p[d]];
            for out in out {
                *out *= inverse;
            }
        }
    }

    /// Speeds on the low and high faces of a row of voxels.
    fn faces(&self, axis: Axis, p: [usize; 3], len: usize) -> [&[f64]; 2] {
        let grid = self.state.geometry();
        let speed = &self.state.velocity[axis.index()];
        let mut q = p;
        q[axis.index()] += 1;
        [p, q].map(|p| &speed[grid.face_unchecked(axis, p)..][..len])
    }

    /// Mean speeds in a row of voxels and in the voxels at both of its ends.
    fn means(&self, axis: Axis, [x, j, k]: [usize; 3], len: usize) -> Halo {
        let n = self.state.geometry().counts()[0];
        let mut out = self.middle(axis, [x, j, k], len);
        let one = |x| self.middle(axis, [x, j, k], 1)[1];
        out[0] = if x > 0 {
            one(x - 1)
        } else {
            self.outside(0, false)
                .map_or_else(|| one(n - 1), |sign| sign * out[1])
        };
        out[len + 1] = if x + len < n {
            one(x + len)
        } else {
            self.outside(0, true)
                .map_or_else(|| one(0), |sign| sign * out[len])
        };
        out
    }

    /// Mean speeds in a row of voxels. Leaves the ends empty.
    fn middle(&self, axis: Axis, p: [usize; 3], len: usize) -> Halo {
        let mut out = [0.; LANES + 2];
        let [low, high] = self.faces(axis, p, len);
        for (out, (low, high)) in out[1..].iter_mut().zip(low.iter().zip(high)) {
            *out = 0.5 * low + 0.5 * high;
        }
        out
    }

    /// Mean speeds in the next row across axis `b`.
    fn beside(
        &self,
        axis: Axis,
        mut p: [usize; 3],
        len: usize,
        b: usize,
        high: bool,
        own: &Halo,
    ) -> Halo {
        let n = self.state.geometry().counts()[b];
        if p[b] == if high { n - 1 } else { 0 } {
            if let Some(sign) = self.outside(b, high) {
                return own.map(|v| sign * v);
            }
            p[b] = if high { 0 } else { n - 1 };
        } else if high {
            p[b] += 1;
        } else {
            p[b] -= 1;
        }
        self.middle(axis, p, len)
    }

    /// Factor of the mirrored speed behind an end of the domain. Nothing if
    /// the domain continues at its other end.
    fn outside(&self, b: usize, high: bool) -> Option<f64> {
        if self.state.periodic.0[b] {
            None
        } else if self.state.no_slip_walls.0[b][usize::from(high)] {
            Some(-1.)
        } else {
            Some(1.)
        }
    }
}

/// [wale::kinematic] for many voxels. Returns where the result holds. The
/// others are at rest, too close to zero or not finite.
fn kinematic(g: &[[Lane; 3]; 3], width: &Lane, cw: f64, out: &mut Lane) -> [bool; LANES] {
    let mut regular = [false; LANES];
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = g;
    for i in 0..LANES {
        let g = [
            xx[i], xy[i], xz[i], yx[i], yy[i], yz[i], zx[i], zy[i], zz[i],
        ];
        let mut scale = 0.;
        for v in g {
            let v = v.abs();
            scale = if v > scale { v } else { scale };
        }
        let inverse = 1. / scale;
        let [xx, xy, xz, yx, yy, yz, zx, zy, zz] = g.map(|v| v * inverse);
        // The square of the gradient without its trace, made symmetric.
        let a = xx * xx + xy * yx + xz * zx;
        let b = yx * xy + yy * yy + yz * zy;
        let c = zx * xz + zy * yz + zz * zz;
        let mean = (a + b + c) / 3.;
        let ab = 0.5 * ((xx * xy + xy * yy + xz * zy) + (yx * xx + yy * yx + yz * zx));
        let ac = 0.5 * ((xx * xz + xy * yz + xz * zz) + (zx * xx + zy * yx + zz * zx));
        let bc = 0.5 * ((yx * xz + yy * yz + yz * zz) + (zx * xy + zy * yy + zz * zy));
        let [a, b, c] = [a - mean, b - mean, c - mean];
        let deviator = a * a + b * b + c * c + 2. * (ab * ab + ac * ac + bc * bc);
        let [sa, sb, sc] = [0.5 * (xy + yx), 0.5 * (xz + zx), 0.5 * (yz + zy)];
        let strain = xx * xx + yy * yy + zz * zz + 2. * (sa * sa + sb * sb + sc * sc);
        let norm = deviator.sqrt();
        let denominator = strain * strain * strain.sqrt() + deviator * norm.sqrt();
        let root = (cw * width[i]) * (scale.sqrt() * norm) * (norm / denominator).sqrt();
        out[i] = root * root;
        regular[i] = (deviator >= f64::MIN_POSITIVE) & (out[i] < f64::INFINITY);
    }
    regular
}
