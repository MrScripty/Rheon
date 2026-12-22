//! The extra clipping plane is parallel to the column. Its intersection
//! with a clipped facet changes topology only at a vertex of the clipped
//! facet or a corner of the rectangle. Use determinants so a contact
//! that grazes an edge never requires division by its slope.
use super::{
    Bounds, Contact, Envelope, Events, Point, Result, Triangle, Vertex, Work, cross, dot, sub,
};

/// Transverse plane n · p ≤ offset + rate t in column-local coordinates.
#[derive(Clone, Copy)]
pub(in crate::cut_cell::swept) struct Gate {
    pub n: Point,
    pub offset: f64,
    pub rate: f64,
}

impl Gate {
    pub(in crate::cut_cell::swept) fn rectangle(self, size: Point) -> Result<Events> {
        let mut events = Events::endpoints();
        self.corners(size, &mut events)?;
        Ok(events.sorted())
    }

    fn corners(self, size: Point, events: &mut Events) -> Result<()> {
        if self.rate != 0. {
            for bits in 0..8 {
                // Each nonzero transverse component doubles the number
                // of distinct projections. Skip repeated depths.
                if (0..3).any(|j| bits >> j & 1 != 0 && self.n[j] == 0.) {
                    continue;
                }
                let corner = std::array::from_fn(|j| if bits >> j & 1 == 0 { 0. } else { size[j] });
                let depth = dot(self.n, corner) - self.offset;
                if depth.abs() < self.rate.abs() {
                    events.split(depth / self.rate)?;
                }
            }
        }
        Ok(())
    }

    // An edge v + λe on the triangle hits a coordinate plane j and
    // the PLIC plane. Eliminate λ. With v relative to the coordinate
    // plane, the equation is ((v × e) × n)ⱼ − (offset + rate t)eⱼ = 0.
    fn edge(self, v: Vertex, edge: Vertex, shift: Point, j: usize, at: f64) -> Contact {
        let mut corner = [0.; 3];
        corner[j] = at;
        let terms = v.offset(corner).cross(edge);
        let offset = self.offset - at * self.n[j];
        let base = |w, e: Point| cross(w, self.n)[j] - offset * e[j];
        let slope = |e: Point| cross(cross(shift, e), self.n)[j] - self.rate * e[j];
        Contact([
            base(terms.start, edge.start),
            slope(edge.start),
            base(terms.sine, edge.sine),
            slope(edge.sine),
            base(terms.versine, edge.versine),
            slope(edge.versine),
        ])
    }

    // A box edge parallel to j crosses the triangle plane at a point
    // of the phase boundary. Clear nⱼ from the unknown coordinate.
    fn face(self, v: Vertex, normal: Vertex, shift: Point, corner: Point, j: usize) -> Contact {
        let Contact(plane) = v.offset(corner).plane(normal, shift);
        let offset = self.offset - dot(self.n, corner);
        let mut terms = plane.map(|x| x * self.n[j]);
        for (i, x) in [normal.start[j], normal.sine[j], normal.versine[j]]
            .into_iter()
            .enumerate()
        {
            terms[2 * i] -= offset * x;
            terms[2 * i + 1] -= self.rate * x;
        }
        Contact(terms)
    }
}

impl Triangle<'_> {
    pub(in crate::cut_cell::swept) fn phase_events(
        &self,
        bounds: Bounds,
        band: &Envelope,
        gate: Gate,
        work: &mut Work<'_>,
    ) -> Result<Events> {
        let mut events = self.events(bounds, band, work)?;
        let size = sub(bounds.hi, bounds.lo);
        gate.corners(size, &mut events)?;
        if gate.n == [0.; 3] {
            // A plane parallel to the aperture selects the entire patch
            // or none of it. Its arrival is already a corner event.
            return Ok(events.sorted());
        }
        let shift = self.motion.shift;
        let angle = self.motion.angle;
        let vertices = self.vertices.map(|v| v.offset(bounds.lo));
        for (i, &v) in vertices.iter().enumerate() {
            if band.vertex_owner(i, bounds) {
                Contact([
                    dot(gate.n, v.start) - gate.offset,
                    dot(gate.n, shift) - gate.rate,
                    dot(gate.n, v.sine),
                    0.,
                    dot(gate.n, v.versine),
                    0.,
                ])
                .roots(angle, &mut events, work)?;
            }
            let edge = self.vertices[(i + 1) % 3].difference(self.vertices[i]);
            for (j, length) in size.into_iter().enumerate() {
                for at in [0., length] {
                    gate.edge(v, edge, shift, j, at)
                        .roots(angle, &mut events, work)?;
                }
            }
        }
        let [x, y, z] = self.vertices;
        let normal = y.difference(x).cross(z.difference(x));
        for j in 0..3 {
            if gate.n[j] == 0. {
                continue;
            }
            let a = (j + 1) % 3;
            let b = (j + 2) % 3;
            for u in [0., size[a]] {
                for w in [0., size[b]] {
                    let mut corner = [0.; 3];
                    corner[a] = u;
                    corner[b] = w;
                    gate.face(vertices[0], normal, shift, corner, j).roots(
                        angle,
                        &mut events,
                        work,
                    )?;
                }
            }
        }
        Ok(events.sorted())
    }
}
