//! Certify a single embedded, orientable boundary before signed integration.
//! The input's surface admission alone carries no inside/outside guarantee.
use super::{Budget, CutCellError, ROUND, Scale};
use crate::CollisionMesh;
use crate::voxel_material::ordered::{LoopError, in_order_by};
use std::array;

mod tree;
use tree::Tree;

type Point = [f64; 3];
type Result<T> = std::result::Result<T, CutCellError>;
/// Each shell has its own topology check. Bound all triangle-pair work
/// across one construction, even when the source consists of many shells.
/// An evenly meshed solid with 100,000 triangles needs a small part of it.
pub(super) struct Checks {
    visits: usize,
    tests: usize,
}

impl Default for Checks {
    fn default() -> Self {
        Self {
            visits: 64_000_000,
            tests: 8_000_000,
        }
    }
}

pub(super) fn validate(mesh: &CollisionMesh, scale: &Scale, budget: &mut Budget) -> Result<()> {
    validate_with_work(mesh, scale, budget, &mut Checks::default())
}

pub(super) fn validate_with_work(
    mesh: &CollisionMesh,
    scale: &Scale,
    budget: &mut Budget,
    work: &mut Checks,
) -> Result<()> {
    let mut points = budget.zeros::<Point>(mesh.vertices().len())?;
    for (v, &source) in points.iter_mut().zip(mesh.vertices()) {
        *v = scale.lattice(source);
    }
    let mut order = budget.zeros::<usize>(points.len())?;
    for (i, v) in order.iter_mut().enumerate() {
        *v = i;
    }
    order.sort_unstable_by_key(|&i| points[i].map(f64::to_bits));
    if order.windows(2).any(|v| points[v[0]] == points[v[1]]) {
        return Err(CutCellError::InvalidShell);
    }
    topology(mesh, &mut order, budget)?;
    let mut boxes = budget.zeros::<Bounds>(mesh.triangles().len())?;
    for (id, bounds) in boxes.iter_mut().enumerate() {
        let [a, b, c] = mesh.triangles()[id].map(|i| points[i]);
        let normal = cross(sub(b, a), sub(c, a));
        if norm(normal) <= ROUND * norm(sub(b, a)).max(norm(sub(c, a))).max(norm(sub(b, c))) {
            return Err(CutCellError::InsufficientPrecision);
        }
        *bounds = Bounds {
            id,
            lo: array::from_fn(|d| a[d].min(b[d]).min(c[d])),
            hi: array::from_fn(|d| a[d].max(b[d]).max(c[d])),
        };
    }
    let tree = Tree::new(&mut boxes, budget)?;
    // Few triangles per batch bound the work done before a limit applies.
    in_order_by(
        2,
        work,
        mesh.triangles().len(),
        &mut || false,
        |_, k| {
            let mut tests = 0;
            let mut apart = true;
            let visits = tree.later_neighbours(k, |a, b| {
                tests += 1;
                let [a, b] = [a.min(b), a.max(b)].map(|id| mesh.triangles()[id]);
                apart = separate(a, b, &points);
                apart
            });
            Ok((visits, tests, apart))
        },
        |work, _, (visits, tests, apart)| {
            for (left, used) in [(&mut work.visits, visits), (&mut work.tests, tests)] {
                *left = left
                    .checked_sub(used)
                    .ok_or(CutCellError::RasterizationLimit)?;
            }
            if apart {
                Ok(())
            } else {
                Err(CutCellError::IntersectingTriangles)
            }
        },
    )
}

impl LoopError for CutCellError {
    fn cancelled() -> Self {
        unreachable!("the shell check has no way to cancel")
    }
    fn allocation_failed() -> Self {
        Self::AllocationFailed
    }
}

// A directed edge (a,b) occurs exactly once and has exactly one reverse.
// The third vertex of each face links successive edges in the fan about a.
// Requiring one cycle at each vertex rejects pinches, including bow ties.
fn topology(mesh: &CollisionMesh, queue: &mut [usize], budget: &mut Budget) -> Result<()> {
    let mut links = budget.zeros::<[usize; 3]>(3 * mesh.triangles().len())?;
    for (edges, &[a, b, c]) in links
        .as_chunks_mut::<3>()
        .0
        .iter_mut()
        .zip(mesh.triangles())
    {
        *edges = [[a, b, c], [b, c, a], [c, a, b]];
    }
    links.sort_unstable();
    if links.windows(2).any(|e| e[0][..2] == e[1][..2]) {
        return Err(CutCellError::InvalidShell);
    }
    let mut offsets = budget.zeros::<usize>(queue.len() + 1)?;
    for &[a, _, _] in &links {
        offsets[a + 1] += 1;
    }
    for i in 0..queue.len() {
        offsets[i + 1] += offsets[i];
    }
    let fan = |i: usize| &links[offsets[i]..offsets[i + 1]];
    let mut seen = budget.zeros::<bool>(queue.len())?;
    queue[0] = 0;
    seen[0] = true;
    let mut count = 1;
    let mut head = 0;
    while head < count {
        let a = queue[head];
        head += 1;
        let ring = fan(a);
        if ring.len() < 3 {
            return Err(CutCellError::InvalidShell);
        }
        let first = ring[0][1];
        let mut b = first;
        for step in 1..=ring.len() {
            if fan(b).binary_search_by_key(&a, |t| t[1]).is_err() {
                return Err(CutCellError::InvalidShell);
            }
            if !seen[b] {
                queue[count] = b;
                seen[b] = true;
                count += 1;
            }
            let k = ring
                .binary_search_by_key(&b, |t| t[1])
                .map_err(|_| CutCellError::InvalidShell)?;
            b = ring[k][2];
            if (b == first) != (step == ring.len()) {
                return Err(CutCellError::InvalidShell);
            }
        }
    }
    if count != queue.len() {
        return Err(CutCellError::InvalidShell);
    }
    Ok(())
}

#[derive(Default, Copy, Clone)]
struct Bounds {
    id: usize,
    lo: Point,
    hi: Point,
}

fn sub(a: Point, b: Point) -> Point {
    array::from_fn(|d| a[d] - b[d])
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Point, b: Point) -> Point {
    array::from_fn(|d| a[(d + 1) % 3] * b[(d + 2) % 3] - a[(d + 2) % 3] * b[(d + 1) % 3])
}
fn norm(a: Point) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: Point) -> Point {
    let n = norm(a);
    if n > 0.0 { a.map(|x| x / n) } else { [0.; 3] }
}

// Only contact on the common indexed simplex is permitted. A strict
// separator is a certificate. Ambiguous near-contact is rejected.
fn separate(mut a: [usize; 3], mut b: [usize; 3], points: &[Point]) -> bool {
    let mut shared = 0;
    for i in 0..3 {
        if let Some(j) = b.iter().position(|&v| v == a[i]) {
            a.swap(shared, i);
            b.swap(shared, j);
            shared += 1;
        }
    }
    let origin = points[a[0]];
    let a = a.map(|i| sub(points[i], origin));
    let b = b.map(|i| sub(points[i], origin));
    match shared {
        0 => disjoint(a, b),
        1 => cones([a[1], a[2], b[1].map(|x| -x), b[2].map(|x| -x)]),
        2 => {
            // A separating plane through the shared edge must divide
            // the two opposite corners in the perpendicular cross-section.
            let normal_a = unit(cross(a[1], a[2]));
            let normal_b = unit(cross(a[1], b[2]));
            let plane = unit(cross(sub(normal_a, normal_b), a[1]));
            dot(plane, a[2]) > ROUND && dot(plane, b[2]) < -ROUND
        }
        _ => false,
    }
}

// A plane through the common vertex separates two triangle cones when
// all four oriented rays lie strictly in one open hemisphere. Test candidate
// directions from the closest vertex, edge or facet of their convex hull.
fn cones(rays: [Point; 4]) -> bool {
    let v = rays.map(unit);
    let accepts = |axis: Point| {
        let n = unit(axis);
        rays.iter().all(|&r| dot(n, r) > ROUND)
    };
    for i in 0..4 {
        if accepts(v[i]) {
            return true;
        }
        for j in 0..i {
            if accepts(array::from_fn(|d| v[i][d] + v[j][d])) {
                return true;
            }
            for k in 0..j {
                let n = cross(sub(v[j], v[i]), sub(v[k], v[i]));
                if accepts(n) || accepts(n.map(|x| -x)) {
                    return true;
                }
            }
        }
    }
    false
}

fn disjoint(a: [Point; 3], b: [Point; 3]) -> bool {
    let edges = |t: [Point; 3]| [sub(t[1], t[0]), sub(t[2], t[1]), sub(t[0], t[2])];
    let u = edges(a);
    let v = edges(b);
    let na = cross(u[0], u[1]);
    let nb = cross(v[0], v[1]);
    let gap = |axis: Point| {
        let n = unit(axis);
        let range = |tri: [Point; 3]| {
            let [x, y, z] = tri.map(|p| dot(n, p));
            (x.min(y).min(z), x.max(y).max(z))
        };
        let (x, y) = range(a);
        let (l, h) = range(b);
        l - y > ROUND || x - h > ROUND
    };
    // The in-plane normals also separate disjoint coplanar triangles.
    gap(na)
        || gap(nb)
        || u.iter()
            .any(|&e| gap(cross(na, e)) || v.iter().any(|&f| gap(cross(e, f))))
        || v.iter().any(|&e| gap(cross(nb, e)))
}
