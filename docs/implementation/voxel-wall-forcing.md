# Acceleration during the wall solve

Rheon can now include acceleration during the implicit update of the
[wall layers](voxel-wall-strip-coupling.md). This is an opt-in
experiment for a stationary object in a single pure fluid. The original
split calculation remains the default. Both use one complex tridiagonal
solve per column with two Radau IIA stages. The staged update
predicts acceleration during viscosity. The split control applies
the external increment afterward.

At 128³ the staged update reduces the compact plate's absolute final
force error from 26.18% to 1.39%, with a small increase in impulse
error from 1.95% to 2.13%. On the bracket, the RMS difference in
hold drag between 1 ms and 0.5 ms steps falls by 75%. Mean hold drag
still changes by about 7.35% between 96³ and 128³. These are short
laminar runs without a measured bracket load.

## Run it on the bracket

Start from the repository root. This example compares the same 32³
geometry, physical refinement depth and inlet history at two time
steps. For CUDA pressure and bulk operations use `--features cuda,parallel`
in the build and `cuda-mg` in the run. The columns stay on the CPU.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
out=$(mktemp -d)
for method in split staged
do
    options=()
    if [ "$method" = staged ]
    then
        options+=(--strip-forcing)
    fi
    for steps in 12 24
    do
        run="$out/$method-$steps"
        mkdir "$run"
        target/release/examples/voxel_wall_refinement cpu-mg 32 uniform \
            --inlet=.1 --ramp-s=.006 --integrated-inlet --end-time=.012 --steps="$steps" \
            --edge-strips=32 --strip-depth-m=.0078125 "${options[@]}" \
            --history-csv="$run/history.csv" --budget-csv="$run/budget.csv" \
            --patch-loads-csv="$run/patches.csv" --viscous-csv="$run/viscous.csv" \
            --wall-units-csv="$run/units.csv" --pressure-response-csv="$run/response.csv" \
            --wall-regions-csv="$run/regions.csv" > "$run/log"
        python3 -B tools/bracket_regions.py "$run" > "$run/regions.json"
        python3 -B tools/bracket_strips.py "$run" > "$run/strips.json"
    done
done
python3 -B tools/bracket_forcing.py "$out"/{split-12,split-24,staged-12,staged-24}
```

The [example](../../examples/voxel_wall_refinement.rs) accepts
`--strip-forcing` with `--wall-strips` or `--edge-strips`, with or
without a depth. Pressure and region files identify these runs with
`strip-forced` or `edge-strip-forced`, followed by `@depth` in metres
when selected. Two signed columns at the end of the viscous file give
the stage work and the work of removing the temporary acceleration
and changing the sampling frame. The [interval checker](../../tools/bracket_response.py)
reconstructs the inlet contribution from normal viscous impulse
times interval-mean inlet speed. All three terms must sum to
`prescribed_work_j`. Earlier files retain their original headers.

## What changes in a step

Call `simulation.enable_wall_strip_forcing()?` after creating the wall
strips and before the first step. Query it with
`simulation.uses_wall_strip_forcing()`. Incremental momentum already
applies pressure in the predictor and is incompatible with this mode.
Existing restrictions on stationary walls, single-grid use, pure fluid,
supported faces and time integration still apply.

Each refined parent receives a uniform temporary shift δ and the two
velocity increments b₁ and b₂, each equal to the time step times the
predicted acceleration at its stage. The [column solver](../../src/voxel_material/viscosity/cut/strip/radau.rs)
includes these sources at one third and at the end of the interval.
The [3D update](../../src/voxel_material/viscosity/cut/strip/solver/advance.rs)
then subtracts δ + ¾ b₁ + ¼ b₂ from every layer in that parent. The
layer deviations survive. Only the viscous impulse reaches the bulk
velocity and the pressure response audit. The outer body and pressure
operators still apply their full increments once. Frozen transverse
gradients, wall ownership and the fallback stencil are unchanged.

The temporary impulses cancel in momentum. Applying them at different
velocities can leave nonzero work. For a layer of mass M and stage
velocities v₁ and v₂, the source contributes M(¾ b₁ v₁ + ¼ b₂ v₂).
Each uniform translation Δu of a parent contributes M Δu (u + Δu/2)
using its mass and mean velocity immediately before the translation.
Both amounts are already included in the reported work. The energy
identity for the viscous update, including unresolved velocity modes,
is

```text
K_after − K_before = prescribed_work_j − dt × dissipation
                     − implicit_damping_j + explicit_correction_j
```

This balance covers the viscous step. The pressure projection and
transport have their own budgets.

### Estimating acceleration

The [predictor](../../src/voxel_material/step/strip_forcing.rs) normally
uses g − ∇p/ρ with the last accepted interval pressure. When an
[integrated ramp](voxel-integrated-inlet.md) is active, the provisional
projection already gives the local interval-mean change m in velocity.
The inlet contribution uses δ = −m, b₁ = 2m and b₂ = (4r − 6)m, where
r is the endpoint change divided by the interval-mean change of the
prescribed speed. These two stage values reproduce both changes for
the inviscid ramp. Integrating the derivative of the smooth ramp avoids
subtracting nearly equal velocities and handles a step extending past
the ramp. This response assumes a fixed pressure operator.

On the first hold interval the preceding pressure still contains the
last inlet acceleration. The predictor skips that pressure once and
resumes after a hold pressure is available. During the ramp and whenever
pressure is unavailable it predicts gravity only in periodic directions
or between two opposite equal-pressure openings. A sealed homogeneous
vessel at rest must build a hydrostatic pressure gradient without
developing artificial wall shear. The first step in a pressure-driven
case with unequal reservoirs has no estimate of that gradient. Changes
in the pressure field, transverse strain, transport and partial wall
coverage all limit the accuracy of this model.

## Analytical plate

Use the [compact 3D flow](voxel-wall-depth.md#refining-all-three-axes).
For this test the time-dependent source is known. Each parent samples
it at the two stage times, then adds the same correction to both to
match the exact integrated increment. The full-grid update applies
the same total source as the control. The experiment isolates wall
timing and does not advance pressure or advection.

```bash
set -e
out=$(mktemp -d)
cargo test --locked --release --lib coupled::depth::finite_plate_depth_sweep \
    -- --ignored --nocapture > "$out/depth.log" 2>&1
cargo test --locked --release --lib coupled::density:: \
    -- --ignored --nocapture --test-threads=1 > "$out/density.log" 2>&1
cargo test --locked --release --lib coupled::forced:: \
    -- --ignored --nocapture --test-threads=1 > "$out/stages.log" 2>&1
python3 -B tools/wall_forcing.py --density "$out/density.log" \
    --depth "$out/depth.log" "$out/stages.log"
```

The [paired check](../../tools/wall_forcing.py) matches 26 cases by
normal and lateral spacing, wet fraction, initialization and time step.
It checks signed errors against analytical force and impulse in SI
units. It also verifies that the shear jump across the final external
increment is identical in both schedules. The force just before this
increment is an intermediate diagnostic. Only the final value represents
the accepted state. Each step checks all three Cartesian
momentum components and kinetic energy, including source work, removal,
damping and the explicit energy correction.

### Cubic grid refinement

All axes refine in a one-metre cube. The plate starts with flat
profiles inside each parent, 32 subdivisions per full layer, a
15.625 mm refined depth and point samples. Compare rows with the same
number of time steps. Force and impulse errors are signed. The
mass-weighted relative velocity norm is nonnegative.

| Grid | Steps | Split impulse | Staged impulse | Split velocity | Staged velocity | Split final force | Staged final force |
|---|---:|---:|---:|---:|---:|---:|---:|
| 16³ | 48 | +91.057% | +91.279% | 5.924% | 5.942% | +2.606% | +0.034% |
| 24³ | 48 | +63.050% | +63.330% | 4.919% | 4.946% | −0.180% | −5.540% |
| 32³ | 48 | +41.366% | +41.680% | 3.602% | 3.636% | +0.065% | −8.589% |
| 48³ | 48 | +17.562% | +17.907% | 1.719% | 1.762% | +8.574% | −7.522% |
| 64³ | 48 | +7.970% | +8.322% | 0.866% | 0.911% | +18.859% | −5.214% |
| 64³ | 96 | +8.149% | +8.322% | 0.889% | 0.911% | +5.967% | −5.214% |
| 96³ | 96 | +4.289% | +4.467% | 0.428% | 0.448% | +17.065% | −2.186% |
| 128³ | 96 | +1.948% | +2.128% | 0.224% | 0.242% | +26.179% | −1.387% |

Within each time series, both schedules improve velocity and impulse
as density increases. In all eight cubic cases the staged method
slightly increases both errors relative to the split control on the
same grid. At 96 steps its absolute endpoint error falls from 5.21%
through 2.19% to 1.39%. Refining only time at 64³ leaves this error
near 5.21%, while the split result moves from +18.86% to +5.97%.
At low density, cancellation can give a small endpoint error even
when the total transferred momentum is far from the target.

### Cut placement and initial data

The other 18 pairs keep both lateral directions at 16 cells/m. Only
the normal direction refines through 64, 96 and 128 cells/m. They
use 24 steps, wet fractions of 0.16, 0.88 and 1, and either point
samples or wet-volume averages for the initial X velocity. The source
is still sampled at staggered face centres. Averaging the initial data
does not change the applied acceleration.

At 128 cells/m with 88% wet and point sampling, the final force error
falls from +118.20% to +0.81%. The impulse error rises from +0.97%
to +1.68%. At 16% wet the centre of the first parent is inside
the solid, so the closest point sample misses the source. Staged
impulse errors with this placement are +0.12%, −0.33% and −0.66%
as the normal grid refines. Increased density does not guarantee
a smaller error on every individual step or cut.

Across all 26 pairs, staged acceleration reduces the magnitude of the
endpoint error in 24 cases and the impulse and velocity errors in
six cases each. The largest final force jump difference between the
two schedules is below 3 × 10⁻¹⁶ N. Peak momentum and energy errors
remain below 4 × 10⁻¹⁷ N·s and 1.5 × 10⁻¹⁴ J.

## Bracket results

The unit cube contains Rheon's stationary bracket with free-slip
outer sides. The inlet speed increases smoothly from zero to 0.1 m/s
in 6 ms, followed by a 6 ms hold. The 96³ and 128³ grids have 32 and
24 subdivisions respectively, both at 7.8125 mm depth. This keeps the
nominal layer spacing at 1/3072 m. Both use the last intact edge pairs.
All velocities and pressures in these runs evolve under the production
transport, gravity and projection schedule, with gravity set to zero.

### Time refinement

The [time comparison](../../tools/bracket_forcing.py) matches each
1 ms interval to the two 0.5 ms intervals covering the same time.
It sums the fine impulses before dividing by the coarse duration.
The numbers are root-mean-square differences in the surface force along
X, in mN, weighted by interval duration. Each total uses the signed sum
of pressure and shear differences before squaring.

| Grid | Window | Split drag | Staged drag | Split pressure | Staged pressure | Split shear | Staged shear |
|---|---|---:|---:|---:|---:|---:|---:|
| 96³ | Startup | 1.6676 | 0.1254 | 0.7397 | 0.0719 | 0.9282 | 0.0601 |
| 96³ | Hold | 0.6554 | 0.1589 | 0.3148 | 0.1070 | 0.3423 | 0.0526 |
| 128³ | Startup | 1.8151 | 0.1204 | 0.8356 | 0.0722 | 0.9799 | 0.0594 |
| 128³ | Hold | 0.7125 | 0.1781 | 0.3568 | 0.1277 | 0.3582 | 0.0516 |

A separate control kept the final ramp pressure for one extra step.
The table shows the X component of shear force averaged over adjacent
1 ms windows in mN. The 0.5 ms results are combined into the same
windows. All predictions agree through the end of the ramp when
the clock is the same.

| Grid | Prediction | 6–7 ms | 7–8 ms |
|---|---|---:|---:|
| 96³ | Reuse ramp pressure | 45.718 | 29.497 |
| 96³ | Skip once | 39.459 | 33.737 |
| 96³ | Skip once, half step | 39.395 | 33.627 |
| 128³ | Reuse ramp pressure | 47.902 | 30.694 |
| 128³ | Skip once | 41.277 | 35.195 |
| 128³ | Skip once, half step | 41.219 | 35.085 |

The delay mattered most in the first interval after the ramp. The
controlled comparison motivates skipping that pressure sample in the
predictor. The full pressure projection always runs.

### Spatial refinement

Mean hold forces on the centred bracket are in mN. The pressure part
of drag is the surface integral over the whole bracket. The
[pressure response](voxel-pressure-response.md) separately analyzes
only the upstream face.

| Step | Method | 96³ drag | 128³ drag | Change | 96³ pressure | 128³ pressure | 96³ shear | 128³ shear |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 1 ms | Split | 64.224 | 68.952 | +7.361% | 33.883 | 37.392 | 30.341 | 31.560 |
| 1 ms | Staged | 63.903 | 68.608 | +7.362% | 33.740 | 37.237 | 30.163 | 31.371 |
| 0.5 ms | Split | 63.851 | 68.541 | +7.344% | 33.686 | 37.164 | 30.166 | 31.377 |
| 0.5 ms | Staged | 63.782 | 68.468 | +7.346% | 33.655 | 37.131 | 30.127 | 31.337 |

At 1 ms, pressure accounts for 3.496 mN of the 4.705 mN increase
in staged hold drag. At the end of the hold, the area integral of
instantaneous shear changes from 23.343 to 24.134 mN. This differs
from the applied shear averaged over the entire hold.

To reproduce the placement study, set `--translate-cells=X,0,0` with
X in cell widths. The downstream and upstream cases align the front
plane to the same fractional coordinate on the two grids. This also
changes the physical distance to the openings slightly. The control
therefore measures sensitivity to these translations, including other
faces and edges.

| X offsets at 96³ and 128³ | Split drag change | Staged drag change | Staged surface pressure change | Staged applied pressure change |
|---|---:|---:|---:|---:|
| 0, 0 | +7.361% | +7.362% | +3.496 mN | +3.458 mN |
| +0.72, +0.28 | +4.882% | +4.873% | +2.921 mN | +3.432 mN |
| −0.28, −0.72 | +4.747% | +4.738% | +2.862 mN | +3.376 mN |

**Pressure inferred from momentum.** The [strip summary](../../tools/bracket_strips.py)
now reports `mean_applied_pressure_x_n` as well as the reconstructed
`mean_pressure_x_n`. For the pressure part alone, subtract the
pressure-gradient impulse delivered to the fluid from the exterior
pressure impulse. With the [momentum audit](voxel-inlet-startup.md)
sign convention this equals the sum of
`solid_pressure_x_ns − pressure_discretization_x_ns`. Divide by the
duration of the comparison window, in seconds, to get newtons.
This is an operator diagnostic for the pressure contribution to the
solid reaction. The total reaction also involves constrained stresses
and momentum transport.

The surface estimate changes more with placement than the pressure
force inferred from momentum. On the centred grids the increase from
96³ to 128³ is almost the same in both measures. Improving surface
pressure reconstruction alone would leave most of that change in the
discrete pressure force.

### Four grids at the same nominal wall spacing

Reduce the nominal layer density to 1,536 layers/m for this separate
series. Set the number of subdivisions to 1,536 divided by the grid
edge. This stays within the 32-subdivision limit on the coarsest grid.
Use the centred bracket with 1 ms steps and the same 7.8125 mm depth.
Rounding the number of layers inside partial parents still affects
their first sample distance.

| Cells/m | Subdivisions | Tangential coverage | Split drag | Staged drag | Staged pressure | Staged shear |
|---:|---:|---:|---:|---:|---:|---:|
| 48 | 32 | 77.46% | 51.740 mN | 51.548 mN | 24.544 mN | 27.004 mN |
| 64 | 24 | 86.39% | 58.148 mN | 57.936 mN | 29.150 mN | 28.786 mN |
| 96 | 16 | 90.03% | 64.381 mN | 64.100 mN | 33.824 mN | 30.276 mN |
| 128 | 12 | 94.63% | 69.167 mN | 68.871 mN | 37.357 mN | 31.514 mN |

The successive increases in staged hold drag are 12.39%, 10.64% and
7.44%. These changes include improved resolution of corners and
different tangential coverage. The changes in grid spacing also have
different ratios. Two individual grids, or a sequence of shrinking
relative differences, cannot establish an asymptotic error bound here.

## Decision

Keep this option experimental. It improves the analytical endpoint
force at fine resolution and reduces time-step sensitivity of bracket
drag. At the same grid spacing it can worsen velocity and accumulated
impulse. No independent physical drag measurement is available for
this bracket. The [whole-object pressure study](voxel-pressure-balance.md)
compares applied, linear and quadratic loads on a known field and
traces the response of the transient flow to the wall and internal
viscous updates. See the [engineering roadmap](../plans/engineering-roadmap/plan.md).
