//! PLIC on the actual wet portion of a cut cell, in unit-cell coordinates.
//! Integrate the oriented shell along parallel columns. A solid interval
//! [a,b] contributes two projected facets of opposite signs, so integrating
//! the clipped heights at b and a also works for a reentrant solid.
mod layer;
use super::{Error, State};
use crate::{Axis, CutCellGeometry, voxel_material::acceleration::Total};
pub(crate) use layer::PressureLayer;
pub(super) use layer::corrected_normal;
use std::array;

type Point = [f64; 3];
type Result<T> = std::result::Result<T, Error>;

pub(super) struct Interface<'a> {
    geometry: &'a CutCellGeometry,
    p: [usize; 3],
    wet: f64,
    normal: Point,
    offset: f64,
    gas: bool,
    minority: f64,
}

pub(super) fn fit(
    state: &State,
    p: [usize; 3],
    normal: Point,
    f: f64,
) -> Result<Option<Interface<'_>>> {
    let grid = state.geometry();
    let cell = grid.cell_unchecked(p);
    if !(0.0..=1.).contains(&f) {
        return Err(Error::InvalidFraction { cell });
    }
    let geometry = state
        .cut_cell_geometry()
        .ok_or(Error::IncompatibleSolidGeometry)?;
    let wet = geometry.fluid_volumes()[cell] / grid.cell_volume();
    if !(wet > 0. && wet < 1.) || normal.iter().any(|n| !n.is_finite()) {
        return Err(Error::ArithmeticFailure);
    }
    let mut d = 0;
    for i in 1..3 {
        if normal[i].abs() > normal[d].abs() {
            d = i;
        }
    }
    let scale = normal[d].abs();
    if scale == 0. {
        return Ok(None);
    }
    let gas = f > 0.5;
    let normal = normal.map(|v| if gas { -v / scale } else { v / scale });
    let fraction = if gas { 1. - f } else { f };
    let columns = Columns::new(geometry, p, d, normal[d] < 0.)?;
    let (n, shift) = columns.plane(normal, 0.);
    let lower = n[1].min(0.) + n[2].min(0.);
    let upper = n[1].max(0.) + n[2].max(0.) + 1.;
    let offset = solve(
        lower,
        upper,
        lower + fraction * (upper - lower),
        fraction * wet,
        |s| columns.wet(1., Some((n, s))),
    )? - shift;
    Ok(Some(Interface {
        geometry,
        p,
        wet,
        normal,
        offset,
        gas,
        minority: fraction,
    }))
}

impl Interface<'_> {
    pub(super) fn coefficients(&self) -> (Point, f64, bool) {
        (self.normal, self.offset, self.gas)
    }

    /// Solve for the slab giving the requested volume after removing
    /// solid. The slab already accounts for motion normal to the face.
    /// Approximate motion across it by shifting the plane to midstep
    /// along the other two axes. This time average is exact for a level
    /// surface translating in a uniform slot until it reaches an edge.
    pub(super) fn face_average(&self, d: usize, high: bool, c: f64, travel: Point) -> Result<f64> {
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        let drift = self.normal[a] * travel[a] + self.normal[b] * travel[b];
        let grid = self.geometry.geometry();
        let mut face = self.p;
        face[d] += usize::from(high);
        let axis = Axis::ALL[d];
        let area = self.geometry.open_areas(axis)[grid.face_unchecked(axis, face)];
        if !(area >= 0. && c > 0. && c <= 1.) {
            return Err(Error::ArithmeticFailure);
        }
        // Both the wet section and its phase cut are invariant along
        // this extrusion. Avoid subtracting two nearly full projected
        // areas to rediscover a constant fraction in a thin sliver.
        if drift == 0. && self.geometry.spanning_axis() == Some(axis) && self.normal[d] == 0. {
            return Ok(if self.gas {
                1. - self.minority
            } else {
                self.minority
            });
        }
        let target = c * self.wet;
        // A wall can uncover an initially closed aperture. When the
        // requested volume is smaller than the clipping roundoff there
        // is no resolved face trace. Retain the old mean in that limit.
        if area == 0. && target <= 4096. * f64::EPSILON {
            return Ok(if self.gas {
                1. - self.minority
            } else {
                self.minority
            });
        }
        let columns = Columns::new(self.geometry, self.p, d, high)?;
        let h = grid.spacing();
        let aperture = area / (h[(d + 1) % 3] * h[(d + 2) % 3]);
        // If the unit-cell product rounds to zero, take the aperture
        // limit. Scale the slab only, leaving the parent face flux intact.
        let width = if target == 0. {
            f64::from_bits(1)
        } else {
            // At an inclined wall the first wet wedge grows quadratically
            // in width. The bracketed solve still measures the actual shell.
            let seed = if aperture == 0. {
                c.sqrt()
            } else {
                (target / aperture).min(1.)
            };
            solve(0., 1., seed, target, |w| Ok(w * columns.wet(w, None)?))?
        };
        let fluid = columns.wet(width, None)?;
        if fluid <= 0. {
            return Err(Error::ArithmeticFailure);
        }
        let (mut n, mut offset) = columns.plane(self.normal, self.offset + 0.5 * drift);
        let reversed = n[0] < 0.;
        if reversed {
            n = n.map(|v| -v);
            offset = -offset;
        }
        let clipped = columns.wet(width, Some((n, offset)))?;
        let part = (clipped / fluid).min(1.);
        // A minority film can lie below the resolution of the local
        // coordinates. No slab contains more than the available phase.
        let minority = if reversed { 1. - part } else { part };
        let minority = minority.min(self.minority / c);
        Ok(if self.gas { 1. - minority } else { minority })
    }
}

// Monotone volume inversion with a geometric first guess. Apertures of
// extrusions are constant along the span, so one evaluation often suffices.
// Accept a secant step only when the last one reduced the residual at
// least twofold, otherwise bisect the bracket.
fn solve(
    mut lo: f64,
    mut hi: f64,
    mut s: f64,
    target: f64,
    volume: impl Fn(f64) -> Result<f64>,
) -> Result<f64> {
    let mut previous = (lo, -target);
    for _ in 0..80 {
        let actual = volume(s)?;
        let residual = actual - target;
        if residual.abs() <= 16. * f64::EPSILON * target {
            break;
        }
        if actual < target {
            lo = s;
        } else {
            hi = s;
        }
        // At a corner the minority volume can be quadratic or cubic
        // in the distance from zero. Arithmetic bisection alone cannot
        // resolve the tail of a very thin wedge in this iteration budget.
        let mut next = if lo > 0. && hi > 16. * lo {
            lo.sqrt() * hi.sqrt()
        } else {
            0.5 * (lo + hi)
        };
        let (last, error) = previous;
        if residual.abs() <= 0.5 * error.abs() {
            let root = s - residual * ((s - last) / (residual - error));
            if lo < root && root < hi {
                next = root;
            }
        }
        if next == s {
            break;
        }
        previous = (s, residual);
        s = next;
    }
    Ok(s)
}

// A solve measures the same column many times. Keep its projected facets, and
// visit the tree of the mesh again only if there are more than this. Tests use
// a low limit to cover that too.
const CACHE: usize = if cfg!(test) { 16 } else { 1024 };
struct Columns<'a> {
    geometry: &'a CutCellGeometry,
    p: [usize; 3],
    axis: usize,
    high: bool,
    cached: Vec<Polygon>,
    count: usize,
}

impl<'a> Columns<'a> {
    fn new(geometry: &'a CutCellGeometry, p: [usize; 3], axis: usize, high: bool) -> Result<Self> {
        let mut this = Self {
            geometry,
            p,
            axis,
            high,
            cached: Vec::new(),
            count: 0,
        };
        project(geometry, p, axis, high, |poly| {
            if this.count < CACHE {
                this.cached.push(poly);
            }
            this.count += 1;
        })?;
        Ok(this)
    }
    // x is distance into the donor from the selected face, (y,z) span it.
    fn plane(&self, normal: Point, offset: f64) -> (Point, f64) {
        let mut n = array::from_fn(|i| normal[(self.axis + i) % 3]);
        if self.high {
            n[0] = -n[0];
            (n, offset + n[0])
        } else {
            (n, offset)
        }
    }
    // Normalize depth by the slab width to resolve even tiny outgoing
    // fluxes. The optional plane has a nonnegative axial coefficient.
    fn wet(&self, width: f64, plane: Option<(Point, f64)>) -> Result<f64> {
        let gate = plane.map(|(mut n, s)| {
            n[0] *= width;
            (n, s)
        });
        let full = Polygon::SQUARE.under(gate);
        let mut solid = Total::default();
        let mut add = |poly: Polygon| solid.add(poly.slab(width, gate));
        if self.count <= CACHE {
            for &poly in &self.cached {
                add(poly);
            }
        } else {
            project(self.geometry, self.p, self.axis, self.high, add)?;
        }
        // An admitted shell has consistent winding, either orientation.
        let wet = full - solid.value.abs();
        let tol = 4096. * f64::EPSILON * solid.absolute.max(1.);
        if !wet.is_finite() || wet < -tol || wet > 1. + tol {
            return Err(Error::ArithmeticFailure);
        }
        Ok(wet.clamp(0., 1.))
    }
}

fn project(
    geometry: &CutCellGeometry,
    p: [usize; 3],
    d: usize,
    high: bool,
    mut emit: impl FnMut(Polygon),
) -> Result<()> {
    geometry
        .visit_column(p, d, |triangle| {
            let mut poly = Polygon::default();
            for v in triangle {
                let x = if high { 1. - v[d] } else { v[d] };
                poly.push([x, v[(d + 1) % 3], v[(d + 2) % 3]]);
            }
            if poly.area2(1, 2) == 0. {
                return;
            }
            for k in [1, 2] {
                poly = poly.clip(|v| v[k]).clip(|v| 1. - v[k]);
            }
            poly = poly.clip(|v| v[0]);
            if poly.len >= 3 {
                emit(poly);
            }
        })
        .map_err(|_| Error::ArithmeticFailure)
}

// A triangle clipped by four transverse sides, two slab bounds and
// two plane tests has at most eleven vertices. Convexity is preserved.
#[derive(Default, Clone, Copy)]
struct Polygon {
    vertices: [Point; 11],
    len: usize,
}
impl Polygon {
    const SQUARE: Self = {
        let mut vertices = [[0.; 3]; 11];
        vertices[0] = [1., 0., 0.];
        vertices[1] = [1., 1., 0.];
        vertices[2] = [1., 1., 1.];
        vertices[3] = [1., 0., 1.];
        Self { vertices, len: 4 }
    };
    fn points(&self) -> &[Point] {
        &self.vertices[..self.len]
    }
    fn push(&mut self, v: Point) {
        self.vertices[self.len] = v;
        self.len += 1;
    }
    fn area2(&self, i: usize, j: usize) -> f64 {
        let [_, x, y] = self.vertices[0];
        let [_, a, b] = self.vertices[i];
        let [_, c, d] = self.vertices[j];
        (a - x) * (d - y) - (b - y) * (c - x)
    }
    fn clip(&self, side: impl Fn(Point) -> f64) -> Self {
        let mut out = Self::default();
        if self.len < 3 {
            return out;
        }
        let mut a = self.vertices[self.len - 1];
        let mut u = side(a);
        for &b in self.points() {
            let v = side(b);
            if (u < 0. && v > 0.) || (u > 0. && v < 0.) {
                let (p, q, r) = if u.abs() <= v.abs() {
                    (a, b, u / (u - v))
                } else {
                    (b, a, v / (v - u))
                };
                out.push(array::from_fn(|i| p[i] + r * (q[i] - p[i])));
            }
            if v >= 0. {
                out.push(b);
            }
            a = b;
            u = v;
        }
        out
    }
    // Integrate a linear height by a signed fan of projected triangles.
    fn integrate(&self, height: impl Fn(Point) -> f64) -> f64 {
        let mut value = 0.;
        for i in 2..self.len {
            let sum =
                height(self.vertices[0]) + height(self.vertices[i - 1]) + height(self.vertices[i]);
            value += self.area2(i - 1, i) * sum / 6.;
        }
        value
    }
    // Two inclusive clips are disjoint in area only if the samples
    // strictly straddle the plane. A grazing wall can round several
    // noncollinear vertices onto it. Assign a one-sided polygon once.
    // In a tie with both signs present, a triangle fan makes the
    // interpolant linear on each piece, so its zero set has zero area
    // unless the whole triangle is coplanar.
    fn partition_sum(
        &self,
        side: impl Fn(Point) -> f64,
        integrate: impl Fn(Self, Self) -> f64,
    ) -> f64 {
        let mut positive = false;
        let mut negative = false;
        let mut tied = 0;
        for &p in self.points() {
            let distance = side(p);
            positive |= distance > 0.;
            negative |= distance < 0.;
            tied += usize::from(distance == 0.);
        }
        if !negative {
            return integrate(*self, Self::default());
        }
        if !positive {
            return integrate(Self::default(), *self);
        }
        let split = |p: &Self| integrate(p.clip(&side), p.clip(|v| -side(v)));
        if tied < 2 {
            return split(self);
        }
        let mut value = 0.;
        for i in 2..self.len {
            let mut tri = Self::default();
            tri.push(self.vertices[0]);
            tri.push(self.vertices[i - 1]);
            tri.push(self.vertices[i]);
            if tri.points().iter().all(|&p| side(p) >= 0.) {
                value += integrate(tri, Self::default());
            } else {
                value += split(&tri);
            }
        }
        value
    }
    fn slab(mut self, w: f64, plane: Option<(Point, f64)>) -> f64 {
        if self.points().iter().all(|p| p[0] >= w) {
            for p in &mut self.vertices[..self.len] {
                p[0] = 1.;
            }
            return self.under(plane);
        }
        self.partition_sum(
            |p| w - p[0],
            |mut below, mut above| {
                for p in &mut below.vertices[..below.len] {
                    p[0] = (p[0] / w).clamp(0., 1.);
                }
                for p in &mut above.vertices[..above.len] {
                    p[0] = 1.;
                }
                below.under(plane) + above.under(plane)
            },
        )
    }
    fn under(&self, plane: Option<(Point, f64)>) -> f64 {
        if self.len < 3 {
            return 0.;
        }
        let Some(([a, b, c], s)) = plane else {
            return self.integrate(|p| p[0]);
        };
        let base = |p: Point| s - (b * p[1] + c * p[2]);
        let top = |p: Point| base(p) - a * p[0];
        if a == 0. {
            return self.clip(base).integrate(|p| p[0]);
        }
        self.partition_sum(top, |full, partial| {
            full.integrate(|p| p[0])
                + partial
                    .clip(base)
                    .integrate(|p| (base(p) / a).clamp(0., p[0]))
        })
    }
}

#[cfg(test)]
mod tests;
