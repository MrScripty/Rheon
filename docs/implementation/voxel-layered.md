# Three-dimensional flow with persistent wall layers

**The graded 3D channel retains its predicted wall shear through
160 time steps. The developing plate is sensitive to the distance
to the outer boundary.** At a fixed lid height of 0.671 m, refining
the developing plate from 18 × 48 to 54 × 144 cells in X and Y
reduces downstream friction error from 5.88% to 2.44% RMS. Moving
the lid down to 0.08 m raises the error above 25% even on the
54 × 72 grid. The two heights describe different physical domains.

This [CPU solver](../../src/voxel_material/layered/mod.rs) is an
experimental part of the numerical library. It advances three velocity
components, modified pressure, k and ω throughout a rectangular duct
with no obstacles in these experiments. A separate constructor now
supports a [backward-facing step](voxel-layered-step.md). Both
complement the [uniform open solver](voxel-sst-layers.md).
Only the Y widths vary. Each layer spans the full X and Z extent.
The [coupled stress study](voxel-coupled-stress.md) compares linear
SST with the opt-in quadratic stress law on the step.
This study leaves the CAD solver, CUDA kernels and desktop unchanged.
The follow-up [open-top experiment](voxel-pressure-top.md) measures
the effect of replacing the lid with a pressure opening and provides
a [turbulent plate study](voxel-graded-sst.md).

## Geometry and stepping

Construct `layered::LayeredSstSimulation` with a `Duct`, a `Profile`
and a managed heap limit in bytes. Pass the full list of Y faces in
metres, starting at zero. X and Z use fixed spacings. Each axis supports
4 to 256 cells. For flow invariant in Z, the graded solver also
accepts [one periodic plane](voxel-graded-balance.md#when-one-periodic-plane-is-sufficient).
Set `nz = 1` and `dz` to the full span. Two and three Z planes
remain unsupported. The fluid has a single positive density and viscosity.

* The inlet holds a nonnegative U profile across Y and Z. The initial
  velocity extends that profile down the duct with V = W = 0. Advection
  uses the incoming V and W traces. The initial k and ω profiles also
  extend along X. A supplied pressure drop per metre initializes a
  linear pressure field. Set it to zero for a cold start.
* X+ has zero modified pressure. Incoming fluid there supplies reservoir
  k and ω, its own normal velocity and zero tangential velocity. Both
  openings have zero diffusive scalar flux. By default both sections
  have zero applied tangential stress. For fully developed flow use
  `developed` to continue the transverse shear at both ends.
* The lower wall has no slip. The upper wall has no slip or is an
  impermeable slip lid. Z is periodic. A `free_lid` cannot vent
  displacement flow through the top.
* `advance(dt, divergence_limit, cancelled)` checks the explicit
  stability margins, scalar balances, pressure correction and maximum
  absolute divergence in s⁻¹. Only an accepted step publishes fields,
  time and the report. The caller can reduce the interval and retry.
  The two sets of fields, pressure tables and cell coefficients are
  allocated at construction. The small column solves use bounded
  stack space.

For a time-dependent incoming crossflow, use
`advance_with_tangents(dt, divergence_limit, InletTangents { v, w }, cancelled)`.
Supply finite velocities in m/s. V has `(ny + 1) * nz` values, with
index `j + (ny + 1) * k`. W has `ny * nz` values at `j + ny * k`,
omitting the repeated periodic face. Supply zeros below the floor, on
the floor for V and at an impermeable top for V. The solver borrows
these traces for incoming X− advection on both momentum stages of one
trial. Normal velocity, k, ω and pressure conditions stay as configured.
The next ordinary `advance` uses the original traces. Recompute the
interval means after reducing a rejected step. The
[shear-layer experiment](voxel-shear-growth.md) gives a working example.

Call [`inlet_flux(reference_speed_m_s)`](voxel-inlet-gaps.md#check-what-the-solver-receives)
to integrate the actual inlet panels. The comparison with continuous
profiles separates conservation of mass from loss of momentum due to
averaging over a panel.

Select X sections with [`enable_xy_shear`](voxel-graded-shear.md)
to inspect molecular and modeled stresses and transverse transport
on the interior XY edges used in the accepted momentum update.
Use [`enable_x_balance`](voxel-graded-balance.md#record-a-balance)
to track momentum changes and all applied impulses in full-span
regions from the floor up to a selected interior Y face.

The [momentum transport](../../src/voxel_material/layered/advection.rs)
uses a donor value by default and one shared volume rate. At a V control volume
the transverse rate contains half the discharge from each adjacent
layer. Their unequal areas matter. The last U control volume has half
the usual width. Its downstream rate is the full physical outlet rate.
The explicit limit includes outgoing donor flux and a conservative
horizontal stress allowance of 4 Δt max(ν + νt)(1/Δx² + 1/Δz²).
On a single plane the 1/Δz² term and Z transport rates drop out.
Both use the old velocity. Scalar transport checks its own explicit
advection and horizontal diffusion limit.

An optional [limited linear reconstruction](voxel-graded-transport.md)
uses two stages with the same volume rates. Enable it before the first
advance with `enable_limited_momentum()?`. All results below use donor
transport. A separate [streamwise scalar option](voxel-graded-scalars.md)
can reduce the spreading of k and ω along X while keeping the donor
method on the other two axes.

The [stress update](../../src/voxel_material/layered/stress.rs)
uses implicit Y diffusion for all components. The XY and YZ rows
combine the new tangential Y derivative with the old transverse
derivative of V. Each resulting shear acts on both components.
The last line solve treats the normal Y stress implicitly. The other
normal and mixed stresses use the old field. The wall force uses the
implicit tangential speed at the actual first half-width. It includes
both half panels at the openings. The free momentum balance excludes
the prescribed inlet and wall velocity reactions.

For mixed strain s at an edge, H is the harmonic mean of the total
kinematic viscosity weighted by the incident cell volumes. A cell
with viscosity A receives Hs²/(4A) in the squared strain used for
production. An end edge has half the volume and two supporting cells.
With each share weighted by its cell volume and turbulent viscosity,
their sum gives the modeled part of the edge work. The molecular
wall contribution supplies no k. The report separates bulk, molecular
and wall losses, end work, and uncapped production. These strain
losses use the velocities of their respective stages. Comparing with
the final kinetic energy also requires the splitting terms, advection
and pressure work.

The [closure](../../src/voxel_material/layered/closure.rs) evaluates
the [SST law](voxel-sst-law.md) on the old fields. The limiter uses
centred gradients with a zero exterior slope for the opening-side
difference in k, ω and tangential velocity. This is an approximation
at developing sections. The [two scalar equations](../../src/voxel_material/layered/scalars.rs)
use the old solenoidal velocity and the same implicit Y conductances,
wall data, destruction rates and cross-diffusion split as the
[graded column](voxel-sst-layers.md).

On the initial or last accepted field, `sst_point([i, j, k])` returns
the inputs to the closure at a fluid cell. The [quadratic stress
diagnostic](voxel-quadratic-stress.md) uses `quadratic_balance(cancelled)`
to test force and power with the same gradient stencil. It reuses the
trial velocity arrays and leaves the accepted fields unchanged.

The [pressure correction](../../src/voxel_material/layered/pressure.rs)
transforms X and Z and solves one positive tridiagonal Y system per
mode. Integrated fluxes use physical areas and centre distances.
The first gradient comes from the last accepted pressure, applied
before the implicit stress update. The new pressure increment uses
a zero value half a cell beyond the last X centre. On graded grids
the code accumulates residual volume flux from both walls towards
the widest layer to control roundoff from pressure differences in
thin cells. The final divergence check includes that layer.

## Developed turbulent channel

Use the [previous full-gap profile and LM180 scaling](voxel-sst-layers.md#resolution-study)
at the actual 3D widths. There are eight axial cells over 4 m and four
periodic cells across 2 m. Start with the stationary pressure gradient
and use developed sections. Each run lasts 0.32 s at 2 ms per step.
Numbers below give the lower wall shear at the last step in Pa.

| Layers per half-gap | Uniform | Exponential grading, g = 3 |
|---:|---:|---:|
| 8 | 0.59171 | 0.87684 |
| 16 | 0.80816 | 0.94213 |
| 32 | 0.89185 | 0.99255 |
| 64 | 0.93789 | 1.0231 |
| 128 | 0.98239 | 1.0391 |

Across the 1,600 steps, peak drift was below 1.09 × 10⁻⁹ m/s in U,
6.87 × 10⁻¹⁰ Pa in pressure and 1.63 × 10⁻¹⁰ Pa in either wall
shear. The largest difference between the modeled bulk loss and
uncapped k production was below 1.05 × 10⁻¹⁷ m²/s² per step.
Maximum divergence stayed below 2.79 × 10⁻¹³ s⁻¹. The equilibrium
test isolates numerical drift. The independent DNS wall stress is
1 Pa. The finest graded SST model still overpredicts it. The close
match at 32 graded layers includes cancellation of errors.

## Developing laminar plate

The [driver](../../examples/voxel_layered_plate.rs) uses the same
[Blasius profile](voxel-plate-entrance.md) at x = 0.25 m as the
earlier uniform test, with k = 0, ω initially 100 s⁻¹, ν = 1/25000 m²/s,
U∞ = 1 m/s and unit density. The outlet is at x = 1 m. Four cells
span a 0.04 m periodic width. The slip lid, initial axial extrusion
and donor transport differ from the earlier pressure-top experiment.
A direct comparison of their errors would mix these changes.

At 3 s compare 0.50 ≤ x ≤ 0.75 m. Friction uses 4νU₀/(h₀U∞²),
where U₀ is the first layer mean after pressure correction. Its
reference is 2 f″(0)/√Reₓ. The speed norm weights full slabs through
η = 5 by their physical widths. Both relative RMS values use the
reference L2 norm in the denominator. Wall pressure gradient uses
centred differences of the lowest pressure samples. Inflow and
comparison share the similarity solution. This checks numerical
behavior against a laminar approximation.

Set yⱼ = H expm1(g j/N)/expm1(g), or use uniform widths for g = 0.
First hold 36 axial cells and Δt = 2.5 ms. Extend the grid by adding
layers above the original 48. Keeping g/N and H/expm1(g) fixed
preserves the original near-wall coordinates to roundoff.

| Lid height (m) | N | g | Friction RMS | U RMS | Mean ∂p/∂x (mPa/m) |
|---:|---:|---:|---:|---:|---:|
| 0.0800 | 48 | 2 | 26.06% | 8.14% | −75.45 |
| 0.2390 | 72 | 3 | 10.17% | 3.01% | −25.29 |
| 0.6711 | 96 | 4 | 3.37% | 1.05% | −2.13 |
| 1.8458 | 120 | 5 | 1.17% | 0.67% | +6.59 |
| 5.0390 | 144 | 6 | 0.99% | 0.66% | +7.43 |

The change of sign in the pressure gradient shows why a single
low friction error cannot establish independence from the boundaries.
At 0.08 m the 36 × 48 graded result changed by less than 0.00001
percentage points when the time step halved. Refining that shallow
case to 54 × 72 reduced friction error only to 25.41%.

With the height fixed at 0.671124487914452 m, g = 4 and the same
2.5 ms time step, both independent directions of refinement help.

| X × Y cells | Friction RMS | U RMS |
|---:|---:|---:|
| 18 × 48 | 5.883% | 1.978% |
| 18 × 96 | 4.782% | 1.552% |
| 36 × 72 | 3.793% | 1.192% |
| 36 × 96 | 3.372% | 1.051% |
| 36 × 120 | 3.103% | 0.959% |
| 54 × 96 | 2.897% | 0.879% |
| 54 × 144 | 2.439% | 0.732% |

At 36 × 96, halving Δt changed friction error by less than 0.00006
percentage points. Applying the developed shear condition at the
ends changed it by less than 0.0003 points. Across all 28 plate
cases and 35,400 accepted steps, maximum divergence stayed below
3.85 × 10⁻¹³ s⁻¹. The plate uses zero turbulent energy throughout.
To assess turbulent friction we still need a developing turbulent
inlet, a controlled outer pressure boundary and independent reference
data for the chosen regime.

## Reproduction

Run from the repository root with the pinned toolchain.

```sh
cargo test --locked --no-default-features --lib layered::
cargo test --locked --release --no-default-features --test voxel_layered --example voxel_sst_layers --example voxel_layered_plate
cargo build --locked --release --no-default-features --example voxel_sst_layers --example voxel_layered_plate
target/release/examples/voxel_sst_layers 32 3 matched --layered 0.32
target/release/examples/voxel_layered_plate 36 96 0.671124487914452 4 3 0.0025
```

The [integration tests](../../tests/voxel_layered.rs) also cover a
discrete one-wall pressure-driven solution, combined stability limits,
memory and rollback. A spanwise-varying inlet exercises all components.
On both types of opening and upper wall the tests sum the actual free
staggered momentum and compare its change with independently integrated
pressure and the reported advective and viscous impulses.
