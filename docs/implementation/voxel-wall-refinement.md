# Refining the flow around a fixed wall

Use a smaller grid with half the cell spacing around the solid when
[wall shear changes with grid spacing](voxel-validation.md#endpoint-stress-on-the-simulated-bracket).
The experimental Rust API and headless example support a fixed buffer
or automatic outward growth. The desktop still runs single-grid scenes.

The comparisons below use full-cell wall traction. For the optional
`--planar-traction` method, see the [matched grid comparisons](voxel-planar-traction.md#coupled-grids).
Use the same wall method and timestep schedule on both grids.
[Wall strips](voxel-wall-strip-coupling.md) are available only with
`uniform` in this example.

**On the periodic bracket, start with four coarse cells of padding and
[enable feedback](voxel-interface-momentum.md).** The latest two-way
solver shares advective momentum at every stage. Use the
[interface study](voxel-interface-momentum.md) for its pressure and force
comparisons. The two-way measurements below use the earlier independent
advection setting for reproducibility. With incremental pressure in
that earlier study,
the wall shear field differed from uniform 128³ by 0.051% in the
area-weighted vector norm. The earlier centered, one-way comparison
below reached 0.734% at eight cells. Use the matching uniform reference
for each scheme. The choice depends on the geometry and flow.
Check both the wall field and integrated loads against a larger buffer
and a finer uniform grid before drawing conclusions.

## Reproduce the comparison

The first experiment uses the original one-way centered scheme.

Run from the repository root with the [CUDA prerequisites](voxel-128.md).
The example and report writer use fresh output paths. For CPU runs,
build with `--features parallel` and use `cpu-mg`. A quick CPU check
is `cargo run --locked --release --example voxel_wall_refinement -- cpu-mg 16 2 --steps=6`.

```bash
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
export RAYON_NUM_THREADS=8
mkdir -p .generated
out=$(mktemp -d .generated/wall-refinement.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
"$solver" cuda-mg 128 uniform --wall-csv="$out/uniform.csv"
for pad in 2 4 8
do
    "$solver" cuda-mg 64 "$pad" --wall-csv="$out/pad$pad.csv"
done
"$solver" cuda-mg 64 2 --grow=8,0.0005 --wall-csv="$out/growing.csv"
python3 tools/compare_bracket_walls.py --edge 128 --output "$out/bracket.html" \
    "$out/uniform.csv" "Adaptive=$out/growing.csv" "Fixed 2=$out/pad2.csv" \
    "Fixed 4=$out/pad4.csv" "Fixed 8=$out/pad8.csv"
echo "$out/bracket.html"
```

Open the printed HTML path in a browser. Select **Vector difference** to
see the magnitude of the change in shear vector at each point. Use the
pointer or arrow keys on either map. The shared scales stay fixed across
the runs. The maps cover the inner rectangular face at x = 0.42 m,
0.42 < y < 0.79 m and 0.28 < z < 0.72 m. The score covers the entire part.

The [example](../../examples/voxel_wall_refinement.rs) also accepts a
single closed mesh path in the unit cube. The report generator is specific
to the supplied [bracket](../../examples/scenes/cut-bracket.obj).
Use a parent edge of 8–128, at least two parent cells of padding, and
`--steps=N` for 1–4096 nominal intervals. Stability limits may shorten
steps. The example caps solver payloads at 2 GiB each for host and device.
An allocation or geometry limit can rule out a requested refinement.

## Bracket measurements

One run per configuration on a GeForce RTX 5090 Laptop GPU with CUDA
multigrid, CUDA bulk updates and eight Rayon threads. The 1 m periodic
cube starts at rest with density 1 kg/m³, dynamic viscosity 0.001 Pa·s
and acceleration 1 m/s² along X. Centered SSPRK3 advances momentum.
Each run accepted 32 equal steps through 0.0625 s. Each nested run
uses a 64³ parent. The fine spacing matches the uniform 128³ reference.

| Padding in parent cells | Final fine grid | Step time total (s) | Final host / device arrays (MB) | Relative shear vector L₂ | Inner mean (mPa) |
|---|---|---:|---:|---:|---:|
| Uniform reference | 128³ | 68.33 | 829 / 407 | 0 | 4.388 |
| Fixed 2 | 84 × 84 × 68 | 43.81 | 297 / 144 | 2.494% | 4.474 |
| Fixed 4 | 92 × 92 × 76 | 49.21 | 362 / 176 | 1.412% | 4.441 |
| Adaptive, 2 to 8 allowed | 100 × 100 × 76 | 54.18 | 408 / 199 | 1.402% | 4.439 |
| Fixed 8 | 108 × 108 × 92 | 64.79 | 531 / 260 | 0.734% | 4.418 |

Times include growth, exclude initial construction and CSV export, and
are subject to shared system load. MB denotes 10⁶ bytes. The table counts
retained solver arrays on both grids. During growth the old and replacement
blocks coexist until commit. Peak memory also depends on construction
scratch, runtime, allocator, driver and other application storage.

The [comparison script](../../tools/compare_bracket_walls.py) matches
25,694 surface patches by centroid and normal rounded to ten decimal
places, checks area and time, and compares endpoint shear from the wall
operator. It ignores the optional quadratic estimates. The percentage
is `100 sqrt(Σ A |τ − τref|² / Σ A |τref|²)`. The inner mean is the
area average of the magnitudes over 0.1628 m². Map bins use area weights
when several triangles contribute to one cell.

| Padding | X pressure impulse (mN·s) | X viscous impulse (mN·s) | Peak shear (mPa) |
|---|---:|---:|---:|
| Uniform 128³ | 4.27643 | 0.166817 | 19.145 |
| Parent 64³ alone | 4.19702 | 0.108465 | 11.731 |
| Fixed 2 | 4.50991 | 0.169632 | 19.604 |
| Fixed 4 | 4.41072 | 0.168492 | 19.410 |
| Adaptive | 4.41368 | 0.168741 | 19.412 |
| Fixed 8 | 4.34626 | 0.167712 | 19.284 |

Impulses sum the reported force times accepted step length. Peak shear
is the maximum reported during the viscous updates across all patches
and steps. It samples a different state from the endpoint CSV. Adaptive
pressure impulse differed by +3.21%, viscous impulse by +1.15% and peak
shear by +1.40%. The parent had a smaller pressure impulse discrepancy
in absolute terms. Resolving the wall alone does not guarantee a better
pressure field. The uniform run is a numerical reference. Sharp edges,
layer resolution and physical validity of the loads remain open issues.

## Incremental pressure comparison

Add `--momentum=incremental` to both the uniform and nested commands.
The example defaults to centered transport. Its `domain_reaction_ns`
and `surface_minus_domain_ns` refer to the complete periodic grid,
which is the parent in a nested solve. A child-only momentum integral
would omit transport across artificial boundaries.

```bash
mkdir -p .generated
out=$(mktemp -d .generated/pressure.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
for mode in incremental centered
do
    "$solver" cuda-mg 128 uniform --momentum="$mode" --wall-csv="$out/$mode.csv"
    "$solver" cuda-mg 64 2 --grow=8,0.0005 --momentum="$mode" --wall-csv="$out/$mode-nested.csv"
done
python3 tools/compare_bracket_walls.py --edge 128 --output "$out/bracket.html" \
    "$out/incremental.csv" "Adaptive incremental=$out/incremental-nested.csv" \
    "Uniform centered=$out/centered.csv" "Adaptive centered=$out/centered-nested.csv"
```

At the same endpoint with 32 intervals, use uniform incremental pressure
as the reference for all three comparisons below. Earlier tables on this
page use uniform centered pressure.

| Run | Whole surface vector L₂ difference | Inner face mean (mPa) |
|---|---:|---:|
| Uniform incremental | 0 | 4.267 |
| Adaptive incremental | 1.595% | 4.328 |
| Uniform centered | 1.799% | 4.388 |
| Adaptive centered | 3.123% | 4.439 |

With incremental pressure the one-way adaptive run grew in Y on step 5, X on
step 6, Z on step 13, then both X and Y on step 20. It finished with
the same 100 × 100 × 76 extent as the centered case. On each expansion
the replacement block takes one full pressure solve. Its following
steps accumulate corrections in the new gauge. The largest divergence
after transfer was 5.11 × 10⁻¹⁰ s⁻¹. The largest interface flux discrepancy
was 8.48 × 10⁻²² m³/s or less, after parent flux corrections of at most
1.37 × 10⁻¹⁴ m³/s. No axis reached the padding cap.

The fine pressure impulse was 4.43429 mN·s (+3.28%), shear impulse
0.177511 mN·s (+0.54%) and peak shear 20.243 mPa (+1.73%) relative
to the [uniform incremental result](voxel-validation.md#incremental-pressure-on-the-bracket).
Changing the pressure split alone did not resolve the pressure impulse
discrepancy. Compare the two uniform runs to isolate pressure splitting.
Compare the adaptive and uniform runs with the same pressure scheme to
assess the effect of nesting. The measurements above do not establish
an external drag or wall stress reference.

## Two-way bracket study

This study isolates the initial pressure exchange. The examples below
use `--independent-advection` to reproduce the earlier two-way solver.
To repeat the earlier adaptive comparison, set `--refresh-passes=0`
as shown. For the current defaults see the [interface study](voxel-interface-momentum.md).

The following comparison uses incremental pressure, a 64³ parent, 2:1
local refinement and 32 accepted steps to 62.5 ms. Compare the fixed
runs first. All use the same 92 × 92 × 76 block at every step.
The adaptive runs use the same starting buffer of two cells, maximum of
eight and 0.5 mm/s trigger. Their growth indicators differ.

```bash
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
export RAYON_NUM_THREADS=6
mkdir -p .generated
out=$(mktemp -d .generated/two-way.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
run_bracket() {
    name=$1
    shift
    "$solver" cuda-mg "$@" --momentum=incremental \
        --wall-csv="$out/$name.csv" --history-csv="$out/$name.history.csv"
}
run_bracket uniform 128 uniform
run_bracket one-way-fixed 64 4
run_bracket two-way-fixed 64 4 --two-way --independent-advection
run_bracket one-way-adaptive 64 2 --grow=8,0.0005
run_bracket two-way 64 2 --grow=8,0.0005 --two-way --independent-advection --refresh-passes=0
run_bracket lagged 64 2 --grow=8,0.0005 --two-way --independent-advection --startup-passes=0 --refresh-passes=0
run_bracket fixed-lagged 64 4 --two-way --independent-advection --startup-passes=0
python3 tools/compare_bracket_walls.py --edge 128 --histories --output "$out/bracket.html" \
    "$out/uniform.csv" "Two-way fixed=$out/two-way-fixed.csv" \
    "Two-way adaptive=$out/two-way.csv" "One-way fixed=$out/one-way-fixed.csv" \
    "One-way adaptive=$out/one-way-adaptive.csv" \
    "Lagged adaptive=$out/lagged.csv" "Lagged fixed=$out/fixed-lagged.csv"
echo "$out/bracket.html"
```

Open the HTML file locally. The view starts at the first accepted
interval. **Force balance across runs** shows the signed difference
in surface force against uniform and the gap between surface force
and momentum reaction within each run. Choose a row or a run under
**Refinement** to switch the plot and map. The percentages above the
plot compare total, pressure and viscous loads separately against
uniform. The L₂ difference weights each force sample equally. The
signed impulse change includes each interval's duration. A percentage
is unavailable when its reference is zero. A small total difference
may hide offsetting changes in pressure and shear.

Use **Compare** to plot pressure, viscous, total or inferred forces.
Inspect an interval with **First step**, **Last step**, the slider or
the chart. Each plateau spans one interval.
**Jump to largest difference** finds the step with
the largest absolute difference between the two displayed values.
**Surface minus reaction** compares the wall integral
with the change in fluid momentum. Both shear maps always show the
endpoint. Use `--histories` only with a `NAME.history.csv` beside each
`NAME.csv` wall file from the same run. The reader checks interval
clocks and the endpoint. Keep each study in a fresh directory to avoid
mixing simulations with identical clocks. Without this option only
the wall exports are read.

| Run | X pressure impulse (mN·s) | X viscous impulse (mN·s) | Peak shear (mPa) | Surface shear vector L₂ difference | Surface impulse gap |
|---|---:|---:|---:|---:|---:|
| Uniform 128³ | 4.29353 | 0.176554 | 19.898 | 0 | −0.194% |
| One-way fixed | 4.43710 | 0.178498 | 20.198 | 1.498% | +7.287% |
| Two-way fixed, lagged | 4.29198 | 0.176576 | 19.895 | 0.046% | −0.152% |
| Two-way fixed, two passes | 4.29084 | 0.176547 | 19.895 | 0.051% | −0.208% |
| One-way adaptive | 4.43429 | 0.177511 | 20.243 | 1.595% | +7.203% |
| Two-way adaptive, earlier restart | 4.29766 | 0.176139 | 19.917 | 0.136% | +0.139% |
| Two-way adaptive, lagged | 4.29329 | 0.176602 | 19.893 | 0.050% | −0.124% |
| Two-way adaptive, two passes | 4.29126 | 0.176558 | 19.893 | 0.051% | −0.198% |

For the fixed block, feedback changed the pressure impulse discrepancy
from +3.344% to −0.063% with the two startup passes. The viscous
impulse discrepancy changed from +1.101% to −0.004%. These percentages
refer to uniform 128³ in this experiment.
Use **surface impulse gap** for a separate internal consistency check.
The domain starts at rest with unit density and unit X acceleration.
Integrate `Vwet (t − (u_left + u_right)/2)` over every fine cell and only
those parent cells outside the block. The gap divides the difference
between pressure plus shear impulse and this independent reaction by
the reaction. The uniform run uses all its wet cells. For a partial
block the example prints `composite_reaction_ns`. The separately printed
`domain_reaction_ns` uses the whole coarse state, including its overlap.

### Transient force checks

The first column of differences below uses the norm of the 32 total
surface force differences divided by the norm of the uniform force
history. Each force is the sum of pressure and shear in X. The last
column uses the largest absolute difference between the surface force
and the change in composite reaction impulse divided by the step length.
This includes any momentum change when a block grows.

| Run | Relative force L₂ difference | Largest force difference from uniform (mN) | Largest internal force gap (mN) |
|---|---:|---:|---:|
| Uniform 128³ | 0 | 0 | 0.172 |
| One-way fixed | 3.442% | 3.457 | 7.467 |
| Two-way fixed, lagged | 0.163% | 0.564 | 1.158 |
| Two-way fixed, two passes | 0.087% | 0.114 | 0.162 |
| One-way adaptive | 3.277% | 2.957 | 6.970 |
| Two-way adaptive, earlier restart | 0.320% | 0.999 | 2.236 |
| Two-way adaptive, lagged | 0.264% | 0.999 | 1.591 |
| Two-way adaptive, two passes | 0.097% | 0.163 | 0.389 |

### First-step pressure exchange

At rest there is no pressure history. With zero passes the initial
predictions on both levels respond to the same uniform acceleration.
The parent barely feels the fine geometry until the next interval.
The default two-way startup solves for pressure on both levels twice
in scratch before the ordinary projections. This supplies the fine
pressure response at the same physical time. See the [transfer
equations](#pressure-and-velocity-transfer).

The initial X forces below are in mN. Each run uses a 1.953125 ms
interval, starts at rest and has zero initial viscous force. The
uniform 128³ surface force is 65.46472 mN and its momentum reaction
is 65.56474 mN. The zero-pass row is the lagged control. Use
`--two-way --independent-advection --startup-passes=N` to repeat a row.

| Extra projection pairs | Adaptive surface | Adaptive gap | Fixed surface | Fixed gap |
|---:|---:|---:|---:|---:|
| 0 | 66.46421 | +1.59059 | 66.02858 | +1.15829 |
| 1 | 65.44195 | −0.16699 | 65.45810 | −0.12866 |
| 2 | 65.46303 | −0.13151 | 65.46251 | −0.11889 |
| 3 | 65.46276 | −0.13199 | 65.46248 | −0.11896 |
| 8 | 65.46276 | −0.13197 | 65.46248 | −0.11896 |

Two passes brought both surface forces within 0.003 mN of the uniform
value. Further passes changed the result by less than 0.001 mN on this
part. For the two-cell buffer the maximum change in a covered parent
speed fell from 2.24 × 10⁻³ m/s on the first pass to 3.27 × 10⁻⁵ on
the second and 7.02 × 10⁻⁷ on the third. At coarser parent resolutions
the remaining force gap varied. At 16³ its magnitude fell from 13.843
to 0.885 mN after two passes. At 32³ it fell from 1.189 to 0.002 mN.

On the 64³ parent, the largest absolute difference from uniform moved
to step 2 for the adaptive block and step 32 for the fixed block. Their largest
internal gaps occurred on steps 8 and 16 respectively.

There is a tradeoff. In the adaptive run the signed pressure impulse
difference changed from −0.00570% to −0.05301%. The earlier positive
startup discrepancy had offset later negative differences. The endpoint
shear difference rose from 0.04990% to 0.05127%. The smaller history
norm and smaller first-step imbalance do not establish greater accuracy
for every quantity or geometry.

### Force balance during expansion

In the interactive report select **Two-way adaptive** and expand
**Force balance during expansion**. Choose **Step 8** or **Step 14**
to inspect **Surface minus reaction**. The example uses the unmodified
total gap for all summary statistics. Only the breakdown separates the
following contributions.

- **Momentum jump** measures fluid momentum immediately after transfer
  minus momentum immediately before it, at the same physical time.
  In Rust, `transfer_momentum_change_ns` contains three components in
  N·s on growth steps and is `None` when the block stays fixed.
- **Transfer / Δt** divides the X jump by the accepted interval.
  A positive fluid momentum jump increases the measured surface
  force minus momentum reaction by this amount.
- **Advance gap** subtracts the transfer contribution from the total
  gap. It still includes discretization, projection, interface and
  wall reconstruction effects. The history CSV appends `transfer_x_ns`.
  Older histories retain their force plots and expansion markers,
  with the transfer breakdown unavailable.

The runs below used identical growth steps, geometry and pressure
scheme. The first two are earlier development controls. The third
and fourth isolate the effect of startup with the current transfer.

| Method | Step 8 gap (mN) | Step 14 gap (mN) | Largest absolute X momentum jump (N·s) | Pressure impulse difference vs uniform |
|---|---:|---:|---:|---:|
| Restart fine pressure | +2.04780 | +2.23609 | 4.51 × 10⁻⁸ | +0.09621% |
| Carry fine pressure | −0.39891 | −0.15069 | 4.51 × 10⁻⁸ | −0.00577% |
| Carry pressure and balance momentum, lagged | −0.38862 | −0.14820 | 2.17 × 10⁻¹⁹ | −0.00570% |
| Carry pressure and balance momentum, two passes | −0.38868 | −0.14793 | 6.51 × 10⁻¹⁹ | −0.05301% |

Before these changes, the velocity transfer alone contributed
+0.02309 mN and +0.00844 mN on the two growth steps. Preserving
pressure gradients removed most of the discrepancy. Balancing
momentum reduced the transfer contribution to roundoff on this
block. With two startup passes the remaining gaps were −0.563% and
−0.208% of the respective momentum reactions. On the same two steps the surface
force differed from the uniform 128³ result by −0.0874 mN and
−0.0282 mN. Agreement with a numerical reference and internal force
balance measure different properties.

### Sensitivity to timestep size

The transfer comparison below used lagged startup. Repeat the
adaptive command with `--startup-passes=0 --refresh-passes=0` and fresh files for
`--steps=16`, `--steps=32` and `--steps=64`. Stability limits shortened
the requested steps in the first pair of runs. Within each pair
the accepted times and growth events matched exactly. Only expansion
steps contribute to the gaps below.

| Requested intervals | Accepted | Growth steps | Worst gap with pressure restart (mN) | Worst gap with current transfer (mN) | Worst current gap relative to reaction |
|---:|---:|---|---:|---:|---:|
| 16 | 26 | 6, 7, 11 | 2.283 | 0.523 | 0.752% |
| 32 | 32 | 8, 14 | 2.236 | 0.389 | 0.563% |
| 64 | 64 | 15, 26 | 2.215 | 0.222 | 0.322% |

The maximum expansion gap fell in every pair. This does not ensure
a smaller signed impulse gap over the complete run. For 64 intervals
that gap went from −0.070% to −0.185%. Positive and negative force
discrepancies can cancel over time. With lagged startup the initial
gap was +1.591 mN in all three cases.

With two startup passes the initial gap was −0.132 mN at all three
step sizes. Each run matched its lagged counterpart in accepted times,
step lengths and expansion events. The largest absolute gap during
growth was 0.524, 0.389 and 0.221 mN respectively. The full histories
include other effects. In the run requesting 16 intervals the last
step shortened from 2.477 to 0.579 ms to reach the endpoint. Its gap
was −1.020 mN without an expansion. The [matched timestep study](#matched-timestep-study)
below repeats it with a fixed block and a uniform control.

### Block extent and cost

The two-way adaptive grid grew in X and Y on step 8 and Z on step 14.
It finished at 92 × 92 × 76. Transfer divergence stayed below
3.23 × 10⁻¹⁰ s⁻¹. Across both coupled cases the largest difference in
interface rates after closure was 8.48 × 10⁻²² m³/s or less. The maximum
parent rate correction was below 1.52 × 10⁻¹⁴ m³/s. The final pair
retained 362 MB of host arrays and 176 MB of device arrays, compared
with 829 MB and 407 MB for uniform 128³. Growth also needs temporary
space for the old block. The coupling reuses the pressure destination
for scratch and adds no grid arrays.

The 32-step adaptive comparison with history export took 55.81 s
with zero startup passes and 56.63 s with two. In a separate timing
probe the first two intervals together took 2.43 s and 3.49 s,
respectively. Both comparisons used six Rayon threads on the same
GPU. These are single measurements under shared load. In that comparison the extra work
was confined to the first interval and any retries of that interval.

A prior timing pass on the same GPU with six Rayon threads and other
workloads active took 96.78 s for uniform, 50.00 s and 42.88 s for
one-way and two-way fixed, and 56.83 s and 50.62 s for the two growing
runs. These elapsed step-loop measurements preceded the new transfer
method and excluded history export.
The runs with histories also integrate the momentum field on every
step. Timing varies with system load, projection iteration counts and
the evolving grid. These data do not establish an isolated speedup
from feedback.

## Matched timestep study

When a long interval is followed by a short one, the pressure accepted
on the long step can give a poor prediction of the next fine pressure.
Use the same clock for all runs to separate this effect from motion of
the interface. The two-way default refreshes pressure on a step size
change or expansion. The controls below keep both startup passes and
disable subsequent refreshes.

```bash
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
export RAYON_NUM_THREADS=6
mkdir -p .generated
out=$(mktemp -d .generated/matched.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
solve_bracket() {
    name=$1
    shift
    "$solver" cuda-mg "$@" --momentum=incremental \
        --wall-units-csv="$out/$name.csv" --history-csv="$out/$name.history.csv"
}
solve_bracket reference 128 uniform --steps=16
clock="$out/reference.history.csv"
solve_bracket newadaptive 64 2 --grow=8,0.0005 --two-way --independent-advection --schedule="$clock"
solve_bracket newfixed 64 4 --two-way --independent-advection --schedule="$clock"
solve_bracket nonrefresh 64 2 --grow=8,0.0005 --two-way --independent-advection --schedule="$clock" --refresh-passes=0
solve_bracket lagged 64 4 --two-way --independent-advection --schedule="$clock" --refresh-passes=0
python3 tools/compare_bracket_walls.py --edge 128 --histories --output "$out/bracket.html" \
    "$out/reference.csv" "Adaptive · refresh=$out/newadaptive.csv" "Fixed · refresh=$out/newfixed.csv" \
    "Adaptive · previous=$out/nonrefresh.csv" "Fixed · previous=$out/lagged.csv"
echo "$out/bracket.html"
```

`--schedule` takes the accepted intervals from a history instead of
`--steps`. Choose `--end-time=SECONDS` on all runs to change the default
0.0625 s. Each solve must pass its own stability and pressure checks.
An interval shortened by a limiter or retry, or an endpoint that differs
from the file, stops the comparison. Discard incomplete outputs. Only
the clock is replayed. Each run produces independent forces.

On the RTX 5090 Laptop GPU the 16 nominal steps became 25 intervals of
2.476831676 ms and one of 0.579208098 ms. The fixed block never changed
size. Both adaptive runs grew at intervals 6, 7 and 11. All 26 accepted
times and step lengths matched exactly in all five histories. The gap
below is surface force minus the force inferred from fluid momentum.
The second difference compares the two surface force measurements.
Values are raw X forces in mN.

| Grid | Final gap | Largest absolute gap | Final force minus uniform | Relative force history L₂ difference |
|---|---:|---:|---:|---:|
| Uniform 128³ | −0.2238 | 0.2238 | 0 | 0 |
| Fixed, previous pressure | −1.0182 | 1.0182 | −0.4467 | 0.1459% |
| Fixed, refresh | −0.1927 | 0.1927 | −0.1343 | 0.0880% |
| Adaptive, previous pressure | −1.0198 | 1.0198 | −0.4454 | 0.1619% |
| Adaptive, refresh | −0.1940 | 0.2837 | −0.1329 | 0.1103% |

The fixed block isolates the effect of the pressure exchange on the
short final interval. The uniform result also has a residual. A smaller
internal gap by itself cannot establish improved physical accuracy.
At 32 equal steps refreshing on growth reduced the largest adaptive
gap from 0.389 to 0.260 mN, but the gap at step 14 grew in magnitude
from 0.148 to 0.260 mN. The pressure impulse difference from uniform
changed from −0.0530% to −0.0534%. Further checks should include time
refinement, pressure synchronization and momentum transport across
the interface.

Select **Last step** and **Surface minus reaction** for the final gap.
Use **Y+** under **Wall maps** to compare the dimensionless spacing on
a common scale. The map is available when all runs include complete
wall units. The map and summary always sample the accepted endpoint,
even while the force plot shows an earlier interval. The uniform case
gave an area mean of 0.63151 and a peak of 1.03179 across 25,694
patches. The adaptive case with refresh gave 0.63145 and 1.03216.
See [wall units](voxel-wall-units.md) for the sample definition.

## Open bracket

For a single-fluid through-flow, supply the speed at the low X face in
m/s. The example uses 0 Pa at high X, free slip on the transverse faces,
no gravity and centered momentum. It uses the same 1 kg/m³ fluid and
0.001 Pa·s dynamic viscosity as the periodic experiment. Pressure and
velocity reservoirs supply this fluid on any inflow, including outlet
backflow. The desktop's short Water/Air example uses different physics.

Use `--ramp-s=0.006` with `--inlet=0.1` to start from rest and reach
the target in 6 ms. Add `--integrated-inlet` to transport the
[mean prescribed speed](voxel-integrated-inlet.md) over each actual
timestep. Add `--budget-csv` to measure impulse on each accepted step.
For a fixed or growing fine block the [composite audit](voxel-composite-momentum.md)
includes momentum transfer, partial coverage of the inlet and the
interface impulses. Uniform runs can also export
[force contributions by face](voxel-bracket-faces.md) with `--patch-loads-csv`.
Use `--translate-cells=0,0.5,0` to move the solid half a parent cell
along Y. On uniform grids, `--viscous-csv` records placement and work
for the [alignment comparison](voxel-bracket-alignment.md).
A partial two-way block refreshes the pressure
through the first constant-speed interval. For the single-grid momentum
audit and a matched comparison with projected startup, see the
[inlet study](voxel-inlet-startup.md).

```bash
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
export RAYON_NUM_THREADS=6
mkdir -p .generated
out=$(mktemp -d .generated/through-flow.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
"$solver" cuda-mg 48 uniform --inlet=0.1 --steps=12 --end-time=0.012 \
    --history-csv="$out/reference.history.csv" --wall-units-csv="$out/reference.csv"
for mode in cpu-mg cuda-mg
do
    "$solver" "$mode" 24 2 --two-way --independent-advection --inlet=0.1 --grow=6,0.0005 \
        --end-time=0.012 --schedule="$out/reference.history.csv" \
        --history-csv="$out/$mode.history.csv" --wall-units-csv="$out/$mode.csv"
done
python3 tools/compare_bracket_walls.py --edge 48 --histories --output "$out/open.html" \
    "$out/reference.csv" "Adaptive CUDA=$out/cuda-mg.csv" "Adaptive CPU=$out/cpu-mg.csv"
echo "$out/open.html"
```

In this 12 ms test the child expanded from 36 × 36 × 32 to 44 × 44 × 40
at step 2. A 1 m² inlet at 0.1 m/s supplied 0.0012 m³. Both adaptive runs
discharged that volume with zero backflow. The largest absolute
per-step volume discrepancy was 5.83 × 10⁻¹⁹ m³. CPU and CUDA total
forces differed by at most 2.26 × 10⁻¹⁴ N. Relative to uniform 48³, the
adaptive CUDA force history differed by 0.953% in the relative L₂ norm,
the pressure impulse by +0.208% and viscous impulse by +0.066%.
These numbers compare grids during startup. The [resolution study](voxel-bracket-resolution.md)
shows substantial local stress changes across uniform grids. These runs cannot establish
steady pressure loss or agreement with a measured drag coefficient.

For the larger GPU comparison use 128 uniform, 64 with two cells of
padding, `--grow=8,0.0005` and `--edge 128`. Keep the same inlet,
time schedule and pressure settings. The block grew once to
92 × 92 × 76. The maximum absolute volume discrepancy was
7.49 × 10⁻¹⁸ m³ or less on the nested grid. Compared with uniform 128³
the nested force history differed by 0.487%, pressure impulse by
−0.857% and viscous impulse by +0.370%. The largest absolute force
difference was 0.3275 mN on step 1. Final array payloads were
362 MB host and 176 MB device, versus 829 MB and 407 MB for uniform.
Growth also requires space for the previous block.

The open history records interval volumes in m³. Net discharge is
`outlet_out_m3 − outlet_backflow_m3`. Compare this with `inlet_net_m3`.
Each row also gives pressure and viscous force on the solid. The periodic
momentum reaction formula would omit external pressure and momentum
transport in this case. Keep the open and periodic histories separate.

### Open boundary rules

The [constructor](../../src/voxel_material/step/refinement/open.rs)
projects the initial fine inlet field using the parent's closed volume
rates at the artificial boundary. This leaves both clocks at zero.
With two-way shared advection, [`--coupled-inlet`](voxel-interface-viscosity.md#coupled-inlet-initialization)
can then update the parent and child initial velocities together.
When the block reaches a domain face it spans that entire axis and
inherits the actual boundary settings. If it reaches a velocity inlet
without a pressure face it also spans a pressure boundary axis.
Subsequent expansion keeps that pressure reference. Reservoir phase
fractions must match the pure fluid. The incremental pressure option
is restricted to closed or periodic runs.

Use `RefinedStepReport::composite_open_exchange` for interval volume
and convected momentum by axis and side. The parent contributes
uncovered tiles and the child supplies the covered area. Neither
artificial interfaces nor covered parent fluxes enter these totals.
The momentum totals omit pressure and viscous traction. Check
`transfer_momentum_change_ns` independently on each expansion.
Growth to physical faces can leave no admissible correction for one
or more components. In particular, when a 16³ parent grew to complete
32³ coverage with the same inlet and 1 ms steps, the transfer retained
a 5.81 × 10⁻⁶ N·s X momentum jump despite closing the volume budget.
The [flux moment analysis](voxel-growth-momentum.md) explains that
jump. With `--balanced-inlet`, artificial boundary fluxes satisfy
three additional moment constraints from initialization onward. The
[matched force study](voxel-subface-pressure.md#growth-through-the-openings)
checks how the added constraint changes both the transfer and the loads.

## How the nested step works

Construct [`RefinedCutCells`](../../src/voxel_material/step/refinement.rs)
with `RefinedCutCells::new(parent, padding, device_limit_bytes)`. The parent
must be a fresh cut-cell simulation with a single pure liquid or gas
and fixed geometry. Start at rest or with the projected inlet flow from
the constructor. The domain may have sealed, periodic and open faces.
Mixed phases, heat transport and constituent diffusion are excluded.
The parent's configured host limit covers the combined solver. Call
`enable_adaptive_growth(max_padding, tolerance_m_s)` before stepping to
allow expansion. The fixed method needs no growth settings.

1. Bound the incident fluid cells of every wall triangle with one padded
   rectangular block. If the buffer touches the domain boundary, span
   that entire axis and keep its physical boundary conditions. Reclip
   the original surface at half the spacing on every axis. Each grid
   axis is limited to 256 cells. A large part may cover the entire domain.
2. Select the smaller timestep limit. Compute the trial parent state,
   close its projected volume rates with the existing flux correction
   and split each interface face among four child faces. For rate Q
   and minmod transverse slopes a and b in rate units, use
   `(Q ± a/4 ± b/4) / 4` with all four sign combinations.
   With [subface pressure](voxel-subface-pressure.md) retain the mean
   and use the current fine speed deviations during projection.
   On a fine grid without an opening, accumulate the signed fluxes
   represented by the rounded speeds with compensated summation.
   Reduce the net residual by adjusting artificial boundary speeds
   within eight machine epsilons of their magnitudes. A short step can
   have a pressure correction much smaller than the through-flow.
   The per-tile flux check, pressure compatibility test and divergence
   limit still apply. Physical faces and the pressure RHS stay intact.
3. Advance fine momentum and project with those normal velocities
   prescribed at the endpoint. One-way tangential transport uses the
   interior trace. Two-way runs [pair the transport stages](voxel-interface-momentum.md)
   before either projection. CUDA multigrid and bulk updates remain available. A nonuniform
   interface needs host pressure assembly. Compare the four measured
   rates with each corrected parent rate and check each grid's phase
   balance and divergence. Publish both histories together. Cancellation
   or an error leaves the previously accepted pair intact.
4. Use `step(requested_dt, cancelled)` and the returned `RefinedStepReport`.
   Use `report.fine.solid_load` for the refined body estimate. The two
   grids overlap, so adding their loads or inventories double counts
   fluid. Access the states with `coarse()` and `fine()`.

By default the method uses [one-way nesting](https://gmd.copernicus.org/articles/14/3185/2021/).
The parent then follows its ordinary trajectory at the same accepted
timestep sequence. To let the inner flow influence the outer solution,
call `enable_two_way()` on the wrapper. The next partial-block step
uses the [coupled predictor](#pressure-and-velocity-transfer).

## Pressure and velocity transfer

On a partial grid the [two-way step](../../src/voxel_material/step/refinement/feedback.rs)
predicts both velocity fields before either solve. The parent carries
the corrected advection predictor in the exterior and on the interface. For an interior
parent face with two covered neighbours, define `R(u) = Σ A_f u_f / A_c`
over the four fine apertures. Skip blocked faces. For a homogeneous
fluid this restriction preserves normal volume and mass rates. The
pressure transfer `P` averages the wet child pressures in each parent
cell after translating each sample to the parent centre with the
hydrostatic gradient `ρg`. This preserves a linear hydrostatic head
even if a solid removes some of the eight samples.

Let `G = (dt / ρ) grad` on each grid, `p` be the previous accepted
pressure and `u*` the velocity just before projection. Use subscripts
f and c for fine and coarse. The replacements are

- Absolute projection uses `R(u*f − Gf pf) + Gc P(pf)`.
- Incremental projection uses `R(u*f) + Gc (P(pf) − pc)`. The fine
  stages already included the fine pressure gradient.

The coarse solve then updates the entire domain, including flow
outside the block. The projected, closed parent rates supply the
normal boundary data for the fine solve as in one-way operation.
Only pressure differences enter the velocity transfer. The two
reference values can vary independently. Two-way expansion carries
the previous interval pressure on both levels. If the block covers
the whole domain the fine solve is independent and feedback is skipped.

At generation zero the old pressure terms are absent. For a partial
block with acceleration or open boundaries, `enable_two_way()` requests two extra
projection pairs before the final solve. Each pass projects the parent
predictor in scratch, closes its rates, imposes the new fine boundary
and projects the same fine interior predictor. Given provisional fine
velocity `v` and absolute pressure `q`, replace each covered parent
face with `R(v) + Gc P(q)`. The velocity already includes the fine
pressure gradient. Only the boundary and covered parent predictor
are updated between passes. Each pressure solve must pass the usual
residual and divergence checks. Transport, viscosity, gravity and the
clock advance once per accepted interval. A retry repeats the exchanges
at the new timestep from the original state.

Use `enable_two_way_with_startup(passes)` to set the count before the
first step. The CLI accepts 0–255 with `--two-way`. Each extra pass
costs two projections and a flux closure. `startup_passes` records the
count on the accepted attempt. `feedback_max_m_s` is the largest
absolute parent predictor change in any one exchange, or `None` when
feedback was skipped.

Later intervals first use the previous pressure and current predicted
rates. After a block change or a change in step size exceeding 64 machine
epsilons relative to the larger interval, both grids project the current
predictors twice more by default. The two triggers together still give
two pairs. The method uses the pressure in the provisional fine solve
directly for absolute projection. For incremental projection it restores
the accepted pressure in the new gauge, adds the provisional increment
and uses `R(v) + Gc (P(q) − pc)`. Final projections still start from the
original predicted interior velocities on the fine level.

Use `enable_two_way_with_passes(startup, refresh)` or
`--two-way --startup-passes=N --refresh-passes=M` to vary the counts.
Read `refresh_passes` on the accepted report. Both counts are zero
on a whole-domain fine solve. Each extra exchange adds two projections.
The fixed pass count does not guarantee convergence of a shared
pressure solution across levels. To also iterate the mean pressure
force on the shared normal faces use `--pressure-passes=N`. The
[residual and work diagnostics](voxel-interface-momentum.md) also run
with zero extra passes. For broader synchronization methods see
[Almgren et al.](https://ccse.lbl.gov/Publications/almgren/abchw.pdf)
and [Martin, Colella and Graves](https://www.osti.gov/servlets/purl/922816).
Use the fine body loads. By default coarse viscous diagnostics describe
the parent prediction before feedback. With [`--shared-viscosity`](voxel-interface-viscosity.md)
they describe only the exterior parent, and the joint report accounts
for energy and interface impulse. Matching the uniform solver on
this short periodic test does not validate physical drag, turbulence
or long wakes.

## Growth and transfer

One coarse cell inside each artificial boundary, compare the parent normal
speed with the mean of four child speeds. Under two-way coupling the
mean can agree because the predictors share information. Also compare
each child speed with the speed obtained by splitting that interior
parent flux with the limited slopes. Take the largest absolute difference
per axis over the active comparisons. If it exceeds the requested speed,
grow both ends of that axis by up to two parent cells before the next
step. The nominal padding cap can still result in full coverage when an
edge is reached. Check `padding_limited` for unresolved discrepancies.
The indicator controls block extent only. It gives no bound on shear
error. There is no shrinking, reorientation or additional grid level.

The [transfer](../../src/voxel_material/step/refinement/transfer.rs)
keeps the old fine velocities, including the old boundary, and fills
the newly added full-fluid shell. Where the shell touches the old block,
use the four accepted rates on each old interface, including earlier
pressure and momentum adjustments. For background on face interpolation,
see [Tóth and Roe](https://websites.umich.edu/~gtoth/Papers/Toth2002_amrct.pdf).
Rheon computes its interior rates using the eight children of each new
parent cell as the vertices of a cube. Start with averages of opposite
exterior rates and measure the eight outward flux sums. The internal
faces form a graph Laplacian with
[sign modes](https://geometric-kernels.github.io/GeometricKernels/theory/hypercube_graph.html).
An eight-point Walsh–Hadamard transform diagonalizes this small problem.
For mode k ≠ 0 divide by `2 popcount(k)`, transform back and divide by
eight. Apply the resulting potential differences to interior rates.
The constant residual is fixed by the parent exterior rates. This is a
local transfer operation. The main pressure solve still uses multigrid.

Two-way growth adds two steps before advancing the new block.

1. [Balance momentum](../../src/voxel_material/step/refinement/transfer/momentum.rs)
   over the old fine volume and the newly covered parent cells. For
   component j, take pairs of neighbouring fine boundary faces separated
   along j on the same parent face. Only tiles wholly in the new shell
   are eligible. At full coverage, balanced inlet transfer can use
   [new pressure opening tiles](voxel-growth-momentum.md#balancing-all-three-components).
   Apply opposite changes to their outward rates and
   a compensating rate Q on the interior face connecting the two cells.
   Both cells keep their divergence and each boundary tile keeps its
   total rate. Normal momentum changes cancel. Each pair adds
   `ρ h_f,j Q` to tangential momentum, so divide the negative of the
   measured jump equally among the available pairs in rate units.
   When no such tile exists, a periodic axis can use a constant speed
   change along complete periodic lines lying entirely in the shell.
   This changes the circulation in those lines while preserving
   divergence and both copies of the seam. If neither option exists,
   leave the residual visible in the report. Constrained physical
   walls and the old fine velocities remain intact. Recheck interface
   fluxes and measure the residual on the corrected field.
2. [Extend pressure](../../src/voxel_material/step/refinement/transfer/pressure.rs)
   in the old fine gauge. On each side being extended, compare the
   first interior coarse pressure with the mean of its eight fine
   samples. Average the differences over all such interface tiles.
   Add this single offset to the shell pressures interpolated from
   the parent. Fine centres sit at ±¼ of the parent spacing. Use
   centred slopes, wrap periodic neighbours and use one-sided slopes
   at physical walls. The eight new pressures average to the shifted
   parent pressure. In a closed block the old fine pressures are
   copied unchanged. When a pressure opening first enters the block,
   shift the old fine pressures by a constant into the physical parent
   gauge instead. Once both levels have a pressure opening, they
   already share the gauge.

A final divergence check gates the transferred state. All changes stay
in the candidate block until both levels accept a common interval.
One-way growth retains the absolute pressure restart and the original
velocity transfer, with the added momentum diagnostic.

In the original centered one-way study the adaptive run grew in X and Y
at step 6, Z at step 14, and X and Y at step 20. The largest post-transfer
divergence was 4.78 × 10⁻¹⁰ s⁻¹ against a 10⁻⁸ s⁻¹ limit. The largest
interface discrepancy was 8.47 × 10⁻²² m³/s relative to the corrected
parent flux. The largest parent correction was 1.38 × 10⁻¹⁴ m³/s.
Final indicators on X, Y and Z were 0.291, 0.282 and 0.411 mm/s, all
below the 0.5 mm/s trigger.

## Regression checks

```bash
cargo test --locked --release --lib voxel_material::step::refinement
cargo test --locked --release --features cuda,parallel --lib voxel_material::step::refinement -- --include-ignored --test-threads=1
cargo test --locked --release --test voxel_wall_refinement_contract
cargo test --locked --release --features cuda,parallel --test voxel_open_refinement_contract --test voxel_wall_units_contract -- --include-ignored
cargo test --locked --example voxel_wall_refinement
cargo test --locked --release --features cuda,parallel --test voxel_wall_refinement_contract -- --ignored --test-threads=1
python3 tools/test_compare_bracket_walls.py
```

The [integration tests](../../tests/voxel_wall_refinement_contract.rs)
exercise whole-domain equality, face fluxes, parent independence,
hydrostatic buoyancy, cancellation, memory refusal, growth and CPU/CUDA
agreement. Additional checks cover the restricted predictor, flow outside
the block, independent pressure offsets, periodic seams, hydrostatic head,
first-step response against uniform pressure and composite momentum,
startup cancellation and retry, pressure continuity through growth,
periodic momentum balance, preservation of old faces, a sealed affine
pressure field and fixed-block pressure impulse.
Comparison tests include rotated shear vectors of identical magnitude,
weighting, invalid geometry, incomplete histories and mismatched times.
