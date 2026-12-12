# Engineering execution record

2026-12-12. Retained the prior worktree, solver executable and startup
measurements as the baseline. The integration owner coordinates the
independent implementation areas in the [plan](plan.md).

## 2026-12-12 — first integration

The integration owner reproduced the previous short interval on uniform,
fixed and expanding grids, then added pressure refresh and compensated
interface closure. Separate contributions covered open boundaries,
schedule replay and reports, and wall units with desktop inspection.
The native release with CUDA and both headless examples were built.
There are no changes to recording formats. Rust literals for
`RefinedStepReport` now need `refresh_passes` and `composite_open_exchange`.
Literals for `CutWallShear` need `y_plus`.

### Evidence

- [Matched steps](../../implementation/voxel-wall-refinement.md#matched-timestep-study)
  compare raw forces on 26 identical intervals across five CUDA runs.
  The largest adaptive surface minus reaction discrepancy fell from
  1.020 to 0.284 mN. The uniform comparison is independent of that
  balance. The additional 32-step case shows the tradeoff on growth.
- [Inlet tests](../../implementation/voxel-wall-refinement.md#open-bracket)
  compare a 24³ parent on CPU and CUDA with uniform 48³ and a 64³ parent
  on CUDA with uniform 128³. A [five-grid study](../../implementation/voxel-bracket-resolution.md)
  also checks half-steps at 64³ and 128³. It identifies an unresolved
  wall stress issue.
- Recomputed friction velocity and y+ from the exported traction and
  distance on 25,694 patches per periodic run. Independently compared
  130 periodic and 60 open-flow report rows to the CSVs using Chromium.
  Checked switching, dimensionless scales and phone-width layouts.
- Verified [native results](../../implementation/voxel-wall-units.md#find-the-peak-in-the-desktop)
  with pointer and keyboard input under Linux Xvfb and Mesa. The desktop
  still advances a single grid. Nested runs use the Rust API and example.

### Checks

On Linux x86-64 with the RTX 5090 Laptop GPU, the release library and
21 voxel integration targets passed 296 ordinary tests. All 33 optional
voxel integration checks and three optional refinement library tests
also passed. The other 16 long-running library validation studies were
outside this set. CUDA Compute Sanitizer reported zero errors on the
open growth and repeated short-step cases. The example passed five
tests and the report tools passed thirteen. The desktop passed 19
selected tests plus the 128³ cold reopen and CUDA replay tests. Two
separate desktop audits requiring prerecorded fixtures were excluded.
Strict Clippy, rustdoc, no-default-feature checks, formatting and
whitespace checks passed.

See [remaining issues](issues.md) before interpreting this evidence as
physical validation or extending the model.

## 2026-12-12 — interface momentum and wall alignment

The integration owner paired transport stages, implemented the pressure
force correction and its diagnostics, linked the comparison mode and
replayed the uniform and nested studies. Separate contributors built
the independent pressure and momentum tests, the wall alignment study
and the cubic export. The desktop release and the two examples were
rebuilt with CUDA. The recording formats and single-grid controls
are unchanged.

Partial two-way runs now share advective momentum by default.
`enable_two_way_with_independent_advection` reproduces the earlier
two-way method. One-way operation remains the wrapper default.
Rust literals for `RefinedStepReport` need `pressure_passes`,
`pressure_residual_max_m_s`, `pressure_residual_rms_m_s`,
`pressure_impulse_residual_ns` and `pressure_work_residual_j`.
The pressure correction is opt-in. The endpoint cubic estimate is
also opt-in and leaves solver forces and y+ unchanged.

### Evidence

- Prior independent advection missed 0.000396728515625 N·s of transverse
  momentum in each of two pulse tests. The [shared flux tests](../../implementation/voxel-interface-momentum.md#how-the-momentum-transfer-works)
  cover both directions, signed counterflow, different stage counts,
  rollback and three-component transport at corners.
- A first implementation transferred the old pressure impulse to
  prescribed fine normals without balancing gravity before strain.
  The existing gas hydrostatics test failed. Restoring the balance
  passed that test. On the growing bracket, the relative X force
  history difference from uniform fell from 0.15857% in that intermediate
  build to 0.08526% with the fix. The earlier independent method gave
  0.11033%. Two pressure passes reduced it further to 0.06656%.
- The [matched bracket runs](../../implementation/voxel-interface-momentum.md#matched-runs-on-the-bracket)
  include the fixed and growing periodic grids and an open inlet.
  Pressure force iterations reduced peak RMS mismatch on all three.
  The measured changes in shear and pressure impulse depend on the case.
  Work from pressure variations within a tile remains. The [pressure
  checks](../../implementation/voxel-interface-momentum.md#pressure-force-and-work)
  reconstruct these quantities from individual fine samples.
- The [planar tests](../../implementation/voxel-wall-alignment.md)
  use 48 combinations of wall spacing, offset and time. Across the
  five uniform inlet runs the histories and original fourteen wall
  columns matched earlier exports exactly. On a common inset of the
  bracket the 96³ to 128³ shear change was +83.46% for matched shear
  and +56.90% for the cubic estimate. Local stress remains unresolved.

### Checks for this integration

The release library and 22 voxel integration targets passed 316
ordinary tests. All 33 optional voxel integration tests, six optional
refinement library tests and the optional CUDA wall alignment test
passed. Sixteen additional long-running library studies were outside
this set. The CPU build without default features passed 39 targeted
tests. The example passed five tests and the report tools passed
thirteen. Invalid or conflicting comparison options were rejected.
Compute Sanitizer reported zero errors on both six-step CUDA runs with
growth and two pressure passes, one periodic and one with an inlet.
Strict Clippy, rustdoc, the desktop and minimal builds, formatting
and whitespace checks passed. See [open questions](issues.md) for
the remaining limits on physical interpretation.

With independent advection, the fixed, growing and inlet wall exports
and histories matched the preceding integration byte-for-byte. In
Chromium the three local reports matched 256 displayed history entries
to their input rows, counting each report's reference. Verification
included switching among all three nested runs, the last step, wall
vector difference maps and y+.

## 2026-12-12 — shared viscosity and inlet initialization

The integration owner implemented the joint viscous operator on the
two active regions, pressure-opening predictor restriction and the
initial inlet projection pairs. Separate contributors built independent
momentum and work checks, open-boundary and cancellation tests, CLI
options and prescribed wall fields. The integration owner added the
three-axis edge tests, extended the comparison reports, ran the
resolution and coupling studies and rebuilt the desktop and examples.

Both options are experimental. Existing runs keep separate viscosity
and the original inlet initialization unless explicitly changed.
Rust literals for `RefinedStepReport` need `interface_viscosity`.
For partial grids using shared stress, use the fine solid load and the
joint energy report. The settings are available in the wrapper and
bracket example. The desktop remains single-grid. CSV and recording
formats are unchanged.

### Evidence

- The [stress study](../../implementation/voxel-interface-viscosity.md)
  covers equal and opposite shear impulse, a normal pulse, constrained
  normal work, corner reciprocity, strain under rigid rotation, spatial
  decay of a cosine mode, hydrostatics, open flux and cancellation.
  Combining the normal masses when bounding their common acceleration
  preserved the 2.47683 ms timestep without relaxing any tolerances.
- With two pressure passes the periodic fixed-grid force difference
  from uniform fell from 0.06589% to 0.03731% and the growing difference
  from 0.06656% to 0.04949%. Both force differences increased without
  the pressure iterations. The growing grid's signed surface impulse
  gap approached the uniform value while increasing in magnitude.
- On the growing inlet grid the original 0.27955% difference rose to
  0.82301% with shared viscosity alone and 0.93923% with coupled
  initialization alone. Together they gave 0.11852%. Tests with fixed
  buffers and 32³, 64³ and 128³ references show that the ranking
  depends on the grid. A small total can hide component errors.
- The [wall study](../../implementation/voxel-wall-oblique.md) used
  24 prescribed cases. At 128 × 128 × 12, force was underestimated
  by as much as 6.66% on the prism and 4.17% on the bracket. Discrete
  work checks passed in both cases. These tests isolate spatial error
  in the applied traction. They do not establish accuracy on an evolving
  wake or a turbulent wall.

### Verification

The release library and 22 voxel integration targets passed 331
ordinary tests. The 35 optional integration tests, eight optional
refinement tests and three optional wall tests passed. Sixteen other
long-running library studies were outside this set. The example
passed seven tests and the comparison tool passed fourteen.
The build without default features passed 51 targeted CPU tests.
Strict Clippy, rustdoc, the CUDA desktop and headless release builds,
formatting, documentation links and whitespace checks passed.
Compute Sanitizer reported zero errors on three six-step CUDA runs
with growth and shared viscosity, covering periodic flow and an inlet
with both initialization modes.

The eight earlier CPU configurations produced byte-identical force
histories and wall exports. Chromium checked 584 history entries
across six standalone reports, counting each reference. It also
checked the individual pressure and viscous scores, last interval,
wall vector and y+ controls and the layout at phone width.
See the [outstanding questions](issues.md) before using these
differences to select an engineering model.

## 2026-12-12 — pressure variation, inlet growth and shear impulse

The integration owner implemented [pressure and viscosity on subfaces](../../implementation/voxel-subface-pressure.md),
the inlet constraint, diagnostics, CLI, matched studies and integration
checks. Independent contributions covered the transfer identity and
outlet correction, inlet contract checks, and the transient wall test.
The transfer now fills shell cells with the old accepted subface rates
where they touch the old block. Reconstructing them again from parent
means could introduce a divergence error when copying the overlap.

The optional settings are `--subface-pressure`, `--subface-viscosity`
and `--balanced-inlet`. The public `RefinedStepReport` gained
`subface_pressure: Option<SubfacePressure>`. Callers constructing this
report by literal must supply that field. The existing mean impulse
and work diagnostics remain available. In subface mode work excludes
the pressure work actually applied to the deviations. Neither stored
recordings nor the history CSV schema changed. All three options are
off by default. The production wall stress operator is unchanged.

### Evidence

- For the growing 128³ inlet comparison, X force history difference
  fell from 0.11852% to 0.04729% with two subface pressure passes.
  It reached 0.13054% with free viscous deviations. At the same
  periodic endpoint, a 40-step clock accommodated the stricter
  viscous limit. Both options together gave 0.03415% compared with
  0.04961% for mean coupling. The internal momentum reaction gap
  increased. See the [longer runs and residuals](../../implementation/voxel-subface-pressure.md#longer-transients).
- [Full coverage at an inlet](../../implementation/voxel-growth-momentum.md)
  exposed a 7.37 µN·s X jump with subface pressure. Enforcing the
  flux moments during both initialization and projection reduced
  the magnitude below 1.4 × 10⁻¹⁶ N·s in the forward case. Newly
  refined outlet tiles allow a separate transverse correction.
  Changing the constraint after startup in an isolated trial produced
  a 3.99% difference in total force history. The shipped API requires
  matched initialization. With it, the difference was 0.19574%
  against 0.18211% without balancing.
- The [evolving plate](../../implementation/voxel-wall-transient.md)
  showed 8.01% impulse error for aligned geometry and 38.69% for a
  1/64-cell offset at N = 64. Fluid momentum closed within
  4 × 10⁻¹⁸ N·s over all twelve cases. A separate experimental
  interpolation reduced the error at the small offset to about 8%.
  That trial lacked general geometry and sample-distance checks.
  The [next implementation](plan.md#next-implementation) will test
  whether the improvement holds with explicit validity conditions.

### Verification and limits

Accepted for numerical comparisons on Linux x86-64. The release
library and all 22 voxel integration targets passed 350 ordinary
tests. The optional set passed 36 integration tests, 11 refinement
tests and four wall reconstruction tests. The latter groups include
stretched cells, CUDA parity, the 128-cell alignment sweep and the
fine transient. Sixteen other long-running library validation studies
were outside this set. The bracket example passed ten tests and the
comparison tool passed fourteen. Without default features, 68 targeted
CPU tests passed. Strict Clippy with and without CUDA, rustdoc, the
CUDA desktop and two release example builds, formatting, local
documentation links and whitespace checks passed. Compute Sanitizer
reported zero errors in four runs covering periodic flow, coupled and
balanced inlets, shared stress, growth and full coverage.

Ten earlier CPU configurations without growth produced byte-identical
wall and force exports. Two four-step growth checks using the old
settings changed at roundoff when the shell used actual accepted
rates. The largest difference in a force component was 3.23 × 10⁻¹⁶ N
and in a shear component 1.74 × 10⁻¹⁸ Pa. The final CUDA executable
reproduced both balanced 128³ histories and endpoint exports exactly.
The documented opening commands reproduced the uniform reference
and all six alternatives byte for byte.

Chromium verified 1,482 accepted intervals including the repeated
references in seven reports. Checks covered component forces,
impulses, volume or reaction, growth markers, wall vector and Y+
controls and phone layout. A fresh extraction of the comparison
archive passed the offline navigation and numerical summary check.
See [open questions](issues.md) for the limits on engineering use.

## 2026-12-12 — applied planar traction and startup

The integration owner implemented optional positive wall strains in
the viscous update, including transpose force scattering, stability,
wall units, trial states and refinement. Contributors independently
checked plate profiles and transient impulse, prism and bracket force
and work, CUDA parity, and export metadata. The default remains the
full-cell method. The [study](../../implementation/voxel-planar-traction.md)
contains formulas, physical assumptions, commands and comparisons.

Rust callers constructing `CutWallUnits` now supply `sample_distance_m`
and `stencil`. The normal distance gives the effective spacing for y+.
`VoxelMaterialError` gained `UnsupportedPlanarTraction`. Existing
recording profiles cannot represent the optional method, so the run
and publication APIs reject it. Existing CSV columns stay unchanged
unless planar wall units are requested.

### Evidence

- On the smooth forced plate, all twelve shifted cases improved both
  shear impulse and final velocity. At N = 64 the largest impulse error
  fell from 38.69% to 5.99%. Quadratic profiles recover exact traction.
  Prescribed unsteady shear converges faster than layer dissipation.
- The prescribed bracket force error envelope fell from 4.17% to 0.91%
  at N = 128. Peak local error remained 9.88%. Dissipation worsened at
  four of twelve grid positions, with up to 15.90% less viscous step
  headroom. The loaded inclined wall retained the original calculation.
- Five uniform inlet grids reached 12 ms on the same clock. Moving
  from 96³ to 128³ changed mean inner shear by −7.15% and total X
  impulse by +28.46%. At 128³, halving the timestep changed each by
  less than 0.74%. These are numerical sensitivities. The bracket
  load remains unsuitable as a physical reference.
- The two growing inlet runs and one periodic run stayed within 0.05%
  of the corresponding uniform X-force history and within 0.03% of
  its endpoint wall vector field. Growth, stability, integrated volume
  and local work checks passed. The periodic clock needed shorter
  steps than the earlier 26-step comparison.
- The additional [impulsive plate](../../implementation/voxel-planar-traction.md#impulsive-flat-plate-startup)
  isolates sudden no-slip startup. At N = 128 the worst impulse error
  fell from 37.17% to 4.91%. On N = 32 the new endpoint overshot by
  41.12% at a half-cell shift. A separate one-dimensional diffusion
  calculation reproduced the 32 force and impulse error pairs to
  within 10⁻⁹ in relative error.

### Verification

The release build passed 158 regular voxel integration tests and 36
additional tests with CUDA enabled, plus 11 bracket example tests.
Both examples and the CUDA desktop built in release mode. Strict
Clippy checks with CUDA and without default features passed, as did
rustdoc, formatting, the local link checks and 16 Python tests.
Compute Sanitizer reported zero errors for a growing balanced inlet
and for fixed and adaptive collapse runs with CUDA bulk transport.

All four CPU comparisons using the original settings produced
byte-identical force histories and wall exports. A fresh uniform
128³ planar inlet with twelve nominal steps reproduced the scheduled
run byte for byte. Chromium checked all 116 time samples in the two
comparison pages, force components, step selection, wall vectors,
y+ and narrow viewports. A fresh extraction of the archive passed
offline navigation and numerical summary checks.

The CUDA and parallel library build passed 206 regular tests and
18 extended tests covering cut-wall viscosity and refinement. Sixteen
other optional library studies were outside this run. All 32 startup
error pairs agreed with the independent column calculation on the
final test build.
