# How the wall refinement footprint changes bracket drag

At 128³, moving 2,270 of 44,024 refined wall columns back to the
ordinary cut-wall treatment raised mean hold drag by 1.137 mN. At
96³ the same geometric rule moved 450 of 23,560 columns and **lowered**
drag by 0.073 mN. Limiting refinement to the interior of the faces
increased the change in drag between these two grids. Keep unrestricted
edge pairs as the control. The new selector is experimental and off
by default.

This study changes the wall treatment at fixed voxel density, then
repeats at higher density. The same object, inlet, clock and wall depth
are used on each pair. For manufactured fields with known answers,
see the [pressure](voxel-pressure-balance.md) and
[transient plate](voxel-wall-depth.md#analytical-checks) comparisons.
There is no measured drag reference for this bracket. A difference
between two grids measures sensitivity and cannot establish which
one is closer to the physical solution.

## Reproduce a pair

Build the example and choose fresh output directories. This example
uses Bash from the checkout root and CUDA multigrid. Substitute
`cpu-mg` for a CPU run.

```bash
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
out=$(mktemp -d)
for mode in full all
do
    dir="$out/$mode"
    mkdir "$dir"
    flags=(--steps=12)
    if [ "$mode" = all ]; then
        flags=(--strip-core=all --schedule="$out/full/history.csv")
    fi
    target/release/examples/voxel_wall_refinement cuda-mg 128 uniform \
        --inlet=.1 --ramp-s=.006 --integrated-inlet --end-time=.012 \
        --edge-strips=24 --strip-depth-m=.0078125 --strip-forcing "${flags[@]}" \
        --history-csv="$dir/history.csv" --budget-csv="$dir/budget.csv" \
        --viscous-csv="$dir/viscous.csv" --patch-loads-csv="$dir/patches.csv" \
        --pressure-balance-csv="$dir/balance.csv" --wall-units-csv="$dir/units.csv" \
        --wall-sources-csv="$dir/sources.csv" >"$dir/log"
done
python3 tools/bracket_wall_sources.py "$out/all" > "$out/all.json"
python3 tools/bracket_footprint.py "$out/full" "$out/all"
```

The first checker returns a summary per face and 1,824 tile records.
The second checks both raw runs and returns the signed change from the
first to the second. All CSV paths must be distinct. Keep files from
each run together. Matching clocks and column counts cannot prove
file identity.

Use 32, 24 and 16 subdivisions at 96, 128 and 192 cells/m respectively.
These give the same nominal strip spacing of 1/3,072 m with a 7.8125 mm
refinement depth. The matched 0.5 ms series requests 24 intervals at all
three densities. The 1 ms series uses 12 intervals at 96³ and 128³.
An adaptive step limit can change a requested clock. Compare the
accepted histories. The 32³ CPU and CUDA checks use 32 subdivisions
and a separate nominal spacing of 1/1,024 m.

## What the selection changes

A column advances tangential velocity on a staggered face. Two cells
support it, each contributing half a footprint. Existing tests require
intact coplanar coverage, clear normal layers and compatible velocity
samples. The selector sees only columns left after overlap rejection.
It cannot re-enable a conflict. On omitted components the ordinary
cut-wall operator supplies the missing traction.

The example uses the centred built-in L bracket on a grid divisible
by 32. A face tile is a square on a fixed 1/32 m lattice in its two
tangential coordinates. On the targeted faces both supporting cells
must lie in tiles completely inside that face. For the caps, use the
union of both rectangles. A seam between triangles or rectangles is
not a physical edge. The eligibility mask has the same dimensions
in metres on every grid. The actual retained columns also depend on
grid spacing, stencil clearance and the location of each pair.

| Option | Faces subject to this test |
| --- | --- |
| Omit `--strip-core` | None, retain all eligible pairs |
| `--strip-core=all` | All eight faces |
| `--strip-core=x`, `y`, `z` | Both signs of that normal |
| `--strip-core=front` | Upstream face at X = 0.21 m |
| `--strip-core=inner` | Inner face at X = 0.42 m |
| `--strip-core=tip` | End face at X = 0.79 m |

A more general Rust caller can use
`enable_selected_edge_wall_strips_to_depth(split, depth_m, retain)`.
The predicate receives a `WallStripFootprint` with the signed normal,
tangent, supporting cell indices and projected centres in metres.
It runs once per eligible column at setup. Returning false for all
columns fails setup. The simulation counts deliberate omissions with
`wall_strip_excluded()` separately from `wall_strip_conflicts()`.
Excluded halves join the existing *other* group in the region audit.
Keeping every column preserves its original order and trajectories.
The selector stores one index per omission and retains the layout
capacity allocated during eligibility checks.

### Independent check of the selected columns

The pressure export labels a selected run with `#core=NAME` after the
physical depth. The source file adds grid, selection, retained, omitted
and conflict counts to each accepted patch row. The checker joins
step, time, interval, patch ID and cell to the previous exports. It
checks the velocity, work and pressure budgets and the analytic clipped
face areas including caps.

The comparison also recovers the actual links from the endpoint
tangential fractions. Combine split triangles in each supporting cell,
counting their shared fraction once. On each nonperiodic row the first
incoming link is zero. Twice the component fraction minus the incoming
link determines whether a link leaves the cell. Pass that value to the
next cell. Reject orphan links and row wrapping. Clip the unrestricted
links against the analytic tile areas and require exactly the recovered
selection, including on untouched faces. This detects moving a link
while keeping the total count unchanged.

## Where pressure comes from

The surface load and the applied pressure reaction have different
definitions. The surface map measures linear pressure and interval
shear **received** by each face at a common outlet gauge. The source
map measures the contribution **originating** at that face to the
pressure reaction on the entire object. Pressure couples distant
surfaces. A source contribution is not an extra force to add to drag.

Use `enable_wall_source_audit()` in place of `enable_wall_strip_audit()`
after enabling strips and a single pressure response on a stationary,
axis-aligned, pure-fluid cut mesh with an opening. It includes the
region audit. Read `wall_source_audit()` in cut-wall order after an
accepted step. Failed or retried steps cannot publish trial data.
Extra storage includes seven f64 values per retained column and two
four-value buffers per patch. The example requires the whole-solid
response for this CSV. The Rust API can also use a selected pressure
target. Callers constructing `CutPressureResponse` exhaustively need
to supply the new `strip_transverse_n` field.

The projection uses the [pressure impulse weights](voxel-pressure-response.md)
of the chosen force. For a primary sample with velocity change Δu the
force contribution is w Δu / Δt. For an equal and opposite transverse
impulse J it is (w₁ J/m₁ − w₂ J/m₂) / Δt. The two masses can differ.
Record these impulses before different columns update the same normal
velocity. Independently project the resulting velocity changes after
assembly. The latter is `strip_transverse_n` grouped by normal axis.
Its repeated CSV value `normal_transverse_n` is checked once per axis
per step. Do not sum that repeated column.

| Source field | Contribution to the selected pressure force in N |
| --- | --- |
| `fallback_n` | Explicit wall traction on uncovered fractions |
| `wall_n` | Direct implicit wall link, already included in `primary_n` |
| `primary_n` | Actual change in the four tangential velocities, including forcing reset |
| `transverse_n` | Three signed pairs of impulses on shared normal samples |

Split each column equally between its supporting cells and use the
patch area divided by nominal full face area within each cell. Allow
for clipping tolerance and roundoff in shared velocity accumulation.
The bracket checker requires agreement within 2 × 10⁻¹³ N absolute or
2 × 10⁻¹¹ relative for each axis and accepted interval.

The direct term is fallback plus wall. Internal tangential transfer is
primary minus wall. All wall sources together are fallback plus primary
plus transverse. Subtract that sum from the viscous pressure response
for the remaining viscous term. Prior velocity, advection, prescribed
openings, body force and the solve residual complete the reaction.

## Results

The fluid has density 1 kg/m³ and dynamic viscosity 0.001 Pa·s.
The integrated inlet reaches 0.1 m/s at 6 ms. All reported changes are
signed +X, time weighted over 6–12 ms. Surface drag is the sum of
surface pressure and shear. At 1 ms steps the unrestricted 96³ to
128³ drag change was +4.705 mN (+7.36%). With the core restriction on
every face, it was +5.915 mN (+9.27%).

### Isolating the wall groups

Each row changes only the named group from the unrestricted case at
128³ and 1 ms steps. The upstream column is the pressure change on
the receiving face at X = 0.21 m.

| Selected group | Omitted columns | Upstream mN | Surface pressure mN | Shear mN | Drag mN | Applied pressure mN |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Upstream | 222 | +0.1310 | +0.1310 | −0.0002 | +0.1308 | +0.1186 |
| Inner X | 111 | +0.0143 | +0.0508 | +0.0008 | +0.0517 | +0.0488 |
| Tip | 222 | +0.0143 | +0.0621 | +0.0003 | +0.0624 | +0.0543 |
| All X | 555 | +0.1596 | +0.2439 | +0.0009 | +0.2449 | +0.2217 |
| All Y | 555 | +0.1356 | +0.2033 | +0.0935 | +0.2968 | +0.1838 |
| Both Z caps | 1,160 | +0.2573 | +0.3455 | +0.2458 | +0.5913 | +0.3269 |
| All eight | 2,270 | +0.5544 | +0.7959 | +0.3410 | +1.1369 | +0.7355 |

The largest individual group effect came from the two caps. Changing
their treatment alone raised the pressure force on the upstream face
by nearly twice as much as changing the upstream face alone. The
three independently measured axis effects sum to +1.133 mN of drag,
within 0.004 mN of the combined experiment. Individual reruns change
the flow, so exact superposition is not expected.

At 96³, selecting either the front or the inner X face removed no
columns. The tip accounted for all 83 X omissions. The Y and Z
selections removed 83 and 284 columns respectively. Their individual
drag changes were −0.047 and −0.026 mN. At 32³ all choices tested
retained the same 2,292 columns. The 32³ control exercises the
selection and reporting paths without a physical change.

### What changes the applied pressure reaction?

For the unrestricted 96³ to 128³ refinement at 1 ms the applied
pressure reaction increased by 3.458 mN. The previous
[pressure audit](voxel-pressure-balance.md) measured +0.319 mN
from internal strip transfer. The more detailed audit splits it into
+0.249 mN tangential and +0.070 mN transverse contributions.

At fixed 128³, restricting all eight faces shifted the direct implicit
wall response by −3.622 mN and the explicit fallback by +4.205 mN.
The sum of those large, opposing terms was +0.583 mN. Internal
tangential transfer changed by −0.069 mN, transverse transfer by
−0.018 mN, other viscous terms by +0.232 mN and transport by
+0.007 mN. Together these explain +0.735 mN of applied pressure
change. The surface pressure change was +0.796 mN. This comparison
does not justify dropping transverse strain.

### Matched time steps across three grids

At 0.5 ms the same sign change persists between 96³ and 128³.

| Cells/m | Columns retained before → after | Drag before mN | Drag after mN | Pressure change mN | Shear change mN | Drag change mN |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 96 | 23,560 → 23,110 | 63.782 | 63.705 | +0.019 | −0.096 | −0.077 |
| 128 | 44,024 → 41,754 | 68.468 | 69.568 | +0.775 | +0.326 | +1.101 |
| 192 | 99,436 → 95,124 | 71.252 | 73.531 | +1.564 | +0.716 | +2.280 |

As the grid gets finer, unrestricted drag changes by +7.35% then
+4.07%. With the restriction it changes by +9.20% then +5.70%.
The relative grid increments also differ. The results do not give
a formal order of convergence. The selected treatment removes 1.91%,
5.16% and 4.34% of the eligible columns on these grids. Its effect on
drag keeps growing from 128³ to 192³ even as that fraction falls.
Counts alone cannot describe the effect of where refinement ends.

### Loads on fixed physical areas

Use the intersection of complete, fully refined tiles across **all**
runs at 96, 128 and 192 cells/m, including every selection. Both
tangential fractions must equal one on every fragment. This leaves
922 interior tiles covering 0.90039 m² or 63.42% of the bracket.
The remaining 902 tiles form the transition region. This is a stricter
intersection than the unrestricted four-grid study. Use the same
partition on both sides of every comparison here.

| Grid and step | Region | Change in pressure mN | Change in shear mN | Change in direct response mN |
| --- | --- | ---: | ---: | ---: |
| 96³, 1 ms | Interior | −0.0078 | +0.0079 | +0.0066 |
| 96³, 1 ms | Transition | +0.0281 | −0.1013 | −0.1837 |
| 128³, 1 ms | Interior | +0.4289 | +0.0099 | +0.0077 |
| 128³, 1 ms | Transition | +0.3670 | +0.3312 | +0.5758 |
| 128³, 0.5 ms | Interior | +0.4151 | +0.0095 | +0.0074 |
| 128³, 0.5 ms | Transition | +0.3597 | +0.3163 | +0.5532 |
| 192³, 0.5 ms | Interior | +0.8482 | −0.0042 | −0.0042 |
| 192³, 0.5 ms | Transition | +0.7153 | +0.7205 | +1.1033 |

At 192³ the transition region accounts for 62.98% of the drag change.
Almost all of the direct response change originates there. Yet the
192 common interior tiles on the upstream face alone receive an
additional 0.638 mN of pressure load. The source map is a projection
onto the whole-object reaction. It cannot assign the response of one
individual receiving tile to a particular source tile.

### Verification and limits

The 26 runs cover 384 accepted intervals and 8,539,392 patch rows.
Summed primary plus transverse terms agree with the corresponding
strip response within 8.37 × 10⁻¹⁶ N per normal. The largest difference
between projected transverse impulses and the response of the shared
velocities after assembly is below 3.04 × 10⁻¹⁸ N. The largest
discrepancy between the applied reaction and the independent momentum
audit is below 6.22 × 10⁻¹⁵ N. The signed prediction residual stays below
1.15 × 10⁻¹¹ N in magnitude. These check the accounting and leave
the spatial error in the flow unresolved.

In the 32³ check the CPU and CUDA pressure reactions agree within
9.27 × 10⁻¹³ N. All six earlier exports for each of six repeated
unrestricted cases match byte for byte with patch tracing enabled.
Both the CPU and CUDA checks use host-side wall integration. The
optional source data increases memory and output volume. Save it
for comparisons that need individual wall contributions.

The [graded wall follow-up](voxel-graded-wall.md) tests a band of
ordinary traction between refined columns against a known transient
plate solution. It also tests keeping fewer layers on the same
columns and repeats the bracket and cap comparisons.
