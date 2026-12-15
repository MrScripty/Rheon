# Pressure and no slip near prism corners

**Keep the corner rule experimental.** At 64 voxels/m the new rule
reduced the magnitude of mean hold drag error from 4.11% to 0.28% at
the original position. Moving the part a quarter voxel in either
direction gave errors of 4.72% and 5.92%. The reference moves with
the part in each comparison.

The [two-wall study](voxel-prism-wedge.md) tests the shifted cells
that contain both slopes and measures their actual shear dissipation.

These are numerical comparisons during laminar startup at Reynolds
number 6.25. They use the [inclined square prism](voxel-cut-prism.md)
in a 2 × 1 × 1 m slip duct. The inlet ramps from rest to 0.25 m/s over
62.5 ms, then holds for another 62.5 ms. The voxel grid has four
identical periodic layers along the span. A density of 128/m here
means 256 × 128 × 4 cells. The results give no physical accuracy
bound for the open bracket or a turbulent three-dimensional wake.

## Why test the outer corners

The [triangular aperture rule](voxel-prism-pressure.md) left a
6.051 mN excess in surface pressure force at 128/m over 512 steps.
Within 62.5 mm of the top and bottom tips the net contribution was
+5.544 mN. Its sign hides cancellation. Cells immediately adjacent
to a change in slope contributed −0.600 mN. The remaining cells in
those sections contributed +6.144 mN. At this placement the tips
are on shared faces, with one wall direction per cell.

The two X faces shared by the incident slopes carry a mean hold
speed of 339.88 mm/s against the fitted 102.30 mm/s. The other
88 partially open X faces have only 1.84 mm/s RMS error. This
concentration makes the corner treatment worth testing even though
the total flow through each cross section already matches the inlet.

## The experimental viscous term

A wet triangle still uses its two open legs. In the additional case a
straight wall cuts a **solid** triangle from the corner of an otherwise
wet cell. The [operator](../../src/voxel_material/viscosity/cut/prism.rs)
checks the two full faces, both partially open faces, solid volume
and projected wall areas. At least one cell across the two partial
openings must be more than half wet. This distinguishes the tested
turns from the alternating triangles along a straight inclined side.
It is a limited geometric criterion for a convex periodic extrusion.

For a partial face perpendicular to X, its open length is the wet
area divided by the span thickness. The mean wall distance is half
that length times the absolute Y component of the unit normal.
Exchange X and Y on the second leg. Both distances must agree.
Unsupported patches keep their configured treatment. In particular,
two wall directions in one cell cannot be combined into one plane.

On each selected patch let `t` be the transverse tangent, `u` the
two wet face velocities, `d` their common mean distance and `A` the
wall area. The transverse strain contributes `μA (t·u)² / d` to
dissipation. Its transpose applies opposite reactions to the liquid
or gas and the wall. Where two slopes meet on one shared face each
patch uses its own tangent and area. The existing row bound includes
both. Axial shear retains its full-cell samples. The pressure
operator and open momentum balance are unchanged.

A small opening can shorten the maximum stable time step. The
driver rejected 512 steps at 128/m, where the viscous bound alone
required at least 654. At 56/m the minimum was 616, higher than at
64/m. At a quarter-cell offset the 32/m and 64/m tests required at
least 220 and 140 steps respectively. The comparisons use equal
completed clocks for each pair. No shortened run contributes data.

## Density, position and time step

The following pairs compare wet triangles alone with triangles plus
corners, using 256 steps and centered transport on the CPU. Drag is
the signed bias in mean X force relative to the independent momentum
balance. Local shear is the RMS error over all eight wall sections
and all time intervals in the hold, divided by the corresponding
reference RMS.

| Voxels/m | X shift (cells) | Ramp drag (%) | Hold drag (%) | Hold local shear RMS (%) |
|---:|---:|---:|---:|---:|
| 32 | −¼ | −9.41 → −6.95 | −2.64 → +3.89 | 16.83 → 19.49 |
| 32 | 0 | −7.48 → −1.11 | +2.24 → +5.74 | 20.73 → 14.03 |
| 32 | +¼ | −9.65 → −7.18 | −4.04 → +2.29 | 27.04 → 15.31 |
| 64 | −¼ | −4.04 → −3.85 | −5.20 → −4.72 | 10.66 → 9.76 |
| 64 | 0 | −3.69 → −1.64 | −4.11 → −0.28 | 12.86 → 5.78 |
| 64 | +¼ | −4.13 → −3.95 | −6.38 → −5.92 | 21.73 → 20.12 |

At the original position the corner rule gives hold drag biases
of +5.62%, +5.74% and +5.80% at 32/m for 128, 256 and 512 steps.
At 64/m the corresponding biases are −0.38%, −0.28% and −0.23%.
Reducing the time step alone cannot explain the placement effect.

At 64/m with 256 steps, the two shifted cells containing both wall
directions on the outer tips contribute −9.64 and −9.72 mN to
the hold pressure error at the two placements. Other patches partly
offset this deficit. For the unshifted case the RMS X velocity error
on partial faces falls from 41.45 to 14.45 mm/s while Y error rises
from 2.74 to 8.95 mm/s. A change in one component can obscure a
regression in the other.

## Finest grid

Both 128/m runs use CUDA multigrid and 1,024 equal steps. The signed
mean force biases use the same fitted reference as the unshifted
CPU runs. CPU and CUDA repeats at 32/m differ by less than
8.3 × 10⁻¹⁵ N across all recorded forces and wall sections. The
64/m to 128/m comparison changes the time step and backend as
well as the grid.

| Quantity | Wet triangles | With corners |
|---|---:|---:|
| Ramp surface drag bias | −0.23% | +0.64% |
| Hold pressure force bias | +5.43% | +1.83% |
| Hold shear force bias | +1.27% | +4.29% |
| Hold surface drag bias | +4.03% | +2.66% |
| Hold momentum drag bias | −1.02% | +0.44% |
| Hold local pressure RMS | 9.11% | 1.99% |
| Hold local shear RMS | 3.78% | 6.02% |
| Hold X velocity RMS on partial faces | 35.49 mm/s | 5.76 mm/s |
| Hold Y velocity RMS on partial faces | 1.82 mm/s | 5.63 mm/s |

The mean X speed at the shared tip openings changes from 340.06 to
94.23 mm/s, against 102.30 mm/s fitted. Their combined absolute
volume rate error falls from 1,384 to 47 mL/s. Within the fixed
62.5 mm regions the pressure bias drops from +5.547 to +0.838 mN.
Across the first two cells it changes from +3.001 to −0.100 mN.
The RMS pressure gradient error there falls only from 23.78 to
23.53 Pa/m. These near-tip gradients and the worsened shear limit
the interpretation of the improved total drag.

Across 12 distinct pairs the corner rule improves local pressure
RMS in both windows every time. The magnitude of mean ramp drag
error improves in 11 pairs, and hold drag in eight. Hold Y velocity
RMS on partial faces deteriorates in every pair. This is a comparison
of the tested settings. It cannot establish a general rate of
convergence.

## Local measurements

- [Pressure](../../tools/prism_corner_pressure.py) splits patches at
  1/16 m and two cell widths from the outer vertices, using uniform
  loads on each solver patch and integrating the fitted wall trace
  piecewise between element edges. Face gradients use the same
  cell-centre difference on the two pressure fields. The exterior
  subset excludes pairs with a centre inside the solid.
- [Flux](../../tools/prism_corner_flux.py) integrates the fitted
  velocity over each opening. A face belongs to a disk if either wet
  segment midpoint is inside. Partial faces are grouped by the wall
  directions and wet triangles in the two incident cells. Sums of
  absolute errors across internal faces describe local differences.
  They cannot measure external volume loss.
- [Viscous work](../../tools/prism_corner_work.py) evaluates normal
  constraint forces and transverse dissipation on window-mean face
  velocities. It applies the same operators to the fitted samples.
  This is a diagnostic proxy. The average of a squared speed depends
  on its variance as well. The accepted history measures the actual
  normal reaction before the viscous step.

At 64/m with 256 steps the normal constraint contributes 4.171 mN to
the hold momentum reaction with triangles and 3.720 mN with corners.
The corresponding estimates on mean velocities are 4.150 and
3.701 mN, against 4.181 mN on fitted means. Within two cells of the
outer tips, the corner shear term on the respective mean velocities
gives 6.873 and 2.627 mW, against 2.174 mW on fitted means. The first
number evaluates a hypothetical term on the triangle-only solution.

## Reproduce the comparison

Use the Rust API's `enable_prism_corner_traction()` before the first
step on a stationary periodic prism without wall strips. Both
`uses_prism_aperture_traction()` and `uses_prism_corner_traction()`
then return true. Inspect the actual patches with `cut_wall_units()`.
The example accepts one of `--corner` or `--aperture`. Omitting both
keeps the default. These options have no desktop or recording path.

Use a fresh output directory with Python, NumPy and SciPy. The
original positions use a fitted mesh with 24 divisions, grading 3.5
and 1,024 steps. Shifted runs use 16 divisions, the same grading
and 512 steps. Use the corresponding physical offset for the fitted
calculation, dividing the shift in cells by the voxel density.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
cargo build --locked --release --features parallel --example voxel_cut_prism
driver=target/release/examples/voxel_cut_prism
out=$(mktemp -d)
python3 -B tools/cut_prism_reference.py diamond 24 1024 --grading 3.5 > "$out/ref.csv"
PYTHONPATH=tools python3 -B -c 'import sys, prism_field as f
f.save(sys.argv[1], f.solve("diamond",24,1024))' "$out/ref.npz"
for rule in aperture corner
do
    "$driver" --fields "$out/$rule.csv" "--$rule" cpu-mg 64 256 centered diamond > "$out/$rule-load.csv"
    python3 -B tools/cut_prism_history.py "$out/ref.csv" "$out/$rule-load.csv" > "$out/$rule-load.json"
    python3 -B tools/prism_corners.py "$driver" "$out/$rule.csv" "$out/$rule-load.csv" --cache "$out/ref.npz" > "$out/$rule-local.json"
done
cargo test --locked --features parallel --test voxel_prism_corner_contract
```
