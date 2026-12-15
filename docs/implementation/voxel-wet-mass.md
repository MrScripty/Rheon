# Pressure force and wet velocity mass at cut walls

**Moving each blocked half volume to its opposite open face fails a
hydrostatic test at corners.** A second approach changes the volume
flux and pressure force together. It can recover the exact total force
for a quadratic pressure, but can also distort the local response to
uniform acceleration. This study uses Python calculations independent
of the time integrator. The cut-wall solver and defaults are unchanged.

## Why a shifted pressure sample is insufficient

In the [gravity study](voxel-hydrostatic-pressure.md), the volume
carrying momentum differs from the volume swept by an open face.
Consider a normal velocity with mass M on an open link of area A
between two wet cells. Keep volume flux A u and the pressure force
−A Δp so their work cancels in a divergence-free field. When the
opposite link is blocked by the part, include its missing half of the
wet cell in M. The outer cube keeps its prescribed boundary halves.

Under unit acceleration along X, exact static balance requires
pressure jumps divided by ρh to equal ℓ = M/(ρ A h) on X links
and zero on transverse links. Any single-valued pressure has zero
circulation around every open cell square. If the two X links in a
square require lengths a and c, and the transverse links have lengths
b and d, even the best choice of pressure has a worst absolute
component error of at least

```text
|a − c| / (a + b + c + d)    in units of the imposed acceleration.
```

The numerator is the missing circulation. Each link can correct at
most its length times the peak error. On the unshifted 100³ bracket,
the XY square starting at zero-based cell (19,20,28) has lengths
1, 1, 1.5, 1 in order. The bound is 1/9 even though the geometry
aligns with cell planes. Moving pressure sample locations or changing
the pressure gauge cannot resolve this contradiction.

The [loop test](../../tools/bracket_mass_loops.py) uses exact intersections
of the two arms of the [bracket](../../examples/scenes/cut-bracket.obj).
It checks 13 densities from 16 to 256/m and four shifts of the part
along X, −¼, 0, ¼ and ½ voxel. Each open square is counted once for
each forcing axis in its plane. All 52 placements had an incompatible
square. At 128/m with no shift, 5,488 of 11,275,032 oriented squares
failed, with a worst bound of 46.47%. At 256/m some shifts reached
91.73%. For all 20 comparisons of N and N + 100 with the same cut
fractions, the incompatible fraction fell while the worst bound stayed
the same. These bounds apply only to the hypothetical mass rule above.

## Change flux and pressure force together

Take a ray normal to a planar patch. Its first active face lies wh
from the wall with 0 < w ≤ 1. A wall on a face gives w = 1 on the
fluid side. Relative to an open prism the missing length in cells is
D = w − ½, which can be negative. For k = 4 or 6 successive open
links, let c be the minimum Euclidean norm solution of

```text
Σ cᵢ = 1,    Σ (w+i) cᵢ = 0,    Σ (w+i)² cᵢ = 0,    i = 0 … k−1.
```

Then cᵀv extrapolates a quadratic speed to the wall and vanishes
for a quadratic satisfying no slip. Add g cᵀ to the identity on
this ray with Σ gᵢ = D. Sum these maps over the open subareas of
each face, weighted by their fraction of h², to obtain F. Let A
now denote the diagonal matrix of aperture fractions. On active
links the proposed quantities are

```text
physical aperture speed = A⁻¹ F v
volume flux             = h² F v
pressure force          = −h² Fᵀ Δp
velocity mass           = ρ h³ diag(Fᵀ 1)
```

The mass correction on each ray is D c. This pairs pressure work
with integrated flux and balances a linear pressure head against a
uniform acceleration of stored velocity. Physical aperture speed is
a different observable. For one isolated wall the uniform acceleration
error on link i equals gᵢ times the imposed acceleration. Its peak
is at least |D|/k. A fixed number of links cannot make that peak
vanish under refinement at constant w when D is nonzero.

| Rule | Choice of g |
|---|---|
| `edge` | Put D on the nearest link |
| `pair` | Divide D equally over the first two links |
| `spread` | Divide D equally over all k links |
| `sym` | Use D c |
| `force` | Minimize the norm subject to Σ gᵢ = D and Σ i gᵢ = −w²/2 |

For pressure x²/2 on a ray with a wall at (j+w)h, the exact integral
of the gradient between zero and the wall is (j+w)²h²/2. The open
prisms give j(j+1)h²/2. The difference is h²(jD + w²/2). The
correction h² Σ (j−i) gᵢ supplies exactly that difference for `force`.
The far end uses the reversed ordering. A half-wet end needs a
nonzero first moment even when D = 0.

## Bracket columns

The [column calculation](../../tools/bracket_flux_moments.py) combines
the ray contributions before checking each velocity link. It groups
identical cross sections with their multiplicities. The smallest
grid is 32/m so that the end stencils fit before the outer box.
Twelve densities, four shifts, three axes and ten rules give 1,440
cases. Active mass plus the fixed outer halves accounts for the
fluid volume. An independent aperture integration checks the
geometry. The results below are extrema over the sweep at unit
density and unit acceleration.

| Rule | Mass / aperture prism | Relative pressure eigenvalues | Peak body error, m/s² | Maximum absolute quadratic force error, N |
|---|---:|---:|---:|---:|
| `spread4` | 0.375–2.125 | 0.587–2.288 | 0.125 | 3.25 × 10⁻⁴ |
| `force4` | 0.375–2.125 | 0.465–5.438 | 0.500 | 8.77 × 10⁻¹⁷ |
| `spread6` | 0.595–1.750 | 0.637–1.575 | 0.0833 | 4.75 × 10⁻⁴ |
| `force6` | 0.595–1.750 | 0.646–2.035 | 0.3333 | 9.11 × 10⁻¹⁷ |

The eigenvalues are of A⁻¹ᐟ² F diag(Fᵀ 1)⁻¹ Fᵀ A⁻¹ᐟ² on open links.
They compare quadratic forms on pressure jumps in one column. They
do not measure convergence of a 3D pressure solver. For both six-link
rules in the table, the hydrostatic residual was below 8 × 10⁻¹⁶ m/s²
and the power discrepancy below 7 × 10⁻¹⁶ W. These checks include the
prescribed outer halves for the quadratic force balance.

## Projecting a known channel flow

The [channel calculation](../../tools/wet_mass_channel.py) uses unit
depth, ρ = 2 kg/m³, Δt = 0.01 s and periodic X. The two walls are
inset by (1−w)h, so the physical height varies slightly with density.
The wet fractions are ⅛, ¼, ½, ¾, ⅞ and 1. Integrate a no-slip
streamfunction on the apertures. Add the exact average pressure
gradient divided by density to the stored acceleration and project
once. The pressure is a linear head plus a cosine in X times a
quadratic in Y. A separate body test uses 0.55 m/s². Pressure RMS
removes the wet-volume mean of the error.

The four controls use ordinary staggered masses (`mac`), the aperture
transpose force with those masses (`aperture`), redistributed mass
with proportional flux and force (`mass_flux`), or redistributed
mass with the end pressure at the wall (`wall`). The last construction
can work on parallel planes. The corner test shows why it cannot
carry over unchanged to a bracket.

The [moment comparison](../../tools/wall_flux_moments.py) repeats the
controls and tests all ten rules. The initial stored velocity solves
for the specified aperture flow. Each table entry is the worst over
the six placements, with velocity in µm/s and pressure in µPa at
nominal sample points.

| N per metre | Spread6 RMS | Spread6 peak | Spread6 pressure RMS | Force6 RMS | Force6 peak | Force6 pressure RMS |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | 26.12 | 407.5 | 2181 | 28.17 | 471.7 | 2270 |
| 32 | 9.96 | 242.7 | 533.5 | 10.38 | 260.0 | 546.0 |
| 64 | 3.66 | 131.5 | 130.3 | 3.74 | 135.9 | 132.0 |
| 128 | 1.32 | 68.3 | 32.10 | 1.34 | 69.4 | 32.31 |

All ten candidates reduced peak and RMS velocity and pressure errors
in every adjacent refinement at fixed w. Projection energy closed
within 3.21 × 10⁻¹⁷ J. The largest body-only errors before projection
remained 0.0458 and 0.1833 m/s² for `spread6` and `force6`. Both
returned to hydrostatic rest within 2.1 × 10⁻¹⁵ m/s. These tests
exclude transport, viscosity, moving boundaries and long transients.

The [3D comparison](voxel-wet-projection.md) couples all three column
directions through a single pressure field. It tests a known nonuniform
gradient and nonzero divergence-free velocity, including startup from
rest, across voxel densities and grid placements.

## Reproduce from the repository root

Use Python with NumPy. The loop calculation allocates full 3D arrays.

```sh
export OPENBLAS_NUM_THREADS=1
out=$(mktemp -d)
python3 -B tools/bracket_mass_loops.py > "$out/loops.csv"
python3 -B tools/bracket_flux_moments.py > "$out/columns.csv"
python3 -B tools/wet_mass_channel.py > "$out/channel.csv"
python3 -B tools/wall_flux_moments.py > "$out/moments.csv"
PYTHONPATH=tools python3 -B -m unittest test_bracket_mass_loops \
    test_bracket_flux_moments test_wet_mass_channel test_wall_flux_moments
```
