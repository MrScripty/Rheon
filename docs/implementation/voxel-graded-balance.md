# Where does the momentum go behind a step?

**Rheon conserves X momentum in the lower wake, yet too little of it
reaches the floor from above.** Half a step height above the floor,
between four and six step heights downstream, the computed transfer
by advection and modeled turbulence was 13.10 mPa. The measured
profiles suggest 36.88 mPa. Most of the gap is in the transport by
the mean flow. The measurements themselves give different estimates
of the vertical velocity, especially close to the floor.

This study extends the [local shear comparison](voxel-graded-shear.md)
to complete control volumes in the experimental [graded CPU solver](voxel-layered.md).
It checks how the simulated fluid gains and loses momentum. The
available measurements cover only part of that balance. Agreement
with conservation alone cannot qualify turbulent loads on CAD parts.

## Compare two sections of the wake

Use the [parallel-wall experiment](voxel-backstep-reference.md)
at Reynolds number 36,000, scaled to step height H = 1 m, reference
speed 1 m/s and density 1 kg/m³. The computational inlet lies 4 H
upstream. Take the full periodic span of 1 H and measure heights
from the downstream floor. The two regions share a section at
x/H = 6, close to the measured return to forward flow at 6.26 ± 0.10.

The following figures use `limited/both_b20_a64` in the report.
It has four X cells per H, 20 layers below the lip and 64 above,
four cells across the span, the [steeper inlet at both walls](voxel-inlet-gaps.md),
limited momentum transport, donor transport of k and ω, and an
outlet at x/H = 14. Each table uses the last 40 s of the 120 s run.

### Signed contributions below y/H = 0.5

Sum the impulses over **every** accepted interval. Divide by the
horizontal area and elapsed time to obtain mPa after scaling by
1,000. Positive terms add X momentum to the fluid. The last row
comes from the change in the velocity field over the window.

| Contribution in mPa | x/H = 4 to 6 | x/H = 6 to 10 |
|---|---:|---:|
| Modified pressure at the ends | −13.581 | −3.566 |
| Advection through the ends | −0.094 | −11.794 |
| Normal stress at the ends | +0.100 | −0.095 |
| Advection through the top | +5.526 | +9.895 |
| Modeled shear at the top | +7.572 | +5.824 |
| Molecular shear at the top | +0.023 | +0.018 |
| Floor on fluid | +0.460 | −0.250 |
| Change in stored momentum per area and time | +0.005 | +0.032 |

The pressure rise accounts for most of the loss from 4 to 6 H.
Farther downstream, most of the loss occurs through the unequal
advective fluxes at the two ends. Mean storage is small in both.
Using linear interpolation in place of the transported speed in
the top flux calculation on the same states raises the two values
by only 0.062 and 0.029 mPa.

Wall taps give an estimate of the pressure contribution if the
pressure difference persists throughout the height y. At ends a
and b this estimate is `[p_floor(a) − p_floor(b)] y / (b − a)`.
From 4 to 6 H the solver's saved floor pressures give −13.737 mPa
and the experimental taps give −19.413 mPa. From 6 to 10 H they
give −3.450 and −2.356 mPa. The first row of the table integrates
the actual modified pressure through the fluid. A wall estimate
cannot replace that integral. Integrating −Cf/2 at this scaling
gives +0.327 and −0.395 mPa for the measured force of the floor
on the fluid.

### How much reaches each height?

The [reference reader](../../tools/backstep_wake.py) checks the
SHA-256 digest of the [original parallel-wall profiles](https://tmbwg.github.io/turbmodels/Bradshaw/d4/bakstp1.dat)
in the [Turbulence Modeling Resource archive](https://tmbwg.github.io/turbmodels/bradshaw.html).
It reads 88 measurements from stations 10 through 17 at x/H = 4,
5, 5.5, 6, 6.5, 7, 8 and 10. The profiles at 4, 6 and 10 must agree
exactly with the overlapping [benchmark data](https://tmbwg.github.io/turbmodels/backstep_val.html).
Within the covered range of 0.1 to 1 H, interpolate U, V and u′v′
linearly in height. At each station form −ρUV and −ρu′v′, then
integrate those quantities with the trapezoidal rule in X and
divide by the region length. The solver uses the sum of applied
top advection and modeled shear. Both comparisons exclude molecular
stress. The applied transport also includes any resolved variation
and discretization effects.

| y/H | Rheon 4–6 H | Inferred 4–6 H | Rheon 6–10 H | Inferred 6–10 H |
|---:|---:|---:|---:|---:|
| 0.140832 | 1.70 | 6.92 | 3.26 | 14.35 |
| 0.5 | 13.10 | 36.88 | 15.72 | 35.78 |
| 1 | 47.86 | 65.78 | 32.10 | 47.92 |

All entries are in mPa. At half height in the upstream region the
inferred mean-flow and turbulent contributions are 27.676 and
9.204 mPa. The corresponding differences from the solver are 22.15
and 1.63 mPa. The downstream differences are 19.37 and 0.69 mPa.

At the shared section and half height, the one-second snapshots give
U = 0.22285 m/s and V = −0.04176 m/s against 0.369 and −0.097 m/s
measured. Split the local difference in −ρUV symmetrically by
multiplying each velocity difference (measured minus simulated)
by the negative mean of the other two values and by density.
U contributes 10.14 mPa and V contributes 16.35 mPa, or 61.7% of
the local difference. This identity describes the two profile
errors. It cannot establish which caused the other.

### How well do the observed velocities satisfy continuity?

For a two-dimensional incompressible mean flow with an impermeable
floor, the mean V through the top equals the integral of
`[U(a,h) − U(b,h)] / (b − a)` from h = 0 to y. Use each measured
height in this integral. To estimate the contribution below 0.1 H,
either connect the first speed linearly to zero at the wall or
hold it constant across the gap. The last column avoids the gap
entirely. It gives the measured change in mean V between 0.1 and
0.5 H minus the integral over that same slab. Positive V points up.

| x/H | Rheon V | Measured V | Linear gap | Constant gap | Slab difference |
|---|---:|---:|---:|---:|---:|
| 4 to 6 | −37.81 | −97.00 | −65.03 | −72.98 | −1.68 |
| 6 to 10 | −30.44 | −66.38 | −25.53 | −28.91 | −6.61 |

Values are in mm/s at y/H = 0.5. Upstream, downward speed in Rheon
is low even against both estimates from U. Downstream, the two
estimates from U are close to the simulation while the direct
average of V differs substantially. Sparse profiles, interpolation
and the assumptions about spanwise flow limit this check. Tuning
the turbulence model to the V values alone would ignore that
discrepancy.

## What changes with resolution and outlet distance?

The [study driver](../../tools/graded_wake_study.py) covers 29 runs
of 120 s each. Twelve repeat earlier four-plane cases with the added
diagnostics. Four move the outlet to 24 H. Five use one plane and the
same 6,480 intervals. The last eight use one plane and halve every
interval for matched comparisons of X and Y refinement. A pilot with
limited transport, eight X cells per H and 20 layers below the lip
exceeded the Courant limit of 1 after 8 s on the original schedule
(1.000402). It is excluded. All eight runs on the shorter schedule
finished without changing the limit.

The table holds the inlet, 64 upper layers and limited momentum
fixed. Transfer through y/H = 0.5 includes advection and modeled
shear in mPa. U error is RMS over 25 measured heights at x/H = 6,
normalized by the reference speed.

| X cells/H | Below lip | Outlet x/H | Steps | Planes | Return x/H | U error | Transfer 4–6 H | Transfer 6–10 H |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 4 | 8 | 14 | 12,960 | 1 | 6.252 | 0.0519 | 14.66 | 15.37 |
| 8 | 8 | 14 | 12,960 | 1 | 6.148 | 0.0502 | 15.12 | 15.20 |
| 4 | 20 | 14 | 12,960 | 1 | 6.741 | 0.0651 | 13.08 | 15.72 |
| 8 | 20 | 14 | 12,960 | 1 | 6.626 | 0.0628 | 13.58 | 15.56 |
| 4 | 20 | 14 | 6,480 | 1 | 6.739 | 0.0650 | 13.10 | 15.72 |
| 4 | 20 | 14 | 6,480 | 4 | 6.739 | 0.0650 | 13.10 | 15.72 |
| 4 | 20 | 24 | 6,480 | 4 | 6.771 | 0.0670 | 12.91 | 15.40 |

Doubling X density improves U in both matched pairs. Splitting
wide layers below the lip increases its error. Halving the time
step and extending the domain have small effects on transfer
compared with the gap to the observations. The next useful check
is to resolve how pressure, axial transport and shear evolve within
the 4–6 H region. Compare velocity changes above the unmeasured
floor gap and vary the inlet separately before changing the closure.

## Record a balance

Before the first accepted advance, call
[`LayeredSstSimulation::enable_x_balance`](../../src/voxel_material/layered/balance.rs)
with a nonempty slice of distinct `XRegion { start, end, top }`.
Use interior faces with `0 < start < end < nx` and `0 < top < ny`.
For a step, `start` must be strictly downstream of the lip. The
region extends from `start × dx` to `end × dx`, from the floor to
`y[top]`, across the full span. Repeating the same ordered selection
before stepping reuses the buffers. Invalid, changed or late
selections return `InvalidSettings`. Trial and accepted data count
against the managed memory limit.

Read `x_balance(region)` after each accepted advance. It returns
`None` for unselected regions and before the first success. The
last accepted `XBalance` survives a cancelled or failed trial.
`residual_ns()` subtracts the ten signed impulses from the momentum
change. Units are N s. Each array lists the left and right ends.

- Weight the two end U control volumes by half and take all interior
  U volumes in full. This places the sections at U faces. Each end
  receives the mean flux on the two neighboring panels. Periodic Z
  contributions cancel.
- Pressure uses the previous modified pressure plus its correction,
  positive at the left and negative at the right. Normal stress
  2ρ(ν + νt)∂U/∂x uses the old velocity and opposite signs.
  Advection carries the actual transported speed into the left end
  and out of the right, including both stages for limited transport.
- Upward flow carries X momentum out of the top. The molecular and
  modeled contributions use the [applied shear](voxel-graded-shear.md)
  from U after implicit vertical diffusion, before projection, and
  the old X derivative of V. The floor contributes the opposite of
  the reaction on the wall.
- `top_centered_ns` gives an alternative interpolated flux for
  comparison. `top_volume_m3` gives the upward volume in m³. Both
  stay outside the momentum sum.

The [step example](../../examples/voxel_graded_backstep/balance.rs)
accepts `--balance` after the optional `--limited-scalars-x` and
before `--clock PATH`. It writes `balance.csv` for every accepted
interval, both regions and each layer boundary from the first
interior face through the lip. Omitting the flag preserves the
previous output. A failed run can leave partial files. Use a fresh
output directory for another attempt.

### Independent checks

The [public balance tests](../../tests/voxel_layered_balance.rs)
include a steady laminar channel 1.25 m high with a 0.021 Pa/m
pressure drop per metre. For a 1.6 × 0.55 m area over 4 ms the
floor impulse is −4.62 × 10⁻⁵ N s. The top impulse changes from
+2.772 × 10⁻⁵ to −2.772 × 10⁻⁵ N s as its height rises from 0.25 to
1 m. Transient tests check individual terms, the second limited
stage, eddy viscosity, memory limits and preservation after failure.

The [balance reader](../../tools/graded_balance.py) checks the step
clock, consecutive inventories, shared ends and closure. A separate
[continuity check](../../tools/graded_balance_flux.py) integrates
each saved U profile at seconds 1 through 119 and compares it with
the upward flow in the **next** accepted interval. The saved
profile weights of ¼, ½ and ¼ match the half-weighted U volumes.
The check allows for the previous field's maximum divergence and
roundoff.

Across the 29 runs all 239,760 steps completed without retries.
The largest absolute residual among 6,168,960 regional balances
was 3.42 × 10⁻¹⁶ N s or less. The largest difference in 86,632
continuity checks was below 4.17 × 10⁻¹⁷ m/s. Peak momentum and
scalar Courant numbers were 0.825 and 0.838.

## When one periodic plane is sufficient

For flow invariant in Z, set `nz = 1` and `dz` to the full span in
the graded solver. Only the constant Z pressure mode remains. All
three velocities and their X and Y derivatives remain active.
Periodic connections back to the same cell impose no extra transport
or diffusion constraint. The [span tests](../../tests/voxel_layered_span.rs)
include a straight channel, a step, a reversing pressure opening,
nonzero W and a span change by a factor of 262,144.

For the four controls at four X cells per H, donor and limited
momentum with 8 or 20 lower layers and 64 above, replacing four
planes with one changed the saved U and V samples by at most
4.0 × 10⁻¹⁵ m/s, wall pressure by at most 1.55 × 10⁻¹⁴ Pa and
wall shear by at most 8.1 × 10⁻¹⁸ Pa over 120 s. This agreement
applies to these symmetric cases. The reduction can change stability
restrictions and limiter behavior. It excludes spanwise disturbances,
instabilities and objects that vary across the span.

On a 72 × 72 mesh with limited momentum, the steeper inlet and
balance output, 64 steps covering 2 s took a median of 2.38 s for
one plane and 10.33 s for four planes. The ratio was **4.34×**.
Median peak process memory was 7,020 and 15,948 KiB respectively.
These are three short runs per setting using the same release binary
pinned to one logical CPU on an Intel Core Ultra 9 275HX under
concurrent load. The timing applies only to this reduction.

## Reproduce

Run from the Rheon repository root with Python 3.10 or newer.
Only the fetch commands need network access for the measurements.
For an existing pinned directory containing all four files, use
that path in place of `"$work/ref"` and skip the fetches.
Allow about 3 GiB for the histories. Adjust `--jobs` to set the
number of concurrent cases.

```sh
set -eu
work=$(mktemp -d)
python3 -BS tools/backstep_reference.py --fetch "$work/ref"
python3 -BS tools/backstep_wake.py "$work/ref" --fetch
cargo build --locked --release --no-default-features --example voxel_graded_backstep
bin=target/release/examples/voxel_graded_backstep
python3 -BS tools/graded_wake_study.py "$work/ref" "$work/study" --run "$bin" --jobs 4
python3 -BS tools/graded_wake_study.py "$work/ref" "$work/study" --compare "$work/report" --jobs 4
```

Open `$work/report/index.html` offline. `windows.csv` gives scores
for three consecutive 40 s intervals, `regions.csv` gives the 2,184
regional comparisons and `replication.csv` compares the four matched
histories. The [comparison tool](../../tools/graded_wake_compare.py)
also accepts an individual case. The window in seconds must divide
the duration. Flux checks require at least two seconds.

```sh
case_dir="$work/study/runs/limited/both_b20_a64"
python3 -BS tools/graded_balance.py "$case_dir" --window 40 > "$work/impulses.csv"
python3 -BS tools/graded_balance_flux.py "$case_dir"
python3 -BS tools/graded_wake_compare.py "$work/ref" "$case_dir" --window 40 > "$work/comparison.csv"
cargo test --locked --release --no-default-features --test voxel_layered_balance --test voxel_layered_span --example voxel_graded_backstep
python3 -BS -m unittest discover -s tools -p 'test_graded*.py'
python3 -BS -m unittest discover -s tools -p 'test_backstep*.py'
```
