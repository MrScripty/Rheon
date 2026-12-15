# Two resolutions for the wall layers

An intact wall column can now keep the coupled wall equation with
fewer normal subdivisions. The [previous experiment](voxel-wall-footprint.md)
returned those columns to ordinary explicit traction. On a flat plate
the reduced count gives substantially better shear and impulse in the
tested transition bands. On the bracket it usually brings the force
closer to the fully refined value. It saves little total memory on
this part. Keep full refinement as the control. Grading is opt-in.

## Using the solver

On the same stationary, pure-fluid cut mesh as the
[edge solver](voxel-wall-regions.md), call the following before stepping.
This example keeps the higher count on walls facing either X direction.

```rust
simulation.enable_graded_edge_wall_strips_to_depth(
    24, 6, 0.0078125, |pair| pair.normal == rheon::Axis::X,
)?;
```

The two counts must satisfy 2 ≤ reduced < full ≤ 32. The selector
visits each independent tangential column once after overlap rejection.
It receives the same `WallStripFootprint` as the omission experiment.
A true result uses the upper count and false uses the reduced count.
Both use the same physical depth. Every retained column still needs
that much wet thickness inside its first three parents. Incomplete
footprints and conflicts retain the previous cut-wall treatment.

The state reports the configured upper count in `wall_strip_subdivisions()`.
The simulation reports `wall_strip_columns()`, `wall_strip_reduced_columns()`,
`wall_strip_excluded()` and `wall_strip_profile_scalars()`. The last is
the number of f64 deviation slots in **one** of the two history buffers.
The accepted and trial buffers remain independent. At a patch touching
several columns the wall spacing diagnostic reports the coarsest
contributing distance.

### Storage and conservation

A mixed layout stores one subdivision count per independent column.
Each buffer stores the first deviation for every column contiguously
for random access during shear queries. The remaining deviations
follow the sweep order with no padding. The unsplit fourth parent
participates through its mean, with no stored fluctuation. Scratch
storage accommodates the longest column. Allocation limits include
the temporary count buffer even when the selector returns a constant.

A constant selector uses the existing uniform layout and arithmetic,
including its padding. This preserves exact repeatability for both
constant choices. A compact layout used unconditionally had changed
a second-step pressure force by about 2 × 10⁻¹⁵ N on an anisotropic grid
because of rounding in the outermost unsplit layer.

Grading changes the partition inside each staggered mass. The coupled
strain, opposite transverse impulses, body-force and reset work, and
the momentum and energy checks are retained. The transition between
columns still uses the parent velocities in the lateral operator.
This is wall-normal refinement on one bulk grid. The limitations on
nested grids, changing phases, motion, recording and step doubling
remain as in the [3D wall model](voxel-wall-strip-coupling.md).

## Flat-plate benchmark

Run the isolated [viscosity experiment](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient/coupled/transition.rs)
and the independent [reference calculation](../../tools/plate_transition_reference.py)
from the checkout root. Keep the single test thread so log rows stay in
order. This benchmark needs no GPU.

```bash
out=$(mktemp -d)
cargo test --locked --release --lib -- coupled::transition::transition_sweep \
    --ignored --nocapture --test-threads=1 > "$out/plate.log" 2>&1
python3 tools/plate_transition.py "$out/plate.log" > "$out/cases.csv"
python3 tools/plate_transition.py --profiles "$out/plate.log" > "$out/profiles.csv"
```

A 0.5 m square plate sits in a 1 m box. The upper fluid receives a
uniform X acceleration, with outer speed 0.1 (3s² − 2s³) m/s where
s is the time divided by 6 ms and capped at one. Density is 1 kg/m³
and dynamic viscosity is 0.001 Pa·s. Each interval uses the exact mean
outer speed for the applied kick and the two wall stages from the
[integrated ramp predictor](voxel-wall-forcing.md). A final kick
restores the imposed end speed. The benchmark isolates viscosity
before advection and pressure projection. It measures departures from
the infinite-wall solution over the central 0.25 × 0.25 m square.
The finite plate and its other surfaces remain in the numerical model.

For kinematic viscosity ν, imposed speed U and distance y above a
stationary infinite plate, the reference is

```text
u(y,t) = ∫₀ᵗ U′(s) erf(y / (2 √(ν (t−s)))) ds
τ(t)   = μ / √(πν) ∫₀ᵗ U′(s) / √(t−s) ds
I(t)   = 2μ / √(πν) ∫₀ᵗ U′(s) √(t−s) ds
```

The checker evaluates the shear and impulse analytically. For velocity
it averages the error function over the first wet thickness, then
integrates in square-root age. It compares the first parent mean
with this volume average. For applied shear the reference is the
difference in I across each interval divided by its duration.
Endpoint shear is checked separately. RMS error divides the root
sum of squared discrepancies by the root sum of squared references
over the same time intervals and spatial bins.

### Controls

- The grids in X, Y, Z order are 32 × 64 × 32, 32 × 128 × 32 and
  64³ with 0.5 ms steps. The second grid also uses 0.25 ms steps.
  Y is wall-normal. Moving the grid vertically leaves 100%, 88%,
  50% or 16% of the first parent filled with fluid.
- The high count is 32 or 16 at 64 or 128 normal cells/m, for
  2,048 nominal layers/m. The common physical depth is 7.8125 mm.
  A lower count is specified **per parent**. Comparing the same
  lower count on two grids also changes its nominal physical spacing.
- The band changes only the upper X columns. The other tangential
  component and the other walls stay fixed. A 125 mm band uses
  ordinary treatment, four or eight subdivisions. Additional cases
  test two subdivisions, a 62.5 mm band and a full upper-face change.
  CSV widths are in units of 1/32 m. Width 0 leaves all columns at
  full resolution. Width 32 includes the entire upper plate.
- A band across the stream varies in X. Its half-open midpoint test
  can change only one of the two X links touching a cell. A band
  along the stream varies in Z and changes both links together.
  The profile export includes the fraction of links changed and the
  signed impulse error for every row on both sides of the transition.
- Normal and spanwise speeds are absolute maxima over the first four
  parent layers in the central square, over all intervals. The export
  also includes lateral gradients of X velocity. The force audit
  counts each active dual mass once, including at periodic seams, and
  includes constrained normal reactions on all axes. The energy
  balance includes external work, stored modes, dissipation,
  implicit damping and the explicit time integration correction.

### Results against known shear

In 32 matched comparisons of the 125 mm band, eight subdivisions
improved absolute total impulse error, RMS applied shear error and
RMS velocity error in all 32. The ramp impulse improved in 32 cases,
the hold impulse in 28 and the final shear in 30. A small cumulative
error can therefore hide a timing error. The table reports the
largest absolute 12 ms impulse errors across the four placements
and both orientations at 0.5 ms. The whole upper X face uses ordinary
traction only in the second column.

| Grid X × Y × Z | Whole face ordinary | Ordinary band | Four in band | Eight in band | Full everywhere |
| --- | ---: | ---: | ---: | ---: | ---: |
| 32 × 64 × 32 | 60.19% | 30.54% | 6.72% | 2.04% | 0.19% |
| 32 × 128 × 32 | 30.71% | 16.59% | 1.61% | 0.44% | 0.18% |
| 64 × 64 × 64 | 60.19% | 30.20% | 6.71% | 2.04% | 0.19% |

For the aligned 32 × 64 × 32 case with the band across the stream,
ordinary treatment gave −29.25% impulse error and a peak unintended
normal speed of 0.198 mm/s. With eight subdivisions the errors were
−1.51% and 0.017 mm/s. Full refinement gave −0.18% impulse error.
Halving the step at 128 normal cells/m left the worst eight-subdivision
impulse error near 0.44%.

**The first wet cell needs a separate check.** At 128 normal cells/m
with 16% wet thickness (1.25 mm), a 125 mm band across the stream
and 0.5 ms steps, the high-count control gave 1.55% RMS speed error.
Lower counts showed a different trend for velocity and impulse.

| Band count | Signed impulse error | RMS shear error | RMS first-parent speed error |
| ---: | ---: | ---: | ---: |
| 2 | −3.37% | 5.83% | 5.52% |
| 4 | −1.61% | 4.09% | 7.86% |
| 8 | −0.44% | 3.29% | 10.25% |

All three reduced counts leave the thin first parent with a single
layer after rounding. The full count of 16 gives three. The exact RMS
speed is about 0.01695 m/s. The [first wet cell study](voxel-first-wet.md)
varies the minimum first-parent count independently of the next
parent's spacing and measures velocity, shear, impulse and work.

Across 240 plate runs and 6,912 intervals, the maximum independent
momentum residual was below 8.26 × 10⁻¹³ N·s and the maximum energy
residual below 5.20 × 10⁻¹⁴ J. Those are closure checks. The
discretization errors above remain material.

## Bracket with advection and pressure

Use the [wall footprint commands](voxel-wall-footprint.md#reproduce-a-pair).
For the second run, add `--outer-strips=6` to `--strip-core=all`
with `--edge-strips=24` at 128³. To target only the two caps use
`--strip-core=z`. Omitting the outer count keeps the earlier omission
experiment. Leaving out both options gives the full-resolution
control. The example requires the centred built-in bracket and an
edge divisible by 32.

The pressure label includes `#core=all#outer=6` and the matching
source CSV core field is `all#outer=6`. The checker reconstructs
staggered links from the wall fractions and checks the expected coarsest
spacing wherever both tangents have full coverage. For cross-grid
comparisons the outer and inner physical spacings must each match.

At 0.5 ms steps the pairs below use a 6 ms ramp and 6 ms hold,
full counts 32, 24 and 16, and reduced counts 8, 6 and 4 respectively.
The nominal inner and outer densities are 3,072 and 768 layers/m.
Values are mean hold surface drag along X in mN. Across the three
grids the full result rose by 7.35% then 4.07%. The graded result
rose by 7.55% then 4.22%.

| Grid | Affected columns | Full | Graded | Ordinary outside core |
| --- | ---: | ---: | ---: | ---: |
| 96³ | 450 | 63.782 | 63.868 | 63.705 |
| 128³ | 2,270 | 68.468 | 68.691 | 69.568 |
| 192³ | 4,312 | 71.252 | 71.588 | 73.531 |

At 192³ the graded change from full was +0.337 mN, 85.2% smaller
than the +2.280 mN ordinary change. At 96³ the ordinary change
was slightly smaller in magnitude than the graded one. Neither
difference estimates absolute error on this CAD part.

At 128³ and 1 ms steps the all-face change in drag was +1.137 mN
for ordinary treatment, +0.217 mN for six subdivisions and +0.030 mN
for twelve. Changing just the caps gave +0.591 mN with ordinary
treatment and +0.086 mN with six subdivisions. The smaller change
includes both the surface pressure and the shear response.

The 128³ graded run with six outer subdivisions held 1,103,764
deviation slots per profile instead of 1,144,624. The two profiles
saved 653,760 bytes before counting the per-column choices. Total
managed host storage fell by 609,736 bytes out of 1,002,365,356.
Device storage stayed the same. Wall resolution is a small fraction
of total storage here. The runs do not establish a speed improvement.
