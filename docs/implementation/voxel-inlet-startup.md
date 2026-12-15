# Inlet startup, channel flow and open-domain momentum

**The 128³ bracket still needs spatial convergence checks.** With a
6 ms acceleration to 0.1 m/s, the two wall methods give 32.61 and
78.51 mN of mean drag during the next 6 ms at 1 ms steps. Even in a
case where total force changes little with grid spacing, local shear
can double. These measurements describe a short laminar calculation.
They do not establish steady drag, turbulence accuracy or a design load.

Here **ramp** uses step-start transport. The follow-up
[interval-mean study](voxel-integrated-inlet.md) eliminates the inflow
deficit and repeats the 32 controls alongside 16 new runs.
[Loads by face](voxel-bracket-faces.md) explain where the changes in
hold drag occur.

## Choose a startup

The [open bracket](voxel-wall-refinement.md#open-bracket) has a 1 m²
inlet, 0 Pa outlet, free-slip transverse faces and no gravity. Density is
1 kg/m³ and viscosity is 0.001 Pa·s. The independent variables are grid
edge, wall method, startup and timestep. Each comparison below keeps
the other three fixed.

- The original `--inlet=0.1` starts with a velocity field already
  projected to satisfy the target inflow. That initialization has no
  elapsed time or reported impulse. The report calls this **abrupt**.
- Adding `--ramp-s=0.006` starts from rest. Every prescribed inlet
  speed is multiplied by `s²(3 − 2s)` with `s = min(t / duration, 1)`.
  The accelerating fluid and bracket now experience a large pressure
  impulse during the recorded run. Comparing raw startup impulses
  across the two histories would include this initial momentum difference.
- **Hold** means the specified inlet speed has reached its target.
  The wake and the wall layers can still evolve. The plots use separate
  vertical scales for startup and hold.

In the library call `simulation.enable_inlet_ramp(duration_s)?` once
on a fresh fixed simulation with at least one velocity inlet. The API
rejects nonpositive, subnormal or nonfinite durations. It retains the
configured pressures and reservoir properties. Read the instantaneous
settings from `state().open_boundaries()` and the final settings from
`simulation.target_open_boundaries()`.

Transport uses the accepted start speed and the explicit strain uses
the transported velocity. Projection imposes the endpoint speed.
An aborted trial cannot advance the inlet clock. Each accepted half
step in `AdaptiveCutCells` uses its own clock. A growing fine block
inherits the current speed when it first reaches the inlet.

This left-endpoint transport rule underestimates volume during
acceleration. For a unit-area inlet and equal steps spanning the whole
ramp, symmetry gives a deficit of `U Δt / 2`. The bracket receives
0.850 L at 1 ms and 0.875 L at 0.5 ms over 12 ms, compared with 0.900 L
for the continuous ramp. Inlet and outlet balance is a separate check.
A single step spanning the ramp transports zero inlet volume in that step.

## Results on the bracket

All runs used centered momentum, CUDA multigrid and the same fixed
geometry. The two time windows meet at 6 ms. Δp is the mean estimated
inlet pressure minus the stated outlet pressure and includes acceleration.
Forces and impulses cover the entire solid along +X.

| 128³, 1 ms step | Startup mean Δp (Pa) | Startup impulse (mN·s) | Hold mean Δp (Pa) | Hold pressure impulse (mN·s) | Hold viscous impulse (mN·s) | Hold drag (mN) |
|---|---:|---:|---:|---:|---:|---:|
| Full cell, abrupt | 0.03447 | 0.20222 | 0.03185 | 0.11829 | 0.06893 | 31.204 |
| Full cell, ramp | 19.796 | 18.7618 | 0.03332 | 0.12394 | 0.07171 | 32.608 |
| Planar, abrupt | 0.08851 | 0.52901 | 0.06728 | 0.21784 | 0.18434 | 67.030 |
| Planar, ramp | 19.821 | 18.9114 | 0.07880 | 0.25360 | 0.21745 | 78.507 |

For the ramp at 1 ms, the area-weighted endpoint shear magnitude and
effective normal sample spacing refer to the 0.1628 m² inner wall at
x = 0.42 m. The effective spacing depends on the [traction stencil](voxel-planar-traction.md).
A small spacing or y+ alone does not establish accuracy.

| Grid | Full-cell drag (mN) | Planar drag (mN) | Full-cell shear (mPa) | Planar shear (mPa) | Full-cell spacing (mm) | Planar spacing (mm) |
|---|---:|---:|---:|---:|---:|---:|
| 32³ | 10.379 | 24.712 | 1.714 | 7.026 | 33.125 | 12.399 |
| 64³ | 20.512 | 43.877 | 7.037 | 10.483 | 9.688 | 8.445 |
| 96³ | 32.249 | 60.984 | 5.361 | 17.726 | 12.292 | 4.266 |
| 128³ | 32.608 | 78.507 | 10.976 | 16.967 | 5.781 | 4.147 |

From 96³ to 128³ the full-cell method changes hold drag by +1.11%
and shear by +104.73%. For planar traction these changes are +28.73%
and −4.28%. The planar pressure and viscous impulses during hold both
rise, by 27.95% and 29.67% respectively. The acceleration impulse changes
less than 0.62% for either method. Reporting only that impulse would
hide much of the sensitivity.

### Halving the timestep on 128³

The table gives percentage changes from 1 ms to 0.5 ms, using the
same physical windows. The peak is the maximum absolute force across
accepted intervals. The startup viscous impulse remains particularly
sensitive to time sampling even when the total barely changes.

| Wall and startup | Startup total impulse | Startup viscous impulse | Startup peak | Hold drag | Hold Δp | Endpoint shear |
|---|---:|---:|---:|---:|---:|---:|
| Full cell, abrupt | −0.30% | −0.28% | +0.01% | −0.19% | −0.20% | +0.25% |
| Full cell, ramp | +0.04% | +9.55% | +2.87% | −0.57% | −0.59% | −0.29% |
| Planar, abrupt | −0.97% | −1.01% | +0.03% | −0.41% | −0.41% | +0.73% |
| Planar, ramp | +0.10% | +8.30% | +2.84% | −1.85% | −1.86% | −0.41% |

At the shorter step the ramped hold drag is 32.42 mN with the
full-cell method and 77.05 mN with planar traction. The spatial
disagreement persists at both timesteps.

## Pressure history on refined grids

During a ramp, the previous pressure contains a contribution from the
last acceleration. A partial two-way block now uses its configured
refresh passes after each interval that begins before the ramp finishes.
This includes the first interval at constant speed. A simultaneous resize
or timestep change shares the refresh. Full coverage needs none.

With two cells of padding, balanced startup, two subface pressure
passes and shared viscosity, the peak force discrepancy during the
ramp fell from 1.743 to 1.671 mN on a 64³ parent against a uniform 128³
reference at 1 ms. During hold it rose from 0.0444 to 0.0450 mN.
At 32³ against 64³ the peak hold difference fell from 0.0695 to
0.0496 mN. Use `--refresh-passes=0` on these fixed grids to compare
with lagged pressure. These differences measure agreement between
discretizations with the same full-cell wall method.

## What the momentum audit measures

Use `let (step, audit) = simulation.step_with_open_momentum(dt, cancelled)?;`
in place of `step` on a single fixed grid. The audit requires a pure
fluid with matching reservoirs and no capillary force or local
subcycling. It checks every accepted interval before publication.
Unsupported models return `UnsupportedOpenMomentum`. Errors and
cancellation leave the accepted state intact. The optional CPU reductions
take additional time even with CUDA pressure and transport.
For a nested grid use the [composite audit](voxel-composite-momentum.md).
It additionally measures artificial boundaries and the momentum
change when the block expands before a step.

The [audit](../../src/voxel_material/step/open_momentum.rs) sums wet
cell mass times the average of the two opposing face velocities for each
momentum component. Positive exterior impulses act on the fluid.
Positive solid loads act on the solid. Compare three results in N·s.

1. `residual_ns` equals the fluid momentum change minus the sum of
   reported convective influx, gravity, prescribed half-cell momentum
   change and exterior pressure and viscous impulses, plus the reported
   pressure and tangential viscous impulses on the solid. The pressure
   projection uses adjacent cell pressures at fixed faces and imposed
   pressures at pressure openings. The separate face-pressure estimate
   for Δp extrapolates from two connected cells at fixed faces, falling
   back to the first cell where necessary. A pressure opening has zero
   imposed viscous impulse. The diagnostic first-layer normal stress
   estimate can still be nonzero there.
2. `operator_residual_ns` subtracts the difference between applied
   pressure-gradient impulse and the exterior minus reconstructed
   solid pressure impulse. It adds the normal viscous impulse on blocked
   solid faces and the shear carried by fixed velocities. This includes
   exterior shear at prescribed inlet velocities and [solid shear at a
   blocked corner](voxel-wall-regions.md#momentum-at-a-corner). These
   are measured directly from the discrete gradients and constraints.
3. `closure_ns` replaces the reported through-flow momentum with the
   [advective impulse on the staggered grid](../../src/voxel_material/transport/impulse.rs).
   Opposing interior transfers cancel. The audit sums the remaining
   exterior transfers, links to prescribed velocities and links to
   blocked interior faces. It evaluates the actual stage velocities and
   frozen mass fluxes with final weights 1 for donor, ½ and ½ for
   limited transport, and ⅙, ⅙ and ⅔ for centered transport.

At 128³ and a 1 ms step, the full-cell ramp gives 195.648 µN·s of
reported solid impulse during hold. The surface residual is −3.772 µN·s.
The pressure correction is +4.095 µN·s, the blocked normal reaction is
+6.268 µN·s and the staggered impulse across blocked links is
−1.599 µN·s. The corresponding planar surface residual is −1.332 µN·s
for 471.043 µN·s of reported impulse. A small final closure verifies
discrete bookkeeping. The surface discrepancy remains relevant when
using reconstructed loads for design.

## Straight channels

A pressure reservoir and an artificial section through a developed
channel represent different end conditions. The reservoir uses the
symmetric viscous strain with zero prescribed viscous traction. For a
sheared axial profile that condition can drive transverse motion near
the ends. Use `simulation.enable_developed_pressure_ends()?` before
stepping only where the axial profile is expected to continue through
both openings. It requires a regular grid with no solids, one opposing
pair of pressure planes, no other openings and a single pure fluid in
the cells and reservoirs. Read the selected axis from
`simulation.state().developed_pressure_axis()`. The channel calculations
use CPU viscosity and either CPU or CUDA pressure multigrid.

The [developed formulation](../../src/voxel_material/viscosity/developed.rs)
uses the nonnegative form μ (|∇u|² + (div u)²). With constant μ,
differentiating and integrating by parts gives the same interior
operator μ (Δu + ∇ div u) as symmetric strain. The natural end condition
is μ (∂ₙu + n div u) = 0, giving zero axial derivative in divergence-free
flow. For normal gradients `sᵢ = ∂ᵢuᵢ` the three pairwise squares
`(sᵢ + sⱼ)²` sum to `Σsᵢ² + (Σsᵢ)²`. Off-diagonal derivatives use
separate rows. End-plane normal velocities have half weight in the
transverse derivative rows. The no-slip panel terms are unchanged.
A fixed side wall can carry μ (∂ₙuₙ + div u) as its normal reaction.
The separate strain estimate always reports 2μ∂ₙuₙ.

The [channel checks](../../tests/voxel_channel_contract.rs) start
from rest between two stationary plates. Length is 4 m, gap H and
periodic width are each 1 m, ρ = 2 kg/m³ and μ = 0.2 Pa·s. A 2 Pa
pressure drop gives acceleration G = 0.25 m/s². The control uses
periodic ends and the equivalent body force. With ν = μ/ρ, the solution
of `uₜ = G + ν uᵧᵧ` follows by subtracting the decaying odd sine modes
of the steady parabola. With `z = y/H` and `k = mπ` for positive odd m,

```text
u = G H² / ν [z (1 − z)/2 − 4 Σ sin(k z) exp(−ν k² t / H²) / k³]
```

Integrating across the gap gives mean speed. Differentiating at a plate
gives shear, whose time integral gives the wall impulse per area. The
table uses 0.3125 s for profile, speed and impulse and the start of the
last interval for the explicit shear. Profile error uses the relative
L2 norm across all axial face samples. Δp is inferred independently
from cell pressures. Both modes impose exactly 2 Pa between the two
boundary planes.

| Ends | Gap cells | Steps | Profile error | Mean speed error | Shear error | Wall impulse error | Inferred Δp (Pa) |
|---|---:|---:|---:|---:|---:|---:|---:|
| Developed | 4 | 16 | 9.05% | +11.37% | −15.58% | −31.38% | 2.00000 |
| Developed | 8 | 32 | 3.31% | +3.67% | −2.97% | −10.13% | 2.00000 |
| Developed | 16 | 128 | 0.86% | +0.95% | −0.70% | −2.61% | 2.00000 |
| Reservoir | 16 | 128 | 3.80% | +1.85% | −3.61% | −5.10% | 2.02392 |

The developed run matched the body-force control. Rotated and reversed
tests compared individual velocity samples and both wall forces. For
the reservoir runs, inferred Δp went from 2.00712 to 2.02847 to
2.02392 Pa over the three grids. Its difference from the developed
solution combines the end condition and discretization. These tests
change spatial and temporal resolution together.

A separate free-slip plug, ramped to 0.25 m/s in 0.125 s from either
end, reproduced the expected signed pressure impulse of ±2 N·s.
The measured volume deficit halved from 9.765625 × 10⁻⁴ to
4.8828125 × 10⁻⁴ m³ as the number of acceleration steps doubled from
16 to 32. The [opening tests](../../tests/voxel_open_momentum_contract.rs)
also cover buoyancy, inlet edges, viscous work and retry isolation.

## Reproduce the comparisons

From the repository root, run the following in Bash. The short version
runs six cases on CPU. For the full study use `device=cuda-mg`,
`edges=(32 64 96 128)` and `counts=(12 24)`, and build with
`--features cuda,parallel` in place of `--no-default-features`.
The HTML opens offline and the CSV gives SI values for each interval
group. Exports require fresh paths.

```bash
cargo build --locked --release --no-default-features --example voxel_wall_refinement
mkdir -p .generated
out=$(mktemp -d .generated/startup.XXXXXXXX)
device=cpu-mg
edges=(32)
counts=(12)
cases=()
for n in "${edges[@]}"; do
    for steps in "${counts[@]}"; do
        for tag in a r m pa pr pm; do
            options=()
            if [[ $tag == p* ]]; then options+=(--planar-traction); fi
            if [[ $tag != *a ]]; then options+=(--ramp-s=0.006); fi
            if [[ $tag == *m ]]; then options+=(--integrated-inlet); fi
            name="$out/$tag$n-$steps"
            target/release/examples/voxel_wall_refinement "$device" "$n" uniform \
                --inlet=0.1 --steps="$steps" --end-time=0.012 "${options[@]}" \
                --wall-units-csv="$name.csv" --history-csv="$name.history.csv" \
                --budget-csv="$name.budget.csv"
            cases+=("$n=$name.csv")
        done
    done
done
python3 tools/bracket_startup.py --split-s=.006 "${cases[@]}" --csv > "$out/windows.csv"
python3 tools/bracket_startup.py --split-s=.006 "${cases[@]}" --html "$out/index.html"
echo "$out/index.html"
```

In the report choose **Both ramps** or **Mean − start** to isolate
the transport change. The sampling deficit compares the specified
profile with the transport rule. The measured deficit uses the actual
volume, including numerical roundoff. The two quantities differ from
the volume balance between openings.

The tool requires a matched history, budget and wall snapshot for each
case, with the split at an accepted sample after or at ramp completion.
It checks the inlet law, accepted clock, load and impulse arithmetic,
including sign conventions. For timestep comparisons each shorter
interval pair must bisect its coarser counterpart. Use `--schedule` to
replay a common accepted clock if stability limits shorten steps.

The channel checks also run independently of the bracket.

```bash
cargo test --locked --release --features cuda,parallel \
    --test voxel_channel_contract --test voxel_open_momentum_contract \
    --test voxel_open_refinement_contract -- --include-ignored
python3 -B -m unittest discover -s tools -p 'test_*bracket*.py'
```

For CPU use `--no-default-features` and omit `-- --include-ignored`.
The existing [recording profiles](../api/recording.md) cannot replay
the ramp or the developed pressure ends. Those modes remain available
through the solver API, with the ramp also exposed in the bracket example.
