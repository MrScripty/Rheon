# Voxel density and pressure force on the CAD bracket

A finer grid usually reduces spatial error. Two grids can still give the
opposite impression when a wall moves from one side of a voxel to the
other. The bracket in this study has all its face coordinates at integer
centimetres. Adding 100 cells/m keeps **every face at the same fraction
of its voxel** with the body and the openings fixed in space.

For a prescribed quadratic pressure, increasing density by 100 cells/m
reduced the error in the discrete pressure reaction in all 125 comparisons
from 32–156 to 132–256 cells/m. Increasing by just one cell/m raised it
142 times out of 224. These counts come from evaluating the geometry of
the operator. Seven centred Rust grids and four shifted placements check
that calculation independently.

The second experiment advances a flow through the bracket. Here the
physical force is unknown. The change from 96³ to 128³ is 4.705 mN
in mean drag from 6 to 12 ms. A new whole-object pressure probe traces
2.614 mN to the pressure induced directly by the wall traction updates.
Another 1.209 mN comes from the change in shear on the solid itself.
Surface integration alone cannot resolve the observed change.
An [independent pressure calculation](voxel-inlet-inertia.md)
now bounds the direct inlet term and six prescribed near-wall
responses. The direct inlet term drops to zero during the hold.

## Compare forces on one pressure field

The [Rust API](../../src/voxel_material/solid_load/balance.rs) accepts
pressure in pascals at Cartesian cell centres, including in partially
filled cells. Use a stationary cut mesh and one pure fluid. The method
reads the field without stepping or modifying the simulation. Pressure
samples in fully solid cells are ignored.

To inspect each patch as well as the group totals, use
`state.visit_cut_pressure_for(p, |wall, forces| { /* ... */ })`.
The [inclined prism pressure study](voxel-prism-pressure.md) demonstrates
how to separate field, sampling and quadrature errors by replaying
the same evaluation with different pressure fields.

```rust
let state = simulation.state();
let p = state.pressure().expect("an accepted pressure solve");
let loads = state.cut_pressure_balance_for(p)?;
let surface = loads.total.linear_n;
let reaction = loads.total.applied_n;
```

Each group contains XYZ force on the solid, in newtons.

| Field | Quantity |
|---|---|
| `cell_n` | Pressure at the adjoining cell centre times the negative oriented wall area |
| `linear_n` | The existing linearly extrapolated surface pressure force |
| `quadratic_n` | Local quadratic pressure integrated over each polygon, with linear fallback |
| `applied_n` | Reaction inferred from the pressure impulse on the fluid |

The [quadratic integration](../../src/voxel_material/solid_load/quadratic.rs)
uses centred differences or two samples on the connected side. Mixed
derivatives require both paths to the diagonal through open faces. The
surface mean includes the centroid offset and the central second moments
of each fragment. A missing coefficient triggers linear fallback on that
fragment. Check `quadratic_area_m2` against `area_m2`. Stencils stop
at the grid boundary, including at periodic seams. Sharp gradients and
under-resolved wakes may defeat the smooth-polynomial assumption.
The new estimate covers force only. The existing torque and simulation
step retain their original formulas.

The `refined`, `mixed` and `unrefined` groups count geometric area once
per fragment. They correspond to full coverage of both tangential wall
samples, some coverage or none. Their union is `total`. The area assigned
to a group changes with resolution. The groups need a common pressure
reference and the division of the discrete impulse among them is a
convention. Only the full reaction has a separate global momentum check.
The [wall traction audit](voxel-wall-regions.md) instead counts each
tangential component separately.

### Why the sum differs from surface pressure

Take one component with spacing h. Let V be wet cell volume, A the open
area between adjacent cells L and R, S the signed outward solid area of a
fragment and δ the corresponding centroid offset from the cell centre in
units of h. The face velocity update uses a pressure jump over h and a
staggered mass of ρ(V_L + V_R)/2. The effective area in the pressure
impulse is B = (V_L + V_R)/(2h). Volume continuity uses A.

```text
F_cell    = −Σ_fragments S p_cell
F_applied = F_cell + Σ_open interior links (B − A)(p_R − p_L)
```

The [local assembly](../../src/voxel_material/solid_load/dual.rs) uses
two geometric identities. The difference of high and low aperture areas
equals ΣS. The wet volume divided by h equals the mean aperture area
minus ΣδS. Use the signed difference p_R − p_L on both links. The low link
receives a coefficient S(½ − δ)/2 from this fragment. The high link
receives −S(½ + δ)/2. Only connected links count.
The algebra allows a transpose without allocating another volume field.
Cut geometry requires a full cell of clearance to the outer boundaries.

For an affine pressure with gradient g, the continuous answer in this
direction is −g times the displaced volume. The discrete reaction also
contains −g times the sum of **wet half volumes at blocked interior
faces**. Those halves belong to cells that carry fluid, but the
corresponding normal velocity cannot respond to a pressure gradient.
This extra volume depends on which faces are fully blocked. It shrinks
on average with the grid spacing. At 96 and 128 cells/m the extra X
volumes are 0.000837 and 0.001326 m³ respectively.

For the smooth quadratic field the discrete jump divided by h is the
gradient at the face centre. Subtracting the blocked-half contribution
as an analysis check leaves a much smaller error from integrating the
gradient over displaced volume with Cartesian samples. In a real flow
the continuation of the pressure through the solid is unknown. This
calculation supplies no universal force correction. Changing the
projection gradient alone would also change hydrostatic balance.

## Known pressure on the stationary bracket

Use the [manufactured Rust cases](../../tests/voxel_pressure_balance_contract.rs)
and [independent Python calculation](../../tools/pressure_field.py).
Use a 64-bit host with room for the 256³ grid and additional test arrays.

```bash
set -e
out=$(mktemp -d)
cargo test --locked --release --test voxel_pressure_balance_contract -- \
    --include-ignored --nocapture --test-threads=1 > "$out/dense.log" 2>&1
python3 tools/pressure_field.py "$out/dense.log" > "$out/field.json"
```

In metres and pascals the affine field is
`2 + 1.1x − 0.43y + 0.61z`. The quadratic adds
`0.75x² − 0.55y² + 0.35z² + 0.23xy − 0.31yz + 0.47xz`.
The Rust reference integrates the pressure gradient in two rectangular
arms. Python integrates the box faces by Simpson quadrature, enumerates
the Cartesian links independently and checks the adjoining cell and
linear surface totals on clipped rectangles. The absolute XYZ force
error below is the Euclidean norm in mN for the centred quadratic case.

| Cells/m | Cell | Linear | Quadratic | Applied | Applied after accounting for blocked halves |
|---:|---:|---:|---:|---:|---:|
| 32 | 8.3323 | 0.029336 | <10⁻¹² | 12.3779 | 0.006920 |
| 48 | 4.0006 | 0.041306 | <10⁻¹² | 3.8220 | 0.004174 |
| 64 | 3.9706 | 0.006121 | <10⁻¹² | 3.7976 | 0.005437 |
| 96 | 2.5578 | 0.007024 | <10⁻¹² | 2.5572 | 0.001428 |
| 128 | 1.8405 | 0.006615 | <10⁻¹² | 3.1732 | 0.000741 |
| 192 | 1.1265 | 0.000122 | <10⁻¹² | 1.2349 | 0.000055 |
| 256 | 0.7920 | 0.000797 | <10⁻¹² | 1.5492 | 0.000162 |

All fragments admitted the quadratic fit on these brackets. The largest
error over the 22 prescribed fields and placements was below 2.74 × 10⁻¹⁶ N
for the quadratic surface integral. The independent link sum and the
applied result agreed within 1.46 × 10⁻¹⁶ N. Neither test exercises a
time-dependent pressure solve.

The independent calculation also visits every integer density from 32 to
256 cells/m. Averaging squared errors over bands reduces sensitivity to
particular wall placements. The intervals include each integer once.
The 256 endpoint is in the pair study and outside the last doubling band.

| Cells/m | Affine applied RMS error | Quadratic applied RMS error |
|---|---:|---:|
| 32–63 | 3.640 mN | 6.670 mN |
| 64–127 | 1.866 mN | 3.425 mN |
| 128–255 | 0.959 mN | 1.762 mN |

## Trace pressure through a transient solve

For the pressure effect on the entire solid, call
`simulation.enable_applied_pressure_response(Axis::X, || false)?` once.
This occupies the same probe slot as the
[selected surface response](voxel-pressure-response.md) and has the same
single-phase opening requirements. It solves one adjoint, stores a face
field and needs no selected patch list. The accepted
`report.pressure_response` then has `applied == true`. With the original
selector it is false. The stage arrays still separate predictor velocity
components that contribute to one scalar force.

The [example](../../examples/voxel_wall_refinement.rs) accepts uniform
grids through 256 cells per axis on 64-bit hosts. The managed payload
budget is 2 GiB through 128 and 8 GiB above 128. The nested example
retains its 128 limit. The reported host and device bytes describe
managed arrays, excluding setup peaks, output, driver and runtime costs.
The 256³ CUDA case below reports 7.82 GB of host arrays and 3.25 GB
of device arrays. A smaller run can use `cpu-mg` without CUDA.

```bash
set -e
out=$(mktemp -d)
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
for n in 96 128 192 256
do
    dir="$out/$n"
    mkdir "$dir"
    if [ "$n" = 96 ]; then
        clock=--steps=26
    else
        clock="--schedule=$out/96/history.csv"
    fi
    target/release/examples/voxel_wall_refinement cuda-mg "$n" uniform \
        --inlet=.1 --ramp-s=.006 --integrated-inlet "$clock" --end-time=.012 \
        --edge-strips=$((3072 / n)) --strip-depth-m=.0078125 --strip-forcing \
        --history-csv="$dir/history.csv" --budget-csv="$dir/budget.csv" \
        --pressure-balance-csv="$dir/balance.csv" --viscous-csv="$dir/viscous.csv" \
        --patch-loads-csv="$dir/patches.csv" --wall-units-csv="$dir/units.csv"
    python3 tools/bracket_pressure_balance.py "$dir" > "$dir/check.json"
done
python3 tools/bracket_pressure_balance.py "$out/96" --compare "$out/128"
```

Use fresh files. The 26 equal requests give about 0.462 ms per step.
With nominal 1 ms requests the first accepted steps at 180³, 192³
and 256³ were about 0.994, 0.884 and 0.481 ms. The shortened intervals
miss the exact ramp endpoint. They were excluded from the comparisons.
Replaying a history with `--schedule` rejects any change to an accepted
time or interval, including shortening for stability. If that occurs,
reduce the step on all grids. Keep the ramp end on an accepted boundary.

The example requires an inlet, a budget and uniform
geometry for this export. Use a separate run for the selected response
or its source-region CSV. The new file starts with the 39 stage columns
and appends 15 columns per coverage group, including the total.
The [checker](../../tools/bracket_pressure_balance.py) requires the
integrated ramp on the supplied bracket, time history and budget.
It checks the force prediction, coverage partition, recorded surface
load and independent reaction
`(solid_pressure_x_ns − pressure_discretization_x_ns)/dt_s`.
If provided, patch loads and viscous work are verified as well.
The comparison rejects changes of time intervals, physical translation,
inlet, wall model, strip depth or nominal layer spacing. It reports
whether all wall positions within cells match. Rounding the number of
layers in partially filled parent cells still changes their spacing.

### What changes between 96³ and 128³

Use the [staged wall predictor](voxel-wall-forcing.md), 1 kg/m³ density,
0.001 Pa·s dynamic viscosity and a 0.1 m/s inlet reached after 6 ms.
All values below are differences in +X force, finer minus coarser, in
mN. They are interval-weighted means over the next 6 ms. The translated
controls align the upstream face only. Their physical placement changes
slightly between grids. They are excluded from the fixed-body comparison.

| X offsets in cells | Step | Surface pressure | Applied pressure | Direct wall | Internal strip | Other viscosity | Transport |
|---|---:|---:|---:|---:|---:|---:|---:|
| 0, 0 | 1 ms | +3.496 | +3.458 | +2.614 | +0.319 | +0.690 | −0.165 |
| 0, 0 | 0.5 ms | +3.476 | +3.441 | +2.617 | +0.318 | +0.679 | −0.173 |
| +0.72, +0.28 | 1 ms | +2.921 | +3.432 | +1.885 | +0.109 | +1.228 | +0.210 |
| −0.28, −0.72 | 1 ms | +2.862 | +3.376 | +1.845 | +0.107 | +1.222 | +0.203 |

Direct wall includes the strip wall link and fallback traction. Internal
strip is the strip update less its wall link. Other viscosity is the
remaining projected viscous update. The terms describe the accepted
pressure response with each run's own history. During the hold the inlet
is constant, the previous projection has small divergence and there is
no body force. The response excludes the solid shear load. Adding that
shear to the linear surface pressure gives the reported drag.

For the centred pair at 1 ms the cell estimate changes by +2.869 mN
and the quadratic estimate by +3.680 mN. The direct wall contribution
to the applied change splits into +2.571 mN from the strips and
+0.043 mN from fallback. Grouping by the receiving surface gives
+4.515 mN on fully covered patches, −0.447 mN on mixed patches and
−0.610 mN on uncovered patches. This grouping counts a changing area,
so it cannot isolate the effect of enabling one wall column.

### Four grids on the same clock

With 26 accepted steps and 3,072 nominal wall layers per metre, the
reported drag rises on every grid. All entries except the final column
are mean streamwise forces in mN over 6–12 ms. The last column is
relative to the preceding, coarser result.

| Cells/m | Linear pressure | Quadratic pressure | Applied pressure | Shear | Surface drag | Drag change |
|---:|---:|---:|---:|---:|---:|---:|
| 96 | 33.648 | 33.434 | 32.879 | 30.124 | 63.772 | — |
| 128 | 37.121 | 37.090 | 36.318 | 31.334 | 68.455 | +7.34% |
| 192 | 39.577 | 39.398 | 38.851 | 31.663 | 71.240 | +4.07% |
| 256 | 41.272 | 41.322 | 40.496 | 32.036 | 73.308 | +2.90% |

The 256³ result is 7.09% above 128³. The 192³ to 256³ increase is
2.068 mN, of which 1.695 mN comes from surface pressure. The
independently inferred pressure reaction rises by 1.645 mN. The
direct response to wall traction rises by 1.632 mN in this comparison.
The changes get smaller, but the grid ratios differ, the bracket
has sharp corners and the wall positions within cells vary. There is
no physical drag reference here. A 2.90% change between grids gives
no absolute accuracy bound for the finer result.

### Repeating the placement of all eight faces

In each row both grids have a nominal 1,440 layers/m, the same physical
depth and the same accepted intervals. Use the command above with
`--edge-strips=$((1440 / n))`. For the 60 and 160 pair request 12 steps.
For the 80 and 180 pair request 14. Replay the coarser history in each
pair or use the comparison tool to verify all the accepted times.

| Cells/m | Step | Coarser drag | Finer drag | Pressure change | Shear change | Applied pressure change |
|---|---:|---:|---:|---:|---:|---:|
| 60 → 160 | 1 ms | 59.957 mN | 71.995 mN | +9.690 mN | +2.347 mN | +9.718 mN |
| 80 → 180 | 0.857 ms | 63.335 mN | 71.927 mN | +7.093 mN | +1.499 mN | +7.096 mN |

The pressure increases persist at matched placement. The finer grids
also change the resolved flow near the corners and the physical area
covered by the wall model. The two pairs use different time steps and
grid ratios. The ratios of their drag changes cannot establish an order
of accuracy.

### Fixed physical areas on the fine grids

The [tile comparison](../../tools/bracket_pressure_tiles.py) subdivides
each of the eight faces on a shared 1/32 m lattice. All four grid edges
are multiples of 32, so every tangential cell lies within one tile.
The checker verifies the clipped area of each tile against the CAD
rectangles, including the two L-shaped caps. A common interior tile must
be a complete square with both tangents fully refined on every contributing
fragment on all supplied grids. The remaining tiles include edges and
changes in coverage. The mask is fixed for all comparisons within a run.
Changing the supplied grid set can change the mask.

Use the previously generated `patches.csv` and `units.csv` in addition to
the three required files. The endpoint wall units identify coverage.
Only the accepted interval loads enter the force average.

```bash
python3 tools/bracket_pressure_tiles.py "$out"/{96,128,192,256}
python3 tools/bracket_pressure_tiles.py "$out"/{96,128,192,256} --tiles > "$out/tiles.csv"
```

Of 1,824 tiles, 990 are complete and fully refined in all four runs.
They cover 0.966797 m². The remaining 834 tiles cover 0.453003 m²,
or 31.91% of the surface. Values below are fine minus coarse over
the 6 ms hold, in mN.

| Cells/m | Interior pressure | Interior shear | Transition pressure | Transition shear | Transition share of drag change |
|---|---:|---:|---:|---:|---:|
| 96 → 128 | +2.093 | −0.103 | +1.381 | +1.312 | 57.51% |
| 128 → 192 | +0.870 | −0.042 | +1.586 | +0.371 | 70.28% |
| 192 → 256 | +1.000 | −0.060 | +0.694 | +0.434 | 54.54% |

The interior shear decreases slightly in all three comparisons. The
transition shear increases by more than the net shear change. Pressure
is sensitive on both areas. At 192³ to 256³ the upstream face alone
contributes +1.165 mN, including +0.777 mN in its common interior.
Pressure on the inside face at X = 0.42 m shows substantial cancellation.
At 96³ to 128³ its interior contributes −0.236 mN and the remaining
tiles contribute +0.244 mN. Its total change of just +0.008 mN
understates the local variation.

These are changes at the receiving surface. The wall terms in the
adjoint measure the pressure response to changes made elsewhere in the
flow step. A pressure change on a fully refined tile could be driven by
a nearby corner or a different face. Adding these two breakdowns would
count the same pressure force twice.

## Implications for refinement

Report a spatial sensitivity alongside the force. Use a control with
the body fixed in physical space, match the accepted time steps and
wall spacing, and include placement checks where possible. The current
results support finer resolution for the smooth pressure test. They
do not certify a voxel density for transient drag on an arbitrary part.

The [wall footprint experiment](voxel-wall-footprint.md) varies which
columns receive extra resolution at fixed grid and clock. It traces
the pressure reaction to each source wall and measures surface loads
on the same physical tiles. Keep a separate hydrostatic and energy
check for any change to the masses at blocked faces.
The [pressure work study](voxel-pressure-work.md) measures that
volume directly and tests the aperture force against the standard
gradient on the same predictors through 256³.
