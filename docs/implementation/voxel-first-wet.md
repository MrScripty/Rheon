# Voxel density and the first wet cell

Higher resolution should bring the flow closer to a known solution.
A cut wall complicates that check. A small shift of the grid can
change the amount of fluid left in the first voxel. Even at the same
density two placements can get very different numbers of fine layers.
This experiment separates these effects on a plate, then tests the
change on a CAD part with advection and pressure.

## Solver option

A wall column carries one tangential velocity per staggered parent
volume. The first parent can contain a thin layer of fluid above a
solid wall. For a parent spacing h, the usual count in a refined
length L is the nearest integer to L × subdivisions / h, bounded
below by one. The remaining depth, if any, is a single volume.

The [graded wall solver](voxel-graded-wall.md) now accepts a minimum
in the partially wet first parent. In this example a full voxel has
24 layers on X-normal faces and six on other faces. The minimum is
two in both grades.

```rust
simulation.enable_graded_edge_wall_strips_to_depth_with_minimum(
    24, 6, 0.0078125, 2, |pair| pair.normal == rheon::Axis::X,
)?;
assert_eq!(simulation.state().wall_strip_minimum_first_layers(), Some(2));
```

- Use a minimum from one through the reduced subdivision count.
  An invalid count fails before the selector runs. The previous
  setup method uses one. Existing wall treatments remain available.
- A column with more layers keeps all of them. The minimum affects
  only the refined length in the first cut parent. The refinement
  boundary, any leftover volume and subsequent parents stay fixed.
  Full cells within 128 binary64 epsilons of unit wet fraction use
  their original count.
- Both histories use the new partition, including its contact distance
  and layer storage. Adding a layer increases the mixed profile by
  one double per history. The longest column also sets scratch size.
  Constant selectors still use the uniform padded layout.
- Eligibility, the two supporting half patches, shared transverse
  impulses and explicit fallback stay the same. The model still
  requires a stationary cut mesh and a single pure viscous fluid.
  Configure it on a uniform grid before the first accepted interval.

## A controlled refinement test

The [plate benchmark](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient/coupled/transition.rs)
uses the [same ramp and analytical solution](voxel-graded-wall.md#flat-plate-benchmark)
as the transition study. The outer speed rises smoothly from zero to
0.1 m/s in 6 ms. The fluid then receives no acceleration for 6 ms.
The comparison uses the central 0.25 m square on a finite 0.5 m
square plate. Only viscosity and the prescribed acceleration act here.
The reference is the infinite-wall solution.

- X and Z stay at 32 voxels/m. Y takes 64, 128, 192 and 256 voxels/m.
  The 125 mm band across the stream uses eight subdivisions per full
  voxel, with 16 elsewhere. Thus the physical spacing changes on
  refinement. Depth stays at 7.8125 mm. The minimum varies from one
  to four. The eight grid shifts leave 100%, 88%, 50%, 32%, 16%,
  8%, 4% and 2% fluid thickness in the upper first parent.
- Keep the same 0.5 ms clock for the density comparison. Secondary
  checks at 128 voxels/m rotate the band, use two or four subdivisions
  in it, or halve the step. A separate set of very thin cells uses
  powers of two. These additional runs stay out of the matched
  density statistics.
- Compare velocity to the **average across the actual wet thickness**
  at the end of each interval. This physical thickness changes with
  density. The dimensional error in m/s helps when the reference
  speed is small. The shear reference at the wall is common across
  placements. Check the applied mean over the interval and the
  instantaneous end value separately.
- RMS percentages are the norm of the error divided by the norm of
  the reference over all steps and eight lateral bins. The density
  summary assigns equal weight to each of the eight placements and
  reports both RMS across placements and the maximum. It counts
  decreases in absolute error at the same fraction on consecutive
  grids. The 0.5 ms comparison rejects missing positions or clocks.
- The independent momentum check sums imposed kicks and measured
  dual momenta with compensated summation. The work check includes
  kinetic energy in the modes, acceleration, reset work, loss,
  implicit damping and the explicit correction. The checker also
  reconstructs changes in the number of layers on both sides of
  the plate and checks that an inactive minimum gives identical values.

### Reproduce the comparison

Run from the repository root. A release test build makes the full
sweep considerably faster. Each log uses one test thread.

```bash
out=$(mktemp -d)
for test in wet_sweep sliver_sweep; do
  cargo test --locked --release --lib -- "coupled::transition::$test" \
    --ignored --nocapture --test-threads=1 > "$out/$test.log" 2>&1 || exit 1
done
python3 tools/plate_wet.py "$out"/*.log > "$out/cases.csv"
python3 tools/plate_wet.py --profiles "$out"/*.log > "$out/profiles.csv"
python3 tools/plate_wet.py --density "$out"/*.log > "$out/density.csv"
python3 tools/plate_wet.py --limits "$out"/*.log > "$out/limits.csv"
```

To inspect just one placement, set `RHEON_PLATE_GROUP=128-0-24`
and `RHEON_WET_PERCENT=16` for `wet_sweep`. The group gives normal
density, band coordinate (0 for X, 2 for Z) and initial step count.
Use the ordinary and profile reports on that subset. The density
report requires all matched groups. `RHEON_SLIVER_BITS=12` selects
1/4096 for `sliver_sweep`. The checker accepts separate logs in any
order, and reports rejected stability trials separately.

## Plate results

At 16% wet thickness, the first volume contains 1.25 mm of fluid on
the 128/m grid. The eight-count band has one layer and the rest has
three. With a minimum of two, only the 64 links in the band change.
The table uses a 0.5 ms step. Errors are RMS percentages except for
the signed impulse difference over the full 12 ms.

| Minimum | Layers in band / outside | Speed | Applied shear | End shear | Impulse | Extra slots per history |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 / 3 | 10.250% | 3.295% | 3.314% | −0.442% | 0 |
| 2 | 2 / 3 | 2.458% | 1.113% | 1.104% | −0.370% | 64 |
| 3 | 3 / 3 | 1.266% | 0.817% | 0.790% | −0.357% | 128 |
| 4 | 4 / 4 | 0.542% | 0.683% | 0.643% | −0.348% | 608 |

Increasing voxel density also helps at this placement. With a minimum
of two the following results hold for the same band and time step.

| Y voxels/m | Wet thickness | Speed RMS | Speed RMS in mm/s | Applied shear RMS | Impulse |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 2.500 mm | 4.327% | 1.298 | 3.722% | −1.159% |
| 128 | 1.250 mm | 2.458% | 0.417 | 1.113% | −0.370% |
| 192 | 0.833 mm | 1.757% | 0.207 | 0.611% | −0.185% |
| 256 | 0.625 mm | 1.397% | 0.126 | 0.388% | −0.105% |

A higher minimum can have a different effect from a higher grid
density. At 8% wet thickness and 64 voxels/m, speed error falls from
13.47% to 2.31% and 2.16% with minima of one, two and three. It
rises to 2.62% with four. The next parent still uses the same
spacing. The change in the first one can either amplify or offset
the remaining errors.

### Across all eight placements

The density comparison contains 128 plate runs. Each of four
minimums gives three successive changes in grid density at each of
eight placements. The RMS velocity, absolute RMS velocity in m/s,
RMS applied shear, RMS endpoint shear and absolute total impulse
errors all fell in **96 of 96** matched increases in grid density.
Ramp impulse improved in all 96 and hold impulse in 92. This is
evidence of spatial convergence for the tested field and clocks.
Only the wall-normal grid was refined in this plate study.

The following values are RMS over the eight placements at each
density, with equal weight. Speed and applied shear are each
normalized by their corresponding reference norm at each placement.

| Normal voxels/m | Speed, min 1 | Speed, min 2 | Speed, min 4 | Shear, min 1 | Shear, min 2 | Shear, min 4 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 | 7.988% | 2.892% | 2.701% | 7.368% | 6.094% | 5.721% |
| 128 | 4.799% | 1.493% | 1.120% | 2.138% | 1.788% | 1.695% |
| 192 | 3.396% | 1.064% | 0.711% | 0.972% | 0.846% | 0.807% |
| 256 | 2.627% | 0.841% | 0.533% | 0.551% | 0.493% | 0.473% |

With the grid fixed, raising the minimum from one to two reduced
the speed error in 15 cases, left 16 unchanged and increased it
in one. Both shear errors and absolute impulse error improved in
16 cases and were unchanged in 16. A minimum of four improved speed
in 18, left 12 unchanged and worsened it in two. The worst speed
error on the 64/m grid fell from 16.49% to 4.70% with two layers
but reached 5.30% with four. The lower average at four hides this
worse result at 2% wet thickness.

### Other controls

For the same 16% wet thickness at 128/m and two layers minimum,
halving the time step changes the speed error from 2.458% to 2.454%
and applied shear from 1.113% to 1.112%. Turning the band along the
stream at 0.5 ms gives 2.491% and 1.136% respectively.

The largest normal speed in the matched density study falls from
210.2 µm/s to 36.7 µm/s on raising the minimum from one to two.
Peak spanwise speed stays below 4.6 × 10⁻¹⁵ m/s. With only two
subdivisions per full voxel in the band, the minimum can also
**increase** transverse motion. At 128/m and 16% wet thickness the
normal peak rises from 76.5 to 154.5 µm/s even as the RMS speed
error falls from 5.52% to 4.10%. The lateral operator still sees
the parent mean. Subdividing its first wet portion alone cannot
resolve all the velocity differences across a grade change.

### Very thin first volumes

At 128/m, six additional placements cover wet fractions 1/64,
1/256, 1/1024, 1/4096, 1/16384 and 1/65536. They all admit the
0.5 ms clock with each tested minimum. At the smallest placement,
the fluid thickness is about 119 nm. Speed error with one layer
is 2.201% or 0.0403 µm/s. With four it is 2.202% or 0.0403 µm/s
to the displayed precision. Applied shear error stays near 2.19%.
This checks the numerical handling of a thin volume. It establishes
neither a minimum supported fraction nor physical validity of a
continuum model at nanometre scales.

Across 252 plate runs and 6,528 intervals, the largest explicit
stability number was 0.326 rounded up (limit one). The maximum
independent momentum residual was below 7.0 × 10⁻¹⁸ N·s and the
energy residual below 5.19 × 10⁻¹⁴ J. The old and new minimum-one
controls agree for all 4,608 common sample rows at 128/m.

## Bracket with advection and pressure

Run the [two bracket commands](voxel-wall-footprint.md#reproduce-a-pair).
At 128³, use the following options for the graded member of the
pair and keep the unrestricted control.

```text
--edge-strips=24 --strip-depth-m=.0078125 --strip-forcing
--strip-core=all --outer-strips=6 --first-layers=4
```

The optional minimum must be an integer between one and the outer
count. It requires the graded setup. The CSV selection label becomes
`all#outer=6#first=4`. Omitting the option preserves older labels.
The [bracket checker](../../tools/bracket_footprint.py) recovers
each intact pair, verifies its physical coverage and checks the
coarsest sample distance on fully covered wall cells. The Python
selection helper now returns three fields, including the optional
`first_layers`. Density comparisons require the same minimum and
matched physical layer spacing for both grades.

For the following table the full and reduced counts are 32/8, 24/6
and 16/4. The nominal layer densities are 3,072 and 768 per metre
as all three dimensions of the bulk grid change. The inlet reaches
0.1 m/s at 6 ms. The loads are mean X surface drag from 6 to 12 ms
with 0.5 ms steps. The last column compares minimum four to minimum
one on the same grid and counts both histories and scratch.

| Grid | Full | Graded, min 1 | Graded, min 4 | Gap from full, min 4 | Extra host bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| 96³ | 63.782 mN | 63.868 mN | 63.815 mN | +32.72 µN | 7,968 |
| 128³ | 68.468 mN | 68.691 mN | 68.630 mN | +162.70 µN | 10,656 |
| 192³ | 71.252 mN | 71.588 mN | 71.284 mN | +32.06 µN | 133,120 |

The gap from full refinement decreases on all three grids. At 192³
it falls from +336.76 to +32.06 µN. Pressure changes by −224.44 µN
and shear by −80.25 µN. The difference in total drag between bulk
grids is much larger than the difference between these wall models.
The full control increases by 7.35% then 4.07% as the grid is refined.
These comparisons measure spatial sensitivity. Without an experimental
or independent reference they give no absolute error for the bracket.

### Changing just the two caps

Use `--strip-core=z` to lower the outer count on the two Z faces only.
The minimum still applies to both grades on every eligible face.
The natural counts on the remaining faces exceed the tested minimum
in the following controls.

- At 128³ with 1 ms steps the outer cap count is six. Both caps are
  84% wet, so their first count rounds to five. Requesting four
  leaves all seven exports identical after stripping the two method
  labels. Requiring six adds 1,160 slots per history. Mean drag falls
  by 29.53 µN, with −15.23 µN from pressure and −14.30 µN from shear.
  Applying the reduced grade on every face at this clock instead
  gives 68.824, 68.776 and 68.764 mN for minima one, two and four.
- At 192³ with 0.5 ms steps the outer count is four. The caps are
  76% wet so their first count rounds to three. Raising the minimum
  to four adds 2,308 slots per history. Mean drag falls from 71.352
  to 71.300 mN, with −30.66 µN from pressure and −21.91 µN from
  shear. The remaining gap from full refinement is +48.16 µN.

The cap-only difference includes the pressure response elsewhere
on the body. It cannot be interpreted as an isolated cap shear load.
The [pressure tile tool](../../tools/bracket_pressure_tiles.py)
can also compare the three graded runs with `--first-layers=4`
on the same interior physical tiles.

## Practical choice

Start with the existing full edge refinement as the comparison
when the footprint fits. For a graded study, a minimum of two is a
useful second run if rounding leaves one wet layer. Inspect both
the wall force and the wet mean, then refine the bulk grid with a
matched clock. Use several wall placements and compare to an
appropriate reference for the quantity being designed. The new
minimum stays opt-in. It cannot replace bulk refinement or supply
an engineering uncertainty bound.
