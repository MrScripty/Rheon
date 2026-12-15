# Coupling wall-normal layers to 3D flow

The experimental single-grid solver can resolve more of a viscous layer
without subdividing the pressure grid. It partitions existing fluid
mass near flat walls. Both tangential velocities, the associated normal
velocities and the patch loads participate in the same update. The
[earlier plate experiment](voxel-wall-strip.md) isolated one tangential
column with a prescribed pressure gradient.

Use these results for numerical comparisons. This laminar model has no
turbulence closure. It cannot establish engineering load accuracy.

## Run the bracket

From the repository root use a fresh output directory. This run uses
a 6 ms smooth inlet ramp followed by a 6 ms hold. Pressure and shear
in the history are interval forces. The wall units file samples the
accepted state at the end.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
out=$(mktemp -d)
target/release/examples/voxel_wall_refinement cpu-mg 32 uniform \
    --inlet=.1 --ramp-s=.006 --integrated-inlet --wall-strips=32 \
    --steps=12 --end-time=.012 --history-csv="$out/history.csv" \
    --budget-csv="$out/budget.csv" --patch-loads-csv="$out/patches.csv" \
    --viscous-csv="$out/viscous.csv" --wall-units-csv="$out/units.csv" \
    > "$out/solver.log"
python3 -B tools/bracket_strips.py "$out"
```

For CUDA, build with `--features cuda,parallel` and select `cuda-mg`.
Bulk strain assembly can run on the GPU. Wall selection, the implicit
solve and the transverse scatter run on the host. The [checker](../../tools/bracket_strips.py)
expects the five named files for the supplied bracket and an interval-mean
inlet. It checks geometry, step times, patch forces, opening impulses,
energy and wall units. Its two windows give time-weighted X forces
in N and the reaction inferred separately from fluid momentum. Each
strip export carries the subdivision count. The earlier full-cell and
planar file formats are unchanged.

## Configure a simulation

Call `simulation.enable_wall_strips(32)?` before the first step. Choose
2 through 32 subdivisions per full parent. This enables planar fallback.
On the command line choose one of `--planar-traction`, `--wall-strips=N`
and `--edge-strips=N`. The [edge experiment](voxel-wall-regions.md)
removes one extra lateral margin and keeps the same layer solver.
Omitting all three preserves the default full-cell stencil.
Both strip variants also accept a
[fixed depth in metres](voxel-wall-depth.md) within the same footprint.

The solver requires one stationary cut mesh and a single pure liquid
or gas with positive viscosity. Every reservoir must have that phase.
It rejects thermal or miscible transport, nested grids, adaptive step
doubling and configurations with no eligible columns. Recording cannot
preserve this history. The desktop continues to use the existing method.

Inspect `wall_strip_columns()` and `wall_strip_conflicts()` on the
simulation. The state exposes `uses_wall_strips()` and
`wall_strip_subdivisions()`. On each `CutWallUnits`, `strip_fraction`
gives each component's area share, either 0, ½ or 1. The normal component
is always zero. The stencil describes the fallback. For y+ we report
the greatest contributing normal distance, including the fallback
when any tangential component still uses it. An instantaneous endpoint
stress can differ substantially from the stress that produced the
interval momentum change. Use `step_with_open_wall_loads` for the latter.

## Column selection and memory

The [selector](../../src/voxel_material/viscosity/cut/planar/strip.rs)
checks both tangents for either sign of each coordinate normal. The two
cells adjoining a tangential face must present coplanar footprints,
matching wet fractions, visible unobstructed samples, consistent open
areas and, with the original method, a lateral margin. A cut parent of depth fh has
max(1, round(fS)) layers for subdivision S. Two more full parents
have S layers each. The fourth parent participates as a single outer
volume. A column must own all four primary tangential velocities.
All candidates in a primary conflict are removed, including any that
would use another primary velocity for a transverse difference. Several
columns can still share the same normal velocity.

Each surviving face supplies half the area of each adjacent wall
footprint. Triangular patches use their actual areas and centroids.
Uncovered fractions keep the original planar or full-cell strain,
including its transpose and torque. Non-axis-aligned walls use the
full-cell method. Coverage measures tangential area, counting each
wall twice. The [earlier geometry counts](voxel-wall-strip.md#what-carries-over-to-a-bracket)
checked only conflicts between primary velocities.

Under the three-parent rule both the accepted and trial states reserve 3S velocity
deviations. Their combined payload is 48S bytes per column, plus the
contact table, layout, interval loads and reusable solve workspace.
Setup charges simultaneous buffers against the host limit. The mean
of each parent's profile is its ordinary MAC velocity. Pressure,
advection and other coarse updates shift that mean. They do not
transport fine-scale variation between columns. Every trial starts
with the accepted deviations and publishes them with the grid only
after the final cancellation check.

## Viscosity and work

First advance the remaining explicit strains. Remove each replaced
mixed strain exactly once from the bulk operator, including both
transverse forces and its dissipation. The full bulk bound still
bounds the retained positive strain rows. Advance the [wall system](../../src/voxel_material/viscosity/cut/strip/solver/advance.rs)
next. This sequential splitting limits the time accuracy of the
combined step even with high-order integration inside a column.

At a fine interface of centre spacing d, let g be the outward
wall-normal difference of tangential speed divided by d plus the
signed transverse derivative of normal speed. Linearly interpolate
that derivative from the coarse crossings and impose zero at the
stationary wall. A row dissipates μAdg² watts for footprint area A.
The fine tangential gradients act implicitly. Normal velocities stay
fixed during each solve. Scatter their conjugate impulses using the
transpose of the interpolation and the signed MAC difference.
Accumulate all contributions to a shared normal face before applying
its velocity change.

For the two stages v and w, the [Radau IIA solve](../../src/voxel_material/viscosity/cut/strip/radau.rs)
uses the following coefficients.

```text
A = [5/12  −1/12]    b = [3/4  1/4]
    [ 3/4    1/4]
```

The final velocity is w. Form x = v + i√2 (v − w)/4 and solve
`((2+i√2) M + Δt K)x = (2+i√2) M u + Δt F` for old speed u,
mass M, tangential stiffness K and frozen forcing F. This replaces
the two coupled real stage equations with one complex tridiagonal
solve per column. Physical velocities, areas and reaction forces
remain real. A [dense real-valued reference](../../src/voxel_material/viscosity/cut/strip/radau/tests.rs)
checks the stages' effects independently. No speedup over other
integrators is assumed.

The impulse uses the weighted mean of the two stresses. Dissipation
uses the weighted mean of their squared strains. The stage energy
identity gives nonnegative numerical damping of
Σ m(3v − w − 2u)²/8 for fine masses m. The integrated balance is

```text
K_after − K_before = prescribed_work − Δt × dissipation
                    − implicit_damping + explicit_correction
```

Both kinetic energies include the deviations from the parent means.
The correction includes the explicit update energy and Σ J²/(2m)
for transverse impulses J summed at each normal mass m. The force-work
check on the original explicit assembly has units of watts. The
combined energy residual has units of joules.

### Stability of the shared normal update

For an interface between parents j and j+1, summing d times its
interpolation weight gives half the sum of the parent depths.
Convexity of the square bounds the interpolated slope squared by the
same interpolation of squared slopes. Applying (a − b)² ≤ 2(a² + b²)
to each coarse difference gives a rate contribution at each incident
normal face of mass mₙ,

```text
μ (mⱼ + mⱼ₊₁) / (ρ hₜ² mₙ)
```

where hₜ is the tangential spacing. Sum over all incident crossings
and take the maximum across faces. The larger of this rate and the
remaining explicit bound must satisfy Δt × rate ≤ 1. The squared
norm of the transpose scatter has the same bound. Consequently the
transverse correction is at most half of the column loss, including
for the weighted two-stage force. The solver checks this inequality
and the impulse and energy identities. [Direct tests](../../src/voxel_material/viscosity/cut/strip/solver/advance/tests.rs)
sum the actual layer powers for alternating and oblique fields. The
aligned checkerboard reaches 5/6 of the bound with one layer in the
internal control. One normal face there belongs to four columns.

## Finite plate checks

Run these from the repository root. Use the same feature selection
as for the example. Include ignored tests for the fine grids.

```bash
cargo test --locked --release --no-default-features --lib transient::coupled \
    -- --include-ignored --test-threads=1 --nocapture
cargo test --locked --release --no-default-features --lib strip:: \
    -- --include-ignored --test-threads=1
cargo test --locked --release --no-default-features --test voxel_wall_strip_contract
```

The [plate fixture](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient/coupled.rs)
retains every MAC velocity and every sublayer after each step.
All sides of the finite solid participate. No lateral values are
reset. The tests isolate viscosity with a prescribed acceleration,
excluding advection and pressure projection. The central square is
0.25 m on a side. Compare its shear against the half-space solution
from the [isolated plate](voxel-wall-strip.md). For the cubic ramp,
the endpoint shear at twice the ramp duration T is

```text
τ(2T) = U √(ρ μ / (π T)) × 12(6 − 4√2)/5
```

This follows by integrating 6s(1 − s)/√(2 − s) from zero to one.
The initial speed is zero. Add the exact interval-mean increment
before viscosity and the remainder after it. For impulsive startup
initialize the upper fluid at 1 m/s and apply no further acceleration.
The same half-space reference on the finite plate includes effects
of its edges and of the switch to the coarse velocity grid.

An earlier coupled trial used two backward Euler half steps and
midpoint thereafter. At 128 normal intervals per metre, wet fraction
1/256 and a 1 ms step, ramp impulse differed by only −0.38% yet final
shear was **−0.29239 Pa** against **+0.01897 Pa**. Impulsive startup
with 48 steps gave 3.9451 Pa against 1.0093 Pa. This motivated
the change to Radau IIA and separate endpoint regression checks.

With Radau IIA the same two endpoint stresses were 0.01851 Pa
and 0.95378 Pa. These are the worst absolute percentage errors
over wet fractions 1/256, 1/64, 0.16, 0.88 and 1, using 32 subdivisions.
N is the number of normal intervals per metre. The grid has 16
intervals per metre in each tangential direction. Ramp and hold
are separate 6 ms windows with the same timestep.

| N | Step (ms) | Ramp impulse | Hold impulse | Final shear |
|---:|---:|---:|---:|---:|
| 64 | 1 | 1.395 | 0.536 | 0.684 |
| 64 | 0.5 | 0.931 | 0.286 | 0.856 |
| 128 | 1 | 1.586 | 1.945 | 2.571 |
| 128 | 0.5 | 1.023 | 2.451 | 2.966 |

For the impulsive start the duration is 12.5 ms.

| N | Steps | Shear impulse | Final shear |
|---:|---:|---:|---:|
| 64 | 48 | 3.259 | 5.087 |
| 64 | 96 | 3.221 | 5.388 |
| 128 | 48 | 4.971 | 5.496 |
| 128 | 96 | 4.907 | 5.962 |

Refinement in the normal direction brings the edge of the refined
region physically closer to the wall. The half-space errors can
increase even as the timestep falls. At N = 128, changing the step
from 1 to 0.5 ms reduces the ramp error but increases the hold error.
The [isolated depth experiment](voxel-wall-strip.md#impulsive-start)
shows why distance to the first unsplit layer needs separate control.
The largest viscous energy residual in these startup runs was
1.63 × 10⁻¹⁴ J or less. This balance alone cannot bound shear error.

### Flow varying along the wall

Use the compact, divergence-free [manufactured plate field](voxel-wall-transient.md)
with a body force integrated exactly over each step. This initial
condition samples velocities at the original MAC positions, including
those on cut parents, and starts with zero deviations within each
parent. It challenges both mixed derivatives and the initial profile.
The diagnostic compares final velocity in the mass norm and the
integrated wall force against the analytical solution.

| N | Steps | Worst impulse error | Worst velocity error |
|---:|---:|---:|---:|
| 64 | 24 | 13.10% | 1.334% |
| 128 | 24 | 3.36% | 0.729% |

These rows cover the same five wet fractions. In a separate coarse
test at N = 32, eight steps and fractions 1/256, 0.5 and 1, impulse
error reached 42.88%. The [earlier planar result](voxel-planar-traction.md)
used different fractions and step counts. A comparison needs identical
inputs, including a choice of how to initialize nonuniform fine-scale
velocity. The transverse forcing, wall reactions and normal constraint
impulses closed the independent momentum budget within 10⁻¹³ N·s.

## Centred bracket

**The 96³ to 128³ change in mean hold drag fell from 27.42% to
10.22%.** This is a comparison of two numerical resolutions. It
does not give the error against a physical measurement. Pressure
accounts for 4.587 mN of the remaining 6.526 mN difference.

These runs use the example above with CUDA multigrid at 32³, 64³,
96³ and 128³, 12 accepted steps, a stationary object and centered
momentum transport. The planar controls use the [same clocks and
placement](voxel-bracket-alignment.md) with `--planar-traction`.
All forces below are mean X forces on the solid in mN, during the
6–12 ms hold.

| Method | Grid | Pressure | Shear | Total |
|---|---:|---:|---:|---:|
| Planar | 32³ | 13.759 | 10.915 | 24.674 |
| Planar | 64³ | 23.516 | 20.118 | 43.634 |
| Planar | 96³ | 32.636 | 27.582 | 60.217 |
| Planar | 128³ | 41.344 | 35.387 | 76.730 |
| Strips ×32 | 32³ | 18.485 | 20.902 | 39.386 |
| Strips ×32 | 64³ | 27.349 | 27.184 | 54.533 |
| Strips ×32 | 96³ | 33.893 | 29.976 | 63.870 |
| Strips ×32 | 128³ | 38.481 | 31.914 | 70.395 |

The [same face decomposition](voxel-bracket-faces.md) gives 3.786 mN
of the hold change on the upstream face. Its adjacent pressure unknowns
contribute 3.071 mN and extrapolation contributes 0.715 mN. The two
Z caps together contribute 1.259 mN of the 1.938 mN shear change. The
rise in total force during the 0–6 ms ramp is much smaller in relative
terms, from 3.16802 to 3.18459 N (+0.52%). The pressure impulse
associated with acceleration dominates that window.

On 128³ the 1 ms run gives a final X shear force of 24.959 mN, a
last-interval mean of 25.645 mN and a full hold mean of 31.914 mN.
Using the endpoint instead of the integrated reaction would distort
the reported impulse. The hold force inferred independently from
the fluid momentum change and the exterior terms is 70.628 mN.
The 0.232 mN difference from the reconstructed surface force is
separate from closure of the discrete momentum equation.

### Applied coverage and computational cost

| Grid | Applied columns | Excluded conflicts | Tangential coverage |
|---:|---:|---:|---:|
| 32³ | 1,558 | 92 | 53.58% |
| 64³ | 8,458 | 204 | 72.72% |
| 96³ | 21,114 | 316 | 80.68% |
| 128³ | 40,658 | 428 | 87.39% |

On 128³ the example reports 990,412,184 bytes of host arrays against
913,725,672 for planar traction. The additional 76,686,512 bytes
include both histories. Device arrays stay at 407,147,008 bytes.
These counts exclude driver memory and separately returned patch
records. The implicit solve adds work per active column. These
measurements do not demonstrate a reduction in runtime.

The 32³ CPU and CUDA runs agreed within 7.34 × 10⁻¹³ N for X pressure
force and 2.16 × 10⁻¹⁵ N for X shear force across all 12 intervals.
Maximum patch differences were below 6.72 × 10⁻¹¹ Pa for pressure
and 4.05 × 10⁻¹⁴ Pa for interval shear. The five exported planar
files for 32³ reproduced the prior centred run byte for byte.

### Halving the timestep

Repeat with `--steps=24` and the same 12 ms end time. The two finer
grids have 12 accepted steps in each window. The checker independently
recovered the following mean hold forces in mN.

| Grid | Pressure | Shear | Total | Change from 1 ms |
|---:|---:|---:|---:|---:|
| 96³ | 33.713 | 29.801 | 63.514 | −0.56% |
| 128³ | 38.237 | 31.718 | 69.956 | −0.62% |

The spatial difference is now 10.14%. Of its 6.441 mN, upstream
pressure contributes 3.743 mN, including 3.034 mN from the cell
pressures. A shorter step has little effect on that contribution.

Across the seven centred strip runs, including the CPU repeat, peak X
momentum closure was below 1.40 × 10⁻¹⁷ N·s and peak viscous
energy residual below 1.54 × 10⁻¹⁵ J. The largest absolute net
volume discrepancy over a ramp or hold window was below
1.27 × 10⁻¹⁶ m³.

A next test should hold geometry and the velocity presented to
projection fixed, then compare the pressure right-hand side, face
apertures and normal pressure impulse. Extend the placement controls
with strips and keep the effective refined depth fixed in metres
while changing grid spacing. The differences here combine changes
in resolution, retained coverage, layer depth and fractional placement.

### Matching the upstream face within a cell

Using the 1 ms runs, repeat the [fractional placement control](voxel-bracket-alignment.md#matching-the-location-of-a-single-face-within-its-cell).
Keep the original case on the grid where the upstream wet fraction
already matches the target. Add `--translate-cells=X,0,0` on the
other grid. At 128³ take 28% of the run at X = −0.72 and 72% at
X = +0.28 for f = 0.16. At 96³ use 72% at X = −0.28 and 28% at
X = +0.72 for f = 0.88. Both interpolations have zero mean shift.

The table gives changes in X force in mN during the hold, 128³ minus
96³. Sum `-cell_pressure_pa × ax_m2` over patches on the negative X
face at each step for the adjacent-cell column. The correction uses
the additional pressure reconstructed to the wall. Compute means
with the accepted interval durations before interpolating.

| f | Adjacent cells | Correction | Upstream face | All surface forces | Inferred reaction |
|---:|---:|---:|---:|---:|---:|
| 0.16 | +3.249 | −0.146 | +3.103 | +6.137 | +6.488 |
| 0.88 | +3.079 | +0.110 | +3.189 | +5.226 | +5.390 |

The corresponding upstream changes with the earlier planar operator
were +6.409 and +6.747 mN. With either wall method a discrepancy
persists in the adjacent pressure field. This control leaves the
placement of the other faces, the interaction with edges and changes
in refined coverage unresolved.

The [pressure response study](voxel-pressure-response.md) traces
these same loads back to transport, openings and viscous velocity
changes. It separates the direct contribution of each wall orientation
from internal exchange between layers.
