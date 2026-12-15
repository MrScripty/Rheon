# Physical depth of wall refinement

The bracket's drag remains sensitive to grid resolution when both grids
use the same refinement depth and nominal layer spacing. At 7.8125 mm
depth, mean drag during the 6 ms hold increases by **7.36%** from
96³ to 128³. At 15.625 mm the increase is **7.33%**. The
[three-parent method](voxel-wall-regions.md) gave 7.28% with 32
subdivisions on both grids.

The depth control is experimental and opt-in. These short laminar
transients have no measured load reference. The plate checks below
use analytical solutions to separate the effects of resolution, initial
conditions and forcing. In the [cubic-grid comparison](#refining-all-three-axes)
at 96 steps, refining from 64³ to 128³ reduces the relative velocity
error from 0.889% to 0.224% and the impulse error from +8.15% to
+1.95%. The final shear error grows from +5.97% to +26.18%.
The [acceleration study](voxel-wall-forcing.md) repeats this test
with the source inside both implicit wall stages.
The [transition study](voxel-wall-transition.md) measures how a
gradual return to the coarse grid changes velocity in each of the
first three layers, integrated force and storage.

## Reproduce the comparison

Run this pair from the repository root. For the GPU pressure and bulk
updates build with `--features cuda,parallel` and select `cuda-mg`.
The wall solve stays on the host.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
out=$(mktemp -d)
for case in control fixed
do
    run="$out/$case"
    mkdir "$run"
    options=()
    if [ "$case" = fixed ]
    then
        options+=(--strip-depth-m=.0078125)
    fi
    target/release/examples/voxel_wall_refinement cpu-mg 32 uniform \
        --edge-strips=32 "${options[@]}" --inlet=.1 --ramp-s=.006 --integrated-inlet \
        --end-time=.012 --steps=12 --history-csv="$run/history.csv" \
        --budget-csv="$run/budget.csv" --patch-loads-csv="$run/patches.csv" \
        --pressure-response-csv="$run/response.csv" --wall-regions-csv="$run/regions.csv" \
        --viscous-csv="$run/viscous.csv" --wall-units-csv="$run/units.csv" \
        > "$run/log"
    python3 -B tools/bracket_regions.py "$run" > "$run/regions.json"
done
python3 -B tools/bracket_depth.py "$out/control" "$out/fixed"
```

The [depth comparison](../../tools/bracket_depth.py) checks each
run with the [strip checker](../../tools/bracket_strips.py). It
requires identical grids, shifts, clock, strip type, subdivision count
and inlet ramp within a comparison. It checks tangential coverage on
each patch, the available depth on every refined footprint and the
first sample distance on fully covered patches. The output gives signed
changes from the first run in N. Use separate comparisons for each grid
and subdivision count. The [region checker](../../tools/bracket_regions.py)
also checks patch forces and pressure contributions by normal.

Keep all files from a run together. Both `response.csv` and
`regions.csv` record `edge-strip@0.0078125` for the fixed case.
The original margin option gives `strip@0.0078125`. The suffix is
absent for the three-parent method. The other files retain their
previous schemas and cannot identify depth on their own.

## How the depth is applied

Use `simulation.enable_edge_wall_strips_to_depth(32, depth_m)?`
or `simulation.enable_wall_strips_to_depth(32, depth_m)?` before
stepping. Both retain the [column selection](voxel-wall-strip-coupling.md#column-selection-and-memory)
of the corresponding three-parent variant. The simulation must use
one stationary mesh with a single viscous fluid on one grid. The
depth must be finite, positive and fit every accepted column.
`InvalidWallStripDepth { max_m }` reports the shallowest available
reach before either profile is published. On a wall with normal
spacing h and first wet fraction f, this reach is (2 + f) h. The
solver uses the actual staggered masses to obtain the depths.

The [partition](../../src/voxel_material/viscosity/cut/strip/partition.rs)
divides the portion between the wall and the requested depth. A fully
refined parent keeps the original layer count. In a parent crossed by
the transition, a refined length L gets max(1, round(S L / h)) equal
layers for S subdivisions. The remainder is a single volume. A
transition within 128 machine epsilons times h of a parent boundary
snaps to that boundary to prevent a roundoff sliver. All further
parents have a single volume each. All four velocities still take
part in the same implicit step.

A layer carries its own width, centre distance and interface position.
The solver interpolates the transverse slope from the physical position
of that interface. The sum of centre distances times either linear
interpolation weight on a parent is its trapezoidal integral, half
the depth of that parent. This keeps the
[shared transverse bound](voxel-wall-strip-coupling.md#stability-of-the-shared-normal-update)
valid across the unequal transition. Mass-weighted restriction,
the transpose scatter, wall reaction and energy audit are unchanged.

Both the accepted and trial profiles store enough entries per column
for the most layers needed in the first three parents. This can include
one extra entry for a short remainder. The solver checks that storage
and the reusable workspace at setup. At 96³ with 32 subdivisions,
the region and pressure diagnostics enabled, the reported host payload
fell from 452,624,196 to 426,607,332 bytes at 7.8125 mm. The device
payload remained 171,986,624 bytes.

## Hold drag on the bracket

The inlet reaches 0.1 m/s after a 6 ms smooth ramp. Each grid has a
one-metre side. Match nominal layer thickness to 1/3072 m by setting
`--edge-strips=32` at 96³ and `--edge-strips=24` at 128³. The first
cut and the last partial volume can differ from this nominal thickness.
Column counts stay at 23,560 and 44,024. The table reports mean X
force in mN during 6–12 ms. Differences use the finer grid minus the
coarser grid. The percentages use the coarser grid as denominator.

| Refined depth | 96³ | 128³ | Change | Pressure change | Shear change |
|---|---:|---:|---:|---:|---:|
| 3.90625 mm | 61.714 | 67.823 | +9.90% | +4.102 | +2.007 |
| 7.8125 mm | 64.224 | 68.952 | +7.36% | +3.509 | +1.218 |
| 11.71875 mm | 64.218 | 68.932 | +7.34% | +3.494 | +1.219 |
| 15.625 mm | 64.222 | 68.928 | +7.33% | +3.487 | +1.219 |
| Three parents | 64.234 | 68.937 | +7.32% | +3.485 | +1.219 |

At 7.8125 mm the upstream face accounts for +2.910 mN of the
pressure change. Of this, +2.232 mN comes from the adjoining cell
pressures. The direct response of that face to tangential wall force
changes by +2.342 mN. This last number describes a cause of the
pressure change and cannot be added to it.

Using 32 subdivisions on both grids gives +7.32% at 7.8125 mm.
At matched nominal spacing and 0.5 ms steps the change is +7.34%.
[Matching the upstream position](voxel-wall-strip-coupling.md#matching-the-upstream-face-within-a-cell)
using two translations gives +6.74% for the 16% wet cell and +5.18%
for the 88% wet cell. The corresponding changes in upstream pressure
are +2.298 and +2.329 mN. Other wall positions still differ.

Across 23 CPU and GPU runs, the checks covered 300 intervals and
5,370,840 patch records. The largest absolute X momentum residual
was 1.67 × 10⁻¹⁷ N·s. The largest viscous energy residual was
2.05 × 10⁻¹⁵ J. The pressure decomposition reproduced upstream
force to within 1.89 × 10⁻¹¹ N. These checks establish consistency
of the numerical accounting. The drag percentages measure sensitivity
to resolution. Determining absolute drag error requires a reference
for this geometry and flow.

## Analytical checks

Run the two studies independently. The three-dimensional density
sweep can take several minutes. Both use the CPU viscous operator,
including the two transverse components, and preserve the wall profiles
between steps. They isolate viscosity and prescribed acceleration.
Neither study advances advection or pressure.

```bash
cargo test --locked --release --lib coupled::depth::finite_plate_depth_sweep -- --ignored --nocapture
log=$(mktemp)
cargo test --locked --release --lib coupled::density:: -- --ignored --nocapture --test-threads=1 > "$log" 2>&1
python3 -B tools/wall_density.py "$log"
```

The [finite plate](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient/coupled.rs)
occupies the middle half of the domain in X and Z and extends from
0.25 to 0.50 m in Y. The compact flow uses the curl of a known
stream function with support on its upper face. The exact X force
decays as exp(−t) for t in seconds. The exact impulse integrates
that force to 12.5 ms. The velocity comparison uses the square root
of the ratio of mass-weighted squared errors to mass-weighted squared
reference speeds. Impulse and endpoint errors below are signed relative
to the analytical result. A negative value indicates an underestimate.

### Refining all three axes

Use the [cubic-grid study](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient/coupled/density.rs)
with the same one-metre box, aligned plate, original margin, 32
subdivisions, point sampling and 15.625 mm refined depth. The only
spatial change is the number of voxels per metre on all three axes.
Compare rows with equal step counts. The two 64³ runs change only
the time step. Each run starts with flat profiles inside each parent.

| Grid | Steps | Shear impulse error | Velocity error | Shear error before last acceleration | Final shear error |
|---|---:|---:|---:|---:|---:|
| 16³ | 48 | +91.057% | 5.924% | −1.945% | +2.606% |
| 24³ | 48 | +63.050% | 4.919% | −8.629% | −0.180% |
| 32³ | 48 | +41.366% | 3.602% | −12.450% | +0.065% |
| 48³ | 48 | +17.562% | 1.719% | −12.281% | +8.574% |
| 64³ | 48 | +7.970% | 0.866% | −10.437% | +18.859% |
| 64³ | 96 | +8.149% | 0.889% | −8.680% | +5.967% |
| 96³ | 96 | +4.289% | 0.428% | −6.072% | +17.065% |
| 128³ | 96 | +1.948% | 0.224% | −5.470% | +26.179% |

The impulse and velocity errors decrease on every refinement at
a given step count. The largest momentum residual in these eight
runs is below 3.35 × 10⁻¹⁷ N·s and the largest work discrepancy is
below 1.39 × 10⁻¹⁴ J. Halving the time step at 64³ slightly increases
both errors and reduces the final shear error. The small final shear
error at 32³ coincides with a 41% impulse error. Use the accumulated
load to assess momentum transfer over the transient.

The [density checker](../../tools/wall_density.py) recomputes the
two force errors and the impulse error from SI data. For absolute
errors E₁ and E₂ at densities N₁ and N₂ it reports the local order
log(E₁/E₂) / log(N₂/N₁) at fixed time step. Negative order means the
error grew between that pair of grids. A local order can be misleading
near cancellation. It is not a general accuracy guarantee.

### Varying just the normal spacing

Keep 16 cells along X and Z, use 64, 96 or 128 normal intervals per
metre and vary the first wet fraction between 16%, 88% and 100%.
Compare three fixed depths with the original three-parent method.
Each case uses 32 subdivisions per full refined parent. The 144 runs
cover the ramp, sudden start and two representations of the compact
initial velocity. The largest absolute momentum residual was below
7.52 × 10⁻¹⁴ N·s and the largest independent work discrepancy was
below 3.99 × 10⁻¹⁴ J.

For the [ramp and sudden start](voxel-wall-strip-coupling.md)
the analytical target is the flat-wall half-space solution. Average
shear over the central 0.25 m square. Use 24 intervals for the 12 ms
ramp and hold and 96 intervals for the 12.5 ms sudden start. The table
shows the largest absolute errors over the nine grid and placement
combinations at each depth.

| Refined depth | Ramp impulse | Hold impulse | Final ramped shear | Sudden-start impulse | Final sudden-start shear |
|---|---:|---:|---:|---:|---:|
| 3.90625 mm | 1.20% | 9.27% | 20.64% | 11.74% | 5.88% |
| 7.8125 mm | 1.02% | 2.49% | 3.15% | 6.90% | 10.47% |
| 15.625 mm | 1.02% | 2.45% | 2.97% | 5.10% | 9.82% |
| Three parents | 1.02% | 2.45% | 2.97% | 4.82% | 5.69% |

A transition too close to the wall can bias the load even with
finely spaced layers next to the surface. No single depth minimizes
every error. The finite plate also permits flow around the edges.
Use this comparison to identify sensitivity to the transition.

For compact flow the analytical target covers the entire plate.
Use 24 intervals. The second initialization integrates the initial
X velocity over each wet staggered volume. Both runs keep the same
pointwise acceleration, Y velocity and initially flat sublayers.
At 128 normal cells/m and 15.625 mm depth the results are as follows.

| Wet fraction | Impulse from point sample | Impulse from wet average | Final shear from point sample | Final shear from wet average |
|---|---:|---:|---:|---:|
| 16% | −1.26% | −1.32% | −5.29% | −5.51% |
| 88% | +0.97% | +2.30% | +118.20% | +118.16% |
| 100% | +2.70% | +1.96% | +116.60% | +116.36% |

Averaging improves the aligned impulse but increases its error at
88% wet fraction. At 16% the first nominal tangential velocity
sample falls below the wall, outside the source field. At this
placement the signed impulse error for the point sample moves
from −0.40% to −0.90% to −1.26% as normal density increases.
This exception is easy to miss in the worst error across positions.
Refinement of just one axis also leaves spacing along the wall fixed.

### Why final shear can diverge from the impulse

In the [3D compact-flow test](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient.rs)
the viscosity step advances the wall profiles. The final prescribed
acceleration then shifts every layer in the same parent by Δu. The
reported endpoint is the resulting instantaneous force. Each covered
area A contributes an extra μ A Δu / d to that reading, with d the
distance to the first layer centre. This change occurs after the
interval's shear impulse has already been applied. On these aligned
grids d = h/64. Holding the time step fixed while reducing h amplifies
the effect of any acceleration that remains nonzero next to the wall.

The [independent calculation](../../tools/wall_density.py) samples the
known source on the two staggered rows adjoining the upper plate.
It reconstructs the refined half areas by counting the complete
footprints with the original one-cell margin. For the remaining area
the planar gradient change is (3 Δu₁ − Δu₂/3) / h, with the samples
averaged across the two X faces. The checker integrates the source
over just the final interval and multiplies the gradient change by
viscosity and area. It needs no numerical velocities. At 64³ and
48 steps, the refined part adds 6.36980 mN and the remaining part
subtracts 0.00011 mN. This accounts for the jump between the two
endpoint readings. At 128³ and 96 steps, the final acceleration
adds 6.88121 mN. The predicted jump agrees with the measured force
difference to within 5 × 10⁻¹⁷ N across all eight cubic grids and
time steps.

### Isolating the timing of acceleration

Run the [one-dimensional experiment](../../tools/wall_acceleration.py)
with `python3 -B tools/wall_acceleration.py`. It starts from rest
with constant acceleration of 1 m/s² between a stationary plate and
a symmetry plane 0.5 m away. Density is 2 kg/m³, viscosity 0.02 Pa·s
and duration 12.5 ms. The reference uses the sine series for this
finite channel. Its final wall shear is 0.0252313252 Pa and the
impulse per area is 0.000210261044 Pa·s.

Both schedules use the aligned 15.625 mm refined region and explicit
outer viscous links. In the first schedule the acceleration increments
all velocities after the wall solve. In the second it enters both
Radau stages as a constant source. In the complex solve this adds
Δt M a to the real right-hand side. Use the two stage velocities v
and w to compute the source work Δt a M (3v + w) / 4. Each outer
cell receives the acceleration once with midpoint work. The test
checks the two real stage equations directly for a nonuniform profile.

| Cells/m | Steps | Impulse error after | Impulse error during | Final shear error after | Final shear error during |
|---|---:|---:|---:|---:|---:|
| 64 | 96 | −1.285% | −0.487% | +31.05% | −1.16% |
| 96 | 96 | −0.931% | −0.126% | +52.42% | −0.28% |
| 128 | 48 | −1.815% | −0.181% | +152.79% | −0.39% |
| 128 | 96 | −0.987% | −0.181% | +73.18% | −0.39% |
| 128 | 192 | −0.580% | −0.181% | +34.41% | −0.39% |

Across the 42 runs, including coarser grids, the peak imbalance was
below 1.64 × 10⁻¹⁶ Pa·s in momentum and 1.37 × 10⁻¹⁸ J/m² in work.
The second schedule reduced absolute impulse error in every pair.
At 16 cells/m with 192 steps it increased absolute endpoint error
from 0.35% to 3.02%. A small error on one coarse grid can result
from cancellation. The [3D follow-up](voxel-wall-forcing.md) couples
known forcing into the wall stages, preserving the same impulse and
accounting for its work once.

### Small values on distant walls

The 96-cell ramp generated tiny transverse velocities on a distant
wall. One wall impulse was about 8.11 × 10⁻³¹³ Pa·s. The CPU strip
viscosity path now allows gradual underflow for linear velocities,
forces and stresses. Geometry, mass, material and pivot checks remain
in force. The per-column momentum test includes an absolute allowance
in units of the least positive subnormal when its relative bound
underflows. The work calculation bounds underflow in dissipation
and damping separately, converts the column allowance to joules
and includes it in the combined energy check. Nonfinite values
still fail. Tests compare a scaled column and a two-step plate
with their unit-amplitude responses. These checks cover the strip
viscosity operation. Other operators retain their own arithmetic
requirements.
