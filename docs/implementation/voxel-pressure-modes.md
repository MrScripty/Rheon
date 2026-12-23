# A direct pressure test at a change of grid spacing

**Can a change to the pressure equation remove more of an exact
gradient?** In a periodic square the best candidate from an initial
screen reduced the remaining acceleration in 39 of 42 additional
comparisons against [full span](voxel-pressure-span.md). The three
exceptions were the shortest diagonal wave on the three coarsest
grids. The [3D comparison](voxel-matched-pressure.md) implements
the matched candidate as an experimental solver option and checks
its pressure, velocity, work and cost.

## An exact answer without a time step

Take a unit square, density 1 kg/m³ and the real part of a pressure
wave of amplitude 1 Pa. Coordinates are in metres. The forcing b is
the exact pressure gradient divided by density. The fluid should
remain at rest. There is no wall, advection, viscosity or time step.

```text
p = exp(2πi (kx x + ky y))
DG q = D b
remaining acceleration = b − G q
```

The [calculation](../../tools/slab_pressure_modes.py) integrates p
over each cell and b over each face using the exact sine integrals.
The fine grid covers ¼ ≤ x ≤ ¾. Its spacing is h = 1/N, with H = 2h
outside. Represent one strip of height H. Translating by H in Y
multiplies each amplitude by z = exp(2πi ky H). Each coarse column
contains one cell and each fine column contains two. Restrict ky to
nonzero harmonics below the coarse Nyquist frequency. This removes
the constant pressure gauge and makes the strip representation exact
for the selected modes.

D sums integrated outward face fluxes. A coarse cell receives both
parts of a split face. B maps paired velocities to stored velocities
by adding s(1 + z)(u_high − u_low)/16 to the adjacent coarse Y
velocity at its upper face. The two u samples are on the split X face.
Here s is +1 on the right end of the fine region and −1 on the left.
The nonzero Y mode already has zero row mean. With † denoting the
conjugate transpose and M the mass matrix per unit depth, use

```text
G = −B M⁻¹ B† D†
```

This makes −DG Hermitian. The slope control omits the leftmost B
and loses this property. On a uniform grid B is the identity.
The program solves both linear systems directly. The largest absolute
divergence of the remaining acceleration across 924 cases was below
2.79 × 10⁻¹¹ s⁻². Divergence alone cannot measure how much spurious
motion remains.

## Which masses change

In full span, each velocity mass is the face length times the distance
between cell centres. Each half of a split face has mass 3h²/2.
The stored mass W instead uses the mean on the coarse half cell.
Subtract h²/2 times the matrix with diagonal 1 and off-diagonal −1
on each split pair. The half-mass rule uses M = W. In all experiments
measure acceleration in the same stored norm, √((N/4) u† W u). The
N/2 strips each contribute a factor ½ from averaging the square of
the real part. Pressure RMS uses the cell areas in place of W.

Three changes to the full-span quadratic form u† M u have a local
interpretation. The formulas below give the amounts **subtracted**.

1. **Normal.** Subtract H²/8 times the squared difference of the
   two mean X velocities in each coarse cell. For a quadratic pressure,
   the exact difference between cell averages on opposite sides of
   a face is

   ```text
   p̄_R − p̄_L = (w_L + w_R) p′_face / 2 + (w_R² − w_L²) p″ / 6
   ```

   Here w denotes cell width. The second term at a change of spacing
   gives the coefficient (H² − h²)/(6H²) = 1/8. The symmetric
   difference contributes this term at the end of a coarse run and
   cancels for a linear gradient in its interior.
2. **Tangent.** Subtract H²/16 times the squared difference of
   adjacent coarse Y velocities across X. Count each connected pair
   once, including the periodic seam. For a smooth pressure, B adds
   s H p_xy / 16 to the stored velocity response at the end. The
   symmetric change to the mass acting on a linear Y gradient supplies
   the corresponding endpoint term, reducing the shift after inversion.
3. **Along Y.** Subtract β H² |(z − 1) u_y|² on each coarse Y link.
   The secant of uniform cell averages for angular wave number k has
   relative factor sinc²(kH/2) = 1 − (kH)²/12 + higher terms, with
   sinc(t) = sin(t)/t. Matching the leading fine-grid error gives
   β = (1 − ¼)/12 = 1/16. We also tested the normal coefficient 1/8.

| Variant | Normal | Tangent | β |
|---|---|---|---:|
| `normal` | Yes | No | 0 |
| `axes` | Yes | No | 1/8 |
| `tangent` | No | Yes | 0 |
| `coupled` | Yes | Yes | 0 |
| `all` | Yes | Yes | 1/8 |
| `matched` | Yes | Yes | 1/16 |

The [tests](../../tools/test_slab_pressure_modes.py) compare basis
columns with a physical periodic grid, check the exact cell-average
Laplacian and independently sum differences in the matched quadratic
form. Every tested M and every paired −DG passed Cholesky
factorization. The 3D comparison derives a separate positivity bound.

## Results and limitations

The study used N = 16, 24, 32, 48, 64, 96 and 128. The initial
wave numbers were (1,1), (1,2), (2,1), (0,1), (0,2) and (−2,1).
These guided coefficient selection. The second set used (0,3),
(1,3), (3,1), (2,3), (3,2) and (3,3). Across the two sets the
matched variant reduced acceleration RMS relative to full span
in 42/42 and 39/42 cases and relative to slope in 35/42 and
35/42. On (3,3) at 16, 24 and 32/m it left more acceleration than
full span, up to 20.35% more. Pressure RMS was lower than all
three slab controls in every case.

At N = 128 and (1,1) the measured errors were

| Method | Remaining acceleration RMS, m/s² | Pressure RMS, Pa |
|---|---:|---:|
| Half mass | 0.0197965 | 0.0004430 |
| Full span | 0.0048096 | 0.0004477 |
| Slope | 0.0011425 | 0.0004616 |
| Coupled | 0.0015073 | 0.0000685 |
| Matched | 0.0012785 | 0.0001740 |

For this wave, slope left less motion and coupled had less pressure
error than matched. This planar calculation supplies no force,
stability or speed result for a moving fluid.

Reproduce with NumPy from the repository root.

```sh
export OPENBLAS_NUM_THREADS=1
python3 -B tools/slab_pressure_modes.py > modes.csv
python3 -B -m unittest discover -s tools -p test_slab_pressure_modes.py
```
