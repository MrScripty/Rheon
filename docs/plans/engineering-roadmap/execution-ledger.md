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

## 2026-12-12 — inlet acceleration and open momentum

The [inlet study](../../implementation/voxel-inlet-startup.md) adds
a cubic speed ramp from rest, a single-grid open momentum audit and
an opt-in pressure-end condition for developed channels. Fixed,
adaptive and growing runs use the accepted clock. A partial two-way
grid refreshes its pressure history during acceleration and into the
first interval at constant speed. Existing recording profiles explicitly
reject time-dependent inlets and developed pressure sections.

Separate contributors implemented the opening audit, channel operator,
analytical comparisons and interactive report. Integration covered
time sampling and rollback, the staggered advective impulse in every
stage, the fixed-wall reactions for developed ends, command-line and
recording behavior and the verification runs.

### Evidence

- The four uniform grids from 32³ through 128³ used two timesteps,
  two wall methods and two startup conditions. A fresh calculation
  from the 576 accepted intervals and endpoint patches reproduced
  all 64 window summaries. At 128³ with a 0.5 ms timestep the
  ramped mean hold force was 32.42 mN using full cells and 77.05 mN
  with planar traction. The startup viscous impulses changed by
  +9.55% and +8.30% when halving the step. Transporting the start
  speed leaves an inlet deficit of 0.025 L on the shorter clock.
- The largest absolute X closure after accounting for all staggered
  transfers was 1.72 × 10⁻¹⁷ N·s or less per interval. The largest
  absolute window discrepancy with the reported surface loads was
  103.33 µN·s or less. The largest absolute window volume imbalance
  was 1.28 × 10⁻¹⁶ m³ or less. No acceptance threshold for the
  physical surface load follows from the discrete closure.
- The 16-cell developed channel matched the periodic control and the
  analytical pressure drop. Mean speed error was +0.95%, wall shear
  error −0.70% and wall impulse error −2.61%. Agreement deteriorated
  with reservoir ends, which represent a different physical condition.
  Rotated and reversed cases checked the full field. A transverse
  forcing case exercised the wall reaction away from axial flow.
- The 128³ original startup reproduced both previous wall exports and
  histories byte for byte at 1 ms and the planar case at 0.5 ms.
  CPU uniform and growing controls at 24³ also matched the previous
  executable. Compute Sanitizer found zero errors on the uniform
  and growing CUDA ramp cases. Peak CPU versus CUDA X pressure-force
  differences were smaller than 7 × 10⁻¹⁴ N in those runs.

### Verification

The release checks passed 178 regular voxel integration tests and
39 additional tests with CUDA and parallel features, plus 12 bracket
example tests. Both headless examples and the CUDA desktop built in
release mode. The selected CPU tests without default features passed
59 cases including the example. Strict Clippy with both feature sets,
rustdoc, formatting and local documentation link checks passed.
All 25 bracket analysis tests passed. Chromium checked the 2,304
chart values from a fresh offline archive extraction and the layout
at widths down to 320 pixels.

The CUDA and parallel library build passed 208 regular tests plus
seven extended cut-wall tests and eleven extended refinement tests.
Sixteen other optional library cases were outside this run.
The next priorities are the volume deficit during acceleration,
the pressure and viscous contributions by surface region and the
momentum balance across partial fine-grid coverage.

## 2026-12-12 — time-integrated inflow and bracket loads by face

Added opt-in [interval-mean inlet transport](../../implementation/voxel-integrated-inlet.md)
on uniform, adaptive and refined runs. The [wall export](../../implementation/voxel-bracket-faces.md)
pairs the accepted pressure with explicit viscous shear on each cut
patch. The ordinary stepping path, the step-start ramp and the
projected start remain available. The budget CSV appends `integrated`.
The comparison accepts earlier budgets without the flag. Desktop and
recording support for ramped boundary conditions remain outstanding.

### Evidence

- The 16 new uniform runs together with 32 controls cover 864 accepted
  steps and 96 windows. The prescribed 0.900 L entered at both tested
  timesteps with mean transport. At 128³ halving the timestep changed
  the full-cell and planar startup viscous impulses by −0.28% and
  −1.04%. With step-start sampling the changes were +9.55% and +8.30%.
  The startup surface discrepancy increased by 0.335 and 0.130 µN·s
  in magnitude on the longer step. Keep the new rule opt-in.
- On all six inlet orientations the analytical plug, phase and heat
  checks passed. A liquid-displacing-gas test caught an excess pressure
  impulse of 8.24 × 10⁻⁸ N·s. Removing only the provisional acceleration
  of the original mass restored the expected impulse to within
  10⁻¹² N·s. The mean velocity remains one sample for nonlinear fluxes.
- Twelve reruns exported 3,109,824 interval samples on cut patches.
  The wall snapshots, accepted histories and budgets matched their
  interval-mean controls byte for byte. Independent pressure and shear
  sums recovered the interval forces. A tetrahedron test checked
  hydrostatic pressure, viscous torque, memory limits and cancellation.
- At 1 ms the 96³ to 128³ planar hold drag increase was 16.513 mN.
  Of this, 8.028 mN came from cell pressure, 0.680 mN from linear
  reconstruction and 7.805 mN from shear. At 0.5 ms the change was
  16.264 mN. The full-cell totals mask local changes of opposite sign.
  The aggregate load remains unsuitable for design use without further
  spatial convergence and physical validation.

### Verification

The release suite passed all 237 voxel integration tests including
extended CUDA cases and 13 bracket example tests. The CUDA desktop
and both headless examples built in release mode. The CUDA and
parallel library run passed 208 regular and 11 extended refinement
tests. The remaining 23 optional library cases were outside this run.
The selected CPU tests without default features passed 78 cases
including the example. Strict Clippy passed with both feature sets.
Formatting, rustdoc, both CPU reproduction recipes and 32 Python
bracket tests passed.

Compute Sanitizer found no errors in the 24³ uniform and growing
interval-mean CUDA examples. Compared with CPU, the maximum pressure
force difference was below 5.6 × 10⁻¹⁴ N. Projected startup still
matched the earlier CPU binary on both grids. Chromium verified 10,368
startup chart readings and 10,480 face report values across the eight
comparisons after archive extraction. Mobile checks reached 320 pixels.

Next extend the open-domain balance to a partial fine block and
account for growth transfers. Keep the surface discrepancy visible
alongside the discrete closure. Test sensitivity of the upstream
pressure and cap and underside shear to wall placement and resolution.

## 2026-12-12 — open momentum on nested grids

Added an opt-in [composite momentum budget](../../implementation/voxel-composite-momentum.md)
for fixed and expanding blocks on a globally stepped open simulation.
The ordinary step report, uniform CSV and recording formats are unchanged.
The example exports accepted grid bounds and physical, interface and
transfer impulses. An offline comparison pairs each simulation with a
uniform fine reference and separates acceleration from constant inflow.

Independent contributions covered staged transport, viscous stress,
operator tests, contract tests and the report. Integration covered
the composite control volume, retries, pressure, velocity reset,
exterior half masses, growth, example exports and data checks.
An early split-inlet assertion used the requested timestep after a
retry. The accepted duration gives the prescribed impulse.

### Findings

The 31-case CUDA comparison used 372 accepted intervals with 30
expansions. All cases transported 0.900 L. The largest absolute
X closure was below 1.95 × 10⁻¹⁶ N·s. An independent reconstruction
from momentum, applied impulses and force histories confirmed that
bound. The maximum absolute transfer discrepancy was 1.05 × 10⁻¹⁷ N·s
or less. The 64³ parent with capped growth used 63.67% as many grid
cells as uniform 128³ and gave a peak hold drag gap of 0.01962 mN.
Its mean hold drag was 76.7485 mN and inferred reaction 76.9638 mN.

### Verification

The release suite passed 245 voxel integration tests across 24
targets, including extended CUDA tests, and 13 bracket example tests.
Built the desktop and both examples with CUDA in release mode. The
CUDA and parallel library suite passed 211 regular tests and 11
extended refinement tests. The remaining 23 optional library cases
were outside this run. The two opening suites and example passed
64 CPU tests without default features. Strict Clippy passed in both
configurations. Formatting, rustdoc, the CPU recipe and 35 Python
bracket tests passed.

Compute Sanitizer found no errors on a split opening or during growth.
The maximum pressure force difference between CPU and CUDA was below
5.4 × 10⁻¹³ N. Wall data and histories for four nested runs matched
the previous binary byte for byte. Uniform 32³, 64³ and 128³ wall
snapshots, histories and budgets were unchanged.

Two sequential passes in opposite order without the audit matched
the histories and wall snapshots of all three timed cases. Uniform
128³ took 28.11–28.22 s, fixed refinement 27.01–27.41 s and capped
growth 44.24–44.58 s. A fresh extraction of the archive reproduced
both window summaries and the offline report byte for byte. Headless
Chromium verified 2,592 force readings over the three time windows,
all 13 chart options and widths down to 320 pixels.

Next test the sensitivity of the upstream pressure and underside
and cap shear to grid alignment. Measure the changes in clearance
and use the uniform reference to separate spatial sensitivity from
the effect of nesting.

## 2026-12-12 — bracket placement and transient layer resolution

Added [translated grid tests and a flat-wall control](../../implementation/voxel-bracket-alignment.md).
The example accepts signed mesh offsets in grid cells and exports
placement, viscous work, dissipation and stability data on uniform
grids. Existing simulation defaults and recording formats are unchanged.
Separate contributors extended the patch geometry checks, implemented
the reduced column calculation and built the two offline reports.
Integration included solver exports, 3D operator tests, comparison
controls, diagnostics and the CPU and CUDA studies.

### Results

The 89 open bracket cases completed 1,068 accepted steps with 0.900 L
admitted per run. Maximum absolute X closure was below 1.72 × 10⁻¹⁷ N·s.
Relative to adjacent whole-cell controls, the +0.5 cell shift in Y
raised 96³ hold drag by 4.231 mN and 128³ hold drag by 0.025 mN. The
same Z shift reduced 128³ hold drag by 3.053 mN. Matching the fraction
cut by the upstream face still left a 6.41–6.75 mN increase in its
pressure load from 96³ to 128³.

In the isolated planar layer, fixing the wet fractions and changing
spacing from 1/96 to 1/128 m raised the hold shear force by 3.94–3.98 mN.
Changing just the fractions added 0.43–0.47 mN. The error against the
analytical hold shear grew initially with refinement. The 1/2048 m
columns reduced it to below 0.45% on every planar plate at 1024 steps.
The column results exclude pressure, corners and flow redistribution.

### Verification

Passed 212 regular release library tests and all 13 selected wall
alignment tests including the extended plate studies and CUDA parity.
The 3D viscosity operator and independent 1D calculation agreed to
within 10⁻¹² Pa on startup and hold means in the ramp fixtures. Both
CPU and CUDA builds passed 15 example tests. Strict Clippy, formatting,
rustdoc, the CPU recipe and 54 Python tests passed. The original
96³ to 128³ comparison reproduced the +16.51324 mN change in hold
drag. Parallel and sequential readers agreed on the short CPU study.

Chromium checked 11,088 displayed placement readings and 2,304
layer table values offline, with keyboard, pointer and layout checks
down to 320 px. Independent summaries from each history, momentum
budget and work record matched all 198 placement window rows.
The 576 resolution records matched the eight separate synthetic
column exports. The original unshifted wall snapshots, budgets and
histories at 32³, 64³, 96³ and 128³ were unchanged. Extracting the
534 raw files reproduced the window CSV and placement HTML byte for
byte. All 382 entries in the compact results archive matched their
source files.

Next quantify the effect of local wall-normal resolution on applied
stress and dissipation before changing the default traction. Keep
the upstream cell pressure study independent of reconstruction.

## 2026-12-12 — conservative resolution at a finite wall

Implemented the [wall-normal strip experiment](../../implementation/voxel-wall-strip.md)
in the viscosity tests. One tangential column partitions its existing
dual masses. Its final flux acts on the first unsplit neighbour.
The trial on the finite plate replaces both derivatives of the
corresponding mixed strains, scatters the transverse impulses and
retains the uncovered fraction of each existing wall row. No production
method, recording or desktop selection changed.

Contributors implemented the planar geometry and bracket coverage
checks, independent analytical and depth controls, and interactive
report. Integration covered the tridiagonal update, work and impulse
checks, 3D scatter, two startup schedules, export and verification.

### Results

The 1,278 plate windows distinguish timestep, spacing, alignment and
subdivision. At N = 128 and 1 ms, the worst ramp and hold errors in
mean shear fell from 53.27% and 33.92% for planar traction to 0.489%
and 0.497% with 32 subdivisions. The largest per-update momentum and
energy residuals were below 3.68 × 10⁻¹⁶ Pa·s and 2.10 × 10⁻¹⁶ J/m².

At 192 steps the impulsive endpoint error fell from 1.316% to 0.0079%
when the transition moved from three to six refined parents. A
two-half-step start still lost about 1.73% of the analytical
dissipation to time discretization. At depth six, grading the first
interval with a cubic sequence kept final shear error below 0.004%
and dissipation error below 0.005% across four offsets and three
clocks. This adds 31 solves. The steady test preserved the imposed
pressure-driven equilibrium. The prescribed gradient does not test
the 3D pressure projection.

At 128³, 13,070 columns qualified for X shear on the centred bracket,
covering 87.72% of the corresponding wall area. A depth of six
generated 530 overlapping Z columns. Removing every overlapping
column left 40,556 candidates across the three tangents. The count
includes the unsplit neighbour when checking for shared velocities.

### Verification

Passed 223 regular release library tests and all 41 cut-wall tests
including ignored studies. All 13 CPU-only and 14 CUDA-enabled
strip checks passed. The nonuniform 3D probe compared every velocity
and patch force. Central impulses and endpoint stresses matched on
the two ramp fixtures and both tested impulsive schedules with CUDA
bulk assembly. The thin layers ran on the host. CPU-only debug and
CUDA-enabled release produced identical report files.

Formatting and strict Clippy passed with and without CUDA. With the
repository's Python test dependencies, 262 tests passed and 27 were
skipped for missing optional fixtures or configuration. Offline
Chromium checked 1,782 measurement and quantity combinations,
keyboard, pointer and layouts down to 320 px. Extracting the 12-file
archive and rerunning the exporter reproduced all nine report files.

Next verify shared transverse coupling, partial fallback forces and
moments, and unrestricted finite-plate evolution. Keep the bracket
comparison behind those checks and continue the separate investigation
of the upstream pressure solution.

## 2026-12-12 — wall strips coupled to 3D flow

Added [an experimental uniform-grid option](../../implementation/voxel-wall-strip-coupling.md)
for stationary single-phase cut meshes. The default full-cell and
optional planar operators remain available. Independent contributions
covered geometry and conflicts, command-line options, export checks,
public contracts, transverse stability and a real-valued reference
for the time integrator. Integration included the signed bulk strain
replacement, implicit columns, shared normal impulses, partial
patch loads and moments, trial history, finite plate and bracket runs.

### Numerical decisions

The initial midpoint integrator produced −0.29239 Pa final shear
against a positive 0.01897 Pa despite a small ramp impulse error.
A two-stage Radau IIA update now solves one complex tridiagonal
system per column. The same coupled plate returned 0.01851 Pa.
Every interval reports the implicit damping and explicit correction
separately. Independent checks covered a dense real implementation,
the transverse power bound, manufactured mixed derivatives, retained
fine histories after cancellation, retries, allocation limits,
pressure and shear loads, torque, and unsupported recording.

All finite plate velocities evolved freely under viscosity and the
prescribed forcing. At 128 normal intervals per metre, across five
wet fractions including 1/256, errors in the 1 ms ramp and hold
impulses reached 1.59% and 1.95%. At 0.5 ms these became 1.02% and
2.45%. Impulsive startup retained nearly 6% error at the endpoint.
These tests include the effects of the finite plate and the transition
to coarse layers. They use prescribed forcing without projection.

### Coupled results

On the open bracket, the 96³ to 128³ change in hold force fell from
16.513 mN with planar traction to 6.526 mN with strips at 1 ms.
Changing to 0.5 ms left 6.441 mN. At 128³, 40,658 columns were used
and 428 excluded for conflicts. The additional reported host payload
was 76,686,512 bytes. The layer solves ran on the host with CUDA bulk
assembly. The 32³ planar control reproduced all five baseline files
byte for byte. The largest difference in 32³ CPU and GPU pressure
force was 7.34 × 10⁻¹³ N or less.

Four translated controls matched the upstream face at wet fractions
0.16 and 0.88. The change on that face dropped from 6.409–6.747 mN
in the prior planar comparison to 3.103–3.189 mN. The change from
adjacent cell pressures alone stayed at 3.079–3.249 mN. Next test
the projection with prescribed incoming face data and measure
individual contributions to the pressure right-hand side.

### Verification

Passed 231 regular release library tests, the three coupled plate
checks and all 47 remaining cut-wall checks with ignored studies
enabled. Passed 253 tests in 25 release voxel integration suites
with ignored cases enabled, and 20 release wall-refinement example
tests. The desktop and both cut examples built with CUDA. CPU-only
debug passed 38 regular cut-wall checks and seven public contracts.
The CUDA-enabled run passed all eight public contracts. Formatting
and strict Clippy checks passed with and without CUDA.

The Python discovery run passed 264 tests and skipped 27 needing
optional fixtures or configuration. After the final checker addition
the focused suites passed all 41 bracket and 14 wall-strip tests.
The checker processed seven centred and four translated strip runs.
Offline Chromium exercised all six component and time selections
at widths from 320 to 1,152 px. All 72 entries in the compressed
summary and measurements matched their individual files.

## 2026-12-12 — pressure on selected cut walls

Added an optional [pressure response](../../implementation/voxel-pressure-response.md)
on a single stationary cut mesh with one phase and an opening that
sets pressure. The wall stencil and its transpose share the same
neighbour choices. One solve at setup supplies the weights for
subsequent accepted intervals. The example exports a separate CSV.
The existing time histories, budgets and patch exports were identical
to earlier results in all 15 bracket runs. At 128³ the additional host
payload was 50,930,416 bytes with no change to the device payload.

### Numerical results

Prescribed velocity tests on translated solids recovered the analytical
pressure and gradient with wet fractions down to 1/4096. Across the
24 projections, maximum pressure error was 1.381 × 10⁻¹² Pa or less.
The normal momentum change of a fluid column omits the contribution
at its blocked endpoint. That distinction persists with an accurate
linear solution. In a separate 32³ octahedron control CPU and CUDA
agreed within 8 × 10⁻¹⁴ N on the selected pressure force.

For the bracket the comparison covered 204 intervals and 3,137,976
patch rows. The largest absolute discrepancy between predicted
and measured upstream pressure force was below 1.72 × 10⁻¹¹ N.
Between 96³ and 128³ with strips, upstream pressure force increased
by 3.786 mN in the hold. Of that increase, 3.563 mN came from direct
wall traction. Halving the step gave 3.743 and 3.534 mN respectively.
Matching upstream placement within a cell left 2.418–2.703 mN from
the direct wall term. The next comparison should distinguish sharp
edges and conflicting columns, especially on the X faces and Z caps.

### Verification

Passed 235 regular release library tests. The focused runs included
all five solid-load and 50 cut-wall tests with ignored cases enabled.
The 26 release voxel integration suites passed 261 tests. After adding
an independent check on the octahedron, both affected suites passed
again with all 17 tests including CUDA, bringing coverage to 262.
The CPU-only run passed 15 with two CUDA tests skipped. The wall
refinement example passed 22 tests. The desktop and both cut examples
built in release mode with CUDA. The documented CPU-only command
reproduced the 32³ pressure means from a clean build. Formatting and
strict Clippy checks passed.

Python discovery passed 270 tests and skipped 27 requiring additional
fixtures or configuration. Offline Chromium exercised all 72 report
settings at each of four widths from 320 to 1,152 px. All 92 entries
in the compressed study matched their individual files.

## 2026-12-12 — wall refinement at bracket edges

The [wall region study](../../implementation/voxel-wall-regions.md)
separates tangential area, shear and direct pressure response for
refined columns, incomplete pairs, extra clearance, overlapping
columns and remaining exclusions. Each tangent has two half areas.
The audit uses the accepted column layout and publishes totals only
after the step commits. The extended method allows intact pairs at
the wall edge. Both methods retain the outer support and overlap
checks. At 128³ the region audit added 155,364 host bytes for the
original method with pressure response. Device storage was unchanged.

An independent slot test exposed a missing momentum term. Shear on
a solid can sample a fixed velocity at the adjoining wall. The open
momentum balance now includes that constraint once on the active
grid. In both aligned 100³ runs the largest X imbalance fell from
about 2.49 × 10⁻⁹ to below 1.20 × 10⁻¹⁷ N·s. Only the constraint,
operator residual and closure columns changed. The histories,
patches, shear diagnostics, pressure responses, wall units and
regional exports matched byte for byte.

### Numerical results

The 23 runs covered 300 intervals and 4,697,976 patch rows, with
seven grid sizes from 32³ to 128³. Extended coverage at 128³ was
94.63% of component area, up from 87.39%. The change in mean hold
drag from 96³ to 128³ fell from 10.22% to 7.28%, or 7.25% with a
half step. The upstream pressure change fell from 3.786 to 2.882 mN.
In the extended comparison the direct pressure changes from refined
columns and conflicts were +2.248 and −0.018 mN respectively.
With matched upstream placement the surface drag still changed by
3.348–4.272 mN. Next test the physical depth of refinement and the
initial velocity representation independently. The comparison
does not establish physical load accuracy.

### Verification

Passed 235 regular release library tests and a focused run of 50
cut-wall tests including ignored cases. All 269 tests in 26 voxel
integration suites passed with CUDA and parallel execution enabled.
The wall refinement example passed 23 tests. CPU-only debug runs
passed 72 tests with 12 ignored. The release desktop and both cut
examples built with CUDA. Formatting and strict Clippy checks passed.

Python discovery passed 276 tests and skipped 27. The documented
CPU-only command reproduced both 32³ summaries. Seventeen earlier
runs reproduced all seven CSVs after the accounting fix. The four
original controls also matched the pressure study. Offline Chromium
exercised 12 chart settings and 144 region comparisons at each of
four widths from 320 to 1,152 px. All 190 files in the compressed
study matched their originals.

## 2026-12-12 — physical refinement depth and voxel density

The [depth control](../../implementation/voxel-wall-depth.md)
keeps the set of eligible columns and places the refinement boundary
in metres. It can end inside one of the first three parent volumes.
The retained outer support, transverse impulse and transpose scatter
are unchanged. An invalid depth returns an error before setup publishes
either profile. Both strip options in the example accept
`--strip-depth-m`. The two pressure and region histories identify
depth in the wall method. The default remains three refined parents.

The 96-cell plate exposed a failure on subnormal reactions at a
distant wall. The CPU viscosity path for strips now permits finite
subnormal linear values and budgets lost work separately. Scaled
column and plate tests cover the reaction, diagnostic and next step.

### Numerical results

The 23 bracket runs covered 300 steps and 5,370,840 patch records.
The change in mean hold drag between 96³ and 128³ was +9.90% at
3.90625 mm, +7.36% at 7.8125 mm and +7.33% at 15.625 mm with
matched nominal layer thickness. Halving the time step at 7.8125 mm
gave +7.34%. The 96³ host allocation at this depth fell by
26,016,864 bytes from the three-parent control. The bracket still
needs a reference for physical accuracy.

The 144 plate runs with fixed tangential spacing varied wet fraction,
normal spacing, forcing, depth and initial samples. Wet averaging at
128 normal cells/m and 15.625 mm depth reduced the aligned impulse
error from +2.70% to +1.96% but raised the error with 88% wet
fraction from +0.97% to +2.30%.

Refining all three axes at fixed time step reduced the compact
plate impulse and velocity errors on each of the six adjacent
grid pairs. With 96 intervals the 64³, 96³ and 128³ velocity
errors were 0.889%, 0.428% and 0.224%. Impulse errors were
+8.149%, +4.289% and +1.948%. The final shear errors grew
from +5.97% to +17.06% to +26.18%. The
[checker](../../../tools/wall_density.py) reconstructed the final
force jump from the prescribed acceleration and coverage to within
5 × 10⁻¹⁷ N over all eight runs. At 128³ this last increment moved
the force from 5.47% below the reference to 26.18% above it.

An [isolated column](../../../tools/wall_acceleration.py) compares
adding the acceleration after viscosity with including it in both
Radau stages. At 128 cells/m and 96 intervals the final shear
error changed from +73.18% to −0.39% and the impulse error from
−0.99% to −0.18%. The first method can give a closer endpoint on
very coarse grids. The 42 runs retained momentum and work balance.
The next step is to test the same timing change in three dimensions.

### Verification

The release library passed 240 regular tests. The focused cut-wall
run passed 55 tests with the three long studies run separately.
Those studies passed all 144 normal refinement cases and eight
cubic-grid cases. The two CPU-only small-value controls passed.
All 272 tests in
26 voxel integration suites and 25 wall refinement example tests
passed with CUDA and parallel execution enabled. The CUDA desktop
and both cut examples built. A repeat of two
32³ controls, the 96³ fixed-depth run and the 128³ matched-spacing
run reproduced all seven CSVs per case byte for byte. Formatting
and strict Clippy checks passed.

Python discovery passed 289 tests and skipped 27. Offline Chromium
exercised 76 selections at each of four widths from 320 to 1,152 px.
All 205 entries in the archive matched their originals. The two
standalone Python calculations reproduced the archived density
summary and acceleration table after extraction.

## 2026-12-12 — acceleration inside wall stages

Added an opt-in [acceleration predictor](../../implementation/voxel-wall-forcing.md)
to the stationary pure-fluid wall solver and bracket example. The
complex tridiagonal update accepts two distinct sources. The parent
mean loses the temporary impulse before pressure and gravity are
applied. Fine velocity deviations remain in the wall state. The two
new signed terms in `ViscosityReport` are included in prescribed
work. Existing Rust struct literals require `strip_source_work_j`
and `strip_reset_work_j`. No extra velocity field, projection or
recording format is required. The option remains experimental.

Two controls changed the implementation. A sealed vessel with no
prior pressure exposed artificial startup shear under gravity.
The predictor now withholds the unbalanced acceleration in that case.
A predictor reusing the final inlet ramp pressure produced a spurious
first hold peak. At 128³ the 6–7 ms shear was 47.902 mN with reuse,
41.277 mN with the pressure skipped once and 41.219 mN at half the
time step with that change.

The analytical plate covers eight cubic cases and 18 placements and
initial conditions with fixed tangential spacing. Both the staged
and split cases improve velocity and impulse with cubic refinement
at each fixed time step. At 128³, 96 steps, the staged endpoint
error is −1.39% versus +26.18% with split forcing. Impulse error
increases from +1.95% to +2.13%. The signed work and momentum
checks include the applied source at every step.

For 1 ms versus 0.5 ms, RMS differences in bracket hold drag fell
from 0.655 to 0.159 mN at 96³ and from 0.712 to 0.178 mN at 128³.
At the finer clock the 96³ to 128³ drag change remains 7.35%.
An additional matched wall spacing of 1/1,536 m gives staged hold
drag of 51.55, 57.94, 64.10 and 68.87 mN on 48³, 64³, 96³ and
128³. Surface pressure and the pressure impulse inferred from the
discrete operator both increase by about 3.5 mN on the centred
96³ and 128³ grids with 1/3,072 m wall spacing at 1 ms.
The bracket still lacks an independent reference.

**Verification.** The CPU-only example reproduced the four requested
runs at 32³. With the option disabled, each of seven exports matched
the previous 32³, 96³ and 128³ controls byte for byte. The 30 bracket
cases passed the interval, patch and pressure checks. Geometry and
ownership matched across 17 paired comparisons. The largest momentum
closure residual was below 1.6 × 10⁻¹⁷ N·s, the viscous energy
residual below 2.3 × 10⁻¹⁵ J and the upstream pressure decomposition
residual below 1.6 × 10⁻¹¹ N.

The optimized CPU and CUDA checks covered 250 library tests, the
extended wall cases, 279 tests in 26 voxel integration suites and 25
bracket example tests. An initial build included the transition test
against the earlier ramp predictor. Rebuilding the wall suite with
the corrected predictor passed all 32 checks including the CUDA
comparison. The desktop and both headless examples built. Formatting,
strict Clippy and local documentation checks passed. Python discovery
passed 300 checks and skipped 27.

The offline report passed 96 control selections at each of four widths
from 320 to 1,152 pixels. The archive checks compared 266 study files
and 60 separate patch files with the originals. The extracted Python
tools reproduced the analytical comparisons and both time studies.

## 2026-12-12 — pressure reaction and voxel density

[Pressure on the same field](../../implementation/voxel-pressure-balance.md)
now covers adjoining cell, linear, quadratic and applied loads. The
quadratic diagnostic integrates a connected polynomial over the actual
wall polygon, with per-fragment linear fallback and measured coverage.
The pressure reaction uses a patch form of the staggered impulse.
A selectable applied-force adjoint attributes its source to the predictor
stages. The existing surface report, upstream probe, time step and
projection equations are unchanged.

Uniform bracket cases on 64-bit hosts now accept the solver's 256-cell
axis limit. The example retains a 2 GiB managed payload budget through
128 and uses 8 GiB above it. The nested example still caps the parent
at 128. The higher-resolution trials exposed automatic shortening
of 1 ms requests. The 180, 192 and 256 pilots were excluded from the
fixed-clock comparison. The repeated 80/180 pair uses 14 steps.
The 96/128/192/256 series uses 26 steps. The comparisons verify every
accepted time and interval, actual physical placement, inlet controls,
wall model, physical depth and nominal wall spacing.

### Pressure reference

The dense test exported 88 rows over 22 prescribed fields and
placements. Independent link and surface integrals checked all four
loads. Full quadratic coverage gave errors below 2.74 × 10⁻¹⁶ N. For
an affine field the discrete force bias was accounted for by wet half
volumes next to blocked normal faces. In a separate geometry scan over
225 integer densities, both fields improved in all 125 comparisons that
repeated each face's position within the voxel. The quadratic applied
RMS error was 6.670, 3.425 and 1.762 mN over successive doubling bands.
These are force calculations on prescribed fields.

### Evolving bracket

Across 25 runs and 384 accepted intervals the largest discrepancy
between the applied pressure probe and the independent momentum audit
was below 7.55 × 10⁻¹⁵ N. The largest absolute response residual was
below 1.15 × 10⁻¹¹ N. The largest momentum closure residual was
below 1.64 × 10⁻¹⁷ N·s. The 32³ CPU and CUDA reactions agreed
within 9.27 × 10⁻¹³ N. All 80 companion files from 16 earlier cases
were byte-identical on repeat with the new pressure target.

On the common 26-step clock, mean hold drag at 96, 128, 192 and
256 cells/m was 63.772, 68.455, 71.240 and 73.308 mN. The final
pair changed by 2.90%. Of the 1,824 fixed surface tiles, 990 were
complete and fully refined on all four grids. The other 834 accounted
for 54.54% of the final pair's drag change. Interior shear decreased
while transition shear increased across all three pairs. Interior
pressure continued to change with density. No measured drag reference
was available.

### Verification

Optimized CPU and CUDA checks passed 258 library tests, 286 integration
tests across 27 voxel suites and 28 example tests. The integration
and example run included the ignored cases. An additional CPU-only
run passed 25 focused tests. The CPU example replayed all accepted
times from the 26-step CUDA history. Python discovery passed 317 checks
and skipped 27. Formatting, strict Clippy, Ruff on the study tools,
API documentation and local links passed. The release desktop and
both headless examples built.

The interactive report passed 16 prescribed-field selections, 38 flow
selections and 96 map selections at each of four widths from 320 to
1,152 pixels. Verification compared 178 files in the study archive
and 50 patch and wall-unit files in the optional archive against their
SHA-256 digests. A separate extraction reproduced the report and CSV
byte for byte. Rechecking all raw files reproduced the run summaries
and the 7,296 rows for the common surface tiles.

## 2026-12-12 — wall refinement footprint and pressure sources

The [wall footprint experiment](../../implementation/voxel-wall-footprint.md)
adds an opt-in selection of whole staggered columns after overlap
rejection. The bracket runner can limit extra wall resolution to
complete physical tiles on all faces, one normal axis or one X face.
An independent check reconstructs each selected link from tangential
fractions on the triangulated mesh. The original solver remains the
unrestricted control.

An optional source audit records signed pressure contributions from
explicit fallback, the implicit wall link, primary tangential updates
and shared transverse impulses. The wall link is a subset of the primary
change. The new public `CutPressureResponse::strip_transverse_n` field
also reports the observed velocity change after assembly. Both the
patch and region audits publish only on acceptance.

### Numerical results

Across 26 runs, 384 intervals and 8,539,392 patch records the summed
strip contributions differed from the observed response by less than
8.37 × 10⁻¹⁶ N per normal. The maximum transverse discrepancy was
below 3.04 × 10⁻¹⁸ N. The independent momentum audit agreed with
the applied pressure reaction within 6.22 × 10⁻¹⁵ N. The largest
momentum closure residual was below 1.56 × 10⁻¹⁷ N·s.

At fixed 0.5 ms steps unrestricted hold drag was 63.782, 68.468 and
71.252 mN at 96, 128 and 192 cells/m. The all-face restriction changed
those loads by −0.077, +1.101 and +2.280 mN respectively. The final
grid change increased from 4.07% to 5.70%. At 128³ with 1 ms steps,
trimming the two caps alone raised upstream pressure load by 0.257 mN.
Trimming the upstream face alone raised it by 0.131 mN.

Of 1,824 physical tiles, 922 had complete coverage on both tangents
in every run at 96³ or finer. At 192³ the remaining 902 accounted
for 62.98% of the drag change when the restriction was applied.
The next test is a controlled transition on a flat wall with known
time-dependent shear. These measurements do not establish absolute
bracket drag accuracy.

### Verification

Optimized tests passed 260 enabled library checks, 293 checks across
27 voxel integration suites and 36 example checks. Integration and
example runs included ignored cases. Thirteen focused CPU-only tests
passed separately. Python discovery passed 323 checks and skipped 27.
Formatting, strict Clippy, Ruff on the affected tools, API docs and
local links passed. The desktop and two headless CUDA examples built.

The original six exports matched byte for byte for six repeated
unrestricted runs. Independent rechecks of the raw data reproduced all
26 summaries and 19 paired comparisons. The offline report passed
35 comparisons and 72 map settings at each of four viewport widths.
SHA-256 comparisons covered 201 study archive files and 78 raw exports.
An extraction rebuilt the tables and report byte for byte. The bundled
replay script reproduced all 14 exports from the 32³ CPU pair and the
same comparison.

## 2026-12-12 — graded wall columns

The [two-resolution wall experiment](../../implementation/voxel-graded-wall.md)
keeps every intact tangential column at a common physical depth. A
setup callback assigns the high or low subdivision count. A mixed
layout packs each profile without padding. A constant choice preserves
the corresponding uniform layout and arithmetic. The original method
and the option to omit selected columns remain available.

### Flat plate

The viscosity test applies a known smooth acceleration to the upper
fluid and tracks all three components of momentum and the energy
balance. It varies X and Z band orientation, width, grid spacing,
wall position and time step. An independent Python reference evaluates
the exact instantaneous shear, interval impulse and wet volume average
of the first tangential velocity. Over 240 cases and 6,912 intervals
the largest momentum discrepancy was below 8.26 × 10⁻¹³ N·s and the
largest work discrepancy below 5.20 × 10⁻¹⁴ J.

With eight subdivisions in a 125 mm band, all 32 matched comparisons
against ordinary cut-wall treatment improved total impulse, RMS shear
and RMS speed error. Hold impulse improved in 28. At 128 normal
cells/m with 16% wet thickness and an X variation, raising the reduced
count from two to eight improved the impulse but increased RMS
first-parent speed error from 5.52% to 10.25%. The first wet parent
had only one layer at every reduced count in this comparison.

### CAD and storage

The 21 bracket cases include 360 intervals. Twelve runs used the
new binary and nine reused matching earlier comparison exports. Three
direct repeats matched all 21 previous CSVs byte for byte. At 0.5 ms
steps with 3,072 inner and 768 outer nominal subdivisions/m, hold
drag was 63.868, 68.691 and 71.588 mN at 96, 128 and 192 cells/m.
At 192³ the difference from full refinement fell from 2.280 to
0.337 mN compared with ordinary traction on the outer columns.
The 128³ graded case saved 609,736 host bytes, about 0.061% of total
managed host storage. No execution speed or absolute accuracy claim
follows from these differences.

### Verification

The optimized CUDA and CPU build passed 264 enabled library checks,
299 tests across 27 voxel integration suites and 38 example tests,
including ignored integration and example cases. The ignored plate
sweep ran in four separate groups. Nine focused CPU-only checks
passed separately. Python discovery passed 336 tests and skipped 27.
The release desktop and two headless examples built. Formatting,
strict Clippy, API documentation, Ruff and local links passed.

The offline report passed 96 plate and 16 bracket selections at each
of four widths from 320 to 1,152 pixels. SHA-256 checks covered 179
study files and 42 optional raw files. The extracted archive reproduced
the tables and interactive report byte for byte. A separate 96³ CUDA
replay using the bundled script matched all seven exports.

## 2026-12-12 — minimum resolution of a first wet volume

### Integration and method

The [first wet cell study](../../implementation/voxel-first-wet.md)
separates the number of layers in a cut volume from the bulk voxel
density and subsequent parent spacing. The integration owner added
the minimum in the shared wall partition and setup API, recorded it
on both histories, exposed it through the bracket CLI and built the
matched plate experiment and density report. Independent contributors
covered the solver partition, public contracts, bracket labels,
sample distances and cross-grid controls. Existing setups select one.

The method keeps accepted and trial profiles separate, uses the
existing allocation checks, includes the unsplit tail in the same
parent and applies the minimum to both grades. It changes neither
the extent of the refined region nor the independent column mask.

### Results and decision

- 252 plate cases and 6,528 accepted intervals. All 96 adjacent density
  comparisons at 0.5 ms reduced RMS velocity, RMS interval and endpoint
  shear and absolute impulse errors. Hold-only impulse improved in 92.
  The first wet fraction ranged from 2% to 100% for those comparisons.
  A separate 128/m test went down to 1/65536 with no stability rejection.
- At 128/m and 16% wet thickness a two-layer minimum changed velocity
  error from 10.25% to 2.46% for 64 additional doubles per history.
  Four layers gave 0.54% for 608 doubles. The two-layer minimum could
  worsen speed at 2% wet thickness on a 64/m grid. The largest
  independent momentum residual was below 7 × 10⁻¹⁸ N·s with
  compensated summation. Energy residual stayed below 5.19 × 10⁻¹⁴ J.
- 18 bracket runs and 348 intervals, including nine earlier control
  runs on the same clocks. At 192³ and 0.5 ms the change in surface
  drag from full refinement fell from +336.76 to +32.06 µN with four
  layers. Changing the cap grade only gave +100.73 and +48.16 µN
  respectively. The nominal bulk resolutions and clocks in each
  pair were identical. The full wall control still changes by 4.07%
  from 128³ to 192³. No new default or physical drag tolerance follows.
- Use the next pressure study to test the inertial volume of velocity
  samples beside blocked faces and its relationship to flux, force
  and prescribed work. Keep the hydrostatic and acceleration controls.

### Verification

The optimized CUDA and parallel build passed 266 enabled library tests,
305 tests across 27 voxel integration suites and 39 example tests.
The integration and example runs included the ignored checks. The
two plate sweeps ran separately. Fourteen focused CPU-only tests
passed. Python discovery passed 345 tests with 27 skips after rerunning
a fixture build that timed out waiting for the shared Cargo directory.
The desktop and both headless examples built in release mode.
Formatting, strict Clippy, rustdoc, Ruff and local links passed.

All 4,608 matching plate samples agreed with the earlier study.
The 128³ cap-only control with a minimum of four reproduced all
seven CSVs after removing the new label suffix. The 96³ CUDA replay
with a minimum of four matched all seven exports byte for byte.
Independent bracket checks covered the physical support and all
three grids of matched pressure tiles.

The offline report passed 896 density, 201 time trace and 14 bracket
selections at each of four widths from 320 to 1,152 pixels. SHA-256
comparisons covered 207 study files and 36 optional raw files.
The extracted study reproduced its four tables and report byte for
byte. Rechecking all 18 bracket summaries and the common tile
comparison with the packaged tools also passed.

## 2026-12-12 — cut-cell and interface pressure work

### Integration and controls

The [pressure work study](../../implementation/voxel-pressure-work.md)
separates pressure power on the moving fluid from the pressure flux
through the domain, the surface load and the momentum reaction.
The new comparison reuses the pressure workspace and the same
convergence tests. No time step uses the experimental cut gradient.
A separate explicit choice in the nested solver changes just the
zero-mean deviations of the fine velocities, including their weighted
inlet constraints. No existing configuration or recording changed.

Independent contributions covered the accelerator and CPU candidate
projection, the exact aperture integrals and CSV checker, the headless
option, the pressure transfer and public integration tests. The
integration owner implemented the work report, manufactured predictors
and measurements, hydrostatic and stretched interface tests, study
runner, offline comparison and documentation. All builds and hardware
checks ran in the shared checkout. The offset inlet test originally
requested 1.5 ms. Its stable interval was shorter. The test now
requests 1 ms and verifies acceptance of the identical interval before
comparing impulses. The solver limits were unchanged.

### Measurements and decision

- Across 370 projections, 24 matched increases of density reduced
  the standard reaction error and the absolute power mismatch in
  all 24 pairs. From 128³ to 256³ at fixed physical position the
  errors fell by 51.74% and 61.25%, respectively. This last comparison
  also changes the fractional wall position.
- At rest, the alternative's peak local speed changed by less than
  0.5% in every matched pair despite falling RMS error. On the
  separate hierarchical hydrostatic test it produced 2.34 mm/s peak
  interface speed. Preserve the standard gradient and reconstructed
  transfer. Test an explicit potential separately from the dynamic
  pressure next.
- Six uniform references and 56 nested runs cover 32³ through 128³
  fine spacing and 1 or 0.5 ms intervals. A lower peak work residual
  at eight passes usually came with a larger drag difference.
  Balanced initialization changed that ranking only on the coarse
  32³ reference in the three-step density study. The uniform mean
  drag itself changed by a factor of 3.30 from 32³ to 128³.

### Verification

The release desktop with CUDA and three numerical examples built.
Release checks with CUDA and parallelism passed 267 ordinary library
tests, three additional interface tests and all 362 tests from
29 voxel contract binaries and two examples, including hardware tests.
The CPU-only checks without default features passed 85 tests. The
Rust formatter, whitespace checks, strict Clippy for all targets
with CUDA and parallelism, library documentation with warnings
denied and Ruff on the new checker and tests passed. Python discovery
passed 349 tests with 27 skips. The four checker tests also passed
under optimized Python. Release tests exercised the 8∶1 stretched
case, hydrostatic equilibrium, CPU and CUDA multigrid and cancellation.

The final build reproduced the two sampled single-grid files, all
124 interface histories and budgets byte for byte, and all 62 logs
after excluding elapsed time. The offline report passed 318 density
and 28 coupling selections at each of four widths from 320 to 1,152
pixels. The extracted study reproduced both tables and the HTML
report byte for byte. All 275 packaged checksums verified.

## 2026-12-12 — pressure head, gravity work and placement

The [gravity study](../../implementation/voxel-hydrostatic-pressure.md)
adds a diagnostic projection for a pure cut fluid. It returns total
pressure for loads and records gravity power and the flux of potential.
A separate two-way mode subtracts the transverse head on the four fine
faces of each tile. The standard stepping and desktop defaults are
unchanged. The wall example accepts a gravity vector and uses its X
component in the periodic momentum reaction.

### Findings

- Measured 370 projections on 74 grids and placements, with the earlier
  370 standard and aperture control measurements. The maximum change
  from imposing the known head was below 1.73 × 10⁻¹³ m/s and
  4.67 × 10⁻¹³ Pa after removing that head and the gauge. Velocity
  RMS, pressure RMS, both force errors and absolute power mismatch
  fell in 24 of 24 matched increases of 100 voxels/m. Peak velocity
  error decreased in three pairs and changed by less than 0.4% in all.
- The nested rest case stayed within 6.96 × 10⁻¹³ m/s including CUDA.
  The channel with the equivalent head moved to its pressure end
  recovered velocity within 4.44 × 10⁻¹² m/s. Periodic drive remained
  active.
- Measured 40 inlet histories, each three 1 ms steps. On the 128³
  fine reference with eight passes the pressure force shift error
  decreased from 1.381 mN to 6.52 × 10⁻¹³ N. The corresponding peak
  pressure work residual rose from 0.368 to 1.424 nJ. The inferred
  reaction shift still differs from the surface result by 1.326 mN,
  as predicted by the blocked fluid volume. Retain the experiments
  for comparison while testing dynamic pressure and flux moments.

### Verification

The desktop with CUDA and the three release examples built. Release
tests with CUDA and parallelism passed 271 ordinary library tests,
12 additional hardware and stretched-grid checks, 325 contracts in
30 voxel test binaries and 49 example tests. Without default features
96 tests passed. Python discovery passed 354 tests with 27 skips.
All five new checker tests also passed with optimized Python. Strict
Clippy, formatting, whitespace, documentation with warnings denied,
local links and Ruff on the new Python checker and tests passed.

Release reruns reproduced both CSV modes at two sampled placements
and all 80 transient history and budget files byte for byte. All 40
logs agreed after excluding elapsed times. The offline report passed
396 density and chart selections and eight inlet settings at each of
four widths from 320 to 1,152 pixels. Regenerating all three summary
tables and the report after extraction preserved all 286 checksums.

## 2026-12-12 — tangential pressure transfer and voxel density

The [moment transfer study](../../implementation/voxel-pressure-moments.md)
implements a two-way 2∶1 pressure option. The method uses reconstructed
exterior pressure and the transpose of that reconstruction on fine
velocity deviations. Existing coarse buffers hold the predictor and
the represented change. The open impulse budget includes its effect.
The work report retains separate residuals on the stored velocities
and on the velocity coordinates paired with pressure.

### Measurements and decision

- On a sealed block with oblique gravity, peak speed stayed below
  6.88 × 10⁻¹³ m/s over two CPU steps. Both pressure residuals fell
  from one to 32 passes on the stretched channel. The transfer
  produced a net impulse in the absence of an extra constraint.
- The bracket comparison includes 72 histories at two accelerations
  and 24 sets of paired velocities and forces. The pressure force
  shift agreed with the known value within 7.26 × 10⁻¹³ N. The largest
  X momentum budget discrepancy was 7.86 × 10⁻¹⁷ N·s.
- At zero gravity the moment and slope methods reduced peak and
  RMS velocity differences and peak drag difference for all six
  increases from 32 to 128 voxels/m at both pass counts. Peak
  viscous force difference decreased on only three of six increases.
  The reference uses the same solid and fine spacing at each density.
- With eight passes at 128 voxels/m, the moment method reduced the
  interior RMS difference from 2.628 to 2.548 µm/s compared with the
  slope method. The drag history gap increased from 0.01768% to
  0.02217%. Its paired work residual peaked at 0.00316 nJ. The
  original work metric peaked at 1.203 nJ without gravity and
  0.494 nJ with gravity.
- A sequential repeat of the 128³ reference took 11.49 s for three
  steps. The nested moment cases took 15.82 and 24.16 s with two
  and eight passes. The solver reported 36% smaller device arrays.
  Keep the option experimental. Next test the whole energy budget
  over time on an analytic viscous mode.

### Verification

The CUDA desktop and release examples built. With CUDA and parallelism,
278 ordinary library tests and 14 additional hardware and stretched
grid tests passed. The contract run passed 326 tests in 30 binaries.
The three examples passed 53 tests. After adding the work diagnostics,
the open and wall refinement contracts and both affected examples
passed again. The build without default features passed 93 tests.
Python discovery passed 359 tests with 27 skips. All five new checker
tests also passed with optimized Python. Strict Clippy, documentation
with warnings denied, formatting, Ruff on the new Python files,
whitespace and local link checks passed.

All ten timed repeats reproduced the histories and momentum budgets
byte for byte. Rebuilding both summaries and the report from the
extracted archive preserved all 290 checksums. The offline report
passed 160 selections at each of four widths from 320 to 1,152 pixels.

## 2026-12-13 — periodic viscous decay and refinement accuracy

Added periodic single-fluid initialization and fixed refinement without
a solid. Both artificial planes accept nonuniform face averages with
a per-tile flux check. The optional periodic energy audit uses the
existing scratch arrays to measure both kinetic energies and total
momentum through transport, shared stress and projection. On a
periodic slab the experimental zero-mean pressure transfer cancels
the tangential impulse while retaining the pressure pairing. Solver
defaults, recording formats and desktop settings are unchanged.

### Measurements and decision

- The [analytic comparisons](../../implementation/voxel-viscous-decay.md)
  cover 119 primary translating vortex runs, 12 diagonal wave runs,
  nine viscous controls and 12 repeats with spatial profiles. All
  five primary vortex methods reduced RMS and peak error at each of
  six increases in X and Y density. The corrected local vortex went
  from 6.955 to 0.380 mm/s RMS. The uniform result at 128/m was
  0.0322 mm/s. Reducing the time step by four reduced energy error
  on the refined grid but slightly increased velocity error.
- On the periodic vortex at 128/m, peak momentum drift fell from
  2.11 × 10⁻¹¹ to 1.04 × 10⁻¹⁶ N·s. Both work identities closed to
  1.96 × 10⁻¹⁶ J per step across the primary matrix. At the first
  step 99.88% of squared velocity error fell in 6.25% of the volume
  near the two transitions. The Y component accounted for 99.40%
  of the total. At the end those shares were 83.16% and 96.98%.
- On the fully three-dimensional wave the uniform 128³ CUDA run
  measured 9.95 µm/s RMS. The corrected local case gave 85.80 µm/s
  and used 37.5% less device array memory. The uniform 64³ control
  gave 40.11 µm/s. The damped comparison at 128/m needed a shorter
  interval. Repeating both cases at 32 equal steps restored a common
  clock. RMS fell slightly with damping and peak error rose.
- Keep the options experimental. Localize the tangential error by
  stage before extending the method to solids. These smooth tests
  cannot determine uncertainty in CAD loads or wall stress.

### Verification

The CUDA desktop and both release examples built. CUDA and parallel
tests passed for 287 ordinary library cases, 14 additional hardware
and stretched-grid cases, 326 contracts in 30 binaries and 61 tests
in five examples. The two new examples also passed without default
features. Python discovery passed 369 tests with 27 skips. A source
change during an earlier fixture build triggered its rejection check.
A full rerun on stable sources passed. The ten new Python tests also
passed with optimization. Strict Clippy, Rust documentation with
warnings denied, formatting, Ruff on the new Python files, whitespace
and local documentation link checks passed.

All 20 paired CPU and CUDA histories agreed to 1.55 × 10⁻¹⁴ m/s in
reported RMS error. The plane reductions reproduced both global
norms at both sampled times. Independent repeats of the nine viscous
controls matched all numerical fields. Rebuilding the report from the
extracted archive preserved all 176 checksums. The offline report
passed 506 selections at each of four widths from 320 to 1,152 pixels.

## 2026-12-13 — tangential transport across a change of spacing

### Results

- Added scoped trial velocity observations after transport and
  diffusion and exact first-step face integrals for each term. The
  [comparison](../../implementation/voxel-tangential-transport.md)
  covers 252 initial profiles, 76 histories with 13,824 accepted
  steps, 24 cube waves and 32 reduced shear cases.
- The 128/m reference slab's first Y transport error was 0.02732
  m/s². Direct interpolation gave 0.00220 and the skew correction
  gave 0.00589 m/s². Both reduced the total vector error in all
  39 matched CPU comparisons, including reversed and zero mean flow.
- RMS velocity error fell with every density increase in both smooth
  cases. At 128/m the balanced exchange reduced vortex error from
  0.380 to 0.196 mm/s and 3D wave error from 85.80 to 54.23 µm/s.
  The uniform 64/m controls remained more accurate.
- Direct interpolation improved the vortex error further to 0.0657
  mm/s but added 2.52 mJ to an isolated shear pulse. An alternative
  three-cell exchange has unit maximum gain to roundoff and lower
  worst-phase wave error in the reduced model. Its 3D extension
  remains open. No production or desktop defaults changed.

### Verification

The CUDA desktop build passed. Release tests passed for 294 ordinary
library cases, 14 additional hardware and stretched-grid cases,
326 contracts and 64 tests in five examples. Both new examples passed
without default features. Python discovery ran 404 tests with 27
skips. All 18 focused tests passed under optimization. Strict Clippy,
Rust documentation, formatting, focused Ruff, whitespace and local
documentation link checks passed.

Across 18 matched histories the largest CPU and CUDA difference in
RMS error was below 9.18 × 10⁻¹⁷ m/s. Thirty small repeats matched
byte for byte. The offline report passed 992 selections at each of
four widths. Rebuilding from the archive preserved all 373 checksums.

## 2026-12-13 — three-cell transport and periodic CAD startup

### Results

- Implemented the [three-cell exchange](../../implementation/voxel-cycle-transport.md)
  in the 3D transport stages. A fixed periodic slab can now enclose a
  stationary cut mesh with full cells at both ends. Both options remain
  experimental. No defaults changed.
- In the isolated counterflow tests at fine Courant number 0.5 the
  largest one-step gain was one to roundoff. The actual solver also
  reproduced the linear shear rate across a tile carrying flow in
  both directions. Pressure still does work on stored velocities.
- Velocity RMS error fell at each density increase on the vortex
  and wave. At 128/m three-cell transport reduced the errors against
  the earlier reference slab from 0.380 to 0.0647 mm/s and from
  85.80 to 47.17 µm/s respectively. Both uniform 64/m controls
  retained lower RMS errors at the same time step.
- At seven bracket densities from 32 to 128/m, interior and interface
  RMS differences from the uniform reference fell at every increment.
  At 16 ms the 128/m drag difference was +2.43 µN. Raising the uniform
  grid from 96³ to 128³ changed drag by +329.26 µN. These comparisons
  cannot establish physical accuracy.
- At 32 and 64/m one pressure pass gave closer final velocities and
  two gave closer drag histories. Separate the normal momentum and
  pressure work errors before choosing a pass count. Retain independent
  spatial and temporal studies and the open-flow wall investigation.

### Verification

The CUDA desktop build passed. Release tests passed for 299 ordinary
library cases, 14 additional hardware and stretched-grid cases,
326 voxel contracts and 65 tests in five examples. All three changed
examples also passed without default features. Python discovery
ran 409 tests with 27 skips for external artifacts and native fixtures.
All 28 focused Python tests passed under optimization. Strict Clippy,
Rust documentation, formatting, focused Ruff, whitespace and local
documentation link checks passed.

The maximum difference in velocity RMS error for 21 matched CPU
and CUDA histories was below 9.18 × 10⁻¹⁷ m/s. At 32/m bracket drag
differed by less than 4.58 × 10⁻¹⁶ N between backends. Thirty-five
small repeats matched byte for byte. The offline report passed 1,248
selections at each of four widths. Rebuilding the extracted report
preserved all 466 checksums. The six documented output files matched
the study after excluding wall-clock timings.

## 2026-12-13 — pressure iteration, applied impulse and spatial error

- Added an opt-in [full-span pressure rule](../../implementation/voxel-pressure-span.md)
  for one periodic slab. Reports now separate the requested and applied
  mean impulse, its residual work and the additional contribution from
  normal variation. The solver and desktop defaults are unchanged.
- Measured 78 bracket runs with matched uniform controls over 816
  intervals. At each increase in density from 32 to 128/m the final
  interior and interface velocity differences fell for all three rules.
  At 128/m with two passes, full span reduced the interface difference
  from 55.51 to 5.40 µm/s but increased the peak drag difference from
  2.43 to 5.29 µN. At 32/m increasing the half-mass passes from two
  to sixteen changed the signed first-step difference from −4.33 to
  +26.45 µN. Smaller iteration residuals can expose spatial error.
- The full-span rule reduced first-step rate error in all 39 matched
  CPU vortex cases. At 128/m and a step of 1/2048 s it increased
  endpoint RMS velocity error slightly on both smooth flows. Retain
  controls for time step and flow direction.
- The [direct pressure model](../../implementation/voxel-pressure-modes.md)
  solved 924 periodic cases. Matching the coarse mass to the gradient
  response reduced the remaining acceleration in 39 of 42 additional
  cases against full span. All three exceptions occurred for (3,3)
  on coarse grids. Test the inverse mass in three dimensions before
  considering it for the solver. Physical validation of turbulent
  wakes, wall stresses and open-flow CAD loads remains open.

### Verification

The CUDA desktop built successfully. Release testing passed 302
ordinary library tests, 14 additional distinct hardware and stretched
grid cases, 326 voxel contracts and 68 tests in five examples. The
three changed examples passed 17 tests without default features.
Python discovery ran 416 tests with 27 skips for optional fixtures.
The six subsequent matrix tests passed separately. All 34 focused
Python tests passed under optimization. Strict Clippy, Rust
documentation, formatting, focused Ruff, whitespace and local link
checks passed.

The independent impulse discrepancy stayed below 8.67 × 10⁻¹⁹ N·s
and the two pressure work identities closed within 3.42 × 10⁻²¹ J.
At 32/m CPU and CUDA drag agreed within 5.83 × 10⁻¹⁶ N. Across
24 matched vortex runs the maximum difference in RMS error was below
9.18 × 10⁻¹⁷ m/s. The existing pressure method reproduced 120
overlapping bracket intervals from the previous study. The documented
samples matched the study excluding timing columns. Offline browser
tests covered 735 selections at each of four widths. Rebuilding the
extracted report preserved all 583 checksums.

## 2026-12-13 — matched pressure and velocity masses near walls

- Implemented [matched pressure](../../implementation/voxel-matched-pressure.md)
  for a single periodic slab, with conservative exchanges on all three
  coarse velocity components, separate impulse and work reports and
  paired energy through the smooth-flow stages. The pressure mass is
  bounded below by half the full-span diagonal. Defaults are unchanged.
- Compared 1,596 direct 3D pressure cases with six methods. The new
  option improved acceleration over full span on 81 of 84 oblique
  comparisons. All seven Rust projection comparisons reproduced the
  direct norms within 5.75 × 10⁻¹² m/s² and 2.71 × 10⁻¹³ Pa, including
  worse acceleration for (3,3,3) at 16, 24 and 32/m.
- The 104 bracket pairs covered 1,088 accepted intervals. At two
  passes the matched peak drag difference from the uniform grid fell
  from 16.84 to 1.56 µN across seven densities from 32 to 128/m.
  At 128/m the uniform load itself had changed by 329 µN since 96/m.
  The large matched slab took 2.24–2.25 times the uniform time in
  two CUDA trials. More passes reduced paired work but left the
  vortex regression. Keep the uniform fine reference.
- The [single-grid wall study](../../implementation/voxel-wet-mass.md)
  found incompatible pressure jumps in all 52 bracket placements
  after moving blocked half masses to the opposite link. Tested ten
  alternatives in 1,440 bracket column cases and 240 channel cases
  with separate controls. A six-link rule reproduced quadratic
  reaction to roundoff but changed local aperture acceleration by
  up to one third. The next test couples all three directions
  through a common 3D pressure field. No wall rule entered the solver.

### Verification

The CUDA desktop built. Release testing passed 305 ordinary library
tests and 15 additional distinct hardware, stretched-grid and short-wave
cases, 326 voxel contracts and 68 example tests. Three examples also
passed 17 tests without default features. Python discovery ran 455 tests
with 27 optional skips. All 67 focused tests passed under optimization.
Strict Clippy, Rust documentation, formatting, focused Ruff, whitespace
and local link checks passed.

Normal impulse and both work identities closed within 8.67 × 10⁻¹⁹ N·s
and 3.42 × 10⁻²¹ J. CPU and CUDA drag agreed within 1.77 × 10⁻¹⁴ N at
32/m. The 118 vortex histories covered 22,272 steps and 27 paired
backend checks. Maximum difference in RMS error was below 9.18 × 10⁻¹⁷
m/s. The review included 378 first-step profiles, 36 waves, 18 extra
pass sweeps and eight timing runs. Offline browser checks covered
841 selections at each of four widths. Rebuilding the extracted report
preserved all 716 checksums.

## 2026-12-13 — 3D pressure reaction and startup on cut walls

- Added a reusable CPU and CUDA [weighted projection](../../implementation/voxel-wet-projection.md)
  for a sealed stationary part in one fluid. The diagonal rule uses
  the existing pressure solve. The example also compares three
  coupled corrections and three controls. The desktop and accepted
  timestep are unchanged.
- Ran 594 CUDA and 46 CPU projections on the bracket. At 128³ without
  translation the six-link diagonal correction reduced established
  momentum reaction error from 2,394 to 0.145 µN. The standard
  quadratic surface estimate already gave 0.406 µN. Starting from
  rest increased the new rule's RMS speed error from 0.150 to
  0.314 µm/s. The coupled balanced rule recovered 0.150 µm/s in
  16 solves, with a regression at 32³.
- For four primary methods, two moving cases, four grid shifts and two
  matched density changes, all 64 comparisons reduced pressure RMS,
  velocity RMS and peak, momentum reaction error and quadratic surface
  load error. Increasing the stencil width improved the pre-projection
  acceleration bias at 128³ while worsening startup velocity.
- Compared 63 independent sparse projections, including 15 startup
  cases with velocity reconstructed from circulation around face edges.
  Peak velocity error and load components agreed with CUDA within
  2.14 × 10⁻¹³ m/s and 1.69 × 10⁻¹³ N. Pressure impulse and kinetic
  energy closed within 1.74 × 10⁻¹⁸ N·s and 1.31 × 10⁻²⁰ J. The
  next check is repeated forcing with consistent viscous momentum
  transfer. Physical CAD loads remain unvalidated.

### Verification

Offline browser checks covered 204 selections at each of four widths.
Rebuilding from the extracted report preserved all 156 checksums.
A separate run at 32³ with a quarter-voxel shift reproduced all
37 Rust projections and 21 independent checks byte for byte.

The CUDA desktop built. Release tests passed 305 ordinary library
cases, 15 additional distinct pressure and hardware cases, 333 voxel
contracts and 80 example cases. The two pressure examples and new
contract passed 23 tests without default features, including the
separate sparse comparison. Python discovery ran 473 tests with 27
optional skips. All 18 focused tests passed under optimization.
Strict Clippy, Rust documentation, formatting, focused Ruff, local
links and whitespace checks passed.

## 2026-12-13 — reversing flow, viscous work and outer-wall error

Added a [transient bracket comparison](../../implementation/voxel-cut-stokes.md)
for the fixed cut mesh. Independent work covered exact spatial
integrals, the sparse box calculation, history checks and public
contract tests. Integration added the unsteady Stokes step, prescribed
acceleration in the standard material step, the shared viscous update,
the measurements and the isolated wall control. No desktop,
recording or default wall behavior changed.

- Ran 120 histories with 2,160 accepted intervals, using 32, 48, 64,
  96, 100, 128 and 132 voxels/m. Varying the voxel density from 32
  to 132 with matched cuts reduced RMS pressure, velocity and shear
  errors for six methods and two placements. Peak velocity improved
  in two of the 12 comparisons. The 1 ms weighted step exceeded the
  explicit stability bound at 64 and 128/m. Use 0.5 ms for the grid
  sweep and test time dependence separately.
- At 128³ the standard donor solver reached 0.095% RMS velocity error
  and 8.60% RMS shear error on the unshifted bracket. Planar traction
  raised the shear error to 16.36%. With advection disabled, the
  six-link pressure mass reduced momentum reaction error from 2,394
  to 5.35 µN but increased RMS pressure error from 24.41 to 34.49 µPa.
  Preserve the standard scheme.
- The worst velocity errors at 32, 64 and 128/m occurred beside the
  outer box. A separate 32-run slab study reduced peak error with a
  quadratic estimate based on two averages. Check this boundary in
  an aligned 3D channel before integrating it with a general stress
  operator. The physical CAD drag and turbulence questions remain open.

### Verification

The independent sparse box comparison passed for CPU and CUDA. All
48 extra diagnostic intervals reproduced the original donor results.
The offline report passed 142 selections at each of four viewport
widths. Rebuilding the extracted report preserved all 64 checksums.
The extracted smoke run reproduced the two discrete box histories,
their reference and the four quarter-cell bracket files byte for byte.

The CUDA desktop and release example built. Release tests passed
305 standard library cases and 15 additional distinct pressure and
hardware cases, 346 voxel contracts and 90 example cases. With
default features disabled, 45 tests passed across three examples
and three contracts. Python discovery ran 494 tests with 27 optional
skips. All 21 focused tests passed under optimization. Strict Clippy,
Rust documentation, formatting, focused Ruff, local links and
whitespace checks passed.

## 2026-12-13 — 3D exterior stress and exact inputs at the bracket

The [outer-wall comparison](../../implementation/voxel-outer-wall.md)
adds a periodic channel to the forced material step. The experimental
quadratic slope applies equal and opposite wall and fluid forces in
the first layer. The energy estimate includes mixed strains and
corners. Use three times the ordinary strain bound and check the
explicit correction. CPU and CUDA share the host wall calculation.
Ordinary simulations and desktop defaults are unchanged.

* **Parallel flow.** The 84 pairs covered 10,944 intervals. All six
  peak and RMS velocity and shear measures improved in every pair.
  The independent slab model checks work, impulse and both stresses.
* **Transverse motion.** The 30 pairs covered 3,776 intervals. All
  improved peak and RMS shear and RMS shear force. At 64 steps the
  quadratic donor-cell shear error grew from 0.124 to 0.142 µPa
  between 64 and 128/m. At 128 steps it fell from 0.119 to 0.095 µPa.
* **Sealed bracket.** The 60 pairs covered 2,160 intervals. Peak
  velocity, RMS velocity and RMS pressure improved in every pair.
  Peak shear error on the part grew by less than 0.2% in every pair.
  The six additional peak histories reproduced all 96 donor intervals.
  All 20 ordinary histories matched the preceding study byte for byte.
* **Exact aperture velocities.** All 32 samples preserved every
  prescribed face without a pressure iteration. At 128³ the ordinary
  stress rule produced 8.44% RMS error with exact inputs. The full
  simulation gave 8.60%. Compare signed patch contributions next.
  These controls provide no acceptance threshold for physical drag.

### Verification

After the final viscosity checks, repeated all 84 parallel files,
the two 32³ CPU bracket placements and the unshifted 128³ CUDA
comparison with identical output. The unstable 256/m parallel and
128/m mixed controls rejected the requested step and produced no CSV.
The final report passed 133 selections at each of four viewport widths.
Rebuilding the extracted archive preserved all 196 checksums.
Running its small CPU and CUDA cases reproduced all ten files byte
for byte, including the controls with prescribed face velocities.

Built the CUDA desktop and three release examples. Passed 305
ordinary library tests and 15 additional distinct pressure or hardware
tests, 352 voxel contract tests and 102 example tests with CUDA and
parallel features. The selected CPU-only builds passed 60 tests.
Python discovery ran 507 tests with 27 optional skips. All 34 focused
tests passed under optimization. Strict Clippy, Rust documentation,
formatting, focused Ruff and local documentation checks passed.

## 2026-12-13 — embedded wall averages and signed shear forces

The [wall shear study](../../implementation/voxel-averaged-traction.md)
separates the stress on exact aperture means from the contribution
of simulated velocities. A new opt-in viscous operator integrates
the normal moments of partially wet faces. Wall forces, transpose
scatter, explicit stability and dissipation use the same positive
rows. Eligible patches follow the existing planar checks. The option
excludes wall strips and recording. No desktop default changed.

* **Sealed bracket.** Collected 63 regional cycles with 18,816
  records and checked common steps against separate histories.
  Maximum discrepancy between the applied patch sum and reported
  wall reaction was 9.76 × 10⁻²⁰ N. With centered transport, new
  endpoint and applied shear RMS errors fell in all 21 comparisons
  against ordinary traction. Integrated shear force error fell in 16.
  At 128³, 16 steps and the original placement, endpoint shear error
  fell from 8.60% to 2.42%. With exact velocities it fell from 8.44%
  to 0.65%. The effect of simulated velocities grew in all 21.
* **Open bracket.** Checked 45 runs with two clocks, seven densities
  and three wall rules, including three 32³ CPU repeats. The largest
  step volume discrepancy was 3.12 × 10⁻¹⁷ m³ or less. With wet
  averages, mean hold drag changed by +25.02% from 96³ to 128³.
  Halving the 128³ step changed drag by −0.66%. No physical drag
  reference was available.
* **Plate control.** The startup shear deficit at 128 intervals/m
  exceeded 50% with wet averages. With the cut fractions fixed at
  the 128³ values and 512 steps, increasing wall-normal resolution
  to 2,048 intervals/m reduced this deficit to 0.30%. Hold errors
  were nonmonotonic. Check transient layer velocities next.

### Verification

Built the CUDA desktop and both release examples. Passed 308 ordinary
library tests and 15 additional distinct hardware or pressure tests,
357 voxel contract tests and 106 example tests with CUDA and parallel
features. Selected CPU-only builds passed 80 tests. Python discovery
ran 518 tests with 27 optional skips before the additional plate tests.
After the plate extension, all 114 bracket tests passed both normally
and with optimization. The 40 focused Stokes tests passed with
optimization. Formatting, strict Clippy, Rust documentation, focused
Ruff and local documentation checks passed.

The offline report passed 944 checks at each of four viewport widths.
The archive regenerated its tables and report with all 347 checksums
intact. All 31 tests included in the archive passed. Repeating the
small CPU and CUDA comparisons reproduced all 32 CSV files byte for
byte.

## 2026-12-13 — wall spacing and pressure during startup

The [three-layer study](../../implementation/voxel-wall-transition.md)
adds an opt-in geometric transition after the fine band on stationary
single-fluid wall columns. The first three wet parents retain their
masses. The fourth stays intact. The per-column allocation check
includes the two profile buffers and the largest implicit system.
Desktop selection, recording and solver defaults remain unchanged.

* **Plate.** Compared 112 finite 3D histories over 4,032 steps with an
  independent transient solution. The audit reconstructs both impulses
  acting on each of the first three wet layers. Against an equally
  deep uniform band, the 3.90625 mm tapered band reduced the RMS
  applied shear error from 3.69% to 0.78%. First-layer velocity and
  applied shear improved in all 16 comparisons. Second- and third-layer
  velocity each improved in 14. For the deeper band tapering slightly
  increased the applied shear error in all 16 comparisons.
* **Bracket.** Across 64 runs and 984 accepted steps, maximum step
  volume discrepancy was below 3.92 × 10⁻¹⁷ m³. At 128³, the short
  tapered band saved 21.43% of stored profile values and 0.21% of
  total host allocation relative to the 7.8125 mm uniform band.
  Hold drag differed by 0.34%. Device allocation was identical.
  The concurrent trials give no speed estimate.
* **Density.** With 1 ms steps, short tapered hold drag changed by
  +7.65% from 96³ to 128³. The inlet accounted for 4.909 mN of
  the first 5.340 mN applied pressure change. During the hold its
  direct contribution vanished and wall terms accounted for 2.679
  of 3.529 mN. Keeping the cuts fixed within each pair gave +24.79%
  drag from 50³ to 150³ and +20.28% from 60³ to 160³. Surface
  pressure accounted for 79–81% of these changes. Absolute drag
  accuracy remains open.

### Verification

The offline report passed 420 control checks at each of four widths.
The extracted archive passed all 22 included tests and regenerated its
tables and HTML with all 352 checksums intact. A fresh plate sweep at
64/m and 16% wet reproduced 518 interval and summary records exactly.
The 48³ CPU/CUDA rerun reproduced all 32 CSVs byte for byte. Both 64³
uniform band controls at 1 ms matched the earlier eight CSVs.

Python discovery ran 531 tests with 27 optional skips before the last
ten plate tests. With those additions, 30 plate and 117 bracket tests
passed both normally and under optimized Python.

The CUDA desktop built successfully. The release build with CUDA and
parallel features passed 312 ordinary library tests, 24 additional
distinct pressure, coverage and device tests, 363 voxel contract
tests and 106 example tests. The plate sweep ran separately. The
selected CPU-only suites passed 117 tests. Formatting, strict Clippy,
Rust documentation, focused Ruff and 739 local documentation links
passed their checks.

## 2026-12-13 — independent pressure response on the open bracket

**Complete for the seven prescribed accelerations.** The
[method and results](../../implementation/voxel-inlet-inertia.md)
cover the unshifted bracket in a 1 m cube. The potential, flux and
inlet contributors delivered independent modules and tests. Integration
added trial field recovery, dual estimates for six tangential inputs,
the wall projection driver, transient audits and a portable comparison.
The existing solver, recording and desktop contracts stayed unchanged.

Two fitted fields bound the inlet coefficient between 0.186753693
and 0.186756966 m³ to the digits shown. The pressure reference uses
3,207,168 wet half-domain cells. A second fitted mesh with 276,460 wet
cells reduced the six interval widths by factors of 22 to 32. The
estimates use numerical residual checks without a formal floating-point
enclosure.

The momentum reaction at 128³ was 0.0755% to 0.0773% high for the
inlet. The linear surface pressure was 0.0082% to 0.0100% high. The
momentum reaction improved for every matched inlet pair and 42 of
60 wall comparisons. Eighteen wall comparisons remain unresolved.
The deeper Y band was low at 128³. All six applied wall predictions
were inside their intervals at 256³.

Across 56 saved runs the direct inlet response agreed to within
1.08 × 10⁻¹¹ N over 944 intervals. It vanishes during the hold.
The 26-step comparison at 128³ and 256³ still shows a 7.09% change
in mean reported hold drag. Retain both pressure measurements and
compare coupled no-slip loads against an independent unsteady solution.

### Verification

The 21 CUDA grids and five CPU grids produced 182 controlled results.
The 26 ordinary inlet steps reproduced the separate frozen controls
byte for byte. The maximum force difference across common backend
cases was 3.77 × 10⁻¹⁵ N. The empty duct, force and work balances,
source support, reflection and backend tests passed.

Release example tests passed with CUDA and parallel features (eight
including hardware checks) and without default features (six).
All 162 bracket tests passed normally and with optimized Python.
Formatting, focused strict Clippy, Ruff and documentation links passed.
The offline browser report passed 700 control checks at each of four
widths. The extracted bundle passed all 45 included tests, regenerated
the tables and report with 416 checksums intact, and reproduced the
small fitted calculations and 32³ CPU and CUDA CSVs byte for byte.

## 2026-12-13 — unsteady loads on an aligned square cylinder

The [crossflow study](../../implementation/voxel-prism-drag.md)
compares the ordinary material solver against a separate fitted
velocity and pressure solve. The reference reproduces accelerated
plug flow and recovers the reaction using two independent load
calculations. Incoming fluid carries no transverse momentum. Including
this in the reference changed the original and shifted hold reactions
by 0.0214 and 0.506 mN respectively at 12 divisions and 512 steps.
All 19 saved reference histories include this term.

Three centered runs initially stopped with an arithmetic failure.
The translated 64/m case failed at step 12 of 128 on CPU. With 512
steps the original position failed at step 21 on CPU at 64/m and step
20 on CUDA at 128/m. Tiny span velocities arose in an exactly uniform
span. Products in momentum, viscous force and volume transport then
entered the subnormal range. Focused tests reproduced the loss of
representable contributions. Keep the strict mass and stability checks,
retain representable small terms and reject complete loss in guarded
products. For repeated inputs, close fluxes per plane and recheck
the averaged pressure against the full operator. Retain the original
solve if it fails that check.

All 33 production runs completed, with maximum momentum defect below
1.16 × 10⁻¹⁶ N·s over 6,912 intervals. The largest difference in
surface drag for the 29 previously successful runs was below
2.72 × 10⁻¹² N. Four matched CPU and CUDA runs agreed within
2.57 × 10⁻¹² N across the six reported forces. The final build
reproduced the translated 64/m CPU and 128/m CUDA histories byte
for byte. The 24-division reference at grading 3.5 also repeated
byte for byte.

At fixed time step the centered surface estimate improved from
−12.83% to −1.05% mean ramp bias from 16 to 128 voxels/m. During
the hold the magnitude of its bias increased from 0.48% to 1.58%
from 64 to 128/m. Pressure and shear errors can offset one another.
Retain the default models. Next compare inclined wet faces and isolate
the source of the difference between surface and momentum estimates.

### Verification

All nine Rust example and span tests passed with CUDA and parallel
features, including the hardware checks. All 24 Python reference and
history tests passed in ordinary and optimized runs. In an offline
browser the report passed all 132 selections at each of four window
widths. The extracted archive regenerated the data tables and report
with all 70 checksums intact. Its 24 tests passed and its short run
reproduced the reference, CPU and CUDA CSVs byte for byte.

With CUDA and parallel features, 317 library tests passed and 56 were
ignored. The 36 voxel contract suites passed 305 tests with 62 ignored.
The two GPU span tests ignored in the general run passed in the
dedicated hardware run above. With default features disabled and
release optimization level 1, the library, selected contracts and
example passed 348 tests with 52 ignored. Python discovery reported
583 passes and 27 skips. Formatting, focused strict Clippy, Ruff,
documentation links and whitespace checks passed.

## 2026-12-13 — periodic cut prisms and oblique loads

The [inclined study](../../implementation/voxel-cut-prism.md) extends
the startup comparison to a fixed convex cross section spanning a
periodic direction. Separate contributors implemented the geometry,
driver and fitted elements. Integration added the solver and recorder
checks, matched reference clocks and force sections, and ran the
experiments. The baseline was the existing working tree at `871182f`.

Splitting the perimeter once across the span preserves the moments,
areas and volumes of repeated layers. Keep the caps out of wall
distance and force queries. Check the simulation boundary pair and
carry the periodic geometry into the refined child. Reject publication
through existing recording versions. Tests cover all three axes,
a tilted side, disconnected pockets and genuine seam disturbances.
Recheck pressure after averaging for exactly repeated inputs and
close flux errors per plane only for those inputs.

On a symmetric 24/m case the first interval lateral force was
−5.727 × 10⁻⁸ N. Roundoff changed the choice of the nearest full
velocity sample on reflected walls. For the baseline periodic prism
stencil, share the patch among ties with matching normal distance.
Use the same contributions for the strain energy, wall reaction,
transpose and stability limit. Over 128 steps peak absolute lift
fell from 6.995 × 10⁻⁵ to 1.530 × 10⁻¹² N. At 64/m and 512 steps
the centered mean hold drag moved from 169.158 to 172.178 mN, further
from the reference of 168.545 mN. Preserve the symmetry correction
and investigate pressure near corners.

All 37 production cases completed 9,984 intervals in total. Two
matched CPU and CUDA histories agreed within 1.80 × 10⁻¹³ N for
every reported force and section. Maximum momentum defect was below
1.23 × 10⁻¹⁶ N·s. The 23 independent reference histories include
changes in grading, time step, density, angle and placement. For the
inclined part at 128/m the hold pressure excess of 8.66 mN accounts
for almost all the surface drag excess. The solver applied a pressure
force within 0.074% of the fitted pressure integral. Leave the model
defaults unchanged pending a pressure reconstruction study.

### Verification

With CUDA and parallel features, 29 focused Rust tests passed,
including the hardware checks. Eleven related contract suites passed
116 tests with 17 ignored. The library passed 317 tests with 56
ignored. With default features disabled the six focused suites passed
24 tests. Five selected release histories repeated byte for byte.
All 42 Python reference and comparison tests passed in ordinary and
optimized runs. The 15 history tests also passed with site packages
disabled. Formatting, focused strict Clippy, Ruff, documentation
links and whitespace checks passed.

The offline report passed 148 selections at each of four browser
widths from 320 to 1160 pixels. After extracting the verification
archive, the rebuilt tables and report retained all 91 checksums.
All 42 Python tests passed from the archive. Its short reproduction
run matched the saved reference, CPU and CUDA histories byte for byte.

## 2026-12-13 — pressure field attribution and prism apertures

The [field comparison](../../implementation/voxel-prism-pressure.md)
adds time means for pressure and midpoint velocity, a per-patch force
visitor, supplied pressure replay and independent fitted field sampling.
One contributor implemented the fitted field and integration tests.
Another implemented the wet-face integrations. A separate review checked
the pressure convention and the effect of solid-side cell centres.
Integration covered the solver, cross-checks, matched runs and analysis.

On the inclined 128/m centered hold, fitted pressure at the patch
centroids gave a 2.881 mN deficit. Linear reconstruction from fitted
Cartesian samples with constant extension added a 2.282 mN deficit.
Substituting solved pressures at fluid-side centres added 10.796 mN
and the remaining samples added 3.022 mN. Merely changing the order
of the surface pressure fit does not account for the observed bias.

For periodic prism cells with a triangular fluid section, the two wet
legs have a common mean distance V/A. An opt-in viscous row uses
their transverse velocity, the same transpose for the opposite force
and the existing stability calculation. Axial sampling remains on full
cells. A manufactured linear shear on a stretched grid verifies the
sample distance, all three forces, work and dissipation. Rotations,
span acceleration, nested transfer and unsupported settings have
separate integration tests.

All 37 original histories repeated byte for byte. The 23 additional
runs include an unchanged aligned control and a matched CPU/CUDA
case at 32/m. The latter agreed within 8.26 × 10⁻¹⁵ N across recorded
force components and sections. Across the 16,128 accepted intervals,
maximum divergence stayed below 2.09 × 10⁻⁹ s⁻¹ and the largest
momentum defect below 1.26 × 10⁻¹⁶ N·s. All 11 fitted mean field pairs
recovered the recorded pressure forces and eight wall integrals.

Among 21 distinct inclined pairs the aperture rule improved mean
ramp drag, local viscous RMS error and transverse velocity on partial
faces in every case. It improved hold drag in 12. At 128/m, hold
velocity error away from the vertices fell but that near vertices
rose. The two outer corner sections account for 5.54 mN of the
remaining 6.05 mN pressure excess. Keep the new rule experimental.

### Verification

With CUDA and parallel features, 318 library tests passed with 56
ignored. All 39 focused tests passed, including GPU tests and the
dense manufactured CAD pressure sweep. Another 116 contract tests
passed with 17 ignored. With default features disabled, 33 focused
tests passed with the dense sweep ignored. The final release reproduced
both 32/m wall rules on CPU and CUDA byte for byte, including the
mean fields. The desktop, CUDA and parallel all-target check, formatting,
strict focused Clippy, Ruff, local documentation links and whitespace
checks passed.

All 62 Python tests passed normally and with optimization. The 16
history tests passed without site packages. A clean second analysis
of all 60 runs regenerated identical data tables and HTML. The offline
browser exercised 74 selections at each of four widths. The extracted
archive retained all 240 checksums after rebuilding the report, passed
its 62 tests and reproduced the original and aperture smoke cases.

## 2026-12-13 — wall forces on shared prism openings

The [outer corner study](../../implementation/voxel-prism-corners.md)
adds a conservative transverse viscous term on one-plane cells with a
dry triangular corner. Both wet openings have the same mean normal
distance and at least one leads to another mostly wet cell. Each
incident patch contributes its own force, work and explicit row bound.
The selection propagates through adaptive states, the inlet ramp and
nested grids. Default settings and desktop behavior are unchanged.

The analysis splits the two tip regions by physical distance and
grid spacing. It measures the pressure gradient and wall integrals
separately from the face flux error and compares viscous stencils on
mean velocities. These work estimates omit time variation and the
pre-viscosity state. The recorded momentum history supplies the
actual normal constraint force.

Twenty-seven inclined runs and two aligned controls include a CPU
and CUDA repeat for each method. The aligned controls have identical
fields and numerical histories. The two 128/m histories use the
same 1,024 intervals after the 512-step corner trial failed the
viscous bound. The triangle-control command wrapper exited with
status 143 after writing the full history and fields. Independently
checking all 1,024 rows and 32,768 field samples recovered the
prescribed times, opening volumes, momentum and pressure loads.
The corner extension reduces surface pressure bias there but increases
local shear error and partial-face cross-stream velocity error.
Keep it experimental.

### Verification

With CUDA and parallel features, 318 library tests passed with 56
ignored. The 43 focused tests passed including the CUDA cases.
Another 116 contract tests passed with 17 ignored. With default
features off, 38 focused tests passed. Strict focused Clippy,
formatting, the desktop, CUDA and parallel all-target check, Python
formatting and lint, local links and whitespace checks passed.

All 77 Python tests passed normally and with optimization. The
17 history checks also passed without site packages. The 32/m
CPU repeat reproduced all three wall selections byte for byte.
The combined analysis rejected the wrong pressure history. The
16/m smoke replay reproduced both raw pairs.
Across the 8,704 inclined intervals the maximum closure defect was
below 1.26 × 10⁻¹⁶ N·s and the maximum divergence below 8.86 ×
10⁻¹⁰ s⁻¹. The offline report passed all 26 selections at each
of four viewport widths. Recomputing all diagnostics from the
extracted archive and rebuilding the report preserved all 139
checksums.

## 2026-12-13 — two wall directions and viscous stage power

Added an opt-in [two-plane prism rule](../../implementation/voxel-prism-wedge.md)
and an open-flow audit reporting the shear dissipation of each explicit
cut-wall patch. The latter also works on fixed 3D cut meshes. No default
wall rule, pressure solver, desktop control or recording format changed.
Rust callers matching every `CutWallStencil` variant need to handle
`PrismWedge`. Periodic prism construction now budgets a temporary sorted
index and retains two indices per cell with exactly two wall fragments.

The 26 histories cover 13 matched pairs and 9,216 intervals. The
shifted trials include separate time refinement, a CPU and CUDA repeat,
and a 128/m comparison at +1/16 cell. The +¼-cell control at 128/m
required more than 1,024 steps and was excluded from that pair.
The two methods gave 2.35% and 2.34% hold drag bias at +1/16 cell.
The pressure and shear contributions moved in opposite directions.
The local pressure fits remain offline. The open bracket and an
independent 3D load reference are next.

### Verification

With CUDA and parallel features, 321 library tests passed with 56
ignored. All 73 focused prism and opening tests passed with hardware
checks enabled. The broader contract run passed 119 with 17 ignored,
including the opening suite. With default features off the focused run
passed 65 with three hardware checks ignored. Strict focused Clippy,
formatting, the desktop, CUDA and parallel all-target check, whitespace
and local documentation links passed. All 92 Python tests passed under
normal and optimized execution, plus 17 history checks without site
packages. Python lint and formatting passed.

The three zero-shift controls matched after normalizing the labels.
The largest CPU and CUDA discrepancy in the repeated 32/m force
columns was below 7.41 × 10⁻¹⁵ N. Across all histories, the maximum
momentum closure defect was below 7.32 × 10⁻¹⁷ N·s and divergence
below 4.32 × 10⁻¹⁰ s⁻¹. The final build reproduced both shifted 32/m
CPU histories, work records and mean fields byte for byte. The offline
report passed 26 selections at each of four viewport widths. Recomputing
the comparisons from the extracted archive and rebuilding the report
preserved all 174 checksums.

## 2026-12-13 — transient bracket with a fitted three-dimensional reference

Added the [independent 3D comparison](../../implementation/voxel-bracket-fitted.md).
The example can export per-patch explicit viscous loss alongside loads.
Both the prism and bracket examples check the sum against the accepted
work budget. The earlier strip exports supply forces by face and region.
Their strip count stays separate from power. Solver defaults and
recording formats are unchanged.

The comparison uses 27 CPU and CUDA runs with 424 accepted intervals
and 8,626,688 explicit patch records. Four earlier 26-step runs add
5,016,856 implicit strip records. The 18 graded fitted histories cover
12,552 steps. At 128³ the default hold drag was 32.399 mN against
74.209 mN of fitted momentum reaction. At 256³ the wall strips gave
73.308 mN, with lower pressure and higher shear than the reference
surface. The summed absolute discrepancies across 32 regions fell from
11.106 to 1.504 mN from 96³ to 256³. There is still appreciable
sensitivity to wall placement and the fitted inlet acceleration term.
This evidence covers one short laminar transient.

### Verification

The largest X momentum closure residual across the explicit runs
was below 1.73 × 10⁻¹⁷ N·s and maximum divergence was below
8.18 × 10⁻⁹ s⁻¹. The repeated CPU and CUDA 32³ pressure, shear and
momentum forces differed by less than 2.77 × 10⁻¹³ N at every step.
The fitted momentum identity closed within 6.73 × 10⁻¹³ N across
all intervals. Recomputing the summaries from the explicit patch
exports reproduced all 27 checked histories. The 200³ planar run
requested with 12 intervals took 13, so both aligned planar cases
were repeated with 14 intervals to preserve the split at 6 ms.

All 75 focused Python tests passed with and without optimization.
The offline report passed 124 selections at each of four viewport
widths. After extraction all 37 packaged tests passed and rebuilding
the report preserved all 269 checksums. The CPU smoke runs reproduced
the two original raw CSV sets and the small fitted history.
With CUDA and parallel features, all 50 bracket and 16 prism example
tests passed including the hardware checks. Strict focused Clippy,
Rust and Python formatting, Python lint, whitespace and local
documentation links passed.

## 2026-12-13 — wall turbulence and channel pressure

The [channel comparison](../../implementation/voxel-turbulent-channel.md)
uses the single-fluid stepper with periodic X and Z, stationary walls,
a divergence-free initial field, pressure forcing and optional feedback
to maintain a fixed bulk speed. The new channel-only options include
a real Fourier and cosine pressure solver and the WALE closure.
The pressure solver retains all modes except the arbitrary constant,
with residual correction and the usual divergence gate. The CUDA path
uses host-evaluated viscosity for its device stress assembly.
The scalar-density periodic operator also needed a wrapped low neighbour
and a diagonal including the seam. The channel already used face
densities. Existing CAD and desktop settings remain unchanged.

The 8 through 64 row laminar equilibrium tests reproduced the expected
2/Ny² relative bulk bias and 1 Pa wall load with and without WALE.
At nominal Reτ = 182.088 in the reference box at fixed flow rate,
refining 24 × 24 × 16 to 32 × 32 × 24 reduced the 6–12 s mean wall
stress deficit from 40.02% to 27.71% without a closure and from 45.64%
to 35.75% with Cw = 0.5. At fixed pressure in a smaller domain the
32 × 32 × 24 mean profile differed from DNS by 1.18% RMS over 8–16 s
while streamwise variance differed by 47.30%. Bulk flow was drifting.
The [open questions](issues.md) record the next tests of resolution,
longer independent sampling and filtering.

### Verification

An initial GPU run with 48 rows exhausted the eight retries after
6.5 s. The rejected step was still over the stress bound by about
3.3 × 10⁻⁷ in relative terms. On an 8³ reproducer the prior code
failed with a stability number of 1.00000019055. Allowing headroom on
repeated WALE stress rejection reached 0.08 s in 21 accepted steps.
Every trial still recomputes and checks its own stress bound. The
WALE cases were repeated after the change.

The library suite passed 335 tests with 56 ignored. A subsequent
regression on reductions from 1 m/s to ±2⁻⁵⁶ m/s exposed loss of the
target speed in the uniform increment. Restoring its rounding remainder
preserved each signed target. On the final code the six CUDA and parallel
test targets passed all 36 tests including the hardware cases. The
core-only run passed 15 with the hardware test ignored. Strict focused
Clippy, formatting and the desktop, CUDA and parallel build check passed.
All 17 Python tests passed normally and with optimization.

The finer GPU run completed 8 s. Across 36 main histories the reader
checked 872 intervals containing 76,056 accepted steps. Peak divergence
was below 2.47 × 10⁻⁹ s⁻¹ and peak streamwise impulse defect below
2.09 × 10⁻¹¹ N·s. All five short controls and 18 timing runs passed
their comparisons. Replaying the first half-second on the final build
matched all recorded values across ten fixed-flow cases.
The offline report passed 336 metric selections at each of five
viewport widths and all six suggested pairs. Rebuilding it from the
extracted archive preserved all 105 checksums. Three short controls
replayed byte for byte on this machine.

## 2026-12-13 — GPU channel stepping and wall-normal transport

The [momentum study](../../implementation/voxel-channel-transport.md)
adds an experimental channel solver on Linux x86-64. Its staggered
velocities, pressure, advection, WALE and stress update stay on the GPU.
A Fourier pressure inverse with even reflection handles the parallel
walls. The CUDA build now links cuFFT. The driver accepts `cuda-fft`
and optional `--tile-seed`. No desktop, recording or CAD load defaults
changed. The resident method requires an uncut, unit-density box.

### Evidence

The 21 long histories ran for 56 s each. At fixed bulk speed, changing
32 × 32 × 24 to 64 × 32 × 36 lowered the absolute friction bias from
26.27% to 0.51% over 24–56 s. Changing only the wall-normal count
from 32 to 48 then increased that error to 11.16%. At 128 × 64 × 72
WALE reduced it from 10.87% to 1.80% and reduced the relative RMS error
in streamwise variance from 26.65% to 21.44%. At 128³ without WALE,
friction was 13.62% high and the variance error was 15.29% RMS.
The wall-normal slab average of the reference
checks sampling sensitivity. A full 3D spatial filter still needs
additional data. The [open questions](issues.md) cover the next checks.

### Verification

The transient shear test follows a two-mode analytic solution on four
grids. The initial 8-row test request of 31.25 ms exceeded the solver's
stress limit. The final study uses 15.625 ms at eight rows and divides
the step by four on each doubling. The peak relative applied shear
error fell from 0.641% to 0.010%. The tests compare the discrete modes
as well as the continuum solution.

The release channel targets passed 21 tests with CUDA and parallel
execution, including pressure and velocity checks for every cell and
face, wall force, retries, cancellation and device allocation limits.
The library suite without default features passed 321 tests with 48 ignored.
Strict focused Clippy, formatting, and a desktop, CUDA and parallel
all-targets build check passed. All 31 Python channel tests passed
with normal and optimized execution.

The reader checked 2,352 intervals with 468,525 accepted time steps.
Peak divergence was below 1.20 × 10⁻¹³ s⁻¹. The largest impulse error
was below 2.46 × 10⁻¹² N·s. Over the selected window, reconstructing
the stress profile from layer momentum gave a maximum discrepancy
below 4.62 × 10⁻¹³ Pa. In 12 short timing runs the largest absolute
difference in the exported velocity moments from the CPU modes was
below 2.08 × 10⁻¹². A separate 128³ run completed 200 WALE steps in
3.55 s. The full 128³ case without WALE took 560.27 s on the laptop GPU.

The momentum page passed offline checks at six widths. The profiles
page passed 252 metric selections at each of five widths. Both pages
passed keyboard navigation and all nine preset comparisons.
Rebuilding the reports and verification tables from the extracted
archive preserved all 121 checksums. A fresh 56 s coarse case matched
the archived history byte for byte on this machine.

## 2026-12-13 — Channel resolution and k–ω SST transport

The [resolution experiments](../../implementation/voxel-channel-resolution.md)
introduce an optional box average of the simulated velocity before
forming second moments. The [SST implementation](../../implementation/voxel-sst-channel.md)
advances k and ω with the channel mean flow. Both changes are confined
to the numerical API and benchmarks. The desktop, recordings, embedded
geometry and defaults are unchanged. SST scalars run on the host with
either CPU or CUDA pressure and stress.

### Evidence

Six CUDA FFT runs covered 864 intervals and 262,295 accepted steps.
The largest divergence was below 6.87 × 10⁻¹⁴ s⁻¹ and the maximum
impulse error below 1.63 × 10⁻¹² N·s. At a matched time step, doubling
density along all three axes reduced relative RMS streamwise variance
error from 51.30% to 22.72%. Over 24–56 s the fine-grid WALE stress
bias changed from −1.80% to +0.70% with the smaller step. At the
original step limit over 24–88 s, the two starts gave −2.04% and
−2.05%. The four layers closest to each wall accounted for about 75%
of the squared variance profile error on that grid.

All 45 stationary SST solutions met the 10⁻¹⁰ residual criterion. In
the finest one-dimensional case the turbulent kinetic energy error
remained 32.89% RMS. The 3D checks preserved the corresponding harmonic
momentum equilibria on four grids for 64 steps each on CPU and CUDA.
Over the 512 steps the maximum speed component drift was below
1.56 × 10⁻¹⁰ m/s and the maximum relative k drift below 5.69 × 10⁻¹⁰.
These results do not cover developing flow, separation or CAD loads.

### Verification

The library suite without default features passed 328 tests with 48
ignored. The focused release suite passed 38 tests with CUDA and parallel
execution. The independent scalar transfer check covered both fields
in all 504 cells. The strict focused Clippy checks, formatting and a
desktop, CUDA and parallel all-targets build check passed. All 46 Python
analysis tests passed. Offline browser checks covered the six resolution
cases, all five presets, multiple viewport widths and all 45 SST runs.

The short CPU and CUDA box measurements differed by less than 1.14 × 10⁻¹³
in absolute value. Sampling preserved the original 56 s of unfiltered
statistics in all three matched runs. A full 88 s coarse replay and
the first interval of each of the six runs reproduced the recorded data
on this machine. Rebuilding both reports from the extracted archive
and the pinned DNS references preserved all 142 file checksums.

## 2026-12-13 — Open SST and developing flow

The [open plate study](../../implementation/voxel-sst-plate.md)
adds a numerical API for single-fluid SST in an uncut rectangular
domain with stationary exterior walls and velocity or pressure openings.
The public constructor requires a production choice. The solver shares
the corrected volume flux with material transport, admits pressure
backflow reservoirs, and measures the molecular and modeled strain work
separately. Desktop, recording and embedded CAD settings are unchanged.

The direct CPU pressure inverse now supports mixed pressure and
velocity ends. On a 32 × 32 × 4 case the direct path required one
correction per step and PCG needed 463 to 465 iterations. Median
whole-step times over 30 pairs were 28.78 and 77.67 ms on one core.
Initial tests exposed a spanwise roundoff velocity in a planar case,
a mismatch in the first ramp interval's strain sample and repeated
Courant rejections on outlet rows. The fixes preserve exactly repeated
planes, use the integrated velocity sample for production and allow
headroom after repeated rejection on the open SST path. The production
test also exposed an invalid neighbor index in an optimized build.
The strain assembly now constructs only valid interior and periodic
neighbors. A release test sums the shear independently across the seam.

### Physical comparisons

There were 23 runs with 41,749 accepted steps and 110 snapshots.
Ten runs used discrete strain work. In all 40 half-second intervals
the uncapped production matched the modeled loss within 1.18 × 10⁻¹⁶
m²/s². With the cell gradient on 32 layers the ratio exceeded 1,130
in the last interval. At Reθ = 677.452 the wall formula applied to
the reference slab underestimated Cf by 45.06%. The simulated first
layer added 45.05 percentage points. The near-zero net bias hid a
22.93% relative RMS error in mean velocity.

For the discrete strain method, increasing the wall-normal count from
48 to 160 reduced the Cf deficit from 50.97% to 22.49%. On 160 layers
the mean velocity discrepancy was 4.99% RMS overall and 14.34% near
the wall. The velocity field contributed 18.75 points to the friction
deficit. At 80 layers, changing the step limit from 4 to 1 ms moved
the bias by less than 0.001 points. Doubling domain height at equal
spacing changed it by 1.41 points. The nine zero-k controls include
a centered sequence whose difference from the ideal Blasius friction
increased from 3.12% to 9.20% RMS. The next task is to isolate the
leading edge and open boundaries. Turbulent CAD loads remain unverified.

### Verification

The core library passed 333 tests with 48 ignored. The focused release
suite passed 35 tests with one ignored without default features and
44 with CUDA and parallel execution, including the hardware cases.
Strict focused Clippy, formatting and the desktop, CUDA and parallel
all-targets check passed. The 24 Python tests passed in both normal
and optimized modes. Nine complete runs and the first snapshot of
eight others matched every recorded field on replay. Six additional
laminar controls used the final executable directly.

Chromium exercised the offline comparison page across 56 turbulent
snapshots, 49 station crossings, 10 presets and screen widths from
320 to 1240 pixels. Rebuilding all reports from the extracted archive
and separately acquired KTH reference tables preserved 115 checksums.
A fresh four-snapshot strain-work case reproduced the CSV byte for byte.
The 512 CPU and CUDA equilibrium steps from the periodic SST study
were rerun after integration. All eight histories remained byte-identical.

## 2026-12-13 — downstream inlet and plate momentum

The [entrance study](../../implementation/voxel-plate-entrance.md)
compares uniform inflow at the leading edge with a developing layer
entering at x = 0.25 m. A new optional velocity profile on the uncut
SST wrapper shares three immutable staggered planes across trial and
accepted states. The solver checks normal speeds during transport and
projection. Transverse velocities contribute to physical and staggered
momentum transfer. The opening audit uses the actual local bulk
viscosity and integrates the constrained inlet edge panel by panel.
The public uniform configuration, CAD defaults and recordings retain
their previous behavior.

### Evidence

The 15 main runs took 17,542 accepted steps. Three independent
extensions to 5 s took 6,021 steps and reproduced every field of the
first 3 s. At 5 s the two starts on the full 48 × 48 plate gave 6.637%
and 6.630% friction error. The downstream inlet gave 0.306%.
At 3 s the uniform cases
gave 2.688%, 6.936% and 8.943% RMS friction discrepancies against
Blasius on the same physical segment. With the developing profile those
fell to 0.795%, 0.304% and 0.118% on matched spacings. Increasing
only Y resolution was insufficient to reproduce the trend. On the
36 × 48 case excluding transverse advection at the inlet raised
the friction discrepancy to 3.492%.

Across 90 intervals, the maximum measured divergence was 7.45 × 10⁻¹³
s⁻¹ or less. The largest discrete balance residual was 5.91 × 10⁻¹³
of the wall impulse. On the finest developing case the change in
momentum still differed from the sum of reported wall and opening
impulses by 2.81% of the wall impulse in the final interval.
Prescribed inlet reactions and the difference between staggered and
physical transport account for that gap.

### Verification

The CPU library passed 333 tests with 48 ignored. The focused release
suite without default features passed 115 tests with 14 ignored.
Both CUDA pressure backends passed the 128³ mixed-liquid thermal
channel with a fixed immersed box, including mass and energy checks.
CUDA multigrid used 54 pressure iterations and the CUDA Jacobi
preconditioner used 1,064. The 13 pressure cases passed with the
hardware tests enabled.

The new tests cover all six face orientations across donor, limited and
centered advection, CPU and CUDA multigrid agreement, buffer limits,
invalid profiles and cancellation. All 30 Python tests passed in normal
and optimized modes. The earlier turbulent 32-layer run replayed
byte for byte and all 3,456 existing rows of the earlier laminar 24-layer
run matched after accounting for the added production selector column.
A fresh 18 × 24 profile run reproduced its entire CSV. Chromium checked
90 time and case combinations at each of four viewport widths.

The focused CUDA and parallel release suite passed 138 tests with
hardware cases enabled. Strict focused Clippy passed in both build
configurations. The desktop, CUDA and parallel all-targets check,
formatting, Python lint and local documentation link checks passed.

## 2026-12-13 — profiled SST inflow and separated-flow reference

[Open SST](../../implementation/voxel-sst-developing.md) now supports
spatially varying k and ω reservoirs on velocity and pressure
openings. Corrected material flux selects the incoming value on
each panel. The new plane lives in the viscosity workspace, is
charged before use and stays fixed across retries. No desktop
settings or recorded file formats changed.

### Evidence

The 30-case comparison uses a first DNS station for setup and two
downstream stations for evaluation. It covers profiles, incoming k
and ω levels, startup, X and Y counts, height, pressure outlet position,
transport and time step. The reported distances use displacement
growth and an independent formula based on momentum thickness as a
sensitivity check. Both draw on downstream data.

- At matched clocks from 40 to 96 layers, the first friction deficit
  falls from 38.25% to 16.72%. At 128 layers with adaptive
  stepping, the first deficit is 16.79%. The k field and layer
  growth still show substantial differences.
- The base case gives 24.73% low skin friction. Replacing the inlet
  turbulence with uniform data gives 37.34% low friction. Uniform
  startup alone gives 24.72% low friction after two seconds.
- A transverse velocity oscillation persists through four seconds.
  Limited linear advection changes the 2 s RMS difference between
  adjacent top faces from 3.221 to 0.025 mm/s in the base comparison.
  Friction remains 24.60% low. The outlet reversal and the distinction
  between load and constrained reaction matter even at small divergence.
- The [backward-facing step comparison](../../implementation/voxel-backstep-reference.md)
  uses measured wall and profile data to check the comparison method
  with published CFL3D results. The main reattachment is 6.543 H in
  those results against 6.26 ± 0.10 H in the experiment. Rheon has
  yet to run this turbulent geometry.

### Verification

The library passed 333 tests with 48 ignored. The focused release
checks passed 122 tests with 14 ignored on CPU and 145 with all
hardware cases enabled in the CUDA and parallel configuration.
Both strict Clippy checks, the desktop/CUDA/parallel all-targets
check and formatting passed. Earlier laminar and turbulent plate
examples reproduced their output byte for byte. The extended
centered run reproduced all 4,062 base steps and four field snapshots.
The two restarted fixed-clock cases matched the saved step history
prefixes. The study itself uses the release CPU solver.

All 91 plate and 15 backward-step Python tests passed in normal and
optimized modes. The audit covered 178,568 accepted steps in 124
intervals. Reconstructed face velocities exposed the oscillation
even where the interpolated profile error appeared small. The report
was checked in Chromium at four viewport widths.

## 2026-12-13 — Fixed walls and the backward-facing step

The [aligned step](../../implementation/voxel-backward-step.md)
extends open SST to stationary full-cell boxes, masks and an attached
step. The step occupies the lower corner through the periodic span.
Empty boxes retain the direct exterior wall distance. Embedded cells
use a cached distance to the nearest wall, including periodic images.
The inlet, scalar means, production and pressure impulses use wet
cells and exposed faces. Blocked periodic velocities must be zero on
both copies. Accepted panel output exposes the two pressure estimates,
tangential stress and signed molecular fluxes of k and ω. Cut geometry
and desktop SST support remain open.

### Evidence

- An independent banded pressure solve for a laminar first interval
  agreed within 3.08 × 10⁻¹⁴ m/s and 3.56 × 10⁻¹² Pa over 36 CPU,
  CPU multigrid and CUDA multigrid runs. Initial wall shear error
  halved on every doubling from four to 32 cells per step height.
- The [22-case series](../../../examples/voxel_sst_backstep/series.txt)
  used 19,132 accepted steps and 760 samples. The largest discrete
  momentum closure error was 5.66 × 10⁻¹⁴ N s. The two-cell CUDA
  repeat agreed with CPU pressure to within 6.69 × 10⁻¹² Pa.
- Over seconds 21–30, the lower-wall ΔCp error fell from 0.14083
  to 0.04122 RMS between two and eight cells per H. Over the same
  range the Cf error fell by only 9.6%. Refining Y at a fixed time
  ceiling had the larger effect on pressure. With 12 Y cells per H,
  the reverse shear at 3.804 H was still only 27% of the measurement.
- Using an inlet length of 0.05 H gives a mean return at 6.271 H
  compared with 6.26 ± 0.10 H in the experiment. The wall shear
  remains far too small. With the nominal length and four cells/H
  the mean return moves from 5.955 to 5.231 H between seconds 21–30
  and 71–80. Check near-wall spacing, the incoming layer and later
  windows before making a turbulence accuracy claim.

### Verification

The CPU library passed 336 tests with 48 ignored. The focused release
checks passed 140 tests with 14 ignored on CPU and 166 with hardware
tests included for CUDA and parallel. Strict Clippy passed for both
configurations. The all-target desktop, CUDA and parallel check and
workspace formatting passed. The final CPU build reproduced the
eight-cell laminar control and the full two-cell transient byte for
byte. Both 80 s runs exactly reproduced their 30 s history prefixes.

All 39 backward-step and 91 plate Python tests passed in ordinary and
optimized modes. Ruff passed on the backward-step tools. The report
was exercised in Chromium with all 22 selections at four viewport
widths. Separate tap interpolation reproduced every lower-wall window
score. The comparison uses 11 H as the common pressure datum.

## 2026-12-13 — Graded SST profiles and developed duct ends

The [wall-normal column](../../implementation/voxel-sst-layers.md)
supports implicit time integration, stationary solutions and arbitrary
layer widths. It shares the local closure with the 3D solver.
Matching production to the actual face stress preserves uncapped
strain work across changes of spacing. The new 3D channel inlet uses
volume averages in the interior and flow-weighted scalar data on the
incoming panels. An optional developed end condition continues the
mixed stresses and accounts for tangential work on both sections.

### Evidence

- The [independent analysis](../../../tools/channel_layers.py)
  checked all 342 solutions against the channel DNS. Numerical
  comparisons used a locally finer 2,048-layer profile of each
  production variant. At 32 cells per half-gap, grading reduced
  the U error against finer SST from 1.16% to 0.31%. The finest
  matched profile remained 5.45% high in wall shear with a 32.20%
  RMS error in k against DNS.
- The uniform 2,048-layer solves reached a relative row imbalance
  near 5 × 10⁻¹⁰ and missed the original 10⁻¹⁰ threshold. The
  repeated study used 10⁻⁹ for all 2,048-layer cases. Smaller
  profiles kept 10⁻¹⁰. Maximum independently reconstructed row
  error across the completed study was below 9.84 × 10⁻¹⁰.
- The periodic controls preserved both production variants across
  1,024 steps on CPU and CUDA. The 36 open ducts covered 18,834
  accepted intervals. At 32 uniform layers with the same source
  profile, changing the ends reduced maximum speed drift from
  1.19 m/s to 6.04 × 10⁻¹⁰ m/s. The reservoir and developed
  choices describe different physical sections.
- With a graded 128-layer source the developed duct reached
  0.9886 Pa wall shear at 64 receiving layers after 0.32 s. The
  source gives 1.0391 Pa. The receiving grid still needs local
  wall resolution during evolution. There is no change to the
  production defaults or the desktop.

### Verification

The library passed 346 tests with 48 ignored. Focused release
checks passed 92 tests with four ignored on CPU and 106 with
hardware cases enabled for CUDA and parallel. The two strict
Clippy runs, all-target desktop/CUDA/parallel check and formatting
passed. Both normal and optimized Python passed 58 channel and
39 backward-step tests. The new Python tools passed Ruff. The
offline study was checked in Chromium at four widths across 108
parameter combinations and four source profiles.

## 2026-12-13 — Graded 3D channel and plate

The [new 3D CPU solver](../../implementation/voxel-layered.md)
retains each layer through momentum transfer, symmetric stress,
the pressure correction and SST transport. The Y column solves share
the positive tridiagonal algorithm with the stationary reference.
The pressure solve uses the existing X and Z bases. The path is
limited to a rectangular duct. It leaves the main solver defaults,
cut cells and desktop unchanged.

### Evidence

- Ten developed channels at 8 through 128 layers per half-gap held
  both wall stresses within 1.63 × 10⁻¹⁰ Pa of the respective
  stationary solutions through 160 steps each. At 128 layers the
  uniform and graded wall stresses were 0.9824 and 1.0391 Pa. The
  independent DNS value is 1 Pa.
- The 28 laminar plate cases advanced 35,400 steps. With fixed
  near-wall widths and 36 axial cells, raising the lid from 0.08 m
  to 0.671 m lowered downstream friction discrepancy from 26.06%
  to 3.37% RMS. At 0.671 m both independent X and Y refinement
  improved friction. The next experiment needs a pressure boundary
  at the top. The current lid prevents lateral displacement there.
- A separate spanwise-varying 128³ duct completed three 1 ms steps.
  Solver buffers occupied 370,944,008 bytes. Each step took 5.12 to
  5.97 s on one CPU thread on a Core Ultra 9 275HX during concurrent
  compilation. Maximum divergence stayed below 4 × 10⁻¹⁴ s⁻¹.
  This short check establishes execution at the target size.
- The integration tests check all three impulses, wall power,
  the uncapped modeled strain work and rollback at the last poll.
  Review identified that separately limiting explicit stress and
  advection could permit an unstable combined update. The solver
  now checks their sum. A regression rejects weights 0.8 and 0.32
  together and accepts half the interval.

### Verification

The library passed 358 tests with 48 ignored. The focused release
runs passed 102 CPU tests with four ignored and 116 tests with CUDA,
parallel and hardware cases enabled. Both strict Clippy runs, the
desktop/CUDA/parallel all-target check and Rust formatting passed.
The ten channel histories were byte-identical after adding the
combined explicit limit. Chromium displayed all five offline
comparisons at four widths. The archive integrity check passed.

## 2026-12-13 — Open upper pressure and graded plate validation

The [upper pressure opening](../../implementation/voxel-pressure-top.md)
evolves the last V half cell with zero external modified pressure
and viscous traction. Both inflow and outflow can occur in the
same step. The top report separates integrated scalar volumes and
pressure-gradient work from staggered advective transfers. Initial
MAC data are optional and checked before publication.

### Evidence

- The independent momentum test initially failed by less than
  2 × 10⁻¹⁶ N·s beyond tolerance. Compensating its two inventory
  sums restored agreement with the original tolerance. Two tests
  cover simultaneous reversal, both tangential donor choices and
  the matched pressure and scalar identities.
- The 29 laminar runs covered 42,000 steps, with 14,400 matched
  intervals against the independent uniform solver. At 18 × 24
  and identical initial velocities the maximum speed difference
  halved twice under successive time step reductions. At 36 × 48
  with g = 2 and an extruded startup, replacing the 80 mm slip lid
  by a pressure opening reduced friction error from 26.06% to
  2.82%. Pressure-top friction error continued to fall under
  height extension at fixed near-wall widths.
- The [graded turbulent study](../../implementation/voxel-graded-sst.md)
  used 67 cases and 58,400 steps. At 16 × 128 with a 32 mm top,
  first-station friction bias changed from −17.28% on a uniform
  grid to −4.80% at g = 6. Increasing X to 128 cells gave −3.90%
  at the first station and −3.24% at the second. The second bias
  was −3.08% with 16 axial cells. At the denser setting the first
  k error was still 28.06% RMS.
- The archived uniform donor calculation reproduces the earlier
  downstream scores when processed through the new graded analysis.
  Two estimated X offsets at each station were checked throughout.
  The study uses a prescribed turbulent inlet and smooth wall.
  The production CAD and desktop paths are unchanged.

### Verification

The library passed 364 tests with 48 ignored. The focused release
suite passed 117 tests on CPU with four ignored. The verification
process exited with signal 15 after that suite. The remaining commands
were rerun and passed, including 131 tests with CUDA and parallel
features and the hardware cases enabled, the all-target desktop check
and formatting. Both strict Clippy runs passed. The 99 plate analysis
tests passed under normal and optimized Python, and Ruff checks passed.
Rebuilding the summaries and interactive report from the saved outputs
gave identical files. Chromium exercised 544 combinations across
four widths. The data and archive checksum checks passed.

## 2026-12-13 — Graded backward-facing step

The [graded solver](../../implementation/voxel-layered-step.md)
supports an aligned step across periodic Z. It has a wet pressure
solve, shortened diffusion columns, molecular wall fluxes, a physical
corner distance and explicit accounting for fluxes beside constrained
velocities. The new `LayeredReport.step_load` separates pressure
reaction and extrapolation from the ledge and riser shear. No desktop,
recording or default CAD solver changes were needed.

### Evidence

- Twenty-four graded and uniform laminar snapshots agreed with the
  independent calculation within 1.52 × 10⁻¹² Pa. The four archived
  donor snapshots reproduced byte for byte after sharing the uniform
  setup. Twelve paired runs at the same physical time showed the
  difference between solvers decrease under time refinement.
- Three laminar 128³ advances used 1.24 GiB of managed arrays and
  matched the four-plane control in velocity within 4.45 × 10⁻¹⁶ m/s.
- Twenty turbulent runs covered 35,897 accepted steps. The maximum
  inlet to outlet mismatch was below 5 × 10⁻¹⁴ m³/s. Over seconds
  71–80 the location of the return to forward flow approached the
  measured 6.26 H under wall-normal refinement. At 108 layers it
  was still 5.75 H, with worse U error at 6 H than at 36 layers.
  The [study](../../implementation/voxel-layered-step.md#what-improves-with-density)
  retains the common measurement coverage for all comparisons.

### Verification

The library passed 375 tests with 48 ignored. The selected release
targets including the two new examples passed 126 tests on CPU with
four ignored and 140 with CUDA, parallel and hardware tests enabled.
Both strict Clippy runs, the desktop all-target check and formatting
passed. All 51 step analysis tests passed under regular and optimized
Python. Ruff checks passed. The final example reproduced the first
second of every turbulent case and every laminar snapshot. The last
two windows matched separate scorer runs within 9 × 10⁻¹⁶. Chromium
checked 640 viewer selections across four widths.

## 2026-12-13 — Limited momentum transport on graded grids

Added optional limited linear reconstruction and two-stage momentum
advection to the layered CPU solver. The old volume rates carry both
stages. The advection report now includes reconstruction work and
mixing loss. The pressure, scalar and stress models are unchanged.
The [paired study](../../implementation/voxel-graded-transport.md)
retains the original donor control and includes a spanwise disturbance.

### Evidence

- In the periodic translation test, doubling the span samples reduced
  the limited error by a factor greater than three at both refinements.
  At 48 samples the normalized mean absolute error was 0.00200 against
  0.02410 with the original method.
- The 48 step runs covered 83,678 accepted steps and 147 retries. Peak
  absolute divergence stayed below 1.02 × 10⁻¹⁴ s⁻¹, and peak section
  imbalance below 5 × 10⁻¹⁴ m³/s. The initial disturbance decayed in
  all four pairs. Eighteen unperturbed pairs used identical time steps.
  In seconds 71–80 all eighteen improved reattachment distance and
  pressure, eight improved friction, and none improved U at 6 H.
- On the smooth plate, all eleven pairs reduced k error and increased
  U and growth errors at both estimated stations. The 20 baseline step
  runs and 11 baseline plate fields reproduced the prior output byte
  for byte for every pre-existing CSV. Keep donor transport as default.

### Verification

The library passed 379 tests with 48 ignored. The 28 selected release
targets passed 135 tests on CPU with four ignored, and 149 with CUDA,
parallel and hardware tests enabled. Both strict Clippy runs, desktop
all-target check and formatting passed. The 155 Python checks passed
under regular and optimized interpreters. Ruff passed. The paired
scorer agreed with 4,800 earlier donor entries within 9 × 10⁻¹⁶.
Chromium checked 768 viewer selections across four widths.

## 2026-12-13 — Inlet uncertainty and time-step replay

The [inlet study](../../implementation/voxel-inlet-gaps.md) adds
independent interpolation knots at the ledge and roof, continuous
and discrete moment checks, and an integral report on the graded
solver. The step driver can replay a checked schedule exactly. The
paired scorer now supports consecutive windows of whole seconds.
Default inlet construction, momentum selection and adaptive time
stepping are unchanged.

### Evidence

- Thirty-two 120 s simulations cover eight shapes, two Y grids and
  both momentum methods. Six additional runs allowed two methods
  and four shapes to share the same 4,088 accepted intervals. Across
  the 38 distinct runs there were 148,678 accepted steps and 45 retries.
- At fixed inlet flow the limited solver on 72 layers improved U error
  by 15.82%, friction error by 10.99% and floor pressure error by 16.29%
  when flow moved from the roof toward the ledge. The donor method's
  pressure and friction errors increased in the same comparison.
- All sixteen Y refinements improved reattachment distance, pressure
  and friction. All increased U error at 6 H. With both walls modified
  and limited transport, the crossing reached 6.249 H while predicted
  U/Uref at 6 H and y/H = 0.3 was still 0.120 against 0.248 measured.

### Verification

The library passed 379 tests with 48 ignored. The 28 selected release
targets passed 144 CPU tests with four ignored and 158 with CUDA,
parallel and hardware checks enabled. Both strict Clippy runs, the
desktop all-target check and formatting passed. All 69 Python checks
passed with regular and optimized interpreters. Ruff passed.

The two baseline grids in both modes reproduced the first 80 s of
the preceding study byte for byte in the four histories. The final
driver reproduced the first second of all 32 main runs. The previous
ten-second scores remained byte-identical. Independent field sums
checked each 40 s result. Chromium exercised 500 viewer selections
across four widths. Rebuilding from the extracted archive with the
pinned measurements reproduced every file checksum.

## 2026-12-13 — Momentum transfer and grid resolution in the wake

The [graded step comparison](../../implementation/voxel-graded-shear.md)
now measures advective momentum flux, molecular stress and modeled
turbulent stress at the same horizontal faces. The inlet generator can
refine either side of the lip and split wide layers while retaining
existing faces. [Limited transport of k and ω](../../implementation/voxel-graded-scalars.md)
is optional in the streamwise direction on the graded CPU solver.
Donor cell remains the default.

### Evidence

- All 32 runs used the same 6,480 intervals over 120 s. The 207,360
  accepted steps required zero retries. The study covers 16 main
  cases, eight additional grids and eight scalar transport controls.
- Doubling X resolution reduced pooled covariance error in all eight
  main pairs and pooled U error in four. Doubling Y resolution
  improved pressure, friction and reattachment in every pair. In
  every pair it increased U error six step heights downstream.
- With limited momentum and the steeper inlet, increasing the layers
  below the lip from 8 to 20 at fixed spacing near the floor reduced
  covariance RMS error at 6 H by 31%. Reattachment moved from 6.250
  to 6.739 H. The measured interval is 6.26 ± 0.10 H.
- With 20 layers below the lip, combined advection and modeled shear
  transferred 16.60 mPa downward at (6, 0.5) against 44.03 mPa
  inferred from observations. Advection accounts for 26.51 mPa of
  the gap. The next comparison needs the full momentum balance
  around this region to establish why the velocities differ.
- The scalar option reduced RMS error by 78% in the isolated
  128-cell translation test. U profile error at 6 H fell by less
  than 2% on the step and roof pressure error rose in all eight pairs.

### Verification

The final library run passed 382 tests with 48 ignored. Ten focused
targets passed 54 tests in CPU release mode and 54 with CUDA and
parallel features enabled. These build checks cover the graded CPU
code. Both strict Clippy checks, the desktop all-target check and
formatting passed. All 83 Python checks passed under regular and
optimized interpreters. Ruff and the 45 packaged checks passed.

The final driver reproduced the first second of each of the 24
default scalar runs. Four interrupted simulations reproduced 267,052
saved CSV lines through their last completed seconds before finishing
the common schedule. The scorer checked 384 station windows and
9,600 point comparisons. Chromium exercised 420 selections across
four viewport widths.
Rebuilding the scores and interactive comparison from the extracted
archive and pinned measurements reproduced all 402 file checksums.

## 2026-12-13 — Regional momentum and spanwise invariance

The [lower wake study](../../implementation/voxel-graded-balance.md)
integrates the signed X momentum impulses on two full-span regions
downstream of the step. It checks each accepted interval against the
change in momentum calculated from the two velocity fields. The
graded CPU solver can use a single periodic plane when the geometry
and flow are invariant across the span.

### Evidence

- The 29 runs covered 120 s each. All 239,760 steps completed without
  retries. The largest residual in 6,168,960 regional balances was
  below 3.42 × 10⁻¹⁶ N s. A separate check against saved U profiles
  gave a maximum discrepancy below 4.17 × 10⁻¹⁷ m/s in 86,632
  comparisons of the vertical flux per area.
- A pilot using limited transport, eight X cells per H and 20 layers
  below the lip exceeded the Courant limit after 8 s. All eight
  matched refinement runs used 12,960 intervals instead of 6,480.
  Doubling X density reduced the U profile error at 6 H for both
  tested lower grids with limited transport. Increasing the lower
  layers from 8 to 20 increased the error at both X densities.
- Over the last 40 s, limited momentum at four X cells per H and
  20 layers below the lip gave 13.10 mPa of combined advective and
  modeled transfer toward the floor at half height from 4 to 6 H.
  The estimate from measured profiles was 36.88 mPa. Pressure rise
  accounts for most of the loss of X momentum in that region.
  Estimates of V from the measured U profiles depend on the
  unresolved floor gap and differ from the directly measured V.
- In four matched controls, the maximum difference between saved
  U or V for one plane and four planes was below 4.0 × 10⁻¹⁵ m/s.
  On a 72 × 72 mesh the median time for 64 steps fell from 10.33
  to 2.38 s in three trials per setting. This reduction excludes
  variation along Z.

### Verification

The release library passed 382 tests with 48 ignored. Twelve
focused targets passed 66 tests in CPU release mode and 66 with
CUDA and parallel features enabled. The graded path runs on CPU.
Strict Clippy, formatting and the desktop all-target check passed.
All 116 Python checks passed under both regular and optimized
interpreters. Ruff checks and formatting passed.

The 12 baseline replays matched the earlier histories. The final
driver reproduced the first second of all 29 runs byte for byte
in all nine CSV tables other than the duration metadata. Both full
time schedules matched numerically. The scorer produced 2,184
region windows. Headless Chromium checked 3,054 selections at
four viewport widths, including every window at 1,320 pixels.
The extracted study passed all 381 file checksums and 38 packaged
Python tests. Rebuilding from those histories and pinned measurements
reproduced the three CSV reports and offline viewer byte for byte.
The individual balance and wake commands also reproduced all 120
regional rows of the selected 20-layer case.

## 2026-12-13 — live 3D water and air

The [live worker](../../implementation/voxel-live.md) exposes the current
two-material solver to the separate Surrogate Lab playground. The solver
selector starts a fresh native CPU multigrid run. The six recipes include
two dam geometries, three piston fills and the driven paddle. The server
checks the engine, scenario, mesh, frame clock, fields and diagnostics.

- The 24 × 12 × 8 dam with a floor block held 36 L through 5 s. At
  1 s it passed 12.86 L beyond the block. The 48 × 24 × 16 case passed
  12.19 L at that time. A 144 × 72 × 48 check covered one step only.
- The piston uses a prescribed flow and a buffer on a fixed grid. After
  one second, axial phase limiting reduced the 24 × 6 × 8 spill case's
  chamber balance error from 74 mL to below 10⁻¹² m³. At ten cycles
  the limited case accumulated 41.4 L of error. The web demo ends the
  run at the first return and offers a fresh replay.
- The paddle source drives the projected velocity field. The 48 × 18 × 48
  case with a 120° swing completed one second. The blade region contains
  fluid. Moving boundaries and load validation remain open work.

### Verification

The worker, tank and six related Rust targets passed 63 tests with
six ignored. Strict Clippy for the worker and tank checks, formatting,
desktop all-target compilation and the CUDA plus parallel compile check
passed. The web adapter passed 11 checks in both regular and optimized
Python, including real HTTP calls for all six scenes. Local headless
Chromium exercised keyboard solver selection, a complete piston cycle,
replay, switching scenes, pause, step, reset, an invalid link and
switching back to the lab. Live links advanced and stepped at desktop
and mobile viewport widths. These checks used local Linux processes
and CPU pressure. They do not qualify loads or real-time performance.

## 2026-12-13 — water spreading in the live dam and paddle

Both demos now use [geometric interface transport](../../implementation/voxel-live.md#water-surface-transport-in-the-dam-and-paddle)
inside the native Water/Air solver. The former donor update conserved
litres while spreading liquid into the air. The former default view then
hid every voxel below 50% water. The new partial fill view shows the
water volume of each visible voxel. The original surface and fraction
views remain selectable. Piston and Surrogate Lab defaults are unchanged.

### Measured outcomes

- At 5 s the 24 × 12 × 8 blocked tank held 36 L. Of 14.10 L downstream,
  12.50 L remained in cells at least half full. In the original run
  13.46 L was downstream and none of it met the half-full threshold.
  Normal speed on blocked faces remained zero.
- At 1 s the 48 × 24 × 16 case held 11.47 L downstream, including
  10.60 L in cells at least half full. The largest grid check covered
  one accepted step at 144 × 72 × 48.
- The 24 × 9 × 24 paddle retained 60.80 L for 15 s at 90° and 5 s
  at 120°. At 14 s the 90° case had 12.62 L in cells between 1% and
  99% water. The earlier worker had no cells at least half full by
  13.5 s. The 48 × 18 × 48 check at 90° covered 1 s.
- The empty 24 × 12 × 8 control showed a maximum spanwise difference
  in water fraction of 0.00078 over 5 s. Peak spanwise speed reached
  0.0364 m/s at 2.55 s. The source of this symmetry error remains
  unresolved. The paddle still applies a prescribed force inside the
  blade region. Moving impermeable geometry and physical validation
  of wave timing and blade loads remain open.

### Verification

The 19 Rust transport tests and 14 release worker and tank tests passed.
Checks include analytical swept slabs, complementary phase volumes, thin
wedges, the shared phase and momentum flux, rollback, repeated paddle
cycles and the advancing dam front. Formatting, strict Clippy for the
worker and tank tests, desktop all-target compilation and the CUDA plus
parallel worker compile check passed. The geometric update runs on CPU.

The [history comparison](../../../tools/voxel_dam_compare.py) passed
seven tests. Local Chromium checked the 14 s paddle, wet and dry cell
populations, the downstream gauge against the raw dam frame, visible
water, view switching, piston replay and the return to the lab. The
unchanged lab modes also passed their moving-solids browser suite.

## 2026-12-13 — Intermediate wake sections

The [matched comparison](../../implementation/voxel-wake-sections.md)
splits the 4–6 H balance at 5 and 5.5 H. It adds 16 histories of
120 s with a common 6,480-step clock, four inlet profiles and a
single periodic plane. All three reaches underpredict the lower
slab's downward transport inferred from U. Redistributing the same
inlet flow changed the overall result by at most 1.75 mm/s. At the
last two stations the predicted change in turbulent shear has the
opposite sign to the observed change at both heights. The upper
slab's measured U and V disagree by 31.43 mm/s over 4–6 H. Independent
measurements and a study of earlier shear growth remain necessary.

All 29 Rust example, balance and span tests, 82 graded Python tests
and 64 backstep Python tests passed. The comparison yielded 2,688
cumulative records, 220 reference records and 384 matched slabs.
The maximum per-step momentum residual was below 1.64 × 10⁻¹⁶ N·s.

## 2026-12-13 — Initial dam release and interior velocities

The [live worker](../../implementation/voxel-live.md) now checks
initial accelerations against the harmonic pressure solution in a
square water column. At 144 cells along X, the centre accelerates
downward at 4.889 m/s² with either geometry, close to the ideal
4.905 m/s². At 0.151 s the blocked tank holds 36 L with 6.91 L past
its initial front. The old display drew separate horizontal layers
for inclined interfaces. The new display estimates a continuous free
surface. Two raw gauges and a four-resolution velocity recording
report the motion independently of that rendering.

Exact plane symmetry in an empty slip tank now survives phase closure
and the pressure solve. The full residual and divergence checks still
apply. The 301 frames of the empty 24-cell case through 5 s and all
61 frames at 48 cells through 1 s had zero spanwise velocity and
identical fractions across the span. The blocked dam and driven paddle
retain three-dimensional motion. The CUDA build uses GPU multigrid
pressure for large dam grids and host geometric phase transport.

The analytical probes, geometric tank contracts, CPU and CUDA release
worker tests, projection symmetry and transport tests passed. Chromium
checked the live 144-cell tank, pressure label, gauges, and view changes.
The initial acceleration comparison does not validate later wave motion.

## 2026-12-13 — Water motion at four dam resolutions

The [dam replay](../../implementation/voxel-live.md#replay-the-velocity-field)
now tracks the centre of mass from the full three-dimensional water
fractions. The live view reports its vertical drop. Near 0.15 s the
20, 40, 60 and 120 voxels/m grids gave 37.3, 38.7, 39.2 and 39.6 mm.
All retained 36 L. The first accepted interval on fine grids develops
velocity before the next interval transports water.

Independent sums of the worker fields matched the replay at shared
times through 0.15 s. All 84 recorded frames preserved the previous
velocities, fractions and gauges. Both CUDA release checks passed at
the larger resolutions. Chromium exercised the drop gauge and velocity
replay. This tests early release and rendering. Later impact and spray
remain open.

## 2026-12-13 — Separated shear layer and stress anisotropy

The [growth study](../../implementation/voxel-shear-growth.md) compared
19 runs through 120 s, covering ten stations from the lip to 6 H.
At 1 H all predicted widths fell between 0.181 and 0.195 H against
0.241 H measured. At 4 H all modeled peaks were below 8.14 mPa
against 12.02 mPa measured. The traveling vortex produced 0.00893 mPa
of RMS temporal shear there. The independent stress check found
42 normal stress sign conflicts in 119 measured locations for all
tested derivative stencils. Keep the current closure unchanged pending
independent nonlinear stress tests.

The graded solver can accept transverse inlet traces for one attempted
interval. The comparison checks the phase of every accepted inlet
interval and keeps stationary and temporal covariances separate.
Rerunning the 120 s limited baseline with the final executable matched
every output byte. Maximum divergence was below 8.53 × 10⁻¹⁵ s⁻¹
over the full study. All 114 graded and 85 backstep Python tests passed
with and without optimization. The 36 layered unit tests, 26 graded
example tests, 15 focused layered integration tests and two analytical
dam probes passed. Formatting, targeted strict Clippy and the desktop
all-target check passed. Chromium exercised all 570 case, station and
time selections in the offline report.

## 2026-12-13 — Quadratic Reynolds stress on fixed fields

The [quadratic comparison](../../implementation/voxel-quadratic-stress.md)
evaluated both laws on eight 120 s runs. Existing outputs matched the
earlier linear histories byte for byte. At 119 points in the last
window the joint baseline error fell from 64.7% to 37.3% with simulated
gradients, and from 64.4% to 27.7% with gradients reconstructed from
neighboring experimental stations. With simulated inputs both normal
and shear errors improved in every case and station. The mean velocity
and pressure fields have yet to respond to these stresses.

An independent tensor calculation checked rotation, realizability
and kinetic energy transfer. Two additional runs checked instantaneous
force and work at every second on the staggered grid. The one-plane run
covered 120 s and the four-plane run 3 s. Maximum force imbalance per
axis was below 3.55 × 10⁻¹⁸ N and power imbalance below 5.43 × 10⁻¹⁹ W.
Time-dependent coupling and its energy budget remain open.

All 392 enabled library tests passed with 48 ignored. The 28 graded
example, 26 focused integration and two dam release tests passed.
The 130 graded and 94 backstep Python tests passed with and without
optimization. The optimized analysis reproduced all three CSVs and
the complete HTML report byte for byte. Chromium exercised 336 report
selections. Strict Clippy, formatting, Ruff and the desktop all-target
check passed.

## 2026-12-21 — water and air around bodies

The [geometric transport study](../../implementation/voxel-geometric-transport.md)
compares geometric and donor runs on nine matched Lab scenes with native
binary64 metrics. Both adapters ran outside the pinned sibling repository.
The interaction recorder reproduced the moving blade and the breadth
recorder reproduced the original cascade byte for byte with the new
transport selection. The isolated single-grid owner retains the original
recording contract. The live worker also uses PLIC on the reversing piston.
Pressure half-cells account for both pressure entry and discharge.

The CPU release library and selected material integration and live suites
passed 545 tests with 69 ignored in the initial combined command. Separate
runs passed the two long obstacle tests and all five periodic prism tests
including a new analytical swept front. All eight CUDA-enabled live tests
passed, including pressure symmetry and acceleration on the large grids.
Strict Clippy, desktop all-target checking and formatting passed. Chromium
checked the two methods in all nine scenes offline. The open drain retained
about 5% of the initial water with PLIC. The physical accuracy of drainage
and moving-body loads remains open.

## 2026-12-21 — graded wake comparison

The [coupled study](../../implementation/voxel-coupled-stress.md)
completed twenty 120 s runs. The edge limiter was inactive in this set.
Regional checks covered eight pairs and the offline report exercised
300 case, window and station selections and 810 regional rows. The
174 graded and 94 backstep Python tests passed in normal and optimized
modes. The nine CSV outputs and HTML were byte-identical between modes.
Ruff checks passed. Keep linear SST as the default.

## 2026-12-21 — drainage and rising gas

The [updated transport study](../../implementation/voxel-geometric-transport.md)
isolated a corner wedge whose neighbor samples repeatedly reset the
interface. Carrying wall orientations under diagonal stretch restored
the analytic exit and reduced the 7 s residual from 2.068 L to
0.563 mL in the stepped drain. Halving the time step caps left
0.932 mL. Tests cover storage admission, complementary phases and
replay after cancellation. The polygonal control has a different
outer wall and a smaller initial volume.

The nine scenes were rerun. Matched spatial and time refinement and
eight cup controls exposed a grid dependence in gas distribution even
without the cup. The first cascade drop differed by about 1% at
0.5 s. No new case was added to the training set.

The CPU library passed 404 tests with 48 ignored. The six targeted
release suites passed all 32 tests including the long obstacle runs.
The tightened wedge check, eight CUDA live tests, formatting, strict
Clippy and desktop checks passed. The updated Lab capture adapters
matched the moving blade and cascade binaries. All 14 slab checks
matched the earlier study. Offline Chromium checked both comparisons
in every scene and all four gas controls. The Lab pin remains unchanged.

## 2026-12-21 — three grids and capillary transport

The [rising gas study](../../implementation/voxel-rising-gas.md) records
26 runs and 156 observed states. A sphere with the same gas volume
as the original stepped pocket reduced the captured-volume range by
68%. The new full-cell sphere initializer passed analytic cap and
local subdivision tests. Geometric runs now admit constant surface
tension and static domain wall angles on full Cartesian cells. Forced
steps reject excess capillary intervals before starting a trial.
The Hysing benchmark exposed spurious transverse flow from changes
in the curvature stencil at free-slip ends. The correction restored
repeated planes and left the original donor stencil intact.

The CPU library passed 404 tests with 49 ignored. Separate runs
passed the reversible 3D deformation test, 51 release integration tests,
two CUDA capillarity tests and two rising-bubble example tests. Formatting,
strict Clippy and desktop checks passed. An isolated fractional input
adapter matched all six shared gas histories after serialization.
The blade and cascade binary controls still matched. Offline Chromium
checked 72 viewer selections and a 375-pixel viewport. No new training
data or solver pin was published.

## 2026-12-22 — moving mesh release check

The [pipe regression](../../../tests/voxel_moving_cut/pipe_mouth.rs)
now checks both ends of a water or air slug as the wall crosses a
grid plane. The former aligned discrepancy of 0.786 voxel volumes
fell below 1e-10. A separate sweep over eight square and octagonal
tube placements gave less than 8e-14 voxel volumes of absolute error
after one cell of travel for the seven admitted cases. A grid-centred
octagon with a wall thickness of 0.25 cells returned `UnresolvedCell`
at setup. This limits the range of usable geometry on that grid.

The release CLI, library, desktop and live worker were built. The
desktop opened the dam-break example. The moving bracket's 13 exported
water inventories agreed with initial volume plus net inflow to within
1.3e-16 m³. Targeted checks passed across 118 library tests, 96
integration and example tests, 11 Lab live tests and four adapter tests.
Ten Rust tests were ignored across the selected suites. Strict Clippy
on the selected targets and formatting passed. The pinned Lab solver
and training data remain unchanged.
