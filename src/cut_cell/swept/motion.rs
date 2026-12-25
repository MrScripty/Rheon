use super::{
    BodyMotion, Bounds, Budget, CutCellGeometry, Domain, Failure, Invalid, Patch, Point, ROUND,
    Result, Scale, Sum, Work, in_order_by,
};
use std::array;

pub(super) fn sub(a: Point, b: Point) -> Point {
    array::from_fn(|d| a[d] - b[d])
}

pub(super) fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(super) fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn harmonic(angle: f64) -> (f64, f64) {
    let (s, c) = (0.5 * angle).sin_cos();
    (2. * s * c, 2. * s * s)
}

// D⁻¹(ω × D r) for a displacement in lattice coordinates. Applying
// Rodrigues directly to lattice vectors would distort unequal spacings.
fn scaled_spin(axis: Point, h: Point, r: Point) -> Point {
    let u = cross(axis, array::from_fn(|d| h[d] * r[d]));
    array::from_fn(|d| u[d] / h[d])
}

impl BodyMotion {
    /// Seen in the initial body frame, a fixed world point travels
    /// along R(-tθ)(r − t shift). Return its endpoint in the cell frame
    /// and a componentwise bound on the deviation from its chord.
    pub(in crate::cut_cell) fn inverse_chord(
        self,
        scale: &Scale,
        p: [usize; 3],
        start: Point,
    ) -> [Point; 2] {
        let shift: Point = array::from_fn(|d| self.displacement_m[d] / scale.h[d]);
        let mut end = sub(start, shift);
        let mut pad = [16. * ROUND; 3];
        let [x, y, z] = self.rotation_rad;
        let angle = x.hypot(y).hypot(z);
        if angle != 0. {
            let pivot = scale.lattice(self.pivot_m);
            let axis = self.rotation_rad.map(|v| v / angle);
            let spin = |v| scaled_spin(axis, scale.h, v);
            let r = array::from_fn(|d| (p[d] as f64 - pivot[d]) + start[d]);
            let (s, c) = harmonic(-angle);
            let a = spin(r);
            let b = spin(a);
            let u = spin(shift);
            let v = spin(u);
            for d in 0..3 {
                let a1 = a[d] - u[d];
                let b1 = b[d] - v[d];
                end[d] += s * a1 + c * b1;
                // Twice differentiating the product gives one angular
                // acceleration term and two identical cross terms.
                let radius = a[d].hypot(b[d]).max(a1.hypot(b1));
                pad[d] += angle * (angle * radius + 2. * u[d].hypot(v[d])) * 0.125;
            }
        }
        [end, pad]
    }

    /// Bounds on the displacement of every material point of a box at
    /// every time, in cell units. The displacement is affine in the start
    /// position. Its extrema occur at corners. The second derivative
    /// bounds the distance of each corner trajectory from its chord.
    pub(in crate::cut_cell) fn excursion(
        self,
        scale: &Scale,
        p: [usize; 3],
        lo: Point,
        hi: Point,
    ) -> [Point; 2] {
        let shift: Point = array::from_fn(|d| self.displacement_m[d] / scale.h[d]);
        let mut min = shift.map(|v| v.min(0.));
        let mut max = shift.map(|v| v.max(0.));
        let [x, y, z] = self.rotation_rad;
        let angle = x.hypot(y).hypot(z);
        if angle != 0. {
            min = [0.; 3];
            max = [0.; 3];
            let axis = self.rotation_rad.map(|x| x / angle);
            let pivot = scale.lattice(self.pivot_m);
            let (s, c) = harmonic(angle);
            for mask in 0..8 {
                let r = array::from_fn(|d| {
                    let u = if mask & (1 << d) == 0 { lo[d] } else { hi[d] };
                    (p[d] as f64 - pivot[d]) + u
                });
                let sine = scaled_spin(axis, scale.h, r);
                let versine = scaled_spin(axis, scale.h, sine);
                for d in 0..3 {
                    let end = shift[d] + sine[d] * s + versine[d] * c;
                    let pad = 0.125 * angle * angle * sine[d].hypot(versine[d]);
                    min[d] = min[d].min(end.min(0.) - pad);
                    max[d] = max[d].max(end.max(0.) + pad);
                }
            }
        }
        [min, max]
    }
}

/// Longest stretch of a path, in cells per axis, that one box covers.
const STRETCH: f64 = 0.1;

pub(super) struct Motion {
    pub scale: Scale,
    pub bounds: Bounds,
    drift: Bounds,
    owner: usize,
    pub shift: Point,
    pub angle: f64,
    pivot: Point,
    axis: Point,
    incident: [bool; 2],
}

/// Coefficients of a lattice point's trajectory in the basis
/// (1, sin(angle*t), 1-cos(angle*t)). All vertices share the same shift.
#[derive(Clone, Copy)]
pub(super) struct Vertex {
    pub start: Point,
    pub sine: Point,
    pub versine: Point,
}

pub(super) struct Triangle<'a> {
    pub vertices: [Vertex; 3],
    pub motion: &'a Motion,
}

impl Motion {
    pub(super) fn cover(
        &self,
        old: &CutCellGeometry,
        next: &CutCellGeometry,
    ) -> Result<super::Cover> {
        let a = old.0.bodies.get(self.owner).ok_or(Invalid::InvalidShell)?;
        let b = next.0.bodies.get(self.owner).ok_or(Invalid::InvalidShell)?;
        if self.at_rest() {
            return Ok(b.cover.clone());
        }
        Ok(a.cover.swept(&b.cover, self.bounds, self.drift))
    }

    /// Cells that the solid can touch at any time during the motion.
    pub(super) fn touched(&self, old: &CutCellGeometry, limit: usize) -> Result<super::Cells> {
        let mesh = old.body_source(self.owner).ok_or(Invalid::InvalidShell)?;
        // A box around a slanted path is wider than the path. Follow it in
        // short stretches, so that a rotor does not seem to grow.
        let travel = self.drift.lo.iter().chain(&self.drift.hi);
        let travel = travel.fold(0., |m: f64, v| m.max(v.abs()));
        let count = (travel / STRETCH).ceil().clamp(1., 8.);
        let at = |v: Vertex, t: f64| -> Point {
            let (s, c) = harmonic(self.angle * t);
            array::from_fn(|d| v.start[d] + (self.shift[d] * t + v.sine[d] * s + v.versine[d] * c))
        };
        // The distance of a curved path from its chord, as in `new`.
        let mut extra = Bounds {
            lo: [0.; 3],
            hi: [0.; 3],
        };
        let bend = 0.125 * (self.angle / count).powi(2);
        for &x in mesh.vertices() {
            let v = self.vertex(x);
            for d in 0..3 {
                extra.hi[d] = extra.hi[d].max(bend * v.sine[d].hypot(v.versine[d]));
            }
        }
        extra.lo = extra.hi.map(|v| -v);
        // Positions span the grid, so pad for rounding at that size.
        let reach = self.bounds.padded(&self.scale);
        for d in 0..3 {
            extra.lo[d] -= self.bounds.lo[d] - reach.lo[d];
            extra.hi[d] += reach.hi[d] - self.bounds.hi[d];
        }
        let paths = (0..count as usize).flat_map(|k| {
            mesh.triangles().iter().map(move |t| {
                t.map(|i| {
                    let v = self.vertex(mesh.vertices()[i]);
                    let [a, b] = [k, k + 1].map(|k| at(v, k as f64 / count));
                    [a, sub(b, a)]
                })
            })
        });
        Ok(super::Cells::new(paths, extra, limit)?)
    }

    pub(super) fn new(
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        owner: usize,
        BodyMotion {
            pivot_m,
            displacement_m,
            rotation_rad: rotation,
        }: BodyMotion,
        work: &mut Work<'_>,
    ) -> Result<Self> {
        if old.geometry() != next.geometry() {
            return Err(Invalid::UnsupportedGrid.into());
        }
        let a = old.body_source(owner).ok_or(Invalid::InvalidShell)?;
        let b = next.body_source(owner).ok_or(Invalid::InvalidShell)?;
        if old.crossed() != next.crossed()
            || old.spanning_axis().is_some()
            || next.spanning_axis().is_some()
            || old.is_fragmented_shell() != next.is_fragmented_shell()
            || (old.is_fragmented() && !old.is_fragmented_shell())
            || (next.is_fragmented() && !next.is_fragmented_shell())
            || (old.body_count() > 1 && a.policy() != b.policy())
            || a.vertices().len() != b.vertices().len()
            || a.triangles().len() != b.triangles().len()
        {
            return Err(Invalid::InvalidShell.into());
        }
        let scale = Scale::new(old.geometry())?;
        let pivot: Point = array::from_fn(|d| (pivot_m[d] - scale.origin[d]) / scale.h[d]);
        let shift: Point = array::from_fn(|d| displacement_m[d] / scale.h[d]);
        let angle = rotation[0].hypot(rotation[1]).hypot(rotation[2]);
        if !angle.is_finite() || pivot.iter().chain(&shift).any(|v| !v.is_finite()) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        let axis = if angle == 0. {
            [0.; 3]
        } else {
            rotation.map(|x| x / angle)
        };
        let mut out = Self {
            owner,
            bounds: Bounds::EMPTY,
            drift: Bounds::EMPTY,
            scale,
            pivot,
            shift,
            axis,
            angle,
            incident: [false; 2],
        };
        let (s, c) = harmonic(angle);
        for (&x, &y) in a.vertices().iter().zip(b.vertices()) {
            work.visit()?;
            let v = out.vertex(x);
            let target = out.scale.lattice(y);
            for d in 0..3 {
                if angle > 0. && (shift[d] != 0. || v.sine[d] != 0. || v.versine[d] != 0.) {
                    out.incident[0] |= v.start[d].fract() == 0.;
                    out.incident[1] |= target[d].fract() == 0.;
                }
                let end = v.start[d] + (shift[d] + v.sine[d] * s + v.versine[d] * c);
                if !end.is_finite() {
                    return Err(Invalid::InsufficientPrecision.into());
                }
                if (end - target[d]).abs() > 16. * ROUND {
                    return Err(Invalid::InvalidShell.into());
                }
                if old.body_count() > 1 {
                    // The difference from the endpoint chord is bounded
                    // by max |x''| / 8 over unit time. Rigid translation
                    // is affine. Bound the rotating sinusoid analytically.
                    let pad = 0.125 * angle * angle * v.sine[d].hypot(v.versine[d]);
                    if !pad.is_finite() {
                        return Err(Invalid::InsufficientPrecision.into());
                    }
                    out.bounds.lo[d] = out.bounds.lo[d].min(v.start[d].min(target[d]) - pad);
                    out.bounds.hi[d] = out.bounds.hi[d].max(v.start[d].max(target[d]) + pad);
                    let delta = target[d] - v.start[d];
                    out.drift.lo[d] = out.drift.lo[d].min(delta.min(0.) - pad);
                    out.drift.hi[d] = out.drift.hi[d].max(delta.max(0.) + pad);
                }
            }
        }
        if old.body_count() > 1 {
            out.bounds = out.bounds.padded(&out.scale);
            out.drift = out.drift.padded(&out.scale);
        }
        for (i, j) in a.triangles().iter().zip(b.triangles()) {
            work.visit()?;
            if i != j {
                return Err(Invalid::InvalidShell.into());
            }
        }
        Ok(out)
    }

    pub(super) fn at_rest(&self) -> bool {
        self.angle == 0. && self.shift == [0.; 3]
    }

    pub(super) fn spin(&self, r: Point) -> Point {
        scaled_spin(self.axis, self.scale.h, r)
    }

    pub(super) fn vertex(&self, x: Point) -> Vertex {
        let start = self.scale.lattice(x);
        let sine = self.spin(sub(start, self.pivot));
        Vertex {
            start,
            sine,
            versine: self.spin(sine),
        }
    }

    pub(super) fn midpoint_velocity(&self, x: Point) -> Point {
        let r = array::from_fn(|d| x[d] - self.pivot[d] - 0.5 * self.shift[d]);
        let spin = self.spin(r);
        array::from_fn(|d| self.shift[d] + self.angle * spin[d])
    }

    pub(super) fn reverse_winding(
        &self,
        old: &CutCellGeometry,
        work: &mut Work<'_>,
    ) -> Result<bool> {
        let mesh = old.body_source(self.owner).ok_or(Invalid::InvalidShell)?;
        // Determine one orientation for the entire shell. Individual
        // tetrahedra of a nonconvex shell need not have the same sign.
        let center = self.scale.lattice(
            old.body_centroid_m(self.owner)
                .ok_or(Invalid::InvalidShell)?,
        );
        let mut volume = Sum::default();
        for face in mesh.triangles() {
            work.visit()?;
            let [a, b, c] = face.map(|i| sub(self.scale.lattice(mesh.vertices()[i]), center));
            volume.add(dot(a, cross(b, c)));
        }
        let signed = volume.value();
        if !signed.is_normal() {
            return Err(Invalid::InsufficientPrecision.into());
        }
        Ok(signed < 0.)
    }

    pub(super) fn portion(&self, pose: &CutCellGeometry, start: f64, end: f64) -> Result<Self> {
        let span = end - start;
        Ok(Self {
            owner: self.owner,
            bounds: self.bounds,
            drift: self.drift,
            scale: Scale::new(pose.geometry())?,
            pivot: array::from_fn(|d| self.pivot[d] + start * self.shift[d]),
            shift: self.shift.map(|v| v * span),
            axis: self.axis.map(|v| v * span.signum()),
            angle: self.angle * span.abs(),
            incident: [false; 2],
        })
    }

    pub(super) fn rasterize(
        &self,
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        pieces: &mut Vec<Patch>,
        budget: &mut Budget,
        work: &mut Work<'_>,
    ) -> Result<()> {
        let reverse = self.reverse_winding(old, work)?;
        // Evaluate an incident endpoint from its exact snapped coordinates.
        // Evaluating close to t=1 from the other pose can leave a tiny
        // fictitious gap on an entire aligned wall. If both endpoints
        // touch a plane, integrate from each end to the midpoint.
        let mut portion = |pose: &CutCellGeometry, start: f64, end: f64| -> Result<()> {
            let span = end - start;
            let part = self.portion(pose, start, end)?;
            let mesh = pose.body_source(self.owner).ok_or(Invalid::InvalidShell)?;
            let Work {
                remaining,
                cancelled,
            } = &mut *work;
            let room = *remaining;
            // Triangles are independent. Their patches keep the serial order.
            in_order_by(
                2,
                &mut (&mut *pieces, &mut *budget, remaining),
                mesh.triangles().len(),
                &mut || cancelled(),
                |_, i| {
                    let mut never = || false;
                    let mut work = Work {
                        remaining: room,
                        cancelled: &mut never,
                    };
                    work.visit()?;
                    let mut vertices = mesh.triangles()[i].map(|i| part.vertex(mesh.vertices()[i]));
                    if reverse {
                        vertices.swap(1, 2);
                    }
                    let tri = Triangle {
                        vertices,
                        motion: &part,
                    };
                    let mut found = Vec::new();
                    tri.visit_cells(Domain::new(pose), &mut work, |place, envelope, work| {
                        let mut values = tri.integrate(place.bounds(), envelope, work)?;
                        for (d, value) in values.iter_mut().enumerate() {
                            // Only the opening of its own column.
                            if place.beyond.is_some_and(|axis| axis.index() != d) {
                                *value = [0.; 4];
                            }
                        }
                        if values != [[0.; 4]; 3] {
                            // Recover moments of t−1/2 in the original interval.
                            for [a, x, y, t] in &mut values {
                                *t = span.abs() * (*t * span + *a * (start + end - 1.) * 0.5);
                                *a *= span.abs();
                                *x *= span.abs();
                                *y *= span.abs();
                            }
                            found
                                .try_reserve(1)
                                .map_err(|_| Invalid::AllocationFailed)?;
                            found.push(Patch::new(place.cell, place.beyond, self.owner, values)?);
                        }
                        Ok(())
                    })?;
                    Ok((found, room - work.remaining))
                },
                |(pieces, budget, left), _, (found, visits)| {
                    **left = left
                        .checked_sub(visits)
                        .ok_or(Invalid::RasterizationLimit)?;
                    for patch in found {
                        budget.push(pieces, patch)?;
                    }
                    Ok::<_, Failure>(())
                },
            )?;
            Ok(())
        };
        match self.incident {
            [true, true] => {
                portion(old, 0., 0.5)?;
                portion(next, 1., 0.5)?;
            }
            [false, true] => portion(next, 1., 0.)?,
            _ => portion(old, 0., 1.)?,
        }
        work.poll()
    }
}

pub(super) fn reduce(pieces: &mut Vec<Patch>, work: &mut Work<'_>) -> Result<()> {
    work.poll()?;
    // Solids may meet the same column outside of the tank.
    let key = |p: &Patch| (p.cell, p.beyond, if p.beyond == 0 { 0 } else { p.owner });
    pieces.sort_unstable_by_key(key);
    let mut count = 0;
    let mut i = 0;
    while i < pieces.len() {
        let first = pieces[i];
        let mut sums = [[Sum::default(); 4]; 3];
        while i < pieces.len() && key(&pieces[i]) == key(&first) {
            work.visit()?;
            if first.owner != pieces[i].owner {
                return Err(Invalid::BodyClearance.into());
            }
            for (axis, moment) in sums.iter_mut().zip(pieces[i].values) {
                for (sum, term) in axis.iter_mut().zip(moment) {
                    sum.add(term);
                }
            }
            i += 1;
        }
        let values = sums.map(|v| v.map(Sum::value));
        // A solid that only passes beyond the low end has no net effect.
        if first.beyond != 0 && values.iter().flatten().all(|v| v.abs() <= ROUND) {
            continue;
        }
        pieces[count] = Patch { values, ..first };
        count += 1;
    }
    pieces.truncate(count);
    Ok(())
}
