# Wall refinement at bracket edges

Extending the refined wall model to the last intact pair of footprints
reduced the 96³ to 128³ change in mean hold drag from **10.22% to
7.28%**. Matching the upstream face's fractional position still leaves
a substantial difference. This is an experimental single-fluid option.
No physical force reference was used, and a smaller difference between
two grids does not establish greater accuracy.

## Reproduce a comparison

Run from the repository root. Start with the CPU case below. To use
CUDA, build with `--features cuda,parallel` and replace `cpu-mg` with
`cuda-mg`. Both run the wall layer solver on the host. Use a fresh
directory per run.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
out=$(mktemp -d)
target/release/examples/voxel_wall_refinement cpu-mg 32 uniform \
    --edge-strips=32 --inlet=.1 --ramp-s=.006 --integrated-inlet \
    --end-time=.012 --steps=12 --history-csv="$out/history.csv" \
    --budget-csv="$out/budget.csv" --patch-loads-csv="$out/patches.csv" \
    --pressure-response-csv="$out/response.csv" --wall-regions-csv="$out/regions.csv" \
    --viscous-csv="$out/viscous.csv" --wall-units-csv="$out/units.csv" \
    > "$out/solver.log"
python3 -B tools/bracket_regions.py "$out" > "$out/regions.json"
python3 -B tools/bracket_strips.py "$out" > "$out/strips.json"
```

Use `--wall-strips=32` for the original control. Keep the solver log,
response and regional CSVs with the run. The older history, budget,
viscosity, patch and wall-unit formats retain the numeric subdivision
count. The two methods share that count. The response and region
files identify the method as `strip` or `edge-strip`. A
[physical depth](voxel-wall-depth.md) appends `@D` to that label,
where D is in metres.

The [region checker](../../tools/bracket_regions.py) expects the supplied
bracket, 6 ms ramp, 12 ms end time and one accepted boundary at 6 ms.
It validates clocks, placements, area by orientation, every shear
component against the patch loads, and direct pressure subtotals
against the [pressure response](voxel-pressure-response.md). The
[strip checker](../../tools/bracket_strips.py) also checks the viscous
work and energy identities, opening impulses and endpoint geometry.
Use both when comparing methods.

## What the solver changes

The [original method](voxel-wall-strip-coupling.md) requires the
wall plane to extend one extra cell past each footprint on both
tangential axes. Near an edge that excludes complete pairs with
valid velocity samples. The experimental method relaxes only that
extra test at the wall. For each column it still requires

- two full footprints on one plane with matching normal, orientation
  and wet fraction
- valid apertures, samples and planar stencils for both footprints
- sight lines and clear outer layers, including the lateral fluid
  neighbours away from the wall
- independent primary velocities and no crossing with a primary
  velocity of a second candidate.

The [selector](../../src/voxel_material/viscosity/cut/planar/strip.rs)
rejects all participants in a conflict. A newly admitted candidate
can therefore exclude an earlier candidate. The layer integration,
mass partition, transverse coupling, explicit fallback and pressure
solver are unchanged. The extra coverage is available only on the
single-grid stationary pure-fluid model. Other wall methods and the
desktop default keep their prior behaviour.

### Measuring the regions

Call `simulation.enable_edge_wall_strips(32)?` or
`simulation.enable_wall_strips(32)?` before the first step. Enable
a [pressure selection](voxel-pressure-response.md#one-solve-at-setup)
and call `simulation.enable_wall_strip_audit()?`. The region audit
requires all wall patches to be axis-aligned. This restriction only
applies to the breakdown. Other slopes still use the full-cell
fallback without it.

`simulation.wall_strip_audit()` returns `None` until the first step
accepted after setup. Its outer array groups source walls by X, Y
and Z normal, both signs combined. The inner array follows the order
in the table. Each entry has `area_m2`, interval mean `shear_n` in
world XYZ on the solid, and scalar `pressure_n` for the direct effect
of that shear on the selected pressure force.

| Region | Meaning of a tangential half footprint |
|---|---|
| Refined | Owned by a column in the accepted layout |
| Edge | No pair of complete matching wall footprints at that location |
| Margin | An otherwise eligible pair fails the original extra clearance rule |
| Conflict | An eligible pair was removed because of overlapping velocity samples |
| Other | Remaining support failures such as insufficient outer depth or visibility |

The [classification](../../src/voxel_material/viscosity/cut/planar/strip/regions.rs)
checks candidates before excluding overlaps. A margin exclusion can
become a conflict in the extended method. The edge label describes
local voxel coverage. It does not identify a particular CAD feature.

A patch has two tangential components. Each component can be refined
on neither, one or both of its staggered faces. Every half footprint
is counted once, giving 2.8396 m² in total over the bracket's 1.4198 m²
surface. Never double the force. The explicit shear row is split
between its uncovered halves. Each refined column supplies its actual
integrated wall reaction. The first pressure group recovers
`strip_wall_n` and the remaining four recover `fallback_n`.
These direct terms exclude internal exchange and the later effects
on flow history.

The audit builds its patch table once. At 128³ the original strip
method with pressure weights used 1,041,342,600 host bytes before the
audit and 1,041,497,964 after it. The retained increase is six bytes
per patch plus two sets of 15 force records. Setup also checks the
storage for temporary geometry indices. With the extended method and
both diagnostics the corresponding total was 1,047,774,748 host bytes.
Both methods reported 407,147,008 device bytes. Separate trial and
accepted buffers keep the preceding result intact when a step is
cancelled or shortened.

## Momentum at a corner

A shear stencil on one wall can sample a velocity held fixed by a
perpendicular wall. At a reentrant corner the full-cell tangent may
average one free face and one blocked face. Both halves contribute to
the patch shear on the solid. Only the free half changes a fluid
velocity. A zero velocity can carry a reaction even when its power
is zero.

The [viscous assembly](../../src/voxel_material/viscosity.rs) now
accumulates the fixed entries of the same transpose that applies a
wall strain to the free velocities. For row c, stiffness k and
velocity u, the constrained part of the solid reaction is the sum of
`k cᵢ (c u)` over fixed samples i of each component. Inspect it in
`step.viscosity.constrained_solid_shear_n`. It is already included
in the surface shear. The open momentum audit includes its negative
times the step duration in `constrained_shear_ns` alongside exterior
constraints. On nested domains the solid term comes from the fine
grid once. The pressure, velocity, applied shear and surface loads
are unchanged.

The [slot tests](../../tests/voxel_wall_strip_contract/edge.rs)
reconstruct this force from exported shear and blocked apertures.
In the five-cell gap the omitted X impulse was 9.962 × 10⁻⁸ N·s.
The partially refined slot closes to less than 7 × 10⁻¹⁶ N·s. In the
100³ bracket run with extended strips the largest constrained X
impulse was 2.488 × 10⁻⁹ N·s to four significant digits. The
remaining X imbalance was below 1.2 × 10⁻¹⁷ N·s.

## Bracket measurements

The model fluid has density 1 kg/m³ and viscosity 0.001 Pa·s.
The inlet smoothly reaches 0.1 m/s at 6 ms and holds for 6 ms.
Transverse walls are free slip. The pressure outlet is at zero gauge
pressure. Results below are time-weighted means during the hold.
This interval is transient. Each grid is uniform, with the same
number of cells on all three axes. The baseline step is 1 ms and
the wall model uses 32 subdivisions per full refined parent.

| Grid | Original coverage | Extended coverage | Original drag (mN) | Extended drag (mN) |
|---|---:|---:|---:|---:|
| 32³ | 53.58% | 78.82% | 39.386 | 49.495 |
| 64³ | 72.72% | 86.39% | 54.533 | 58.114 |
| 80³ | 78.35% | 89.52% | 61.707 | 63.395 |
| 96³ | 80.68% | 90.03% | 63.870 | 64.234 |
| 100³ | 85.78% | 94.99% | 67.167 | 67.569 |
| 112³ | 83.63% | 91.74% | 68.950 | 67.666 |
| 128³ | 87.39% | 94.63% | 70.395 | 68.911 |

At 128³ the number of active columns rose from 40,658 to 44,024.
Rejected conflicts rose from 428 to 444. The geometry aligns exactly
at 100³. Moving from 96³ to 100³ changes both spacing and placement.
The next rows compare the finer grid minus the coarser grid at
96³ and 128³. All entries are mN.

| Method | Total drag | Surface pressure | Surface shear | Upstream pressure | Reaction from fluid momentum |
|---|---:|---:|---:|---:|---:|
| Original | +6.526 | +4.587 | +1.938 | +3.786 | +7.049 |
| Extended | +4.677 | +3.473 | +1.204 | +2.882 | +5.235 |
| Extended, 0.5 ms | +4.630 | +3.437 | +1.193 | +2.862 | +5.190 |
| Extended, 16 subdivisions | +4.633 | +3.458 | +1.175 | +2.870 | +5.191 |
| Extended, upstream f = 0.16 | +4.272 | +3.332 | +0.940 | +2.264 | +4.644 |
| Extended, upstream f = 0.88 | +3.348 | +2.878 | +0.470 | +2.306 | +3.522 |

Use `--steps=24` for the 0.5 ms comparison. Use `--edge-strips=16` for
the subdivision control. For each matched fraction use the same
[zero-mean interpolation](voxel-wall-strip-coupling.md#matching-the-upstream-face-within-a-cell)
of two translated runs on one grid as in the pressure study.
The upstream face contributes to the surface pressure column. The
reaction is a separate calculation from momentum and exterior loads.

### Direct response of upstream pressure

The table partitions the pressure change caused directly by wall
traction, again in mN. The location of the shear can differ from the
upstream face where the pressure is evaluated.

| Region | Original change | Extended change |
|---|---:|---:|
| Refined | +2.292 | +2.248 |
| Edge | +0.180 | +0.113 |
| Margin | +1.118 | 0 |
| Conflict | −0.011 | −0.018 |
| Other | −0.016 | −0.016 |
| All direct terms | +3.563 | +2.326 |

The extended direct change consists of +0.889 mN from the X walls,
+0.339 mN from the Y walls and +1.099 mN from the Z caps. Other
viscous changes add +0.654 mN while transport contributes −0.098 mN.
The remaining sensitivity is concentrated in the refined columns.
Changing the number of layers has little effect in this comparison.
The refined depth in metres still changes with grid size, as does
the location of the first pressure sample. The
[fixed-depth study](voxel-wall-depth.md) isolates the first of these
effects while keeping column selection unchanged.

Across 23 bracket runs the two checks covered 300 accepted steps
and 4,697,976 patch rows. The largest discrepancy in predicted
upstream pressure was below 1.53 × 10⁻¹¹ N. The maximum absolute
imbalance in X momentum was below 1.67 × 10⁻¹⁷ N·s. On the 32³
extended run CPU and CUDA agreed to within 8.50 × 10⁻¹⁵ N on
individual regional pressure terms and 6.19 × 10⁻¹³ N on the
whole bracket pressure force in X.
