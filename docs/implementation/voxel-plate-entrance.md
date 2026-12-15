# What a developing inlet changes on a flat plate

**The entrance condition can change the direction of the refinement
trend.** Starting one quarter of a metre downstream with a prescribed
laminar profile reduced the downstream friction discrepancy from 0.795%
to 0.118% RMS as both grid spacings decreased. With a uniform inlet
at the leading edge it rose from 2.688% to 8.943%. These are comparisons
with a boundary-layer solution at a specified time. They establish
neither the accuracy of a simulated leading edge nor that of turbulent
CAD loads.

## What was controlled

The [earlier study](voxel-sst-plate.md) found a discrepancy with the
turbulence contribution switched off. Here the same 3D momentum, SST
and pressure solvers advance unit-density fluid at U∞ = 1 m/s with
ν = 0.00004 m²/s, k = 0 and ω initially 100 s⁻¹. The inlet and both
pressure reservoirs supply those same turbulence values. k and its
production remained zero. The lower wall has no slip, the top and
downstream end have zero gauge pressure, and four cells of width
0.01 m span a periodic direction. The outlet is at x = 1 m. The height
is 0.08 m unless specified. Momentum transport is centered. The pressure
solve uses the separable CPU method.

All comparisons use **0.50 ≤ x ≤ 0.75 m at 3 s**, with 6, 12 or 18
axial stations in the main series. This window differs from the middle
half of the earlier study. The common step ceiling is 2.5 ms. Every
case records six half-second intervals. The inlet at x = 0 starts with
uniform flow. The other cases start with a developing layer and hold
its velocity profile at the upstream end. Axial spacing matches within
each pair even though the simulated lengths differ.

| Inlet | Grid X × Y | Friction RMS | Velocity RMS | Peak U − U∞ (mm/s) | Mean θ difference (mm) |
|---|---:|---:|---:|---:|---:|
| Uniform at 0 | 24 × 24 | 2.688% | 2.887% | +17.94 | −0.801 |
| Uniform at 0 | 48 × 48 | 6.936% | 5.476% | +33.49 | −1.462 |
| Uniform at 0 | 72 × 72 | 8.943% | 6.666% | +39.14 | −1.635 |
| Developing at 0.25 m | 18 × 24 | 0.795% | 1.164% | −0.16 | +0.087 |
| Developing at 0.25 m | 36 × 48 | 0.304% | 0.338% | −0.07 | +0.055 |
| Developing at 0.25 m | 54 × 72 | 0.118% | 0.148% | −0.03 | +0.040 |

The [initial field](../../examples/voxel_plate_entrance/blasius.rs)
uses differences of the streamfunction ψ = √(νU∞x) f(η) at voxel corners,
with η = y√(U∞/(νx)). The shared corners make the two divergence terms
cancel. A Taylor expansion advances the similarity equation. Separately,
the [reference](../../tools/plate_laminar.py) uses a normalized Runge–Kutta
solution. The inlet supplies the slab mean of U and the transverse
advective velocity V = ½√(νU∞/x) (η f′ − f) at staggered heights.

For velocity, compare cell means with full slabs through η ≤ 5.
For the endpoint friction coefficient use 4νU₀/(Δy U∞²) in the first
layer against 2 f″(0)/√Reₓ. Report 100 times the L2 norm of the
difference divided by that of the reference. Applying the wall formula
to the exact first slab alone gives 0.087%, 0.011% and 0.003% RMS at
the three resolutions. Integrate momentum thickness θ over the whole
height using (U/U∞)(1 − U/U∞), retaining negative contributions where
the flow exceeds U∞. The reference is 2 f″(0) √(νx/U∞).

## Which changes matter

Each row changes one input to the 36 × 48 developing case. The last
control changes only the initial field of the full 48 × 48 plate.

| Change | Friction RMS | Signed friction bias | Velocity RMS | Mean near-wall ∂p/∂x (mPa/m) |
|---|---:|---:|---:|---:|
| Baseline | 0.304% | +0.195% | 0.338% | 1.690 |
| Zero inlet V in advection | 3.492% | +3.374% | 2.132% | 1.487 |
| 24 Y layers | 0.553% | −0.533% | 0.621% | 2.276 |
| 72 Y layers | 0.437% | +0.377% | 0.295% | 1.343 |
| 18 X cells | 1.626% | +1.513% | 0.929% | 1.716 |
| 72 X cells | 0.283% | −0.274% | 0.141% | 1.534 |
| 0.16 m high, same spacing | 0.547% | −0.459% | 0.233% | 3.703 |
| 5 ms step ceiling | 0.317% | +0.213% | 0.322% | 1.693 |
| Inlet at 0.375 m, same spacing | 0.405% | +0.357% | 0.402% | 0.818 |
| Full plate, developing initial field | 6.514% | +6.495% | 5.371% | 2.095 |

The near-wall pressure gradient uses centered differences in the
lowest layer. At the uniform inlet the first pressure cell next to
the wall rose from 27.74 to 81.42 mPa across the three grids. Pressure
integrated up that first column rose from 1.039 to 2.028 mN/m. With
the developing inlet it ranged from −0.168 to −0.113 mN/m. These
adjacent-cell pressures are proxies for the opening pressure.
The downstream overshoot and deficit in momentum thickness track the
inlet excess.

One further check uses the outer flow at 7 ≤ η ≤ 14 on the uniform
inlet cases. The RMS excess in total pressure, p + ½ρ(U² + V² − U∞²),
is 11.42, 17.30 and 17.73 mPa on 24, 48 and 72 layers. Estimate the
incoming height of each streamline by integrating U/U∞ up to the
sample centre. Subtract the first-column pressure interpolated at
that height and the RMS differences fall to 0.11, 0.30 and 0.54 mPa.
This is consistent with acceleration from an inlet pressure excess.
The streamline estimate assumes steady planar flow and uses the
endpoint velocity with the last interval pressure.

Three independent 48-layer runs extended the comparison to 5 s.
The full plate with a uniform initial field and the one seeded with
the developing field converged toward the same result. Their friction
discrepancies were 6.637% and 6.630%, with 33.43 mm/s of excess speed
in both cases. At the downstream inlet the discrepancy was 0.306%
with velocity error of 0.339%. The initial transient alone does not
explain the difference.

Refining only Y improved velocity throughout but the friction bias
changed sign. Increasing height also changed the pressure gradient.
The developing inlet supplies part of the reference solution, and the
outer boundary and outlet still differ from the ideal infinite domain.
These results test downstream evolution. They are insufficient to infer
a general spatial order of accuracy.

## Two ways to count momentum

The [independent integral](../../examples/voxel_plate_entrance/momentum.rs)
uses the measured change in X momentum including both end half-cells,
reported incoming minus outgoing advective momentum, first-column
pressure, the solver's pre-diffusion normal stress impulse and the
reported wall impulse. The endpoint friction above samples a different
time from this integrated wall force.

On the final half second of the 48 × 48 uniform case the difference
between momentum change and summed impulses is **9.85% of the wall
impulse**. The wall report includes a half-cell at the inlet whose
speed is held fixed. Its reaction accounts for the entire difference
here. On the developing 36 × 48 case the gap is **3.98%**. The fixed
sample accounts for 2.12 points and the staggered advective flux for
1.86 points. Across the three developing grids the total gap falls
from 7.48% through 3.98% to 2.81%.

In this forward flow the staggered flux minus the opening flux can be
reconstructed by summing ½ρ Δt Δx Δz V₀ⱼ (U₀ⱼ − U₀,ⱼ₋₁) on interior
Y faces in the first column and across the span. The estimate uses
the original velocities before the small flux correction. Its largest
difference from the solver's transfer was 6.42 × 10⁻¹⁴ of the wall
impulse. Using the actual staggered transfer and removing the fixed
reaction closed all 90 interval balances to within 5.91 × 10⁻¹³ of
the wall impulse. This verifies the discrete accounting. Surface loads
and inlet reactions still need separate interpretation.

## Using the profile

[OpenSstSimulation](../../src/voxel_material/step/open_sst.rs)
accepts one profiled velocity inlet on a fresh simulation without a
ramp. Call `initialize_profiled_inlet(axis, high, velocity, tangent)`.
The first callback supplies a compatible staggered initial field. The
second supplies the incoming tangential velocity on each staggered
edge of the opening. Both use signed world components in m/s. The
normal profile must point inward or vanish locally with some positive
inflow. The solver copies periodic seams and rejects a nonzero component
through a wall. Tangential viscous traction at the opening remains zero.
A failed setup preserves the previous field. Immutable plane arrays are
shared between accepted and trial states and charged once.

Use `step_with_open_momentum` to include the pressure, transport and
viscous balances. The normal stresses include modeled viscosity.
The [integration tests](../../tests/voxel_inlet_profile.rs) cover six
orientations, three transport schemes, nonzero turbulent viscosity,
failure and retry, and CPU and CUDA multigrid. Profiles are also
available on [fixed full-cell walls](voxel-backward-step.md) through
the open SST API. Desktop, replay and default CAD settings are unchanged.

## Reproducing the comparison

From the repository root, run the [example](../../examples/voxel_plate_entrance/main.rs)
and [analysis](../../tools/plate_entrance.py) with Rust and Python 3.10 or later.

```sh
cargo build --release --locked --no-default-features --example voxel_plate_entrance
bin=target/release/examples/voxel_plate_entrance
work=$(mktemp -d)
"$bin" 48 48 .08 0 .0025 6 plug > "$work/plug48.csv"
"$bin" 48 48 .08 0 .0025 6 similarity > "$work/seed48.csv"
"$bin" 36 48 .08 .25 .0025 6 similarity > "$work/shift48.csv"
"$bin" 36 48 .08 .25 .0025 6 normal > "$work/tangentOff.csv"
python3 -B -S tools/plate_entrance.py "$work/summary.csv" "$work"/*.csv --samples 6
```

The arguments are X and Y counts, height, X origin, step ceiling,
half-second output count and startup choice. For the extended runs
replace 6 by 10 in the first three commands and use `--samples 10`
with those three files. Use a fresh output directory
so that only raw cases are included in the input glob.
