//! Friction of whole rows of faces away from walls and phase boundaries.
//!
//! The general assembly adds each strain to the velocities it touches. Here
//! each face collects its six strains instead, in the order in which the
//! general assembly would add them. The forces and stability bounds agree in
//! every bit, but all threads can work on their own faces. The strains that
//! touch any other face still take the general way.
use super::{
    Dof, Marks, MaterialViscosityWorkspace as Workspace, Region, Response, Strain, Target,
    VoxelMaterialError as Error, VoxelMaterialState as State, WorkRoundoff, checked, multiply,
    upper, viscous_value,
};
use crate::Axis;
use crate::parallel::map_costly;
use crate::voxel_material::{
    face_mass,
    ordered::{in_rows, update},
    regular::{Irregular, Run, merge},
    stretch::Stretch,
};

/// Faces per vectorized piece of a row.
const LANES: usize = 64;
/// The same for faces near wider layers, which need more coefficients.
const WIDE: usize = 32;
/// Strains of the general kind collected before they are evaluated.
const BATCH: usize = 1 << 15;
/// Strains or triples of them held at a time.
const EVALUATED: usize = 1 << 14;
/// Smallest group of strains worth handing to another thread.
#[cfg(feature = "parallel")]
const GROUP: usize = 512;
/// Pairs of axes with a shear strain, in the order of the assembly.
const PAIRS: [(usize, usize); 3] = [(0, 1), (0, 2), (1, 2)];

/// Loss and rounding of the faces of one block.
#[derive(Default)]
struct Part {
    dissipation: f64,
    work_scale: f64,
    roundoff: WorkRoundoff,
}

/// One strain that a face collects. `terms` are the offsets of its samples
/// from the face, by axis, with their coefficients.
#[derive(Clone, Copy)]
struct Link<const N: usize> {
    terms: [(usize, isize, f64); N],
    /// Force on the face per strain rate.
    pull: f64,
    /// Sample at the face itself.
    own: usize,
    /// Samples whose share of the loss the face accounts for.
    shares: f64,
    /// Volume of the strain in units of the lattice.
    volume: f64,
}

/// Coefficients that all faces of a regular run share. The weights belong to
/// one voxel of the lattice.
struct Shared {
    normal: [Link<2>; 2],
    shear: [Option<Link<4>>; 4],
    shear_weight: f64,
    bound: f64,
}

/// Bounds that the general response finds. Samples on the end of the domain
/// are fixed.
fn bounds<const N: usize>(
    weight: f64,
    terms: [f64; N],
    masses: [f64; N],
    fixed: [bool; N],
) -> Result<[f64; N], Error> {
    let mut sum = 0.;
    let mut alpha = [0.; N];
    for (((a, c), mass), fixed) in alpha.iter_mut().zip(terms).zip(masses).zip(fixed) {
        if !fixed {
            let root = mass.sqrt().next_down();
            *a = upper(super::divide(c.abs(), root)?)?;
            sum = upper(sum + *a)?;
        }
    }
    let mut out = [0.; N];
    for (b, a) in out.iter_mut().zip(alpha) {
        *b = upper(multiply(upper(multiply(weight, a)?)?, sum)?)?;
    }
    Ok(out)
}

/// Add the share of one strain to a piece of a row. Returns false if a value
/// leaves the range in which plain arithmetic matches the general rules.
#[inline(always)]
fn collect<const N: usize, const L: usize>(
    link: &Link<N>,
    speeds: [&[f64; L]; N],
    count: usize,
    force: &mut [f64; L],
    squares: &mut [f64; L],
    scales: &mut [f64; L],
) -> bool {
    let mut odd = false;
    let coefficients = link.terms.map(|t| t.2);
    let share = link.shares * link.volume;
    for i in 0..count {
        let mut strain = 0.;
        let mut size = 0.;
        for (u, c) in speeds.iter().zip(coefficients) {
            let term = c * u[i];
            strain += term;
            size += term.abs();
            odd |= (term.abs() < 1e-280) & (u[i] != 0.);
        }
        odd |= ((strain.abs() < 1e-140) & (strain != 0.)) | (size >= 1e140) | size.is_nan();
        force[i] += link.pull * strain;
        squares[i] += share * (strain * strain);
        scales[i] += share * (size * size);
    }
    !odd
}

impl Shared {
    fn new(state: &State, axis: Axis, p: [usize; 3]) -> Result<Self, Error> {
        let grid = state.geometry();
        let counts = grid.counts();
        let d = axis.index();
        let inverse = [0, 1, 2].map(|a| super::divide(1., grid.spacing()[a]));
        let [x, y, z] = inverse;
        let inverse = [x?, y?, z?];
        let stride = |a: usize, along: usize| -> isize {
            let [nx, ny, _] = grid.face_counts(Axis::ALL[a]);
            [1, nx, nx * ny][along] as isize
        };
        let fraction = state.liquid_fraction()[grid.cell_unchecked(p)];
        let mu = checked(state.materials.viscosity(fraction))?;
        let shear_weight = multiply(mu, grid.cell_volume())?;
        let normal_weight = multiply(2., shear_weight)?;
        let mass = face_mass(state, state.liquid_fraction(), axis, p)?;
        let mut out = Self {
            normal: [Link {
                terms: [(d, 0, 0.); 2],
                pull: 0.,
                own: 0,
                shares: 0.,
                volume: 1.,
            }; 2],
            shear: [None; 4],
            shear_weight,
            bound: 0.,
        };
        if mu == 0. {
            return Ok(out);
        }
        let stretch = state.stretch.as_deref();
        // All voxels around a run are full of the same fluid. The factor keeps
        // the bounds above those with exact masses.
        let unit = checked(state.materials.density(fraction))? * grid.cell_volume();
        let mass_at = |axis: usize, face: [usize; 3]| match stretch {
            // Faces on an end are fixed.
            Some(s) if (1..counts[axis]).contains(&face[axis]) => {
                unit * s.dual(axis, face) * (1. - 16. * f64::EPSILON)
            }
            _ => mass,
        };
        // The voxel below the face holds it as its second sample.
        for (link, own) in out.normal.iter_mut().zip([1, 0]) {
            let first = if own == 1 { -stride(d, d) } else { 0 };
            let mut cell = p;
            cell[d] -= own;
            let mut above = cell;
            above[d] += 1;
            let (width, volume) = stretch.map_or((1., 1.), |s| (s.width(d, cell[d]), s.size(cell)));
            let a = inverse[d] / width;
            let weight = normal_weight * volume;
            let terms = [(d, first, -a), (d, first + stride(d, d), a)];
            let pull = multiply(weight, terms[own].2)?;
            // A sample on a closed end is at rest. It leaves its share.
            let fixed = [own == 1 && p[d] == 1, own == 0 && p[d] + 1 == counts[d]];
            *link = Link {
                terms,
                pull,
                own,
                shares: if fixed == [false; 2] { 1. } else { 2. },
                volume,
            };
            let masses = [mass_at(d, cell), mass_at(d, above)];
            let limits = bounds(weight, [-a, a], masses, fixed)?;
            out.bound = upper(out.bound + limits[own])?;
        }
        let mut slot = 0;
        for (a, b) in PAIRS {
            if d != a && d != b {
                continue;
            }
            let other = if d == a { b } else { a };
            for upper_edge in [false, true] {
                let edge = p[other] + usize::from(upper_edge);
                slot += 1;
                // A strain on the surface of the domain is not a bulk strain.
                if edge == 0 || edge == counts[other] {
                    continue;
                }
                let mut at = p;
                at[other] = edge;
                let (gaps, volume) = stretch.map_or(([1.; 2], 1.), |s| {
                    let gaps = [s.gap(a, at[a]), s.gap(b, at[b])];
                    let c = 3 - a - b;
                    (gaps, gaps[0] * gaps[1] * s.width(c, at[c]))
                });
                let [ca, cb] = [inverse[b] / gaps[1], inverse[a] / gaps[0]];
                let weight = shear_weight * volume;
                let [mut below_a, mut below_b] = [at; 2];
                below_a[b] -= 1;
                below_b[a] -= 1;
                let masses = [
                    mass_at(a, below_a),
                    mass_at(a, at),
                    mass_at(b, below_b),
                    mass_at(b, at),
                ];
                let limits = bounds(weight, [-ca, ca, -cb, cb], masses, [false; 4])?;
                // Offset of the edge from this face, in the faces of each axis.
                let step = |axis: usize| {
                    if upper_edge { stride(axis, other) } else { 0 }
                };
                let terms = [
                    (a, step(a) - stride(a, b), -ca),
                    (a, step(a), ca),
                    (b, step(b) - stride(b, a), -cb),
                    (b, step(b), cb),
                ];
                let own = 2 * usize::from(d == b) + usize::from(!upper_edge);
                let pull = multiply(weight, terms[own].2)?;
                out.shear[slot - 1] = Some(Link {
                    terms,
                    pull,
                    own,
                    shares: 1.,
                    volume,
                });
                out.bound = upper(out.bound + limits[own])?;
            }
        }
        Ok(out)
    }
}

type Lane<const L: usize> = [f64; L];

#[inline(always)]
fn lanes<const L: usize>(value: impl Fn(usize) -> f64) -> Lane<L> {
    std::array::from_fn(value)
}

/// Sizes along one axis for the layers and the faces on it, once per step.
/// Every table starts with the layer before the first one. Equal voxels
/// surround the grid. They fill the lanes that a row does not use.
///
/// A strain has the size of the space between its samples. The force on a
/// face is the difference of the stress on both sides times the area in
/// between. The stability bound of a face adds, for each strain, the viscosity
/// over the density times a factor. That factor is a sum of products of sizes
/// along single axes, so none of this needs to be computed for each face.
struct Layers {
    /// Factors on the width of a layer and on the gap at its lower face.
    width: Vec<f64>,
    gap: Vec<f64>,
    /// One over the width and over the gap in m.
    across: Vec<f64>,
    between: Vec<f64>,
    /// Factor of the bound for the normal strain below and above a face.
    normal: [Vec<f64>; 2],
    /// The factor for a shear strain with another axis is `alone` on the axis
    /// across the face, plus `own` along the axis of the face times `edge`
    /// across it. Two edges lie below and above the middle of a face.
    alone: [Vec<f64>; 2],
    edge: [Vec<f64>; 2],
    own: Vec<f64>,
}

impl Layers {
    fn new(state: &State, a: usize) -> Result<Self, Error> {
        let grid = state.geometry();
        let (n, h) = (grid.counts()[a], grid.spacing()[a]);
        let stretch = state.stretch.as_deref();
        let len = n + WIDE + 2;
        let make = |value: &dyn Fn(usize) -> f64| {
            let mut out = crate::voxel_material::allocate(len)?;
            for (i, out) in out.iter_mut().enumerate() {
                *out = value(i);
            }
            // The general rules reject other sizes as well.
            let sound = |x: &f64| (f64::MIN_POSITIVE..f64::MAX).contains(x);
            if out.iter().all(sound) {
                Ok(out)
            } else {
                Err(Error::ArithmeticFailure)
            }
        };
        let size = |sizes: fn(&Stretch, usize) -> &[f64]| {
            make(&|i| {
                let sizes = stretch.map(|s| sizes(s, a));
                let own = sizes.zip(i.checked_sub(1)).and_then(|(s, i)| s.get(i));
                own.copied().unwrap_or(1.)
            })
        };
        let (width, gap) = (size(Stretch::widths)?, size(Stretch::gaps)?);
        // Values behind the last lane never matter.
        let w = |i: usize| width[i.min(len - 1)];
        let g = |i: usize| gap[i.min(len - 1)];
        let edge = |i: usize, step: usize| {
            // The layer in the middle of the face and the edge beside it.
            let e = i + step;
            1. / h / (w(i) * g(e)).sqrt()
        };
        let roots = |i: usize| 1. / w(i.saturating_sub(1)).sqrt() + 1. / w(i).sqrt();
        Ok(Self {
            across: make(&|i| 1. / h / w(i))?,
            between: make(&|i| 1. / h / g(i))?,
            normal: [
                make(&|i| {
                    // A sample on a closed end has no speed to limit.
                    let below = if i == 2 {
                        0.
                    } else {
                        1. / g(i.saturating_sub(1)).sqrt()
                    };
                    let sum = below + 1. / g(i).sqrt();
                    2. / (h * h * w(i.saturating_sub(1))) * sum / g(i).sqrt()
                })?,
                make(&|i| {
                    let above = if i == n { 0. } else { 1. / g(i + 1).sqrt() };
                    let sum = 1. / g(i).sqrt() + above;
                    2. / (h * h * w(i)) * sum / g(i).sqrt()
                })?,
            ],
            alone: [
                make(&|i| roots(i) / (h * h * g(i) * w(i).sqrt()))?,
                make(&|i| roots(i + 1) / (h * h * g(i + 1) * w(i).sqrt()))?,
            ],
            edge: [make(&|i| edge(i, 0))?, make(&|i| edge(i, 1))?],
            own: make(&|i| roots(i) / (h * g(i).sqrt()))?,
            width,
            gap,
        })
    }
}

/// Values of a table for layer `i` on, or for all lanes in layer `i` if the
/// row runs across the axis.
#[inline(always)]
fn sizes<const L: usize>(table: &[f64], a: usize, i: usize) -> Lane<L> {
    let mut out = [table[i + 1]; L];
    if a == 0 {
        out.copy_from_slice(&table[i + 1..][..L]);
    }
    out
}

/// What the faces of a piece collect from their strains.
struct Collected<const L: usize> {
    force: Lane<L>,
    bound: Lane<L>,
    /// Loss and its scale, for normal strains and for shear.
    squares: [Lane<L>; 2],
    scales: [Lane<L>; 2],
    plain: bool,
}

/// One strain of each face with its geometry.
struct Strained<'a, const L: usize> {
    strain: Lane<L>,
    /// The same with the absolute values of all terms.
    size: Lane<L>,
    viscosity: Lane<L>,
    /// Area over which the stress pulls in m², in the direction of the force.
    area: Lane<L>,
    /// Volume in units of the lattice, times the share that the face accounts
    /// for.
    volume: Lane<L>,
    bound: &'a Lane<L>,
}

impl<const L: usize> Collected<L> {
    fn new() -> Self {
        Self {
            force: [0.; L],
            bound: [0.; L],
            squares: [[0.; L]; 2],
            scales: [[0.; L]; 2],
            plain: true,
        }
    }

    #[inline(always)]
    fn add(&mut self, shear: usize, s: &Strained<L>) {
        let mut odd = false;
        let (squares, scales) = (&mut self.squares[shear], &mut self.scales[shear]);
        for i in 0..L {
            let (strain, size, viscosity) = (s.strain[i], s.size[i], s.viscosity[i]);
            // Plain arithmetic matches the general rules in this range.
            odd |= (strain.abs() < 1e-140) & (size != 0.) & (strain != 0.);
            odd |= (size < 1e-140) & (size != 0.);
            odd |= !((size < 1e140) & (viscosity > 1e-140) & (viscosity < 1e140));
            let stress = viscosity * strain;
            self.force[i] += s.area[i] * stress;
            self.bound[i] += viscosity * s.bound[i];
            squares[i] += s.volume[i] * (stress * strain);
            scales[i] += s.volume[i] * (viscosity * (size * size));
        }
        self.plain &= !odd;
    }
}

/// Everything a thread needs to work on a row of faces.
struct Rows<'a> {
    stress: &'a Workspace,
    layers: &'a [Layers; 3],
    state: &'a State,
    axis: Axis,
}

impl Rows<'_> {
    /// End of the faces from `x` on, up to `stop`, whose strains all have the
    /// same sizes and viscosity along x, or all do not, and whether they have.
    fn alike(&self, x: usize, stop: usize) -> (usize, bool) {
        if self.stress.eddy.is_some() {
            return (stop, false);
        }
        let Some(stretch) = &self.state.stretch else {
            return (stop, true);
        };
        let widths = stretch.widths(0);
        // The faces two layers away have the last masses that matter.
        let equal = |x: usize| {
            let around = &widths[x.saturating_sub(2)..(x + 2).min(widths.len())];
            around.iter().all(|w| *w == 1.)
        };
        let same = equal(x);
        let end = (x + 1..stop).find(|&x| equal(x) != same);
        (end.unwrap_or(stop), same)
    }

    /// Values of the voxels along a row from `q` on. Unused lanes repeat the
    /// last one.
    fn row<const L: usize>(&self, values: &[f64], q: [usize; 3], count: usize) -> [f64; L] {
        let first = self.state.geometry().cell_unchecked(q);
        let row = &values[first..first + count];
        let mut out = [row[count - 1]; L];
        out[..count].copy_from_slice(row);
        out
    }

    /// Collect the strains of up to `L` faces with layers and eddies of any
    /// size.
    fn collect<const L: usize>(&self, p: [usize; 3], count: usize) -> Collected<L> {
        let state = self.state;
        let grid = state.geometry();
        let counts = grid.counts();
        let d = self.axis.index();
        let h = grid.spacing();
        let lattice = grid.cell_volume();
        let fraction = state.liquid_fraction()[grid.cell_unchecked(p)];
        let mu = state.materials.viscosity(fraction);
        let eddies = self.stress.eddy.as_ref();
        let speeds = |axis: usize, q: [usize; 3]| {
            let first = grid.face_unchecked(Axis::ALL[axis], q);
            let mut out = [0.; L];
            out[..count].copy_from_slice(&state.velocity[axis][first..first + count]);
            out
        };
        let mut out = Collected::new();
        let [b, c] = [(d + 1) % 3, (d + 2) % 3];
        let own_width = &self.layers[d].width;
        let [wb, wc] = [b, c].map(|a| sizes::<L>(&self.layers[a].width, a, p[a]));
        let side = lanes::<L>(|i| wb[i] * wc[i]);
        let middle = speeds(d, p);
        for step in [0, 1] {
            // The voxel below or above the face.
            let mut cell = p;
            cell[d] = p[d] + step - 1;
            let mut far = p;
            far[d] = p[d] + 2 * step - 1;
            let far_end = far[d] == 0 || far[d] == counts[d];
            let far = speeds(d, far);
            let across = sizes::<L>(&self.layers[d].across, d, cell[d]);
            let width = sizes::<L>(own_width, d, cell[d]);
            // These are resistances. Stretching above the face pulls it on.
            let sign = if step == 1 { 1. } else { -1. };
            let area = -sign * lattice * 2. / h[d];
            // A sample on a closed end is at rest. It leaves its share.
            let share = if far_end { 2. } else { 1. };
            out.add(
                0,
                &Strained {
                    strain: lanes(|i| sign * across[i] * (far[i] - middle[i])),
                    size: lanes(|i| across[i] * (far[i].abs() + middle[i].abs())),
                    viscosity: eddies.map_or([mu; L], |e| self.row(&e.effective, cell, count)),
                    area: lanes(|i| area * side[i]),
                    volume: lanes(|i| share * (side[i] * width[i])),
                    bound: &sizes(&self.layers[d].normal[step], d, p[d]),
                },
            );
        }
        let gap = sizes::<L>(&self.layers[d].gap, d, p[d]);
        let between = sizes::<L>(&self.layers[d].between, d, p[d]);
        let own = sizes::<L>(&self.layers[d].own, d, p[d]);
        for (o, thick) in [(b, &wc), (c, &wb)] {
            for step in [0, 1] {
                let edge = p[o] + step;
                // A strain on the surface of the domain is not a bulk strain.
                if o != 0 && (edge == 0 || edge == counts[o]) {
                    continue;
                }
                let layers = &self.layers[o];
                let mut beside = p;
                beside[o] = (p[o] + 2 * step).wrapping_sub(1);
                let beside = speeds(d, beside);
                // The speeds along the other axis on both sides of the edge.
                let mut at = p;
                at[o] = edge;
                let mut before = at;
                before[d] -= 1;
                let [low, high] = [before, at].map(|q| speeds(o, q));
                let apart = sizes::<L>(&layers.between, o, edge);
                let edge_gap = sizes::<L>(&layers.gap, o, edge);
                let alone = sizes::<L>(&layers.alone[step], o, p[o]);
                let edges = sizes::<L>(&layers.edge[step], o, p[o]);
                // The harmonic mean of the four voxels around the edge.
                let viscosity = eddies.map_or([mu; L], |e| {
                    let [mut q, mut r] = [before, at];
                    q[o] -= 1;
                    r[o] -= 1;
                    let [s, t, u, v] =
                        [before, at, q, r].map(|q| self.row::<L>(&e.inverse, q, count));
                    lanes(|i| 4. / ((s[i] + t[i]) + (u[i] + v[i])))
                });
                let sign = if step == 1 { 1. } else { -1. };
                let area = -sign * lattice / h[o];
                out.add(
                    1,
                    &Strained {
                        strain: lanes(|i| {
                            sign * apart[i] * (beside[i] - middle[i])
                                + between[i] * (high[i] - low[i])
                        }),
                        size: lanes(|i| {
                            apart[i] * (beside[i].abs() + middle[i].abs())
                                + between[i] * (high[i].abs() + low[i].abs())
                        }),
                        viscosity,
                        area: lanes(|i| area * (gap[i] * thick[i])),
                        volume: lanes(|i| gap[i] * thick[i] * edge_gap[i]),
                        bound: &lanes(|i| alone[i] + own[i] * edges[i]),
                    },
                );
            }
        }
        // Covers the rounding of the bounds with a wide margin.
        let per_density = (1. + 256. * f64::EPSILON) / state.materials.density(fraction);
        for bound in &mut out.bound {
            *bound *= per_density;
            out.plain &= (0. ..f64::MAX).contains(bound);
        }
        out
    }

    /// Collect a regular run near wider layers or with eddies.
    fn run_wide(
        &self,
        p: [usize; 3],
        force: &mut [f64],
        bound: &mut [f64],
        part: &mut Part,
    ) -> Result<(), Error> {
        let pieces = force.chunks_mut(WIDE).zip(bound.chunks_mut(WIDE));
        for (k, (force, bound)) in pieces.enumerate() {
            let mut q = p;
            q[0] += k * WIDE;
            let count = force.len();
            let found = self.collect::<WIDE>(q, count);
            if found.plain {
                force.copy_from_slice(&found.force[..count]);
                bound.copy_from_slice(&found.bound[..count]);
                let [squares, scales] = [&found.squares, &found.scales].map(|s| [&s[0][..], &s[1]]);
                self.finish(1., force, squares, scales, part)?;
                continue;
            }
            for (i, (force, bound)) in force.iter_mut().zip(bound).enumerate() {
                let mut q = q;
                q[0] += i;
                let [force, bound] = [force, bound].map(std::slice::from_mut);
                if self.stress.eddy.is_some() {
                    let shared = Shared::new(self.state, self.axis, q)?;
                    if shared.shear_weight != 0. {
                        bound[0] = self.careful(&shared, q, force, part)?;
                    }
                } else {
                    self.run(q, force, bound, part)?;
                }
            }
        }
        Ok(())
    }

    /// Collect a regular run that starts at face `p`.
    fn run(
        &self,
        p: [usize; 3],
        force: &mut [f64],
        bound: &mut [f64],
        part: &mut Part,
    ) -> Result<(), Error> {
        let shared = Shared::new(self.state, self.axis, p)?;
        if shared.shear_weight == 0. {
            return Ok(());
        }
        bound.fill(shared.bound);
        if force.len() == 1 {
            // Every wider layer is a run of its own.
            return self.piece::<1>(&shared, p, force, part);
        }
        for (k, force) in force.chunks_mut(LANES).enumerate() {
            let mut q = p;
            q[0] += k * LANES;
            self.piece::<LANES>(&shared, q, force, part)?;
        }
        Ok(())
    }

    /// Collect up to `L` faces of a run.
    fn piece<const L: usize>(
        &self,
        shared: &Shared,
        p: [usize; 3],
        force: &mut [f64],
        part: &mut Part,
    ) -> Result<(), Error> {
        let grid = self.state.geometry();
        let count = force.len();
        let base = [0, 1, 2].map(|a| grid.face_unchecked(Axis::ALL[a], p) as isize);
        let load = |(a, offset, _): (usize, isize, f64)| {
            let first = (base[a] + offset) as usize;
            let mut out = [0.; L];
            out[..count].copy_from_slice(&self.state.velocity[a][first..first + count]);
            out
        };
        let mut sum = [0.; L];
        let mut squares = [[0.; L]; 2];
        let mut scales = [[0.; L]; 2];
        let mut plain = true;
        for link in &shared.normal {
            let u = link.terms.map(load);
            let (s, t) = (&mut squares[0], &mut scales[0]);
            plain &= collect(link, u.each_ref(), count, &mut sum, s, t);
        }
        for link in shared.shear.iter().flatten() {
            let u = link.terms.map(load);
            let (s, t) = (&mut squares[1], &mut scales[1]);
            plain &= collect(link, u.each_ref(), count, &mut sum, s, t);
        }
        if !plain {
            return self.careful(shared, p, force, part).map(|_| ());
        }
        force.copy_from_slice(&sum[..count]);
        let fraction = self.state.liquid_fraction()[grid.cell_unchecked(p)];
        self.finish(
            self.state.materials.viscosity(fraction),
            force,
            [&squares[0], &squares[1]],
            [&scales[0], &scales[1]],
            part,
        )
    }

    /// Check the forces of a piece and add its loss. The squares of the strains
    /// still lack the factor `viscosity`.
    fn finish(
        &self,
        viscosity: f64,
        force: &[f64],
        squares: [&[f64]; 2],
        scales: [&[f64]; 2],
        part: &mut Part,
    ) -> Result<(), Error> {
        let count = force.len();
        for f in force {
            viscous_value(*f)?;
        }
        let shear = viscosity * self.state.geometry().cell_volume();
        // Each sample of a strain owns an equal share of its loss.
        let shares = [0.5 * (2. * shear), 0.25 * shear];
        for ((share, squares), scales) in shares.into_iter().zip(squares).zip(scales) {
            let loss: f64 = squares[..count].iter().sum();
            let scale: f64 = scales[..count].iter().sum();
            part.dissipation = checked(part.dissipation + share * loss)?;
            // Covers the rounding of about 2 * L operations.
            let scale = share * scale * (1. + 512. * f64::EPSILON);
            part.work_scale = upper(part.work_scale + scale)?;
        }
        Ok(())
    }

    /// The same sums through the general response, which also accepts numbers
    /// close to the smallest and largest ones. Returns the bound of the last
    /// face.
    #[cold]
    fn careful(
        &self,
        shared: &Shared,
        p: [usize; 3],
        force: &mut [f64],
        part: &mut Part,
    ) -> Result<f64, Error> {
        let d = self.axis.index();
        let mut bound = 0.;
        for (i, force) in force.iter_mut().enumerate() {
            bound = 0.;
            let mut q = p;
            q[0] += i;
            let mut below = q;
            below[d] -= 1;
            *force = 0.;
            for (cell, link) in [below, q].into_iter().zip(&shared.normal) {
                let region = Region::Whole;
                let (dofs, weight) = self.stress.normal_strain(self.state, region, cell, d)?;
                let limit = self.add(&dofs, weight, link, force, part)?;
                bound = upper(bound + limit)?;
            }
            let mut slot = 0;
            for (a, b) in PAIRS {
                if d != a && d != b {
                    continue;
                }
                for step in 0..2 {
                    let mut edge = q;
                    edge[if d == a { b } else { a }] += step;
                    let link = &shared.shear[slot];
                    slot += 1;
                    if let Some(link) = link
                        && let Strain::Ready(_, response) = self.stress.shear_strain(
                            self.state,
                            Region::Whole,
                            None,
                            (a, b),
                            edge,
                        )?
                    {
                        part.add(&response, 0.25)?;
                        *force = viscous_value(*force + response.force[link.own])?;
                        bound = upper(bound + response.bound[link.own])?;
                    }
                }
            }
        }
        Ok(bound)
    }

    fn add(
        &self,
        dofs: &[Dof; 2],
        weight: f64,
        link: &Link<2>,
        force: &mut f64,
        part: &mut Part,
    ) -> Result<f64, Error> {
        let response = Response::<2>::new::<false>(self.state, dofs, weight, 0.)?;
        part.add(&response, 0.5 * link.shares)?;
        *force = viscous_value(*force + response.force[link.own])?;
        Ok(response.bound[link.own])
    }
}

impl Part {
    fn add<const N: usize>(&mut self, response: &Response<N>, share: f64) -> Result<(), Error> {
        self.dissipation = checked(self.dissipation + share * response.dissipation)?;
        self.work_scale = upper(self.work_scale + share * response.work_scale)?;
        self.roundoff.absorb(response.roundoff)
    }
}

/// Whether the rows of a face index belong to the general assembly, by run.
struct General {
    irregular: Irregular,
    counts: [usize; 3],
}

impl General {
    fn faces(&self, a: usize, j: usize, k: usize, out: &mut Vec<Run>) {
        out.clear();
        let mut dims = self.counts;
        dims[a] += 1;
        if j < dims[1] && k < dims[2] {
            self.irregular.faces(Axis::ALL[a], j, k, out);
        }
    }

    /// Call `visit` for each position in a row of strains that touches a
    /// general face. `rows` holds the row of each sample as its axis, row
    /// and offset along x. The bits tell which samples are general.
    fn strains<const N: usize>(
        &self,
        rows: [(usize, [usize; 2], isize); N],
        len: usize,
        mut visit: impl FnMut(usize, u8) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut runs: [Vec<Run>; N] = std::array::from_fn(|_| Vec::new());
        let mut all = Vec::new();
        for ((a, [j, k], offset), runs) in rows.into_iter().zip(&mut runs) {
            self.faces(a, j, k, runs);
            // Sample x - offset belongs to the strain at x.
            for run in runs.iter_mut() {
                let shift = |x: usize| x.saturating_add_signed(offset).min(len);
                *run = (shift(run.0), shift(run.1));
            }
            all.extend_from_slice(runs);
        }
        merge(&mut all);
        let mut next = [0; N];
        for (first, end) in all {
            for x in first..end.min(len) {
                let mut bits = 0;
                for (i, (runs, next)) in runs.iter().zip(&mut next).enumerate() {
                    while *next < runs.len() && runs[*next].1 <= x {
                        *next += 1;
                    }
                    if runs.get(*next).is_some_and(|run| run.0 <= x) {
                        bits |= 1 << i;
                    }
                }
                if bits != 0 {
                    visit(x, bits)?;
                }
            }
        }
        Ok(())
    }
}

/// A strain position with the bits of its general samples.
type Found = (usize, u8);

fn push(list: &mut Vec<Found>, item: Found) -> Result<(), Error> {
    if list.len() == list.capacity() {
        let more = list.len().max(1024);
        list.try_reserve(more)
            .map_err(|_| Error::AllocationFailed)?;
    }
    list.push(item);
    Ok(())
}

fn append(list: &mut Vec<Found>, more: Vec<Found>) -> Result<(), Error> {
    list.try_reserve(more.len())
        .map_err(|_| Error::AllocationFailed)?;
    list.extend(more);
    Ok(())
}

impl Workspace {
    /// The bulk strains around moving bodies. Gives the same forces and
    /// bounds as the general assembly. Sums over all strains, such as the
    /// loss, can differ from it by their rounding.
    pub(super) fn assemble_around_walls(
        &mut self,
        state: &State,
        near: &Marks,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let general = General {
            irregular: Irregular::new(state, cut, Some(near.cells()))?,
            counts: self.grid.counts(),
        };
        let [x, y, z] = [0, 1, 2].map(|a| Layers::new(state, a));
        let layers = [x?, y?, z?];
        for axis in Axis::ALL {
            self.collect_rows(state, axis, &general, &layers, cancelled)?;
        }
        self.add_general(state, near, &general, cancelled)
    }

    fn collect_rows(
        &mut self,
        state: &State,
        axis: Axis,
        general: &General,
        layers: &[Layers; 3],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let d = axis.index();
        let mut force = std::mem::take(&mut self.ku[d]);
        let mut bound = std::mem::take(&mut self.row_bound[d]);
        let rows = Rows {
            stress: &*self,
            layers,
            state,
            axis,
        };
        let n = self.grid.counts();
        let mut total = Part::default();
        let result = in_rows(
            self.grid.face_counts(axis),
            &mut force,
            &mut bound,
            cancelled,
            || (Part::default(), Vec::new()),
            |(part, runs), [first, j, k], force, bound| {
                force.fill(0.);
                bound.fill(0.);
                // Nothing moves on the ends across y and z.
                if d != 0 && [0, n[d]].contains(&[first, j, k][d]) {
                    return Ok(());
                }
                general.faces(d, j, k, runs);
                let end = first + force.len();
                let mut x = first;
                for &(a, b) in runs.iter().chain(&[(end, end)]) {
                    let stop = a.min(end);
                    while x < stop {
                        let (end, equal) = rows.alike(x, stop);
                        let force = &mut force[x - first..end - first];
                        let bound = &mut bound[x - first..end - first];
                        if equal {
                            rows.run([x, j, k], force, bound, part)?;
                        } else {
                            rows.run_wide([x, j, k], force, bound, part)?;
                        }
                        x = end;
                    }
                    x = x.max(b);
                }
                Ok(())
            },
            |(part, _)| {
                total.dissipation = checked(total.dissipation + part.dissipation)?;
                total.work_scale = upper(total.work_scale + part.work_scale)?;
                total.roundoff.absorb(part.roundoff)
            },
        );
        self.ku[d] = force;
        self.row_bound[d] = bound;
        result?;
        self.dissipation = checked(self.dissipation + total.dissipation)?;
        self.strain_work_scale = upper(self.strain_work_scale + total.work_scale)?;
        self.power_roundoff.absorb(total.roundoff)
    }

    fn add_general(
        &mut self,
        state: &State,
        near: &Marks,
        general: &General,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let n = self.grid.counts();
        let mut list = Vec::new();
        // Normal strains of all axes go voxel by voxel. Six bits hold the
        // samples of the three axes.
        let planes = map_costly(n[2], |k| {
            let mut list = Vec::new();
            for j in 0..n[1] {
                let row = n[0] * (j + n[1] * k);
                let samples = [
                    (0, [j, k], 0),
                    (0, [j, k], -1),
                    (1, [j, k], 0),
                    (1, [j + 1, k], 0),
                    (2, [j, k], 0),
                    (2, [j, k + 1], 0),
                ];
                general.strains(samples, n[0], |x, bits| push(&mut list, (row + x, bits)))?;
            }
            Ok::<_, Error>(list)
        });
        for plane in planes {
            append(&mut list, plane?)?;
            if list.len() >= BATCH {
                self.add_normal(state, near, &list, cancelled)?;
                list.clear();
            }
        }
        self.add_normal(state, near, &list, cancelled)?;
        for (a, b) in PAIRS {
            list.clear();
            let mut dims = n;
            dims[a] += 1;
            dims[b] += 1;
            let planes = map_costly(dims[2], |k| {
                let mut list = Vec::new();
                for j in 0..dims[1] {
                    let row = dims[0] * (j + dims[1] * k);
                    // Samples in the order of the strain. Rows below the
                    // first one wrap around and count as outside.
                    let before = |axis: usize| {
                        let shift = |i: usize, along: usize| i.wrapping_sub((axis == along).into());
                        ([shift(j, 1), shift(k, 2)], isize::from(axis == 0))
                    };
                    let [(ra, xa), (rb, xb)] = [before(b), before(a)];
                    let samples = [(a, ra, xa), (a, [j, k], 0), (b, rb, xb), (b, [j, k], 0)];
                    general
                        .strains(samples, dims[0], |x, bits| push(&mut list, (row + x, bits)))?;
                }
                Ok::<_, Error>(list)
            });
            for plane in planes {
                append(&mut list, plane?)?;
                if list.len() >= BATCH {
                    self.add_shear(state, near, (a, b), dims, &list, cancelled)?;
                    list.clear();
                }
            }
            self.add_shear(state, near, (a, b), dims, &list, cancelled)?;
        }
        Ok(())
    }

    fn add_normal(
        &mut self,
        state: &State,
        near: &Marks,
        list: &[Found],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.add_found(state, list, cancelled, |this, (cell, bits)| {
            let p = crate::voxel_material::coordinate(&this.grid, cell);
            let mut strains = [(Strain::<2>::Skipped, 0); 3];
            if state.solid_cell(p) || near.cell(p) {
                return Ok(strains);
            }
            for (d, strain) in strains.iter_mut().enumerate() {
                let bits = bits >> (2 * d) & 3;
                if bits == 0 {
                    continue;
                }
                let (dofs, weight) = this.normal_strain(state, Region::Whole, p, d)?;
                *strain = (Strain::new(state, &dofs, weight)?, bits);
            }
            Ok(strains)
        })
    }

    fn add_shear(
        &mut self,
        state: &State,
        near: &Marks,
        pair: (usize, usize),
        dims: [usize; 3],
        list: &[Found],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.add_found(state, list, cancelled, |this, (i, bits)| {
            let p = [i % dims[0], i / dims[0] % dims[1], i / (dims[0] * dims[1])];
            let strain = this.shear_strain(state, Region::Whole, Some(near), pair, p)?;
            Ok([(strain, bits)])
        })
    }

    /// Evaluate the listed strains and add them to their general samples
    /// only. The other samples collect their part on their own.
    fn add_found<const N: usize, const M: usize>(
        &mut self,
        state: &State,
        list: &[Found],
        cancelled: &mut impl FnMut() -> bool,
        find: impl Fn(&Self, Found) -> Result<[(Strain<N>, u8); M], Error> + Sync,
    ) -> Result<(), Error> {
        let mut found = Vec::new();
        found
            .try_reserve_exact(list.len().min(EVALUATED))
            .map_err(|_| Error::AllocationFailed)?;
        for list in list.chunks(EVALUATED) {
            found.resize(list.len(), [(Strain::Skipped, 0); M]);
            let this = &*self;
            update(&mut found, cancelled, |i, value| {
                *value = find(this, list[i])?;
                Ok(())
            })?;
            for (strain, bits) in found.as_flattened() {
                if let Strain::Ready(targets, response) = strain {
                    self.add_totals(state, targets, response, *bits)?;
                }
            }
            let [x, y, z] = &mut self.ku;
            let [bx, by, bz] = &mut self.row_bound;
            add_in_groups(
                found.as_flattened(),
                [(x, bx), (y, by), (z, bz)].map(|(force, bound)| Faces {
                    first: 0,
                    force,
                    bound,
                }),
            )?;
        }
        Ok(())
    }

    /// Everything but the forces on free faces.
    fn add_totals<const N: usize>(
        &mut self,
        state: &State,
        targets: &[Target; N],
        response: &Response<N>,
        bits: u8,
    ) -> Result<(), Error> {
        let share = f64::from(bits.count_ones()) / N as f64;
        let part = Response {
            dissipation: share * response.dissipation,
            work_scale: share * response.work_scale,
            ..*response
        };
        self.add_parts::<false, false, N>(state, *targets, &part, |i| bits >> i & 1 == 1)
    }
}

/// Force and bound of a range of faces across one axis.
struct Faces<'a> {
    first: usize,
    force: &'a mut [f64],
    bound: &'a mut [f64],
}

/// Axis, face, force and bound.
type Share = (usize, usize, f64, f64);

impl Faces<'_> {
    fn add(&mut self, (_, face, force, bound): Share) -> Result<(), Error> {
        let i = face - self.first;
        self.force[i] = viscous_value(self.force[i] + force)?;
        self.bound[i] = upper(self.bound[i] + bound)?;
        Ok(())
    }

    /// Take the faces below `end` off the front.
    #[cfg(feature = "parallel")]
    fn split_to(&mut self, end: usize) -> Self {
        let count = end.saturating_sub(self.first).min(self.force.len());
        let (force, rest) = std::mem::take(&mut self.force).split_at_mut(count);
        self.force = rest;
        let (bound, rest) = std::mem::take(&mut self.bound).split_at_mut(count);
        self.bound = rest;
        let first = self.first;
        self.first += count;
        Self {
            first,
            force,
            bound,
        }
    }
}

/// Shares of free faces in the order of the strains.
fn shares<const N: usize>(found: &[(Strain<N>, u8)]) -> impl Iterator<Item = Share> {
    found.iter().flat_map(|(strain, bits)| {
        let ready = match strain {
            Strain::Ready(targets, response) if !response.empty => Some((targets, response)),
            _ => None,
        };
        ready.into_iter().flat_map(move |(targets, response)| {
            let chosen = move |i: &usize| bits >> i & 1 == 1 && !targets[*i].fixed;
            (0..N).filter(chosen).map(move |i| {
                let Target { axis, index, .. } = targets[i];
                (axis.into(), index, response.force[i], response.bound[i])
            })
        })
    })
}

/// Add the forces of the strains. Each face receives its shares in the order
/// of the strains, so the rounded sums match a serial loop. Every group of
/// strains owns the faces that no earlier group reaches. It keeps its shares
/// of the others, which follow once all groups are done.
fn add_in_groups<const N: usize>(
    found: &[(Strain<N>, u8)],
    mut faces: [Faces<'_>; 3],
) -> Result<(), Error> {
    #[cfg(feature = "parallel")]
    if found.len() >= 4 * GROUP && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        let size = found
            .len()
            .div_ceil(rayon::current_num_threads())
            .max(GROUP);
        let ends = found
            .par_chunks(size)
            .map(|found| {
                shares(found).fold([0; 3], |mut ends, (axis, face, ..)| {
                    ends[axis] = ends[axis].max(face + 1);
                    ends
                })
            })
            .collect::<Vec<_>>();
        let mut rest = faces.each_mut().map(|f| Faces {
            first: 0,
            force: &mut *f.force,
            bound: &mut *f.bound,
        });
        let own = ends
            .iter()
            .map(|ends| {
                let [x, y, z] = &mut rest;
                [
                    x.split_to(ends[0]),
                    y.split_to(ends[1]),
                    z.split_to(ends[2]),
                ]
            })
            .collect::<Vec<_>>();
        let late = own
            .into_par_iter()
            .zip(found.par_chunks(size))
            .map(|(mut own, found)| {
                let mut late = Vec::new();
                for share in shares(found) {
                    let own = &mut own[share.0];
                    if share.1 >= own.first {
                        own.add(share)?;
                    } else {
                        late.push(share);
                    }
                }
                Ok(late)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        for share in late.into_iter().flatten() {
            faces[share.0].add(share)?;
        }
        return Ok(());
    }
    for share in shares(found) {
        faces[share.0].add(share)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "parallel"))]
mod tests {
    use super::*;

    #[test]
    fn forces_have_the_same_bits_on_any_number_of_threads() {
        const FACES: usize = 4000;
        let mut seed = 7_u64;
        let mut random = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        // Strains advance through the faces and also reach far back.
        let found = (0..20_000)
            .map(|i| {
                let targets = std::array::from_fn(|_| Target {
                    axis: random(3) as u8,
                    fixed: random(9) == 0,
                    index: (i * FACES / 20_000).saturating_sub(if random(50) == 0 {
                        random(FACES)
                    } else {
                        random(60)
                    }),
                });
                let response = Response {
                    empty: random(11) == 0,
                    strain: 0.,
                    dissipation: 0.,
                    work_scale: 0.,
                    trace_work: 0.,
                    force: std::array::from_fn(|_| (random(2000) as f64 - 999.5) / 7.),
                    bound: std::array::from_fn(|_| random(1000) as f64 / 3.),
                    roundoff: WorkRoundoff::default(),
                };
                (Strain::<4>::Ready(targets, response), random(16) as u8)
            })
            .collect::<Vec<_>>();
        let run = |threads| {
            let mut fields = Box::new([[0.; FACES]; 6]);
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
            pool.unwrap().install(|| {
                let [x, y, z, bx, by, bz] = fields.each_mut();
                let faces = [(x, bx), (y, by), (z, bz)].map(|(force, bound)| Faces {
                    first: 0,
                    force,
                    bound,
                });
                add_in_groups(&found, faces).unwrap();
            });
            fields
                .as_flattened()
                .iter()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        };
        let one = run(1);
        for threads in [2, 4, 7] {
            assert!(run(threads) == one, "{threads} threads");
        }
    }
}
