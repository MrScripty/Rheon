# Local wall-normal resolution on a finite plate

Resolving a thin viscous layer reduced both the startup and hold shear
errors at fixed grid spacing. **The distance to the first coarse layer
also matters.** In an impulsive start, doubling the refined depth from
three cells to six cut the worst final shear error from 1.316% to
0.0079% at the finest timestep.

This isolated plate study uses a prescribed pressure gradient and
test-only integration schedules. Its bracket experiment measures
geometric coverage only. The subsequent [coupled 3D study](voxel-wall-strip-coupling.md)
uses the same layer geometry with a different time integrator. It
includes actual pressure projection and interval loads on the bracket.
The default solver, recordings and desktop controls are unchanged.

## Reproduce the measurements

From the repository root, run the following Bash commands. The test
filter includes the geometry checks. The report generator needs a
complete serial run, both output streams and a fresh destination.

```bash
set -e
out=$(mktemp -d)
cargo test --locked --release --no-default-features --lib strip:: \
    -- --include-ignored --test-threads=1 --nocapture > "$out/tests.log" 2>&1
python3 -B tools/wall_strip_study.py "$out/tests.log" "$out/report"
python3 -B -m unittest discover -s tools -p 'test_wall_strip*.py'
```

With a supported NVIDIA device and toolchain, repeat with
`--features cuda,parallel` in place of `--no-default-features`. CUDA
assembles the original bulk strains. The strip and wall patches run
on the host in both cases.

Open the printed HTML file. Choose the case and quantity, then
select any measurement to hold its other inputs fixed. Each chart has
its own error scale. The three-parent study supplies 1,278 measured
windows. The CSVs use SI units and signed fractional errors.

| Output | What to inspect |
|---|---|
| `index.html`, `summary.md` | Shear, time and alignment comparisons for the three-parent study |
| `plate.csv`, `analytic.csv` | Measured values, analytical references and paired timestep changes |
| `work.csv` | Pressure work, dissipation, damping, explicit correction and kinetic energy change per window |
| `depth.csv`, `depth.md` | Independent calculation varying the number of refined parents |
| `startup.csv` | Six-parent Rust results with two different initial clocks |
| `coverage.csv` | Bracket columns and conflicts by tangential velocity component |

[The exporter](../../tools/wall_strip_study.py) pairs work records
with their actual shear windows, checks the energy balance and compares
the three- and six-parent controls with a second solver. For a subset of
the plate rows use `python3 -B tools/wall_strip.py plate.csv`.

## What gets refined

The [finite plate](../../src/voxel_material/viscosity/cut/reconstruction/alignment.rs)
occupies the middle half of a 1 m wide box in X and Z. Its top is at
Y = 0.5 m. The grid is 16 × N × 16, periodic in X and Z. Normal spacing
is h = 1/N m. Translating the grid changes the fluid fraction f of the
first wet layer. Its thickness is fh. The distance to the symmetry
plane is H = (N/2 − 1 + f)h.

Each column belongs to one **tangential MAC velocity**. It owns
half the patch area on each side of the face. The [geometry checks](../../src/voxel_material/viscosity/cut/planar/strip.rs)
require a pure phase, matching planar footprints, a one-cell lateral
margin and clear fluid through the first unpartitioned neighbour.
They check the actual apertures, volumes, visibility and moving mass.
A grid-aligned opposing wall can invalidate even a full-volume cell.
Unsupported patches retain the prior traction. Where only one side
of a patch participates, half the original row weight remains.

For subdivision m, use max(1, round(fm)) equal layers in the first
parent and m in each further refined parent. Divide its measured dual
mass among them. Store the mass-weighted mean on the parent and retain
only zero-mean deviations for the next step. A change to the parent
mean shifts its whole profile. Momentum can be summed from either
representation. Kinetic energy must include the deviations.

The [column solver](../../src/voxel_material/viscosity/cut/strip.rs)
replaces the normal shear links through the first unsplit neighbour.
Both sides of the final link take the same impulse with opposite signs.
The first centre is half a layer from the no-slip wall. For layer
velocity u, centre spacing d and interpolated transverse derivative c,
each link has the following strain, stress and loss per unit area.

```text
g = (u_right − u_left) / d + c
τ = μ g
D = Δt μ d g²
```

The [3D update](../../src/voxel_material/viscosity/cut/strip/scatter.rs)
removes both derivatives of the original mixed strain and their
transpose forces. It interpolates the tangential derivative of
normal velocity from the original interfaces, with zero at the
stationary wall. The transpose of this interpolation returns the
conjugate impulse to the normal velocities. This part remains explicit.
The tangential velocities solve a tridiagonal system at the midpoint
of the step, with the other explicit forces and prescribed pressure
increment on its right-hand side. The symmetry tests use c = 0.
A separate nonuniform test exercises all velocity components without
resetting the profile between its two updates.

In the isolated column, write v = u_old + θ Δu. For implicit midpoint
θ = 1/2. Backward Euler uses θ = 1. The reported balance is

```text
K_new − K_old + Σ D + (θ − 1/2) Σ mass (Δu)²
    = pressure work at v + Σ J_explicit (v − u_sample)
```

The last term accounts for explicit impulses evaluated at a different
velocity. The third term on the left is numerical damping. Both are
reported separately from viscous loss. The largest absolute per-update
residuals in the sweep were 3.68 × 10⁻¹⁶ Pa·s in momentum and
2.10 × 10⁻¹⁶ J/m² in energy, rounded up. A small residual alone gives
no bound on physical error.

## Ramp and hold

Use the [same cubic ramp](voxel-bracket-alignment.md#isolated-wall-layer)
to 0.1 m/s over 6 ms followed by 6 ms at constant outer speed.
Density is 1 kg/m³ and viscosity 0.001 Pa·s. An imposed pressure drop
per metre of ρ U′(t) supplies the exact speed increment over the
step. The strip uses the midpoint solve. The original planar operator
samples the interval-mean free-stream increment before its explicit
update. The analytical time means are 31.58804 and 24.67179 mPa.

These are the largest absolute errors in percent over f = 1/64, 0.16,
0.5, 0.84, 0.88 and 1 at a step of 1 ms. The three entries for each
window compare original planar traction, the replacement with one
layer per parent and the replacement with 32 subdivisions.

| N | Ramp planar | Ramp ×1 | Ramp ×32 | Hold planar | Hold ×1 | Hold ×32 |
|---:|---:|---:|---:|---:|---:|---:|
| 64 | 75.52 | 80.04 | 0.962 | 40.33 | 51.97 | 0.807 |
| 96 | 64.00 | 70.61 | 0.610 | 17.24 | 31.90 | 0.576 |
| 128 | 53.27 | 61.78 | 0.489 | 33.92 | 25.29 | 0.497 |

Changing the stencil and time integration without subdivision can
increase error. Improvement can also reverse between intermediate
resolutions. At N = 96, f = 0.16 and 96 steps, the signed hold error
rises from +3.05% at ×4 to +5.64% at ×8 before falling to +0.18% at ×32.

At N = 128 and ×32, reducing the step from 1 to 0.5, 0.25 and 0.125 ms
gives worst hold errors of 0.497%, 0.196%, 0.120% and 0.101%.
The last run spans just 0.0058 percentage points across alignments.
This grid has a normal spacing of 0.244 mm inside full refined parents.

## Impulsive start

Set the initial speed to 1 m/s, density to 2 kg/m³, viscosity to
0.02 Pa·s and apply no further forcing. A stationary no-slip wall
acts for T = 12.5 ms. For ν = μ/ρ and initial speed U, the half-space
solution u = U erf(y / (2 √(νt))) gives these controls.

```text
τ(T) = μ U / √(π ν T)
I(T) = 2 T τ(T)
∫∫ μ (∂u/∂y)² dy dt = U I(T) / √2
```

Mean shear is 2.018506 Pa, final shear 1.009253 Pa and integrated
viscous loss 0.01784124 J/m². Use N = 128, ×32, and f = 1/64,
0.16, 0.88 and 1. The [independent calculation](../../tools/wall_strip_depth.py)
solves for acceleration and retains every velocity separately. Each
row gives the worst absolute percentage error at 192 nominal steps.
The first interval uses two backward Euler half steps. Subsequent
intervals use midpoint for the strip.

| Refined parents | Mean shear | Final shear |
|---:|---:|---:|
| 3 | 0.38461 | 1.31593 |
| 4 | 0.03177 | 0.25825 |
| 6 | 0.00308 | 0.00785 |
| 8 | 0.00308 | 0.00764 |

At depth six the last refined face is 39.18–46.88 mm from the wall.
The diffusion length √(νT) is 11.18 mm. Moving that face farther
changes little at this clock. At 48 steps even eight parents leave
about 0.55% error in the final stress.

### Resolving the first interval

The kinetic energy balance can close while backward Euler accounts
for a significant part of the loss. As a second control, put time
boundaries at Δt (j/32)³ for j = 0…32 within the first nominal
interval. Split only the shortest interval in two for backward Euler
and use midpoint thereafter. Keep every later nominal interval
unchanged. This costs 31 extra solves compared with the two-half-step
start. These are six-parent Rust results, again worst absolute
percentage errors. Dissipation excludes numerical damping.

| Steps | Initial schedule | Solves | Mean shear | Final shear | Dissipation |
|---:|---|---:|---:|---:|---:|
| 48 | Two halves | 49 | 0.00431 | 0.55071 | 3.56118 |
| 48 | Cubic | 80 | 0.00167 | 0.00377 | 0.00409 |
| 96 | Two halves | 97 | 0.00333 | 0.31483 | 2.49473 |
| 96 | Cubic | 128 | 0.00266 | 0.00133 | 0.00426 |
| 192 | Two halves | 193 | 0.00308 | 0.00786 | 1.73669 |
| 192 | Cubic | 224 | 0.00291 | 0.00259 | 0.00429 |

An exploratory 16-interval quadratic schedule produced an endpoint
error over 200% for f = 1/64 at 48 steps even though its impulse
error was below 0.007%. The regression tests check the endpoint,
impulse and loss independently. The cubic schedule was selected
using these fixtures. More extreme slivers and different fluids
need separate tests before choosing a general timestep rule.

## Steady pressure gradient

Over 48 steps the solver maintains a discrete equilibrium for a
constant pressure drop G = 0.2 Pa/m with symmetry at H. Each link
carries G(H − y). Starting at the stationary wall, integrate these
discrete gradients to initialize the profile. Compare with the
continuous parabola u = G y(2H − y)/(2μ), using the same material
as the impulsive test. Wall shear GH is preserved within 10⁻¹² Pa.
At ×32 the worst depth-averaged speed errors are 0.0486%, 0.0217%
and 0.0122% at N = 64, 96 and 128. The reference is GH²/(3μ).
Pressure work balances viscous loss. This checks equilibrium
preservation with a prescribed pressure gradient. The approach
to equilibrium and the pressure projection are separate questions.

## What carries over to a bracket

The 3D plate comparisons reimpose lateral translation symmetry
before each step and retain the central column. They check full
updates, including partial patch replacement at the boundary of the
refined area. They do not evolve a wake around the plate. In the
nonuniform check, the scattered impulses and work must balance even
away from translation symmetry.

The [bracket geometry check](../../src/voxel_material/viscosity/cut/planar/strip/coverage.rs)
counts the two tangent velocities separately. Each accepted column
owns a complete footprint for one component. Exclude every candidate
that shares a velocity with another column, including their unsplit
ends. Only Z columns collided in these centred placements. The X
column uses 0.9094 m² of tangential wall as its denominator. The last
two columns count each wall twice, once for each tangential component,
for a total of 2.8396 m². Entries are retained percentages.

| Grid | X, either depth | All, depth 3 | All, depth 6 |
|---:|---:|---:|---:|
| 32³ | 54.34 | 55.23 | 52.96 |
| 64³ | 72.65 | 73.61 | 72.32 |
| 96³ | 80.85 | 81.29 | 80.40 |
| 128³ | 87.72 | 87.86 | 87.17 |

In `coverage.csv`, layers includes the first unsplit neighbour, so
the two reported counts are 4 and 7. On 128³, 530 of 41,086 candidates
overlap at depth six. Restricting to independent tangential masses
still leaves coupling through transverse strain. The
[3D follow-up](voxel-wall-strip-coupling.md) accounts for that coupling,
partial fallback, memory limits and rejected steps at depth three. The [upstream pressure discrepancy](voxel-bracket-alignment.md#matching-the-location-of-a-single-face-within-its-cell)
remains unresolved.
