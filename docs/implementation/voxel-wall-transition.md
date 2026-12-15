# A gradual change in layer spacing near a wall

The new option keeps a band of fine layers next to the solid, then
increases the spacing in stages. On the 128³ bracket it used **21.4%
fewer profile values** than a uniform band twice as deep. Mean hold
drag differed by 0.34% between those two calculations. Total host
allocation fell by 0.21%. The GPU allocation was unchanged.

The plate has an analytical solution. The bracket is a comparison of
predictions without measured drag. Both tests are laminar. This
experimental setting leaves the desktop and existing defaults unchanged.

## Using the method

For a stationary, single-fluid cut simulation configure the wall
model before the first step. For example, on a 128³ grid spanning
1 m on each side use

```rust
simulation.enable_tapered_edge_wall_strips_to_depth(12, 1.0 / 256.0)?;
simulation.enable_wall_strip_forcing()?;
```

The first call uses the [edge coverage rules](voxel-wall-regions.md)
and the [physical depth check](voxel-wall-depth.md). The second
enables the [acceleration estimate](voxel-wall-forcing.md). It is
optional. A taper uses all eligible columns. A selected footprint,
a separate lower layer count outside the footprint, and
[wet-average traction](voxel-averaged-traction.md) are separate
choices. Ordinary planar or full-cell terms still cover unrefined
patches. The strip solve runs on the host.

Use `simulation.state().uses_tapered_wall_strips()` to identify the
method. `wall_strip_depth_m()` measures the fine band. Additional
layers may extend farther into the fluid. The existing
`simulation.wall_strip_profile_scalars()` counts stored deviations
per buffer, including padding. Check the memory budget for both
buffers and the implicit solve.

### Partition and conservation

Let h be the full normal spacing and s the requested subdivisions
per full parent, between 2 and 32. Up to depth D retain the existing
layers with nominal spacing h/s. For a remaining interval of width
L that starts x beyond D, target an initial width of a = 2h/s + x.
A sequence with widths a, 2a, 4a, … fills length a(2ᵐ − 1) after m
layers. Use the following fit within each parent.

```text
m = max(1, round(log₂(1 + L/a)))
b = L / (2ᵐ − 1)
width(i) = b 2ⁱ
left(i)  = start of remainder + b (2ⁱ − 1)
```

[Partition construction](../../src/voxel_material/viscosity/cut/strip/partition.rs)
uses successive powers of two times √2 for the rounding thresholds.
The factor of two applies within each remainder. A fixed parent
boundary can shorten the next layer. The fourth parent stays intact
and exchanges momentum with the first three.

Each layer mass is proportional to its width. Normal derivatives use
the true centre spacing. Transverse strain interpolates at the left
interface in physical coordinates. The same weights distribute
opposite impulses. Restriction uses the volume mean. The
[implicit Radau update](../../src/voxel_material/viscosity/cut/strip/radau.rs)
and the explicit transverse stability bound are unchanged. The
[public tests](../../tests/voxel_wall_strip_contract/tapered.rs)
cover allocation failure, cancellation, work, the unchanged first
sample and CPU/CUDA agreement.

## Three layers above a stationary plate

The [3D test](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient/coupled/layers.rs)
starts at rest. A spatially uniform body acceleration drives the upper
fluid to 0.1 m/s in 6 ms with a cubic ramp and holds for 6 ms. Density
is 1 kg/m³ and dynamic viscosity is 0.001 Pa·s. The plate test isolates
viscosity and the imposed acceleration. It omits pressure projection
and advection. Use 32 cells along each tangent and 64 or 128 cells/m
normal to the plate. The first wet thickness is 16%, 50%, 88% or
100% of h. At each placement repeat 24 steps at 0.5 ms and 48 at
0.25 ms. Compare all seven methods at each setting.

The first three parent intervals have boundaries y = [0, f h,
(f+1)h, (f+2)h], where f is the first wet fraction. Average both X
faces over the central 0.25 × 0.25 m² on each layer. The reference
uses the [actual wet interval](../../tools/plate_transition_reference.py).
Applied stress uses the force during the update. Endpoint stress is
sampled after the final acceleration increment. The refined cases
use a common nominal fine spacing of 1/2,048 m and two-stage forcing.

### Reconstructing the momentum transfer

For age b, the [independent stress calculation](../../tools/plate_layer_reference.py)
integrates the following kernel with the outer acceleration for
instantaneous stress or with outer speed for cumulative impulse.

```text
K(y,b) = √(ρμ/(π b)) exp(−y²/(4ν b))
```

Let I₀ be the interval wall impulse per area and Mᵢ the mass per
area of layer i. The exact imposed velocity increment ΔU acts on
each layer. The [audit](../../tools/plate_layers.py) infers the
effective impulse leaving each layer at its upper boundary.

```text
Iᵢ₊₁ = Iᵢ + Mᵢ (uᵢ,end − uᵢ,start − ΔU)
velocity errorᵢ = (cumulative error in Iᵢ₊₁ − cumulative error in Iᵢ) / Mᵢ
```

The sign convention gives positive shear at the lower boundary for a
positive X flow. Inferred impulses include lateral momentum exchange
on the finite patch. A small error in the net velocity can result
from two much larger boundary errors cancelling.

For each explicit rule, evaluate the wall rows with exact wet means
at the start. Then add the prescribed change to the mean inlet speed
for this interval. Finally substitute the simulated starting values.
The signed differences give the spatial error at the start, the change
due to temporal sampling relative to the exact interval average, and
the effect of computed velocity. For interior planes the audit adds
the viscous bulk link to the share of wall force distributed above
that plane. The remaining difference includes transverse and lateral
effects. The refined methods retain internal profiles, so their
forces cannot be reconstructed from just three parent means.

### Plate results

These are RMS errors over the 16 settings per method, with equal
weight per setting. Velocities are in mm/s. Each shear percentage
uses the exact shear RMS at the same steps. Impulse percentages
summarize the signed relative errors over each 6 ms window by RMS.

| Method | First layer | Second | Third | Applied shear | Endpoint shear | Ramp impulse | Hold impulse |
|---|---:|---:|---:|---:|---:|---:|---:|
| Ordinary | 38.186 | 2.852 | 0.192 | 74.026% | 73.975% | 81.232% | 57.784% |
| Planar | 29.320 | 3.005 | 1.017 | 51.274% | 51.325% | 60.439% | 25.850% |
| Wet averages | 30.596 | 2.376 | 1.153 | 53.607% | 53.667% | 63.408% | 26.337% |
| Short, 3.90625 mm | 1.338 | 0.787 | 0.0328 | 3.694% | 3.805% | 0.812% | 5.765% |
| Short tapered | 0.182 | 0.108 | 0.0263 | 0.778% | 0.780% | 0.618% | 0.228% |
| Deep, 7.8125 mm | 0.220 | 0.122 | 0.0387 | 0.774% | 0.773% | 0.588% | 0.342% |
| Deep tapered | 0.180 | 0.024 | 0.0107 | 0.775% | 0.774% | 0.588% | 0.366% |

Tapering the short band improved first-layer velocity, applied and
endpoint shear, and both impulse errors in all 16 matched comparisons.
Second- and third-layer velocity each improved in 14. At 128/m with
24 steps the aligned second layer regressed from 119 to 197 µm/s.
At 16% wet thickness, third-layer error rose from 37 to 75 µm/s.
Both regressions persisted with 48 steps. Tapering the deep band
reduced second-layer error in all 16 settings but **increased**
applied shear error slightly in all 16.

At 128/m, 16% wet and 24 steps, the mean first-layer velocity
error with wet averages was 55.42 mm/s RMS. The wall impulse error
contributed 66.64 mm/s and the opposite boundary 11.70 mm/s RMS.
Most of the 12.85 mPa applied shear RMS error was already present
in the spatial formula on exact velocities (14.08 mPa). Timing
and evolving velocities contributed 1.54 and 2.06 mPa. The signs
vary within a cycle. This rapidly accelerating layer is much harder
to resolve than the smooth [sealed reversal](voxel-averaged-traction.md).

In the same setting, the short band gave 0.528 mm/s first-layer
error despite contributions of 2.532 and 2.965 mm/s. Tapering
reduced these to 0.779 and 0.661 mm/s, giving 0.255 mm/s total.
The RMS error in the effective shear across the first internal
interface fell from 0.858 to 0.129 mPa. Tracking both interfaces
reveals the improvement even where the net velocity conceals it.

## Open bracket at matched layer spacing

Use a 1 m cube, a uniform grid, centered momentum transport,
the same ramp, integrated inlet, pressure outlet and free-slip
transverse boundaries. The four wall options use intact edge
pairs, 1,536 nominal layers/m and the same staged acceleration
estimate. The number of subdivisions per full voxel is 24, 16 or
12 on these three grids. The three force columns use the
original placement. A separate X shift of a quarter cell tests
alignment. There is no measurement of the actual force.

| Wall band | 64³ | 96³ | 128³ | Change, 96³ to 128³ | Shifted change | Profile values at 128³ |
|---|---:|---:|---:|---:|---:|---:|
| Short | 55.660 | 61.621 | 67.796 | +10.02% | +7.26% | 396,216 |
| Short tapered | 57.733 | 63.760 | 68.640 | +7.65% | +5.31% | 484,264 |
| Deep | 57.936 | 64.100 | 68.871 | +7.44% | +5.14% | 616,336 |
| Deep tapered | 57.956 | 64.110 | 68.856 | +7.40% | +5.09% | 704,384 |

The force columns give mean X drag in mN from 6 to 12 ms using
1 ms steps. The short tapered prediction was 0.34–0.54% from the
deep prediction across all 11 matched settings, including a 48³
CPU/CUDA pair. It was closer to deep than short for both pressure
and shear in each window and setting. In the original 128³ case
the short tapered solve used 987,533,032 host bytes compared with
989,646,472 for deep. Both used 407,147,008 device bytes. The
number of stored values is informative about wall cost. Concurrent
run timings cannot establish a speedup.

At the original placement, of the 4.879 mN rise from 96³ to 128³
with the short tapered band, 3.568 mN came from surface pressure
and 1.311 mN from viscous traction. At 128³ the reconstructed
surface drag was 68.640 mN and the force inferred from momentum
was 67.833 mN. The [pressure audit](voxel-pressure-balance.md)
checks the two quantities separately. Further wall refinement
alone does not resolve this pressure difference.

The applied pressure contribution rose by 3.529 mN. The signed
contributions to that change were +2.679 mN from pressure responding
to wall traction, +0.325 mN from exchanges within the columns,
+0.691 mN from the remaining viscous terms and −0.165 mN from
transport. The first term includes +1.141 mN on X-normal strips and
+1.101 mN on Z-normal strips. These values describe how pressure
reacts to changes in velocity. Adding the pressure response again
to the surface drag would count it twice.

The source of the pressure difference changes during startup.
The following values in mN use the short tapered option and the
original placement. Each row shows the change from 96³ to 128³
over a 1 ms step. X and Z are parts of the wall column. The total
also includes the remaining viscous terms and other stages.

| Interval, ms | Inlet | All walls | X-normal strips | Z-normal strips | Total applied pressure |
|---|---:|---:|---:|---:|---:|
| 0–1 | 4.909 | 0.388 | 0.169 | 0.174 | 5.340 |
| 3–4 | 15.955 | 4.820 | 2.038 | 1.886 | 21.759 |
| 5–6 | 4.909 | 4.992 | 2.086 | 1.915 | 11.233 |
| 6–7 | 0 | 3.841 | 1.596 | 1.484 | 5.067 |
| 11–12 | 0 | 1.891 | 0.854 | 0.851 | 2.411 |

The inlet speed history is identical on both grids. Its contribution
measures how the grid transfers that change in velocity into pressure
on the part. Once the inlet speed is constant, the direct increment
vanishes. Prior acceleration still affects the velocity field. The
X and Z contributions already differ between grids on the first step,
including with the 0.5 ms clock. A small final pressure difference
can also conceal cancellation. On the first 50³ to 150³ step the
inlet contributed −2.131 mN and the walls +1.253 mN to a net change
of −0.728 mN.

With the original 128³ placement and the short tapered band, halving
the step to 0.5 ms changed mean hold drag by −0.20% and shear by
−0.11%. Applying viscosity separately, without the staged acceleration
estimate, gave −0.54% and −0.51%. Both calculations integrate the
same inlet ramp. The smaller step leaves a substantial difference
between spatial resolutions.

### Holding every face at the same fraction of a cell

The model's face coordinates are integer multiples of 0.01 m. Adding
100 cells along each axis shifts each face coordinate by an integer
number of cells, keeping the cut fraction fixed. Compare each pair
at its own constant nominal layer spacing, depth and 1 ms step.
Both use the original placement and the staged acceleration estimate.

| Grids | Layers/m | Wall band | Coarse drag, mN | Fine drag, mN | Change | Pressure change, mN | Shear change, mN |
|---|---:|---|---:|---:|---:|---:|---:|
| 50³ → 150³ | 1,500 | Short tapered | 57.228 | 71.415 | +24.79% | +11.249 | +2.938 |
| 50³ → 150³ | 1,500 | Deep | 57.549 | 71.779 | +24.73% | +11.273 | +2.957 |
| 60³ → 160³ | 1,440 | Short tapered | 59.509 | 71.578 | +20.28% | +9.689 | +2.379 |
| 60³ → 160³ | 1,440 | Deep | 59.957 | 71.995 | +20.08% | +9.690 | +2.347 |

Pressure accounted for 79–81% of the force change in these pairs.
Refinement changes the number of eligible wall columns, how the edges
are resolved and how the pressure field responds to wall momentum.
The changes persist with matched wall cuts. The two finest runs have
different cut fractions and layer spacing. Their similar drag cannot
establish convergence. A reference with known time-dependent pressure
and load is needed to tell which prediction is more accurate.

## Reproducing the checks

From the repository root on a CUDA host, use a fresh output directory.
The plate test runs on the CPU. It retains the three near-wall means
and the wall impulse for each accepted step.

```sh
out=$(mktemp -d)
cargo test --locked --release --features cuda,parallel --lib \
  coupled::layers::layer_sweep -- --ignored --nocapture --test-threads=1 \
  >"$out/plate.log" 2>&1
python3 -B tools/plate_layers.py "$out/plate.log" >"$out/plate.csv"
python3 -B tools/plate_layers.py --trace "$out/plate.log" >"$out/intervals.csv"
```

To restrict the sweep set any of `RHEON_LAYER_N` (64 or 128),
`RHEON_WET_PERCENT` (16, 50, 88 or 100), `RHEON_LAYER_STEPS` (24 or
48) and `RHEON_LAYER_METHOD` (`ordinary`, `planar`, `average`, `short`,
`taper`, `strips` or `long-taper`) on the test command.

For the original bracket run, use a uniform grid. The following two
runs match the nominal wall spacing and physical depth.

```sh
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
for n in 96 128; do
  dest="$out/$n"
  mkdir "$dest"
  target/release/examples/voxel_wall_refinement cuda-mg "$n" uniform \
    --inlet=.1 --ramp-s=.006 --integrated-inlet --steps=12 --end-time=.012 \
    --tapered-strips="$((1536/n))" --strip-depth-m=.00390625 --strip-forcing \
    --history-csv="$dest/history.csv" --budget-csv="$dest/budget.csv" \
    --viscous-csv="$dest/viscous.csv" --pressure-balance-csv="$dest/balance.csv" \
    >"$dest/console.log"
done
python3 -B tools/bracket_pressure_balance.py "$out/96" --compare "$out/128"
```

For the deep control use `--edge-strips` and `--strip-depth-m=.0078125`.
For the matched cuts change the pair of grid sizes and the numerator
of the subdivision calculation together, using the layers/m column.
To halve the step use `--steps=24` with the same end time.
