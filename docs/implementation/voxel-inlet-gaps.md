# Unmeasured inlet flow over a backward-facing step

**The inlet shape changes the predicted wake even at fixed mass flow.**
With 72 wall-normal layers and limited transport, changing the
assumptions in both gaps moved reattachment from 6.366 to 6.249 step
heights. The experiment gives 6.26 ± 0.10. Pressure, friction and both
velocity scores improved in this comparison. A large speed deficit
near the floor remains. Keep the original measured-point interpolation
as the default until the inlet can be constrained independently.

## What changes at the inlet

Use the [Driver and Seegmiller measurements](voxel-backstep-reference.md)
and the [graded 3D step](voxel-layered-step.md). H = 1 m, Uref = 1 m/s,
ρ = 1 kg/m³ and Re based on H is 36,000. The upstream floor sits at
y/H = 1, the roof at 9. The first U measurements at x/H = −4 are
0.657 m/s at 0.1 H above the ledge and 0.943 m/s at 0.8 H below the
roof. These gaps leave about 11% of the inlet height unmeasured.

The [generator](../../tools/backstep_inlet.py) accepts `--ledge T F`
and `--roof T F` independently. Measure T from the wall as a fraction of
the corresponding gap. F gives the fraction of the adjacent measured
speed. Connect the wall, optional knot and measurement by straight
segments. Require 0 < T < 1 and 0 ≤ F ≤ 1. Retain every measured point,
all V and turbulence values, and the mixing length 0.1 H. The same
U profile initializes the domain. This comparison includes the startup
effect of extending U downstream. Fluid below the lip starts at rest.

For gap width d and measured speed u, the knot increases flow by
d u (F − T) / 2 per unit span. Use two shapes to separate total flow
from velocity distribution. Shape 1 reaches 80% at 10% of the gap.
Shape 2 reaches 90% at 20%. They add the same flow, and their wall
gradients differ by a factor of 8 / 4.5. These deliberately simple
shapes test sensitivity. Neither supplies a turbulent wall law.

The [eight variants](../../examples/voxel_graded_backstep/gaps.txt)
use the following values. Axial momentum is the continuous profile
integral for the full 1 m span. Displacement includes both walls.

| Name | Ledge | Roof | Mass rate (kg/s) | Axial momentum (N) | Displacement (m) |
|---|---|---|---:|---:|---:|
| linear | Linear | Linear | 7.312550 | 6.991610 | 0.687450 |
| ledge | 1 | Linear | 7.335545 | 7.009740 | 0.664455 |
| ledge2 | 2 | Linear | 7.335545 | 7.010747 | 0.664455 |
| roof | Linear | 1 | 7.576590 | 7.290398 | 0.423410 |
| roof2 | Linear | 2 | 7.576590 | 7.306997 | 0.423410 |
| both | 1 | 1 | 7.599585 | 7.308527 | 0.400415 |
| both2 | 2 | 2 | 7.599585 | 7.326134 | 0.400415 |
| transfer | 1 | Reduced | 7.576590 | 7.273268 | 0.423410 |

The transfer case moves 0.022995 m³/s from the roof gap to the ledge
relative to `roof`. It uses T = 0.1 and F = 0.8 − 0.7 × (0.1 × 0.657) /
(0.8 × 0.943) at the roof. Even when mass is held fixed, momentum
and advected turbulent energy can change. No downstream velocity or
pressure observation enters this calculation.

### Check what the solver receives

Call [`LayeredSstSimulation::inlet_flux(reference_speed_m_s)`](../../src/voxel_material/layered/inlet.rs)
with a positive, normal reference speed. The report sums actual panel
areas, volume and mass rates, axial momentum, modeled turbulent energy
transport and volume transport of ω at X−. It excludes solid rows and
all backflow through pressure openings. For r = U/Uref, integrate
1 − r and r(1 − r) over the open height and average over the span.
Speeds above the reference contribute negatively. These are whole
section integrals, distinct from a thickness inferred for one wall.

The [driver](../../examples/voxel_graded_backstep.rs) saves the report
as `inlet_flux.csv`. Use `--moments` on the inlet generator to compare
the sampled and continuous inputs. Over a segment of width h with
endpoint speeds a and b, the integral of U² is h(a² + ab + b²)/3.
A face mean preserves volume flux and loses the within-panel variance
in momentum. With both walls using shape 1, the sampled momentum
increases from 7.307608 to 7.308285 N with refinement. All eight
momentum differences from their respective continuous profiles
decrease. At 72 layers the turbulent energy entering with the flow
changes from 0.007547 W for `linear` to 0.007807 W for `both` even
though the prescribed k and ω are unchanged.

The ledge gradients give nominal inlet friction coefficients of
0.000365, 0.002920 and 0.001643 for the linear, first and second
shapes. The closest measured value is 0.00288 ± 0.000202 at −3.956 H.
That position lies outside the common range of CFD samples. This
comparison of input slopes cannot validate a predicted wall stress.

## Forty-second means

Use 72 cells in X, 36 or 72 layers in Y at g = 5, and four cells
over one periodic step height in Z. The outlet lies at 14 H. Advance
120 s with a maximum interval of 31.25 ms. Compare both [momentum
methods](voxel-graded-transport.md) using three consecutive windows.
Average the 40 fields saved at integer seconds in each window before
computing any score. The wall comparison uses 12 signed friction
stations, 17 lower pressure taps and six roof taps. Both pressure
traces are relative to the lower tap at 11 H. Each velocity score
combines 25 heights at each of 1, 4, 6 and 10 H.

Here are the results over seconds 81–120 with limited transport. Errors
are absolute RMS differences of normalized quantities. Compare
reattachment against 6.26 H and the other five columns against zero.

| Layers | Input | Return / H | Friction error × 1000 | Floor Cp | Roof Cp | U | V |
|---:|---|---:|---:|---:|---:|---:|---:|
| 36 | linear | 4.880 | 0.565 | 0.02956 | 0.02045 | 0.05789 | 0.02575 |
| 36 | both | 4.796 | 0.527 | 0.03286 | 0.01829 | 0.03734 | 0.02275 |
| 72 | linear | 6.366 | 0.299 | 0.01746 | 0.01807 | 0.06163 | 0.02483 |
| 72 | ledge | 6.386 | 0.262 | 0.01454 | 0.01700 | 0.05378 | 0.02397 |
| 72 | roof | 6.208 | 0.277 | 0.02010 | 0.01550 | 0.04901 | 0.02239 |
| 72 | both | 6.249 | 0.247 | 0.01667 | 0.01435 | 0.04158 | 0.02154 |
| 72 | both2 | 6.285 | 0.247 | 0.01590 | 0.01480 | 0.04339 | 0.02182 |
| 72 | transfer | 6.245 | 0.247 | 0.01683 | 0.01419 | 0.04126 | 0.02149 |

The original donor method responds differently. At 72 layers, going
from `linear` to `both` reduces its U error from 0.05457 to 0.03523 and
its V error from 0.02572 to 0.02364. Return moves upstream from 5.296
to 5.073 H. Floor pressure error increases from 0.03986 to 0.04963,
and friction error from 0.000421 to 0.000472. A single inlet cannot
be recommended on the strength of the velocity comparison alone.

### Grid and time sensitivity

Across all 16 refinement pairs, the pressure errors on both walls,
friction error, V error and distance to the measured return improve.
Pooled U error improves on all eight donor pairs and worsens on all
eight limited pairs. At 6 H, U error increases on every pair.

With `both` and limited transport, the last four ten-second crossings
at 72 layers are 6.2499, 6.2486, 6.2483 and 6.2482 H. The last 40 s
mean gives 6.2488 H, down 0.0559 H from the preceding 40 s. The
location is still sensitive to the grid. In particular the 36-layer
result is 1.45 H upstream of the 72-layer result. Two grids cannot
establish convergence.

Of the 32 main runs, five limited cases with a modified ledge and
72 layers required shorter steps. All 45 retries occurred during the
first 40 s. Across 124,150 accepted steps, absolute divergence stayed
below 4.29 × 10⁻¹⁵ s⁻¹ and the section mismatch below 2.05 × 10⁻¹⁴ m³/s.

### Replaying the same 4,088 intervals

Use the accepted intervals of the 72-layer `both` limited case.
The limited `transfer` case already had an identical clock. Replay the
six remaining combinations of `linear`, `roof`, `both` and `transfer`
with the two methods. Verify exact equality of every step index,
accepted time and duration. In the final window the six reruns
differ from their original crossings by at most 0.000006 H. The
largest change in pooled U error is below 2.2 × 10⁻⁷. This controls
for the effect of these different clock histories. All share the
same late step size, so it cannot establish time convergence.

In this comparison, replacing the linear inlet with shape 1 on
both walls reduces the limited method's U error by 32.53% and
friction error by 17.49%. The change increases total flow by 3.93%.
To isolate redistribution at fixed mass rate, compare `roof` with
`transfer` on the same clock. The latter lowers U error by 15.82%,
V error by 4.02%, friction error by 10.99%, floor pressure error by
16.29% and roof pressure error by 8.48%. The return moves from
6.208 to 6.245 H. With donor transport the same redistribution
raises friction and floor pressure errors by 3.29% and 3.92%.

The [clock reader](../../examples/voxel_graded_backstep/clock.rs)
accepts the full `budgets.csv` or the columns `step,time,dt` only.
Every interval must be finite, positive, within the configured
ceiling and reach the specified time exactly. The run must reach
every integer-second endpoint and consume the clock exactly.
A stability failure stops the run without reducing a prescribed
interval. Replay uses one attempt per row. An invalid clock or other
failure can leave partial files. Use the
[paired audit](../../tools/graded_inlet_compare.py) to check complete
histories and reject incomplete outputs.

### Remaining velocity error

With `both` and limited transport the refined U score improves from
0.01794 to 0.01645 for the samples at or above the lip height. Below
that height the score worsens from 0.06442 to 0.07402. At x/H = 6 and
y/H = 0.3 the experiment gives 0.248. The prediction drops from
0.1603 to 0.1198. A near match in reattachment can coexist with a
large local speed error. Check streamwise resolution and the shear
transport across the separated layer before extending this turbulence
model to general cut surfaces.

The [shear comparison](voxel-graded-shear.md) uses the linear and
two-wall inlets to examine the remaining error at the same velocity
stations, with independent X and Y refinement.

## Reproduce

Use Python 3.10 or newer and a release build. The fetch command
verifies the pinned reference files. With a verified local directory,
use it in place of `$work/ref` and skip the fetch. The full study
runs 38 CPU calculations. Each output directory must be new.

```sh
set -eu
work=$(mktemp -d)
python3 -B -S tools/backstep_reference.py --fetch "$work/ref"
cargo build --locked --no-default-features --release --example voxel_graded_backstep
bin=target/release/examples/voxel_graded_backstep
mkdir -p "$work"/cases/donor "$work"/cases/limited "$work"/replay/donor "$work"/replay/limited
for n in 4 8; do
    while read -r name options; do
        tag=${name}_$n
        # Split the numeric options from the checked-in case list.
        python3 -B -S tools/backstep_inlet.py "$work/ref" "$n" .1 --grading 5 \
            $options > "$work/$tag.csv"
        python3 -B -S tools/backstep_inlet.py "$work/ref" "$n" .1 --grading 5 \
            $options --moments > "$work/${tag}_moments.csv"
        for mode in donor limited; do
            "$bin" "$work/$tag.csv" "$work/cases/$mode/$tag" 4 14 .03125 120 4 1 "$mode"
        done
    done < examples/voxel_graded_backstep/gaps.txt
done
clock="$work/cases/limited/both_8/budgets.csv"
cut -d, -f1-3 "$clock" > "$work/clock.csv"
for tag in linear_8 both_8 roof_8 transfer_8; do
    for mode in donor limited; do
        out="$work/replay/$mode/$tag"
        case "$mode/$tag" in
            limited/both_8|limited/transfer_8)
                cp -R "$work/cases/$mode/$tag" "$out" ;;
            *)
                "$bin" "$work/$tag.csv" "$out" 4 14 .03125 120 4 1 "$mode" --clock "$clock" ;;
        esac
        cut -d, -f1-3 "$out/budgets.csv" | cmp - "$work/clock.csv"
    done
done
for study in cases replay; do
    python3 -B -S tools/graded_inlet_compare.py "$work/ref" "$work/$study" \
        --window 40 > "$work/${study}_windows.csv"
done
cargo test --locked --release --no-default-features \
    --test voxel_layered --test voxel_layered_step --example voxel_graded_backstep
python3 -B -S -m unittest discover -s tools -p 'test_backstep*.py'
python3 -B -S -m unittest discover -s tools -p 'test_graded*.py'
```

The comparison requires complete unbroken histories in both modes,
identical input tables and matching physical spans and grids. The
`dt_history` column compares accepted intervals between donor and
limited runs of one case since startup. The separate clock comparison
above covers all four inlet shapes.
