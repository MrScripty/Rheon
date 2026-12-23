# Pressure from inlet acceleration and near-wall forcing

The open bracket has a pressure response that we can check independently.
At 128³, the X force applied through momentum for a unit inlet acceleration
is **0.0755% to 0.0773% high**. The linear surface estimate is **0.0082%
to 0.0100% high**. These percentages cover only the direct inlet term.
During the constant-speed hold, this term vanishes. The fluid keeps
moving and exerting a load.

In the [26-step runs](voxel-pressure-balance.md), mean drag from 6 to
12 ms rises from **68.455 mN at 128³ to 73.308 mN at 256³**. The 7.09%
change measures sensitivity to the grid. The [3D transient comparison](voxel-bracket-fitted.md)
puts these forces 7.75% and 1.21% below a separate numerical estimate.
The physical drag still requires experimental validation.

The [square-cylinder comparison](voxel-prism-drag.md) includes the
evolving viscous force and pressure in a separate aligned geometry.
It measures both during the ramp and hold against a fitted unsteady
solution.

## Fixed geometry and two force measurements

Use the unshifted [bracket mesh](../../examples/scenes/cut-bracket.obj)
in a 1 m cube. In metres, the solid spans 0.21 to 0.79 in X and Y,
with either X or Y below 0.42, and 0.28 to 0.72 in Z. The X inlet
prescribes normal velocity, the opposite outlet sets zero pressure and
the transverse boundaries allow slip. Density is 1 kg/m³. Both tests
start from rest with zero gravity and viscosity.

- [Inlet acceleration](../../examples/voxel_inlet_inertia.rs) takes one
  ordinary 1 ms step to 0.001 m/s. The ramp starts at zero. The driver
  checks zero initial momentum and transport impulse, the actual time
  step, inlet work, flux energy and the pressure reaction. An empty
  duct gives uniform acceleration, linear pressure and zero solid force.
- [Wall response](../../examples/voxel_wall_response.rs) keeps the
  inlet at rest and projects six prescribed velocity changes. Each
  slows fluid tangentially by 0.001 m/s over 1 ms in a specified volume.
  The driver clips the support against staggered control volumes and
  checks the wet mass and net impulse. These artificial inputs isolate
  the projection. They do not predict the shear a no-slip wall develops.

Both measure whole-object X force. The **applied** value follows from
the momentum change on staggered wet masses and the opening forces.
The **linear** value integrates pressure reconstructed at the surface.
The drivers also report constant cell pressure and the quadratic estimate
with its usual fallback. See [pressure balance](voxel-pressure-balance.md)
for differences between these four outputs.

## What improves with more voxels per metre?

All bracket coordinates fall on centimetre planes. Comparing N and N+100
keeps each bracket face at the same fraction of a voxel. The physical
forcing regions stay fixed. Their ends may cut different fractions of
the grid. The coarse densities were 32, 48, 50, 60, 64, 80, 96, 100, 128
and 132 voxels/m. Additional grids include 256³.

| X pressure force | Inlet closer out of 10 | Wall cases closer out of 60 | Wall cases unresolved |
|---|---:|---:|---:|
| Applied momentum reaction | 10 | 42 | 18 |
| Cell pressure | 10 | 39 | 21 |
| Linear surface | 9 | 36 | 24 |
| Quadratic surface | 10 | 36 | 24 |

No wall comparison showed a definite increase in error. For the inlet,
the linear surface result moved 0.0000347 mN farther above the reference
from 128³ to 228³. Both grids share the same unknown exact value. For
coarse and fine predictions c and f, we evaluate
`(f − c)(f + c − 2t)` at both ends of the reference interval for t.
This difference of squared errors is affine in t. Two negative signs
establish improvement throughout the interval, two positive signs
establish an increase and a crossing leaves the comparison unresolved.

| Grid | Inlet reaction (mN) | Signed error | Linear surface (mN) | Signed error |
|---|---:|---:|---:|---:|
| 96³ | 186.23526 | −0.2793 to −0.2776% | 186.29478 | −0.2475 to −0.2457% |
| 128³ | 186.89802 | +0.0755 to +0.0773% | 186.77229 | +0.0082 to +0.0100% |
| 228³ | 186.82199 | +0.0348 to +0.0366% | 186.77233 | +0.0082 to +0.0100% |
| 256³ | 186.67211 | −0.0454 to −0.0437% | 186.64689 | −0.0589 to −0.0572% |

For the six near-wall tests, the wall label denotes the normal axis.
The input acceleration has unit magnitude in the negative Y direction
at the X wall and negative X at the Y and Z walls. All distances below
are metres. The two depths D are 1/32 and 1/128.

| Normal | X extent | Y extent | Z extent |
|---|---|---|---|
| X | 0.21−D to 0.21 | 0.50 to 0.75 | 0.3125 to 0.6875 |
| Y | 0.25 to 0.75 | 0.21−D to 0.21 | 0.3125 to 0.6875 |
| Z | 0.25 to 0.75 | 0.25 to 0.375 | 0.28−D to 0.28 and 0.72 to 0.72+D |

| Normal | Depth (mm) | Reference (mN) | Applied 128³ | Linear 128³ | Applied 256³ |
|---|---:|---:|---:|---:|---:|
| X | 31.25 | 0.947115 to 0.951421 | 0.948610 | 0.949842 | 0.949315 |
| Y | 31.25 | 1.898616 to 1.902958 | **1.897309** | 1.899711 | 1.900551 |
| Z | 31.25 | 1.194179 to 1.197875 | 1.194701 | 1.195974 | 1.196313 |
| X | 7.8125 | 0.240297 to 0.242516 | 0.241280 | 0.241671 | 0.241445 |
| Y | 7.8125 | 0.478866 to 0.481098 | 0.479146 | 0.479808 | 0.479967 |
| Z | 7.8125 | 0.301328 to 0.303193 | 0.301970 | 0.302325 | 0.302374 |

The deeper Y band gives an applied pressure reaction 0.069% to 0.297%
low at 128³. The other five applied values and all six linear values
fall inside their intervals at 128³. An interval containing a prediction
leaves room for error on either side. Numbers in the tables are rounded.

## Separating the inlet in a transient computation

With fixed geometry and constant density, the pressure equation is linear
in the source at each step. Multiply the unit response by the inlet speed
increment divided by the accepted time step. The result agrees with the
independently logged inlet reaction to within 1.08 × 10⁻¹¹ N in 944
intervals from 56 earlier runs. They reach 0.1 m/s in 6 ms and hold
until 12 ms. The direct inlet impulse range is **18.675369 to
18.675697 mN·s**. It depends on the net speed change.

| First 6 ms of 26-step run (mN·s) | 128³ | 256³ |
|---|---:|---:|
| Applied inlet pressure | 18.689802 | 18.667211 |
| Applied pressure, all sources | 18.914374 | 18.938159 |
| Linear inlet pressure | 18.677229 | 18.664689 |
| Linear pressure, all sources | 18.905073 | 18.939207 |
| Viscous impulse | 0.231764 | 0.240552 |

The runs use a 7.8125 mm band with 3,072 nominal layers/m. During the
hold, mean applied pressure induced by wall traction rises from 27.941
to 31.839 mN. This term is already included in applied pressure. Reported
drag combines surface pressure and shear. The next check needs an
independent solution for the coupled unsteady flow, including no-slip
diffusion, pressure and the resulting load history.

## Independent pressure calculation

Normalize pressure by density and inlet acceleration. Let P solve
Laplace's equation in the fluid with outward fluid normal n, normal
derivative 1 on the inlet, zero pressure on the outlet and zero normal
derivative elsewhere. Set U = −∇P. Each X slice carries unit flux.
Integration by parts gives the energy E and pressure force coefficient C
for this unit cube.

```text
E = ∫fluid |∇P|² = ∫inlet P
C = ∫solid surface P nₓ = ∫fluid ∂ₓP + ∫inlet P = E − 1 m³
Fₓ = density × inlet acceleration × C
```

The empty duct has C = 0. For any continuous trial V with zero outlet
trace, and any divergence-free Q with the required normal flow on the
walls and inlet, the potential and flux estimates give

```text
L = 2 ∫inlet V − ∫fluid |∇V|² − 1 m³  ≤  C  ≤  H = ∫fluid |Q|² − 1 m³
A = −∇V                    M = (A + Q)/2
H − L = ‖A − Q‖²           ‖U − M‖ = √(H − L)/2
```

Here all norms are volume L² norms. The two errors are orthogonal by
integration by parts since Q − U has zero divergence and zero normal
flow except at the outlet, where V − P vanishes. This is the
[Prager–Synge identity](https://ems.press/content/serial-article-files/46166#page=7).
The discrete pressure energy using aperture volumes also agrees with
the cell force plus the duct term in the inlet example. The applied
reaction uses different masses.

The [reference driver](../../tools/bracket_inertia.py) builds a fitted
mesh directly from the dimensions. It uses 4 × 4 × 2 segments in the
lower half of the cube, with 29 fluid segments, then reflects in Z.
Each axis of each segment has n graded intervals, clustered towards
the bracket planes with exponent 2.25. This n is independent of the
voxel density. Two independent calculations supply the trial fields.

1. [Trilinear finite elements](../../tools/bracket_inertia_potential.py)
   give a continuous V. For the larger meshes a positive seven-point
   auxiliary operator preconditions conjugate gradients on the full
   trilinear stiffness matrix.
2. [Finite volume fluxes](../../tools/bracket_inertia_flux.py) give a
   lowest-order Raviart–Thomas field Q. Routing the remaining imbalance
   through fluid faces to the outlet preserves the specified boundary
   flow. The outlet distribution is free.

[Polynomial recovery](../../tools/bracket_inertia_recovery.py) adds a
shared edge term to V using `P₂(t) − 1`, where `P₂ = 6t² − 6t + 1`
and t is a local coordinate from zero to one. The flux correction adds
shared tangential slopes times `P₁ = 2t − 1` to the normal traces. For a
slope s along axis k on faces normal to j, the k component receives
`−hₖ Δⱼs (P₂ − 1)/(6 hⱼ)`. Here Δⱼ is the difference between the two
face coefficients and h is the cell length. This term cancels the
divergence of the added slope and vanishes on the k faces. Each trial
uses one energy-optimizing scale between −2 and 2.

| n | Fluid cells in half domain | L (m³) | H (m³) |
|---:|---:|---:|---:|
| 8 | 14,848 | 0.186397980 | 0.186990685 |
| 16 | 118,784 | 0.186705746 | 0.186787843 |
| 24 | 400,896 | 0.186740311 | 0.186765531 |
| 32 | 950,272 | 0.186749075 | 0.186759914 |
| 48 | 3,207,168 | 0.186753693 | 0.186756966 |

At n = 48, recovery narrows the interval from 0.00005658 to
0.00000327 m³. The largest remaining cell flux imbalance is
5.27 × 10⁻²⁰ m². These bounds hold in exact arithmetic. The scripts
check floating-point residuals and boundary conditions numerically.
Rounding error has no formal enclosure.

### Response to a local acceleration

For the prescribed acceleration a = −b, let b be the unit vector along
axis d inside a band B and zero elsewhere. With the inlet held fixed
the normalized pressure q satisfies `∫ ∇q·∇v = ∫ a·∇v` for tests v that
vanish at the outlet. Taking v = P gives the X response

```text
R = ∫fluid ∂ₓq + ∫inlet q = ∫fluid (eₓ − U)·a = ⟨U,b⟩ − δₓd |B|
```

The [direct estimate](../../tools/bracket_inertia_bands.py) replaces U
by M and uses its norm error. For a tighter interval, a
[second mesh](../../tools/bracket_inertia_response.py) fits the edges
of the bands as well as the solid. A [dual calculation](../../tools/bracket_inertia_dual.py)
approximates b by ∇r + T. Here r vanishes at the outlet and T is
divergence-free with zero normal flow at the inlet and walls.
Then `⟨U,T⟩ = 0` and `⟨U,∇r⟩ = −∫inlet r`. With w = b − ∇r − T,

```text
centre = −∫inlet r + ⟨M,w⟩ − δₓd |B|
radius = √((H − L) ∫fluid |w|²)/2
```

[Cross-mesh integration](../../tools/bracket_inertia_moments.py) uses
five moments per component on each cell and two-point quadrature on
each one-dimensional intersection. With 276,460 wet cells in the
second half mesh, the six intervals are 22 to 32 times narrower than
the direct estimates. The reference calculations use no voxel forces.

## Reproducing the checks

Use Python 3.12 with NumPy 2.3.5, SciPy 1.16.3 and PyAMG 5.4.1 for the
reference calculations. The audit scripts require only the standard
library. Start with n = 8 and dual size 2 for a small reference. The
commands below run the larger study for a single matched pair.

```sh
set -eu
out=$(mktemp -d)
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
python3 -B tools/bracket_inertia.py 4 8 16 24 32 48 > "$out/reference.csv"
python3 -B tools/bracket_inertia_bands.py 48 > "$out/direct.csv"
python3 -B tools/bracket_inertia_response.py 48 10 > "$out/dual.csv"
cargo build --locked --release --features cuda,parallel \
  --example voxel_inlet_inertia --example voxel_wall_response
for n in 128 228; do
  target/release/examples/voxel_inlet_inertia cuda-mg "$n" > "$out/inlet-$n.csv"
  target/release/examples/voxel_wall_response cuda-mg "$n" > "$out/wall-$n.csv"
  python3 -B tools/bracket_inertia_audit.py "$out/reference.csv" "$out/inlet-$n.csv"
done
python3 -B tools/bracket_inertia_wall_audit.py "$out/dual.csv" \
  "$out/wall-128.csv" --compare "$out/wall-228.csv"
```

For CPU use `--features parallel` and `cpu-mg`. To compare a saved
history, pass `--ramp DIR` to the inlet audit. Use an unshifted
[uniform ramp run](voxel-wall-transition.md#reproducing-the-checks)
at the same density with `balance.csv`, `history.csv`, `budget.csv`,
`viscous.csv` and `console.log`. The [26-step setup](voxel-pressure-balance.md)
gives the longer grid series. Across the 21 CUDA grids and five CPU
grids tested here, all 182 controlled projections had maximum divergence
below 4.38 × 10⁻¹¹ s⁻¹. At shared densities the largest CPU to CUDA
difference across all four force estimates was 3.77 × 10⁻¹⁵ N.
