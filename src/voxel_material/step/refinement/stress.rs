//! Impulses on the exterior parent cells and the entire child. The open
//! audit permits only a fixed regular refinement with a single pure fluid.
use super::{Axis, Error, Stage, State, WallBlock, checked, divide, multiply};
use crate::voxel_material::coordinate;

#[derive(Default)]
pub(super) struct Stress {
    pub normal: [[f64; 2]; 3],
    pub trace: [[f64; 2]; 3],
    pub wall: [f64; 3],
    pub constrained: [f64; 3],
    pub solid_normal: [f64; 3],
    pub interface: [f64; 3],
    /// Part of the interface impulse from mixed rows with fixed physical endpoints.
    pub perimeter: [f64; 3],
}

pub(super) fn measure(
    parent: &State,
    child: &State,
    block: WallBlock,
    shared: bool,
    dt: f64,
    cancelled: &mut impl FnMut(Stage) -> bool,
) -> Result<Stress, Error> {
    let mut stress = Stress::default();
    let mu = parent.materials.viscosity(parent.liquid_fraction()[0]);
    if mu == 0. {
        return Ok(stress);
    }
    let scale = multiply(mu, dt)?;
    if child.refinement_axes().contains(&true) {
        stress.level(parent, Some(block), shared, scale, cancelled)?;
        if shared {
            stress.shared_edges(parent, child, block, scale, cancelled)?;
        } else {
            stress.local_edges(parent, block, scale, cancelled)?;
        }
    }
    stress.level(child, None, shared, scale, cancelled)?;
    Ok(stress)
}

type Point = [usize; 3];

fn velocity(s: &State, d: usize, p: Point) -> f64 {
    s.velocity[d][s.grid.face_unchecked(Axis::ALL[d], p)]
}

fn add(value: &mut f64, impulse: f64) -> Result<(), Error> {
    *value = checked(*value + impulse)?;
    Ok(())
}

impl Stress {
    fn level(
        &mut self,
        state: &State,
        covered: Option<WallBlock>,
        shared: bool,
        scale: f64,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let n = grid.counts();
        let h = grid.spacing();
        let artificial = state.refinement_axes();
        for i in 0..grid.cell_len() {
            if i.is_multiple_of(512) && cancelled(Stage::Viscosity) {
                return Err(Error::Cancelled);
            }
            let p = coordinate(grid, i);
            if covered.is_some_and(|b| b.contains(p)) || state.solid_index(i) {
                continue;
            }
            for axis in Axis::ALL {
                let d = axis.index();
                let mut q = p;
                q[d] += 1;
                let boundary = !state.periodic.0[d] && (p[d] == 0 || q[d] == n[d]);
                if !boundary && covered.is_some() {
                    // All solid stencils are strictly inside the covered parent.
                    continue;
                }
                let mut high = q;
                high[d] = state.periodic.canonical_face(d, q[d], n[d]);
                let low_active = state.face_active(axis, p);
                let high_active = state.face_active(axis, high);
                if !boundary && low_active == high_active {
                    continue;
                }
                let du = checked(velocity(state, d, q) - velocity(state, d, p))?;
                let coefficient = multiply(divide(2. * scale, h[d] * h[d])?, state.wet_volume(i))?;
                let strain = multiply(coefficient, du)?;
                if !boundary {
                    // A blocked interior face leaves the opposite impulse on the solid.
                    add(
                        &mut self.solid_normal[d],
                        if low_active { -strain } else { strain },
                    )?;
                    continue;
                }
                let side = usize::from(q[d] == n[d]);
                let impulse = if side == 0 { -strain } else { strain };
                if artificial[d] {
                    if !shared {
                        // Local viscosity holds the artificial face fixed.
                        add(&mut self.interface[d], impulse)?;
                    }
                    continue;
                }
                add(&mut self.trace[d][side], impulse)?;
                if low_active != high_active {
                    add(&mut self.normal[d][side], impulse)?;
                }
                if state.no_slip_walls.0[d][side] {
                    let stiffness = divide(multiply(scale, grid.cell_volume())?, h[d] * h[d])?;
                    self.panel(state, d, p, stiffness, shared)?;
                }
            }
        }
        Ok(())
    }

    // Two tangential samples per wall panel. At an artificial edge a
    // local parent face sees half of each adjacent panel. Equal panel
    // stiffness makes that precisely the uncovered panel contribution.
    fn panel(
        &mut self,
        state: &State,
        normal: usize,
        p: Point,
        stiffness: f64,
        shared: bool,
    ) -> Result<(), Error> {
        let n = state.grid.counts();
        for a in 0..3 {
            if a == normal {
                continue;
            }
            for side in 0..2 {
                let mut q = p;
                q[a] += side;
                q[a] = state.periodic.canonical_face(a, q[a], n[a]);
                let shear = multiply(-stiffness, velocity(state, a, q))?;
                add(&mut self.wall[a], shear)?;
                if state.periodic.0[a] || (q[a] != 0 && q[a] != n[a]) {
                    continue;
                }
                if state.interface_phase[a].is_some() {
                    if !shared {
                        add(&mut self.interface[a], -shear)?;
                    }
                } else if !state.face_active(Axis::ALL[a], q) {
                    add(&mut self.constrained[a], shear)?;
                }
            }
        }
        Ok(())
    }

    // With independent viscosity the parent advances its full dual
    // masses. Integrate the resulting stress over just the exterior.
    // A normal face on the block has weight 1/2. Its two adjoining
    // differences telescope. Each tangent receives half of each edge
    // strain from the two neighboring rows of tiles.
    fn local_edges(
        &mut self,
        parent: &State,
        block: WallBlock,
        scale: f64,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let n = parent.grid.counts();
        let h = parent.grid.spacing();
        let weight = multiply(scale, parent.grid.cell_volume())?;
        let mut count = 0usize;
        block.visit(|axis, p, _| {
            if count.is_multiple_of(256) && cancelled(Stage::Viscosity) {
                return Err(Error::Cancelled);
            }
            count += 1;
            let b = axis.index();
            let sign = if p[b] == block.lower()[b] { 1. } else { -1. };
            let force = divide(sign * weight, h[b])?;
            let mut low = p;
            low[b] -= 1;
            let mut high = p;
            high[b] += 1;
            let normal = divide(velocity(parent, b, high) - velocity(parent, b, low), h[b])?;
            add(&mut self.interface[b], multiply(force, normal)?)?;
            for a in 0..3 {
                if a == b {
                    continue;
                }
                for offset in 0..2 {
                    let mut edge = p;
                    edge[a] = parent.periodic.canonical_face(a, p[a] + offset, n[a]);
                    if !parent.periodic.active_face(a, edge[a], n[a]) {
                        continue;
                    }
                    let mut prev_a = edge;
                    prev_a[a] = parent.periodic.previous(a, edge[a], n[a]);
                    let mut prev_b = edge;
                    prev_b[b] -= 1;
                    let db = divide(
                        velocity(parent, a, edge) - velocity(parent, a, prev_b),
                        h[b],
                    )?;
                    let da = divide(
                        velocity(parent, b, edge) - velocity(parent, b, prev_a),
                        h[a],
                    )?;
                    add(
                        &mut self.interface[a],
                        multiply(0.5 * force, checked(db + da)?)?,
                    )?;
                }
            }
            Ok(())
        })
    }

    // A shared row scatters equal and opposite forces across the block.
    // The exception is a hanging fine edge one fine spacing from a
    // constrained physical plane. Its coarse interpolation uses half
    // the fixed endpoint, whose share cannot accelerate the fluid.
    fn shared_edges(
        &mut self,
        parent: &State,
        child: &State,
        block: WallBlock,
        scale: f64,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let n = child.grid.counts();
        let h = child.grid.spacing();
        let artificial = child.refinement_axes();
        for b in 0..3 {
            if !artificial[b] {
                continue;
            }
            for a in 0..3 {
                if artificial[a] || child.periodic.0[a] {
                    continue;
                }
                let c = 3 - a - b;
                for side in [0, 1] {
                    if child.open.0[a][side].is_some_and(|f| f.pressure().is_some()) {
                        continue;
                    }
                    for plane in [0, n[b]] {
                        let sign = if plane == 0 { 1. } else { -1. };
                        let area = multiply(h[a], h[c])?;
                        let weight = multiply(-0.5 * sign * scale, area)?;
                        for k in 0..n[c] {
                            if k.is_multiple_of(256) && cancelled(Stage::Viscosity) {
                                return Err(Error::Cancelled);
                            }
                            let mut q = [0; 3];
                            q[a] = if side == 0 { 1 } else { n[a] - 1 };
                            q[b] = plane;
                            q[c] = k;
                            let mut p = std::array::from_fn(|d| block.lower()[d] + q[d] / 2);
                            p[b] -= usize::from(plane == 0);
                            // The two fine centres in c receive opposite
                            // slope offsets from this same coarse row. In
                            // the net impulse those offsets cancel exactly,
                            // including at a one-sided reconstruction.
                            let first = velocity(parent, a, p);
                            p[a] += 1;
                            let second = velocity(parent, a, p);
                            let outside = 0.5 * first + 0.5 * second;
                            let mut inner = q;
                            inner[b] -= usize::from(plane != 0);
                            let db =
                                divide(sign * (velocity(child, a, inner) - outside), 1.5 * h[b])?;
                            let mut low = q;
                            low[a] -= 1;
                            let da = divide(velocity(child, b, q) - velocity(child, b, low), h[a])?;
                            let impulse = multiply(weight, checked(db + da)?)?;
                            add(&mut self.perimeter[a], impulse)?;
                            add(&mut self.interface[a], impulse)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        GridGeometry,
        voxel_material::{
            Inflow, MaterialPair, MaterialProperties, OpenFace,
            viscosity::MaterialViscosityWorkspace as Workspace,
        },
    };

    const LIMIT: usize = 1 << 20;
    const DT: f64 = 0.0001;

    // Slab crossing both the velocity inlet and a no-slip wall.
    // Exercise their common edge and each intersection with the slab.
    fn fixture(grid: GridGeometry, fine: bool, periodic: bool) -> State {
        let material = MaterialProperties::new(1., 0.25).unwrap();
        let f = vec![1.; grid.cell_len()];
        let mut state = State::new_with_periodic_axes(
            grid,
            MaterialPair::new(material, material),
            &f,
            [periodic, false, periodic],
            LIMIT,
        )
        .unwrap();
        if fine {
            state.interface_phase[1] = Some(1.);
        }
        if !periodic {
            let inflow = Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 300.,
            };
            state.open.0[0] = [
                Some(OpenFace::VelocityInlet {
                    speed_m_s: 0.25,
                    inflow,
                }),
                Some(OpenFace::Pressure {
                    pressure_pa: 0.,
                    inflow,
                }),
            ];
            state.no_slip_walls.0[2] = [true; 2];
        }
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, nz] = state.grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        let u = if !periodic && d == 0 && i == 0 {
                            0.25
                        } else if state.face_active(axis, p) || (fine && d == 1) {
                            ((i + 3 * j + 5 * k + 7 * d + i * k + j * k) % 17) as f64 / 16. - 0.5
                        } else {
                            0.
                        };
                        state.velocity[d][state.grid.face_unchecked(axis, p)] = u;
                    }
                }
            }
            state
                .periodic
                .copy_seam(&state.grid, axis, &mut state.velocity[d]);
        }
        state
    }

    fn momentum(outer: &State, inner: &State, block: WallBlock) -> [f64; 3] {
        let mut total = [0.; 3];
        for (state, coarse) in [(outer, true), (inner, false)] {
            for i in 0..state.grid.cell_len() {
                let p = coordinate(&state.grid, i);
                if coarse && block.contains(p) {
                    continue;
                }
                for (d, value) in total.iter_mut().enumerate() {
                    let mut q = p;
                    q[d] += 1;
                    *value += 0.5
                        * state.grid.cell_volume()
                        * (velocity(state, d, p) + velocity(state, d, q));
                }
            }
        }
        total
    }

    #[test]
    fn composite_impulse_matches_the_actual_local_and_shared_updates() {
        for periodic in [true, false] {
            for shared in [None, Some(false), Some(true)] {
                let block = WallBlock {
                    low: [0, 1, 0],
                    high: [4, 5, 4],
                };
                let grid = GridGeometry::new([4, 6, 4], [0.25, 0.125, 0.5], [0.; 3]).unwrap();
                let mut inner = fixture(block.grid(&grid).unwrap(), true, periodic);
                let mut outer = fixture(grid, false, periodic);
                let before = momentum(&outer, &inner, block);
                let mut coarse = Workspace::new(&outer.grid, LIMIT).unwrap();
                let mut fine = Workspace::new(&inner.grid, LIMIT).unwrap();
                let s =
                    measure(&outer, &inner, block, shared.is_some(), DT, &mut |_| false).unwrap();
                if let Some(free) = shared {
                    coarse
                        .apply_pair(
                            &mut outer,
                            (&mut fine, &mut inner),
                            block,
                            crate::voxel_material::viscosity::InterfaceStrain {
                                free_offsets: free,
                                ..Default::default()
                            },
                            DT,
                            || false,
                        )
                        .unwrap();
                    if periodic {
                        assert_eq!(s.interface, [0.; 3]);
                    }
                    assert_eq!(s.perimeter, s.interface);
                } else {
                    assert_eq!(s.perimeter, [0.; 3]);
                    coarse.apply(&mut outer, DT, || false).unwrap();
                    fine.apply(&mut inner, DT, || false).unwrap();
                }
                let after = momentum(&outer, &inner, block);
                if !periodic {
                    assert!(s.constrained[0] < 0.);
                    assert_eq!(s.normal[0][1], 0.);
                    assert_ne!(s.trace[0][1], 0.);
                    assert_ne!(s.interface[0], 0.);
                }
                for d in 0..3 {
                    let expected = s.normal[d].iter().sum::<f64>() + s.wall[d] - s.constrained[d]
                        + s.interface[d];
                    let actual = after[d] - before[d];
                    assert!(
                        (actual - expected).abs() < 1e-14,
                        "{periodic} {shared:?} {d} {actual:e} vs {expected:e} interface={:?}",
                        s.interface
                    );
                }
            }
        }
    }
}
