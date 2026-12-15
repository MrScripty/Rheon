//! Unsigned nearest distance to the indexed surface. Reuse the balanced
//! collision tree in place, independent of its contact tolerances.
use super::{Bounds, CollisionMesh, cross, dot, sub};

impl Bounds {
    fn distance_sq(&self, point: [f64; 3]) -> f64 {
        let offset = std::array::from_fn(|d| point[d] - point[d].clamp(self.low[d], self.high[d]));
        dot(offset, offset)
    }
}

impl CollisionMesh {
    // The caller supplies a finite query from the cut grid and a squared
    // upper bound from physical walls or previously visited periodic images.
    pub(crate) fn nearest_surface_sq(&self, point: [f64; 3], best: f64) -> f64 {
        self.nearest_wall_sq(point, best, None)
    }

    pub(crate) fn nearest_wall_sq(
        &self,
        point: [f64; 3],
        best: f64,
        span: Option<crate::Axis>,
    ) -> f64 {
        if self.nodes[0].bounds.distance_sq(point) >= best {
            return best;
        }
        self.nearest_in_node(0, point, best, span.map(crate::Axis::index))
    }

    fn nearest_in_node(
        &self,
        node: usize,
        point: [f64; 3],
        mut best: f64,
        span: Option<usize>,
    ) -> f64 {
        let node = &self.nodes[node];
        if let Some(children) = node.children {
            let [mut a, mut b] = children.map(|i| (self.nodes[i].bounds.distance_sq(point), i));
            if b.0 < a.0 {
                std::mem::swap(&mut a, &mut b);
            }
            if a.0 < best {
                best = self.nearest_in_node(a.1, point, best, span);
            }
            if b.0 < best {
                best = self.nearest_in_node(b.1, point, best, span);
            }
        } else {
            for &index in &self.order[node.begin..node.end] {
                // Validated prism normals are either axial (artificial caps)
                // or transverse (walls). Allow for roundoff on split sides.
                let normal = self.normals[index];
                if span.is_some_and(|d| normal[d].abs() > std::f64::consts::FRAC_1_SQRT_2) {
                    continue;
                }
                let vertices = self.triangles[index].map(|i| self.vertices[i]);
                best = best.min(triangle_sq(point, vertices, normal));
            }
        }
        best
    }
}

// The perpendicular foot is interior exactly when its three oriented
// edge tests have a common sign. Either winding is valid. Outside the
// face, minimize distance on each finite edge including both endpoints.
fn triangle_sq(p: [f64; 3], [a, b, c]: [[f64; 3]; 3], normal: [f64; 3]) -> f64 {
    let edges = [(a, b), (b, c), (c, a)];
    let side = edges.map(|(v, w)| dot(cross(sub(w, v), sub(p, v)), normal));
    if side.iter().all(|&s| s >= 0.) || side.iter().all(|&s| s <= 0.) {
        return dot(normal, sub(p, a)).powi(2);
    }

    let mut best = f64::INFINITY;
    for (v, w) in edges {
        let e = sub(w, v);
        let vp = sub(p, v);
        // Mesh admission excludes degenerate triangles and zero-length edges.
        let t = dot(vp, e) / dot(e, e);
        let gap = if t <= 0. {
            vp
        } else if t >= 1. {
            sub(p, w)
        } else {
            sub(vp, e.map(|x| t * x))
        };
        best = best.min(dot(gap, gap));
    }
    best
}
