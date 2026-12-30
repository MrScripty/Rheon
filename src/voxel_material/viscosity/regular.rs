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

/// One strain of faces whose layers along x differ. See [Link].
struct WideLink<const N: usize, const L: usize> {
    offsets: [(usize, isize); N],
    coefficients: [[f64; L]; N],
    pull: [f64; L],
    /// Share of the loss times the volume of the strain.
    share: [f64; L],
}

/// The coefficients of [Shared] for faces whose layers along x differ.
struct Wide<const L: usize> {
    normal: [WideLink<2, L>; 2],
    shear: [Option<WideLink<4, L>>; 4],
    bound: [f64; L],
}

#[inline(always)]
fn lanes<const L: usize>(value: impl Fn(usize) -> f64) -> [f64; L] {
    std::array::from_fn(value)
}

/// Whether all values are normal and positive. The general rules accept these.
#[inline(always)]
fn sound<const L: usize>(values: &[f64; L]) -> bool {
    let mut sound = true;
    for &x in values {
        sound &= (f64::MIN_POSITIVE..f64::MAX).contains(&x);
    }
    sound
}

/// Add the shares of one strain to a piece of a row, as [collect] does.
#[inline(always)]
fn collect_wide<const N: usize, const L: usize>(
    link: &WideLink<N, L>,
    speeds: [&[f64; L]; N],
    force: &mut [f64; L],
    squares: &mut [f64; L],
    scales: &mut [f64; L],
) -> bool {
    let mut odd = false;
    for i in 0..L {
        let mut strain = 0.;
        let mut size = 0.;
        for (u, c) in speeds.iter().zip(&link.coefficients) {
            let term = c[i] * u[i];
            strain += term;
            size += term.abs();
            odd |= (term.abs() < 1e-280) & (u[i] != 0.);
        }
        odd |= ((strain.abs() < 1e-140) & (strain != 0.)) | (size >= 1e140) | size.is_nan();
        force[i] += link.pull[i] * strain;
        squares[i] += link.share[i] * (strain * strain);
        scales[i] += link.share[i] * (size * size);
    }
    !odd
}

/// Sizes of the layers around a piece of a row along one axis, by lane.
#[derive(Clone, Copy)]
struct Layer<'a, const L: usize> {
    /// Factors on the width of a layer and on the gap at its lower face.
    width: &'a [f64; L],
    gap: &'a [f64; L],
    /// One over the width and over the gap in m.
    across: &'a [f64; L],
    between: &'a [f64; L],
    /// One over the roots of the two factors.
    width_root: &'a [f64; L],
    gap_root: &'a [f64; L],
}

impl<'a, const L: usize> Layer<'a, L> {
    fn new([width, gap, across, between, width_root, gap_root]: [&'a [f64; L]; 6]) -> Self {
        Self {
            width,
            gap,
            across,
            between,
            width_root,
            gap_root,
        }
    }
}

/// The same for all layers of an axis. Equal voxels surround the grid. They
/// fill the lanes that a row does not use.
struct Layers([Vec<f64>; 6]);

impl Layers {
    fn new(state: &State, a: usize) -> Result<Self, Error> {
        let grid = state.geometry();
        let (n, h) = (grid.counts()[a], grid.spacing()[a]);
        let stretch = state.stretch.as_deref();
        let table = |sizes: fn(&Stretch, usize) -> &[f64], value: &dyn Fn(f64) -> f64| {
            let mut out = crate::voxel_material::allocate(n + WIDE + 2)?;
            out.fill(value(1.));
            if let Some(stretch) = stretch {
                for (out, &size) in out[1..].iter_mut().zip(sizes(stretch, a)) {
                    *out = value(size);
                }
            }
            Ok::<_, Error>(out)
        };
        let [width, gap] = [Stretch::widths, Stretch::gaps];
        let inverse = |x: f64| 1. / h / x;
        let root = |x: f64| 1. / x.sqrt();
        Ok(Self([
            table(width, &|x| x)?,
            table(gap, &|x| x)?,
            table(width, &inverse)?,
            table(gap, &inverse)?,
            table(width, &root)?,
            table(gap, &root)?,
        ]))
    }

    /// The layer before `i`, layer `i` and the one after it, for each lane
    /// from there on.
    fn along<const L: usize>(&self, i: usize) -> Option<[Layer<'_, L>; 3]> {
        let mut tables = [[&[0.; L]; 6]; 3];
        for (i, layer) in (i..).zip(&mut tables) {
            for (values, table) in layer.iter_mut().zip(&self.0) {
                *values = table.get(i..)?.first_chunk()?;
            }
        }
        Some(tables.map(Layer::new))
    }

    /// The same three layers for lanes that all lie in layer `i`.
    fn beside<const L: usize>(&self, i: usize) -> [[[f64; L]; 6]; 3] {
        [i, i + 1, i + 2].map(|i| self.0.each_ref().map(|table| [table[i]; L]))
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

    /// The coefficients of up to `L` faces with layers and eddies of any size.
    /// Without eddies the strains agree in every bit with [Shared]. None if a
    /// value needs its checks. `beside` has the layers around the row across
    /// y and z.
    ///
    /// Both kinds of samples of a shear strain weigh a product of sizes along
    /// the three axes, so the roots of their masses are products as well.
    fn wide<const L: usize>(
        &self,
        p: [usize; 3],
        count: usize,
        beside: [[Layer<L>; 3]; 2],
    ) -> Option<Wide<L>> {
        let state = self.state;
        let grid = state.geometry();
        let counts = grid.counts();
        let d = self.axis.index();
        let h = grid.spacing();
        let stride = |a: usize, along: usize| -> isize {
            let [nx, ny, _] = grid.face_counts(Axis::ALL[a]);
            [1, nx, nx * ny][along] as isize
        };
        let fraction = state.liquid_fraction()[grid.cell_unchecked(p)];
        let mu = state.materials.viscosity(fraction);
        let lattice = grid.cell_volume();
        let eddies = self.stress.eddy.as_ref();
        let unit = state.materials.density(fraction) * lattice;
        // Covers the rounding of the bounds with a wide margin.
        let per_mass = (1. + 256. * f64::EPSILON) / unit;
        let mut good = sound(&[mu, mu * lattice, 2. * (mu * lattice), unit, per_mass]) && sound(&h);
        let [y, z] = beside;
        let layers = [self.layers[0].along(p[0])?, y, z];

        let mut bound = [0.; L];
        let mut normal = |own: usize| {
            let first = if own == 1 { -stride(d, d) } else { 0 };
            let mut cell = p;
            cell[d] -= own;
            let [b, c] = [(d + 1) % 3, (d + 2) % 3].map(|a| &layers[a][1]);
            let [low, high] = [&layers[d][1 - own], &layers[d][2 - own]];
            let volume = {
                let [x, y, z] =
                    [0, 1, 2].map(|a| &layers[a][if a == d { 1 - own } else { 1 }].width);
                lanes::<L>(|i| x[i] * y[i] * z[i])
            };
            let a = low.across;
            let viscosity = eddies.map_or([mu; L], |e| self.row(&e.effective, cell, count));
            let weight = lanes::<L>(|i| 2. * (viscosity[i] * lattice) * volume[i]);
            let pull = lanes::<L>(|i| weight[i] * a[i]);
            let fixed = [own == 1 && p[d] == 1, own == 0 && p[d] + 1 == counts[d]];
            // A fixed sample has no speed of its own to limit.
            let [below, above] = fixed.map(|fixed| if fixed { 0. } else { 1. });
            let mine = if own == 0 {
                &low.gap_root
            } else {
                &high.gap_root
            };
            let limits = lanes::<L>(|i| {
                let roots = below * low.gap_root[i] + above * high.gap_root[i];
                pull[i] * a[i] * mine[i] * roots * per_mass / (b.width[i] * c.width[i])
            });
            good &= sound(&volume) & sound(&a) & sound(&weight) & sound(&pull) & sound(&limits);
            bound = lanes(|i| bound[i] + limits[i]);
            let shares = if fixed == [false; 2] { 1. } else { 2. };
            WideLink {
                offsets: [(d, first), (d, first + stride(d, d))],
                coefficients: [a.map(|a| -a), *a],
                pull: if own == 0 { pull.map(|x| -x) } else { pull },
                share: if eddies.is_some() {
                    let per = 1. / mu;
                    lanes(|i| shares * volume[i] * (viscosity[i] * per))
                } else {
                    volume.map(|v| shares * v)
                },
            }
        };
        let normal = [normal(1), normal(0)];
        let mut shear = [const { None }; 4];
        let mut slot = 0;
        for (a, b) in PAIRS {
            if d != a && d != b {
                continue;
            }
            let other = if d == a { b } else { a };
            for upper_edge in [false, true] {
                let step = usize::from(upper_edge);
                let edge = p[other] + step;
                slot += 1;
                if other != 0 && (edge == 0 || edge == counts[other]) {
                    continue;
                }
                let mut at = p;
                at[other] = edge;
                // The layers below and above the edge.
                let around = |a: usize| {
                    let o = if a == other { step } else { 0 };
                    [&layers[a][o], &layers[a][o + 1]]
                };
                let ([la, ha], [lb, hb]) = (around(a), around(b));
                let wc = &layers[3 - a - b][1].width;
                let volume = lanes::<L>(|i| ha.gap[i] * hb.gap[i] * wc[i]);
                let [ca, cb] = [hb.between, ha.between];
                // The harmonic mean of the four voxels around the edge.
                let viscosity = eddies.map_or([mu; L], |e| {
                    let [mut below_a, mut below_b, mut both] = [at; 3];
                    below_a[b] -= 1;
                    below_b[a] -= 1;
                    both[a] -= 1;
                    both[b] -= 1;
                    let around =
                        [at, below_b, below_a, both].map(|q| self.row::<L>(&e.inverse, q, count));
                    lanes(|i| 4. / (around[0][i] + around[1][i] + around[2][i] + around[3][i]))
                });
                let weight = lanes::<L>(|i| viscosity[i] * lattice * volume[i]);
                let own = 2 * usize::from(d == b) + usize::from(!upper_edge);
                let mine = if d == a { &ca } else { &cb };
                let pull = lanes::<L>(|i| weight[i] * mine[i]);
                // Roots of the masses of this face and of both kinds of samples.
                let (gap, width) = if d == a {
                    (&ha.gap_root, if upper_edge { lb } else { hb })
                } else {
                    (&hb.gap_root, if upper_edge { la } else { ha })
                };
                let limits = lanes::<L>(|i| {
                    let along_a = ca[i] * ha.gap_root[i] * (lb.width_root[i] + hb.width_root[i]);
                    let along_b = cb[i] * hb.gap_root[i] * (la.width_root[i] + ha.width_root[i]);
                    let own = gap[i] * width.width_root[i];
                    pull[i] * own * (along_a + along_b) * per_mass / wc[i]
                });
                good &= sound(&volume) & sound(&ca) & sound(&cb) & sound(&weight);
                good &= sound(&pull) & sound(&limits);
                bound = lanes(|i| bound[i] + limits[i]);
                let step = |axis: usize| {
                    if upper_edge { stride(axis, other) } else { 0 }
                };
                shear[slot - 1] = Some(WideLink {
                    offsets: [
                        (a, step(a) - stride(a, b)),
                        (a, step(a)),
                        (b, step(b) - stride(b, a)),
                        (b, step(b)),
                    ],
                    coefficients: [ca.map(|c| -c), *ca, cb.map(|c| -c), *cb],
                    pull: if own.is_multiple_of(2) {
                        pull.map(|x| -x)
                    } else {
                        pull
                    },
                    share: if eddies.is_some() {
                        let per = 1. / mu;
                        lanes(|i| volume[i] * (viscosity[i] * per))
                    } else {
                        volume
                    },
                });
            }
        }
        (good && sound(&bound)).then_some(Wide {
            normal,
            shear,
            bound,
        })
    }

    /// Collect a regular run near wider layers or with eddies.
    fn run_wide(
        &self,
        p: [usize; 3],
        force: &mut [f64],
        bound: &mut [f64],
        part: &mut Part,
    ) -> Result<(), Error> {
        let beside = [1, 2].map(|a| self.layers[a].beside(p[a]));
        let beside = beside
            .each_ref()
            .map(|axis| axis.each_ref().map(|layer| Layer::new(layer.each_ref())));
        let pieces = force.chunks_mut(WIDE).zip(bound.chunks_mut(WIDE));
        for (k, (force, bound)) in pieces.enumerate() {
            let mut q = p;
            q[0] += k * WIDE;
            let wide = self.wide::<WIDE>(q, force.len(), beside);
            if let Some(wide) = wide
                && self.wide_piece(&wide, q, force, part)?
            {
                bound.copy_from_slice(&wide.bound[..force.len()]);
                #[cfg(test)]
                for i in 0..if self.stress.eddy.is_some() {
                    0
                } else {
                    force.len()
                } {
                    let ([mut one], [mut limit]) = ([0.], [0.]);
                    let [f, b] = [&mut one, &mut limit].map(std::slice::from_mut);
                    self.run([q[0] + i, q[1], q[2]], f, b, &mut Part::default())?;
                    assert_eq!(force[i].to_bits(), one.to_bits(), "face {q:?} + {i}");
                    let ratio = bound[i] / limit;
                    assert!(
                        (1. ..1. + 1e-12).contains(&ratio),
                        "face {q:?} + {i}: {ratio}"
                    );
                }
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

    /// Collect up to `L` faces near wider layers. Returns false without a
    /// result if a value leaves the range of [collect].
    fn wide_piece<const L: usize>(
        &self,
        wide: &Wide<L>,
        p: [usize; 3],
        force: &mut [f64],
        part: &mut Part,
    ) -> Result<bool, Error> {
        let grid = self.state.geometry();
        let count = force.len();
        let base = [0, 1, 2].map(|a| grid.face_unchecked(Axis::ALL[a], p) as isize);
        let load = |(a, offset): (usize, isize)| {
            let first = (base[a] + offset) as usize;
            let mut out = [0.; L];
            out[..count].copy_from_slice(&self.state.velocity[a][first..first + count]);
            out
        };
        let mut sum = [0.; L];
        let mut squares = [[0.; L]; 2];
        let mut scales = [[0.; L]; 2];
        let mut plain = true;
        for link in &wide.normal {
            let u = link.offsets.map(load);
            let (s, t) = (&mut squares[0], &mut scales[0]);
            plain &= collect_wide(link, u.each_ref(), &mut sum, s, t);
        }
        for link in wide.shear.iter().flatten() {
            let u = link.offsets.map(load);
            let (s, t) = (&mut squares[1], &mut scales[1]);
            plain &= collect_wide(link, u.each_ref(), &mut sum, s, t);
        }
        if !plain {
            return Ok(false);
        }
        force.copy_from_slice(&sum[..count]);
        self.finish(
            p,
            force,
            [&squares[0], &squares[1]],
            [&scales[0], &scales[1]],
            part,
        )?;
        Ok(true)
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
        self.finish(
            p,
            force,
            [&squares[0], &squares[1]],
            [&scales[0], &scales[1]],
            part,
        )
    }

    /// Check the forces of a piece at `p` and add its loss.
    fn finish(
        &self,
        p: [usize; 3],
        force: &[f64],
        squares: [&[f64]; 2],
        scales: [&[f64]; 2],
        part: &mut Part,
    ) -> Result<(), Error> {
        let count = force.len();
        for f in force {
            viscous_value(*f)?;
        }
        let grid = self.state.geometry();
        let fraction = self.state.liquid_fraction()[grid.cell_unchecked(p)];
        let shear = self.state.materials.viscosity(fraction) * grid.cell_volume();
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
