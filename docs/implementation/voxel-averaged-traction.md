# Wall shear from the fluid part of a face

**The experimental wall rule reduced RMS shear error on the sealed
128³ bracket from 8.60% to 2.42%.** In the open bracket the mean
drag prediction still changed by about 25% from 96³ to 128³.
Keep the method opt-in. The sealed problem has a prescribed answer.
For the open problem we can measure sensitivity to resolution, but
we have no independent drag reference.

## Which error changed?

Use the [reversing flow](voxel-cut-stokes.md#a-known-solution-with-reversing-flow)
in a sealed 1 m cube with the original bracket, 16 steps over 8 ms,
centered momentum transport and CUDA multigrid. Only the applied
traction on the embedded part changes. The box uses the ordinary
half-cell wall treatment.

| Error at 128³ | Ordinary | [Planar](voxel-planar-traction.md) | Wet averages |
|---|---:|---:|---:|
| Shear from exact aperture velocities, RMS % | 8.441 | 16.191 | 0.649 |
| Contribution from simulated velocities, RMS % | 1.830 | 3.309 | 2.344 |
| Cross term, percentage points squared | −0.579 | −5.538 | −0.068 |
| Endpoint shear, RMS % | 8.603 | 16.357 | 2.419 |
| Shear entering the update, RMS % | 8.602 | 16.325 | 2.238 |
| Peak endpoint shear, µPa | 11.28 | 20.92 | 3.62 |
| Integrated endpoint shear force, RMS nN | 209.66 | 452.05 | 28.74 |
| Applied shear force, RMS nN | 209.63 | 451.78 | 27.92 |

For each wall patch let T be the analytical traction at its centroid
at unit amplitude. Let S be the traction from the numerical rule
given exact velocities averaged over the open faces. At the end of
a step, a is the exact sinusoidal amplitude and E is the traction
from the accepted numerical state. Split the endpoint error into

```text
E − aT = a(S − T) + (E − aS)
```

The first term tests the wall calculation. The second measures the
effect of the velocities supplied to it. Average the squared vector
norms over area and time, including twice their dot product. Normalize
by the mean square of aT. This explains why the two RMS percentages
cannot simply be added. The input term includes the feedback of each
rule on the flow.

The applied force uses velocities after transport, before viscosity.
Compare it to the exact force at the **start** of the step. Force
errors in the table use the analytical integral over the entire part.
The [regional traces](../../examples/voxel_cut_stokes/shear.rs)
use centroid values for the signed contributions on individual faces.
Summing applied patch forces matched the reported reaction within
9.8 × 10⁻²⁰ N across 63 cycles. That checks bookkeeping. It does
not establish accuracy against a physical load.

## Density and wall placement

Each row gives endpoint shear RMS error in percent for the same
16-step CUDA run. The second placement moves the bracket by one
quarter cell along X. Its physical displacement depends on the grid.

| Voxels/m | Ordinary | Wet averages | Ordinary, shifted | Wet averages, shifted |
|---:|---:|---:|---:|---:|
| 32 | 25.619 | 18.298 | 26.650 | 15.133 |
| 48 | 17.057 | 5.027 | 17.205 | 5.930 |
| 64 | 12.122 | 4.335 | 14.825 | 4.482 |
| 96 | 9.039 | 2.825 | 9.210 | 3.222 |
| 100 | 5.784 | 0.716 | 7.769 | 2.309 |
| 128 | 8.603 | 2.419 | 8.278 | 2.313 |
| 132 | 8.381 | 3.449 | 8.660 | 2.947 |

The 32 and 132 grids cut the planes at the same fractions. All
original planes align at 100/m. A single change of resolution can
also change which part of a voxel is occupied by fluid. At 128³
doubling the steps reduced the new endpoint error to 2.365% and
raised the applied error to 2.276%.

There were 21 comparisons per wall method, including two CPU repeats,
four additional CUDA runs with 32 steps and one with eight steps.
Relative to ordinary traction, both RMS shear errors fell in all 21,
the peak fell in 17 and applied shear force error fell in 16. The
velocity contribution rose in all 21. Four force regressions came
from the original 32³ placement and one from shifted 96³.

**Cancellation matters.** At 32³ and 2 ms, X force errors on the
lower Y face and Y notch were −683 and +592 nN with ordinary sampling.
Wet averages gave −836 and +395 nN. Over the cycle, applied force
error rose from 126 to 418 nN despite smaller RMS shear error.
At 128³ the two face errors became −53 and +45 nN with wet averages.

The [eight face groups](../../examples/voxel_cut_stokes/regions.rs)
distinguish patches within one cell width of a physical edge, using
distance from each patch centroid to finite edges. Triangle seams and
extensions of the notch lines do not count. At 128³ this band
covered 8.50% of the area and contributed 4.94% of the new squared
error. The largest remaining contribution came from the flat regions
collectively. The new rule applied to 1.3921 of 1.4198 m².

The [quadratic box wall](voxel-outer-wall.md) is independent.
Enabling both options at 128³ gave 0.0492% velocity error, 2.417%
shear error and 19.06 nN applied shear force error. The explicit
stability number rose from 0.202 with ordinary walls to 0.739 with
both options. The pressure reaction error remained about 2.394 mN.
This is a shear improvement with a separate pressure problem.

## What the operator assumes

A tangential velocity on a partially open face represents its average
over the fluid opening. On an eligible flat column let h be the normal
spacing, f the first wet fraction, and x distance from the wall in
units of h. Average each opposed pair of tangential face velocities.
Call the resulting values u₀, u₁ and u₂, corresponding to intervals
[0,f], [f,f+1] and [f+1,f+2].

```text
d₀ = f/2       d₁ = f + 1/2       d₂ = d₁ + 1
t = f          D = h ((1−t)d₁ + t d₀)
v = (1−t)u₁ + t u₀
Eᵢⱼ = (dⱼ uᵢ − dᵢ uⱼ)/(dⱼ − dᵢ)
b = t²/(1+t)
c = (1−t)(d₁² + 1/12)/(d₁(d₁+1) − 1/12)
K = μ A / D
```

An aligned wall uses t = 0, d₁ = 1/2 and omits u₀. The effective
distance D stays at least h/2 as the cut becomes thin. For each
tangent on area A, the [wall operator](../../src/voxel_material/viscosity/cut/planar.rs)
uses the following load on the solid and dissipation rate.

```text
F = K (v + b E₀₁ + c E₁₂)
W = K (v² + b E₀₁² + c E₁₂²)
```

The three rows scatter their opposite forces to fluid momentum
using their own coefficients. The squared terms have nonnegative
weights. For a linear no-slip profile the extrapolations vanish.
For x² the interval means give E₀₁ = −f(1+f)/3 and
E₁₂ = 1/12 − d₁(d₁+1). The two corrections cancel the spurious
wall derivative of x². Exact shear for these profiles does not imply
exact work or an accurate transient velocity field.

Use the same eligibility checks as planar traction, including two
complete outer layers and consistent open areas and phase. Clipped
edges, oblique walls and other ineligible patches retain ordinary
traction. Wall terms run on the host even with CUDA bulk viscosity.

## Open flow and the independent plate test

Ramp a uniform inlet to 0.1 m/s over 6 ms, then hold for 6 ms.
Use the [integrated inlet](voxel-integrated-inlet.md), a pressure
outlet, free-slip transverse boundaries and the unshifted bracket.
These are mean X forces on the part in mN during the hold.

| Rule | 96³, 1 ms | 128³, 1 ms | 128³, 0.5 ms | 128³ pressure, 1 ms | 128³ viscous, 1 ms |
|---|---:|---:|---:|---:|---:|
| Ordinary | 32.078 | 32.399 | 32.320 | 20.517 | 11.882 |
| Planar | 60.217 | 76.730 | 76.192 | 41.344 | 35.387 |
| Wet averages | 57.666 | 72.096 | 71.620 | 39.342 | 32.754 |

With wet averages, halving the time step changed the prediction by
−0.66% at 128³. Refining from 96³ to 128³ at fixed time step changed
it by +25.02%. Pressure contributed +7.84 mN and viscosity +6.59 mN.
Ordinary traction changed by only +1.00% across this pair but gave
51.859 mN at the aligned 100³ placement. A seemingly stable pair of
predictions can be misleading. The [locally refined grid](voxel-wall-forcing.md)
is a separate experimental control.

To isolate viscous startup, use the [analytical plate control](voxel-bracket-alignment.md).
It replaces each parallel face with a plate in the same imposed outer
stream. The following are signed errors in area-weighted mean shear
over the specified window at 1 ms per step.

| Intervals/m | Window | Ordinary | Planar | Wet averages |
|---:|---|---:|---:|---:|
| 96 | Ramp | −84.29% | −58.90% | −62.07% |
| 96 | Hold | −61.47% | −6.51% | −13.17% |
| 128 | Ramp | −83.18% | −45.65% | −50.32% |
| 128 | Hold | −59.31% | +13.14% | +5.28% |

Keep the wet fractions from the 128³ bracket and take 512 steps in
every column. With wet averages the startup error falls from −51.29%
at 128 intervals/m to −20.86% at 256, −3.23% at 512 and −0.30% at
2,048. Hold error first increases from +3.85% to +18.06%, then
falls to +2.10% and +0.11%. These are **one-dimensional** changes
in normal spacing. The plates exclude pressure drag, corners and
changes in the outer flow. They justify further comparisons with
local wall refinement before selecting a general wall model.

## Reproduce a small comparison

Run from the repository root. The commands use the CPU. To repeat
the CUDA measurements, build with `--features cuda,parallel` in
place of `--no-default-features` and use `cuda-mg`.

```bash
set -e
cargo build --locked --release --no-default-features \
    --example voxel_cut_stokes --example voxel_wall_refinement
bin=target/release/examples
out=$(mktemp -d)
for method in centered planar average; do
    "$bin/voxel_cut_stokes" cpu-mg 32 0 16 "regions-$method" \
        > "$out/regions-$method.csv"
done
python3 -B tools/stokes_regions.py "$out"/regions-*.csv
for method in material average outer average-outer; do
    "$bin/voxel_cut_stokes" cpu-mg 32 0 16 "$method" \
        > "$out/$method.csv"
done
python3 -B tools/stokes_history.py --material "$out"/{material,average,outer,average-outer}.csv
"$bin/voxel_cut_stokes" cpu-mg --traction-average 32 0
"$bin/voxel_wall_refinement" cpu-mg 32 uniform --averaged-traction \
    --inlet=.1 --ramp-s=.006 --integrated-inlet --steps=12 --end-time=.012 \
    --wall-units-csv="$out/open.csv" --history-csv="$out/open.history.csv" \
    --budget-csv="$out/open.budget.csv" > "$out/open.log"
python3 -B tools/bracket_layer.py --method average --steps 12 96 128
python3 -B tools/bracket_layer.py --method average --steps 512 \
    --wet-from-edge 128 128 256 512 1024 2048
```

Use `enable_averaged_wall_traction()` before stepping a stationary
cut simulation. The ordinary and planar controls stay available.
The averaged rule is incompatible with strips. The CLI accepts
`--averaged-traction` for uniform and nested grids. The desktop and
replay keep their existing behavior.

[Regional validation](../../tools/stokes_regions.py) checks the signed
resultants, squared-error identity, area coverage and phase at each
interval. It checks lower bounds on peaks and squared errors. The
group summaries alone cannot detect every overstatement. The separate
[history audit](../../tools/stokes_history.py) checks endpoint errors,
force, dissipation and stability. Region totals and history rows can
be compared at each common step.
