# Two wall directions in a voxel

**Keep the wedge rule experimental.** In laminar flow past a rotated
square, it improves mean drag during acceleration at every shifted
position in the 32, 48 and 64 voxels/m sweep. During the hold it
improves three of the six positions. At 48/m and +¼ cell the mean
drag is only 0.36% high, yet pressure force is 3.06% low and shear
force is 7.08% high. These errors largely cancel.

This is a numerical comparison with an independently discretized
finite element solution. It uses the [same flow and duct](voxel-prism-corners.md)
at Reynolds number 6.25. The four periodic layers are identical.
These tests do not establish an error bound on a 3D bracket.

## Sensitivity to density, position and time step

Each pair below uses 256 intervals, centered transport, CPU multigrid
and the same physical offset in its reference solution. Each entry gives
the signed error in mean surface drag relative to the reference momentum
balance. Read pairs as corner → wedge. Ramp and hold each last 62.5 ms.

| Voxels/m | X shift in cells | Ramp | Hold |
|---:|---:|---:|---:|
| 32 | −¼ | −6.95% → −4.73% | +3.89% → +6.47% |
| 32 | 0 | −1.11% both | +5.74% both |
| 32 | +¼ | −7.18% → −4.91% | +2.29% → +5.13% |
| 48 | −¼ | −4.73% → −3.47% | −0.63% → +1.59% |
| 48 | 0 | −1.17% both | +4.49% both |
| 48 | +¼ | −4.86% → −3.60% | −1.84% → +0.36% |
| 64 | −¼ | −3.85% → −3.13% | −4.72% → −3.21% |
| 64 | 0 | −1.64% both | −0.28% both |
| 64 | +¼ | −3.95% → −3.23% | −5.92% → −4.45% |

Zero shift puts the two outer tips exactly on cell faces. The field,
history and work files agree byte for byte after removing the scheme
label difference. With a +¼ cell shift at 64/m, reducing the time
step by half changes the wedge hold bias from −4.45% to −4.41%.
At 32/m the analogous change is +5.13% to +5.18%. Changing the time
step alone leaves the spatial error.

At 64/m and +¼ cell, the hold RMS velocity errors on partially open
faces drop from 34.44 to 21.20 mm/s along X and from 5.17 to 4.83 mm/s
along Y. Local pressure force error across the eight wall sections
rises from 8.99% to 10.40% RMS. Integration over the cells containing
both slopes alone shows a smaller deficit, from −9.72 to −9.48 mN.
The wider region within two cell widths along the wall from each
outer tip worsens from −6.05 to −6.84 mN.

The 128/m case is a 256 × 128 × 4 grid. At +¼ cell the viscous limit
required at least 2,540 intervals for the corner control. The paired
1,024-step runs therefore use +1/16 cell. This changes the placement
and cannot be counted as another doubling at the previous offset.
The CUDA pair reduces the RMS hold error in streamwise speed on
partially open faces from 11.54 to 4.93 mm/s. Hold drag bias barely
changes, from +2.35% to +2.34%. Pressure force bias falls from +1.92%
to +0.99% while shear bias rises from +3.19% to +4.98%. Ramp drag
bias rises from +0.23% to +0.49%. These two changes reinforce the
decision to leave the default alone.

## A common transverse velocity

The [two-plane rule](../../src/voxel_material/viscosity/cut/prism/wedge.rs)
uses exactly two wall fragments in a cell of a fixed convex periodic
prism. A sparse index preserves the patch order for load reports.
The two supporting planes must intersect inside the transverse cell.
For a location `x`, outward unit normals `n_i` and fragment centres
`x_i`, use the piecewise linear profile

```text
D(x) = max(0, n₁·(x − x₁), n₂·(x − x₂)).
```

This is a height above the active supporting plane. In front of the
vertex it can differ from the Euclidean distance to the vertex.
For each staggered face, split the transverse interval at the plane
crossing and clip at zero. Integrate `D` on the wet pieces and divide
by their combined width. Check against the geometric opening, including
a relative tolerance of 10⁻¹⁰ on every positive width.

Each transverse component can interpolate between the mean heights on
its two open faces. A single open face gives only one attainable height.
Choose the smallest positive height `d` common to both ranges.
Use convex weights for the corresponding velocity components. Closed
faces receive zero weight. An unsupported pair falls back to full-cell
sampling. A cell with more than two fragments cannot use the new rule.
Other eligible cells still use the corner or triangular rule.

Both fragments use the same interpolated vector `u`. Each has its own
unit tangent `t` and area `A`. The shear force on the solid is
`(μA/d) t (t·u)`. The transpose of the interpolation distributes the
opposite reaction on the fluid. The same coefficients contribute to
the explicit time bound and the nonnegative power `(μA/d) (t·u)²`.
Axial shear retains full-cell sampling. The pressure equation is unchanged.

The [manufactured tests](../../src/voxel_material/viscosity/cut/prism/wedge/tests.rs)
exercise all three span directions with a prescribed vector proportional
to `D`. This checks the constitutive operator in isolation. The
[translated-square test](../../tests/voxel_prism_corner_contract.rs)
covers a sliver only one representable coordinate wide near 10,000 m.
The previous absolute check accepted a fourfold error in the inferred
height. The corrected rule falls back on both patches. A slow inlet
of 10⁻⁷ m/s isolates the shear test. At 0.25 m/s the initial pressure
projection still fails before this wall rule acts.

## Dissipation and pressure

The [stage audit](../../tools/prism_stage_work.py) uses shear power
from the transported velocities immediately before viscosity acts.
The [independent comparison](../../tools/prism_wedge_work.py) reconstructs
the same height directly from the diamond equation. Each active patch
must satisfy `|mean shear force|² ≤ (μA/d) mean power`. The two
velocity estimates below use averages of endpoint velocities. Neither
gives the time integral of power.

| Hold at +¼ cell, wedge rule | Measured stage power | From mean solver velocity | From mean fitted velocity |
|---:|---:|---:|---:|
| 32/m | 3.966 mW | 3.847 mW | 1.482 mW |
| 48/m | 2.640 mW | 2.584 mW | 1.004 mW |
| 64/m | 1.718 mW | 1.688 mW | 0.662 mW |

These totals cover the two slopes in each of two cells per layer.
The covered area decreases as the grid is refined. The falling
power alone does not demonstrate convergence.

The [offline pressure fit](../../tools/prism_tip_pressure.py) tests
whether nearby exterior samples resolve the signed force at the tips.
A 270° fluid corner admits a singular Stokes solution with leading
velocity exponent near 0.54448, as discussed in the
[Czech Technical University workshop proceedings, p. 42](https://sgs.cvut.cz/workshopy/ws2003.pdf#page=42).
For half-angle `α = 3π/4`, enforcing zero velocity on both rays gives
`sin(2αλ) = ±λ`. The leading odd and even pressure terms here use
`λ ≈ 0.54448` and `0.90853`. They scale as `r^(λ−1)` with angular
factors `sin((λ−1)θ)` and `cos((λ−1)θ)`, measured from the outward
bisector. Normalize each to one at the positive ray.

Fit an affine pressure with and without those modes on exterior
cell centres one to three or one to four widths from each tip. Along
the two equal wall lengths only the odd part contributes to X force.
Integrate analytically out to two widths on both rays, avoiding any
evaluation at the vertex. On the shifted +¼ cell wedge case at 64/m
the hold bias changes from −6.839 mN in the solver to +1.597 and
+0.117 mN for the two enlarged fits. During acceleration those same
fits give +11.361 and +15.358 mN against −10.605 mN in the solver.
Even fitted field samples give +20.254 mN on the wider ring during
acceleration. The steady corner modes cannot be used as a general
transient correction. The fit affects no simulated loads.

## Reproduce one comparison

Use NumPy and SciPy. The shifted reference uses 16 base divisions,
grading 3.5 and 512 steps, or 1,024 steps at 128/m. The zero-offset
control uses 24 divisions, grading 3.5 and 1,024 steps.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
cargo build --locked --release --features parallel --example voxel_cut_prism
driver=target/release/examples/voxel_cut_prism
out=$(mktemp -d)
python3 -B tools/cut_prism_reference.py diamond 16 512 --grading 3.5 --shift-m 0.00390625 > "$out/ref.csv"
PYTHONPATH=tools python3 -B -c 'import sys, prism_field as f
f.save(sys.argv[1], f.solve("diamond",16,512,3.5,0.00390625))' "$out/ref.npz"
for rule in corner wedge
do
    "$driver" --fields "$out/$rule.csv" --work "$out/$rule-work.csv" "--$rule" cpu-mg 64 256 centered diamond 0.25 > "$out/$rule-load.csv"
    python3 -B tools/cut_prism_history.py "$out/ref.csv" "$out/$rule-load.csv" > "$out/$rule-load.json"
    python3 -B tools/prism_corners.py "$driver" "$out/$rule.csv" "$out/$rule-load.csv" --work "$out/$rule-work.csv" --cache "$out/ref.npz" > "$out/$rule-local.json"
done
```
