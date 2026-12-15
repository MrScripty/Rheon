# Pressure above a graded boundary layer

**The upper boundary matters as much as the first few layers in the
laminar plate test.** Opening the top of the 80 mm domain lowered
friction error from 26.06% to 2.82% RMS at 36 × 48 cells. The inlet,
time step, wall layers and transport scheme stayed the same. In the
[turbulent plate comparison](voxel-graded-sst.md), a pressure opening
and tighter wall spacing improve friction. The error in turbulent
kinetic energy remains substantial.

## Boundary and field data

The [graded CPU solver](../../src/voxel_material/layered/mod.rs) now
supports a zero modified-pressure boundary above the fluid. Use
`LayeredSstSimulation::new_with_pressure_top(duct, profile, top, limit)`.
Set `duct.free_lid = true` and `duct.developed = false`. The existing
`new` constructor keeps the [impermeable lid or second wall](voxel-layered.md).
The lower wall is stationary with no slip. The span is periodic.
No internal objects are supported on this path.

The surface may admit and expel fluid on different panels in the same
step. Supply a [TopOpening](../../src/voxel_material/layered/top.rs)
with `backflow` for k and ω. Set `tangential` to `Some([u,w])` for a
uniform incoming trace or `None` to extrapolate the two local speeds.
The Y velocity at the inlet's top edge uses the final entry in each
column of `Profile::v`. Both pressure openings apply zero external
viscous traction and zero scalar diffusion. The X+ reservoir in this
configuration extrapolates transverse speeds during reversal. In the
impermeable configuration X+ receives zero transverse momentum on
backflow.

Before stepping, `initialize_velocity(limit, sample)` accepts a
three-component face field. Supply the MAC face averages on the
physical mesh including the repeated span face. The code checks
the fixed X inlet, impermeable walls, periodic seam and absolute
divergence in s⁻¹ on disposable storage. Failure leaves the initial
velocity and pressure intact. Pressure and the scalar profiles
still come from the constructor.

## How the opening exchanges momentum and energy

* The [pressure solve](../../src/voxel_material/layered/pressure.rs)
  includes a top conductance 2 Δx Δz / h in the last Y row of
  each transformed column. Here h is the uppermost layer width.
  The old pressure gradient and the solved increment both act across
  h/2. Roundoff correction keeps the corrected top flux intact.
* The [V stress solve](../../src/voxel_material/layered/stress.rs)
  adds one unknown over that same half-width. The last physical
  cell couples its two V faces with one shared normal strain.
  The applied top wall force is zero. There is no top wall value
  for ω and only the bottom wall contributes to wall distance.
* [Donor transport](../../src/voxel_material/layered/advection.rs)
  uses the physical normal discharge at the top. The V half cell
  receives half the transverse discharge of the adjacent layer.
  At the X+/Y+ corner each normal component owns its own half
  volume. `top_impulse` and `top_kinetic_transport_j` are signed
  parts of the net transfers over the free staggered masses.
  They exclude the prescribed X− half panel.
* [Scalar transport](../../src/voxel_material/layered/scalars.rs)
  uses the old signed panel flux and one donor per face. The
  accepted `report.top` gives positive incoming and outgoing
  volumes, plus k and ω integrated against each volume. Divide
  by total volume to compare with the mean scalar budgets.
* The top pressure-gradient impulse on the free half cells is
  Δt Σ p_last Δx Δz. Its contraction with corrected V gives the
  reported gradient work. External gauge pressure work is zero at
  the two pressure openings. Summing the gradient work on all
  free velocities recovers the inlet pressure work up to the
  pressure-weighted divergence. A full kinetic energy balance also
  includes advection, the stress stages and time integration terms.

The [reversing-flow tests](../../tests/voxel_layered_top.rs) use
different signs of V across the span. They independently sum every
boundary contribution, the three changes in free momentum, scalar
inventories, kinetic transport and pressure work for both tangential
choices. In the initial check the streamwise momentum difference
missed a 5 × 10⁻¹⁶ N·s absolute allowance by roughly 1.7 × 10⁻¹⁶.
Compensating the test's two large inventory sums resolved this
without changing the solver or the tolerance.

## Laminar comparison

The [plate driver](../../examples/voxel_layered_plate.rs) continues the
[slip-lid experiment](voxel-layered.md#developing-laminar-plate).
The lower wall starts upstream. The inlet is at x = 0.25 m and
the outlet at 1 m. Use ρ = 1 kg/m³, U∞ = 1 m/s, ν = 4 × 10⁻⁵ m²/s,
k = 0 and initial ω = 100 s⁻¹. Four periodic cells span 40 mm.
Compare the field at 3 s over 0.50 ≤ x ≤ 0.75 m with the same
[Blasius reference](voxel-plate-entrance.md). Friction uses the
post-projection first-layer mean. Relative speed RMS weights full
slabs through η = 5 by thickness.

### Same near-wall grid, different heights

Start with the inlet U profile extended along X and zero interior V.
At the inlet use the transverse similarity velocity in advection,
including the upper half cell when open. Keep Δt = 2.5 ms and 36 X
cells. Extend the same Y grid above the original 48 layers. The first
width stays at 0.53275 mm. None of these X outlets reversed.

| Height (m) | Y layers | g | Lid friction RMS | Open friction RMS | Open speed RMS |
|---:|---:|---:|---:|---:|---:|
| 0.0800 | 48 | 2 | 26.059% | 2.822% | 0.946% |
| 0.2390 | 72 | 3 | 10.167% | 2.028% | 0.779% |
| 0.6711 | 96 | 4 | 3.372% | 1.182% | 0.671% |
| 1.8458 | 120 | 5 | 1.170% | 0.989% | 0.658% |
| 5.0390 | 144 | 6 | 0.988% | 0.987% | 0.658% |

The first open case allows displacement flow to leave through the
top. The near-wall mean ∂p/∂x changes from −75.45 to +0.68 mPa/m
on opening that domain. Height sensitivity persists. Both boundary
choices approach about 1% friction error at this axial resolution.
On the 80 mm grid with g = 2, changing X × Y from 18 × 24 to
36 × 48 to 54 × 72 gives 5.42%, 2.82% and 1.85% friction error
respectively. The additional 18 × 48 pressure case had an outlet
minimum of −0.062 mm/s. It was the only one of the 29 cases with
detected X+ reversal.

### Independent uniform calculation

The [paired driver](../../examples/voxel_layered_plate/open.rs)
constructs `OpenSstSimulation` and the graded solver with zero
grading. It requires identical initial face velocities and scalars,
then checks that both accept every requested interval at the same
time. Both use donor momentum, extrapolated pressure-face tangents
and the same inlet. The uniform solver applies explicit viscous
stress and a full pressure solve. The layered path uses implicit
Y diffusion and an incremental pressure update. Comparing with the
earlier centered transport result would also change the momentum
scheme.

At 18 × 24 cells and 80 mm height, initialize both with the full
similarity field. The following are maximum absolute field
differences at 3 s.

| Δt (ms) | ΔU (mm/s) | ΔV (mm/s) | Δp (µPa) |
|---:|---:|---:|---:|
| 2.500 | 0.44594 | 0.03322 | 12.932 |
| 1.250 | 0.22284 | 0.01660 | 6.461 |
| 0.625 | 0.11139 | 0.00830 | 3.229 |

At 36 × 48 cells and 2.5 ms the same initialization gives friction
errors of 3.732% and 3.734%. Extending the inlet U downstream at
startup gives 3.789% and 3.791%. The agreement checks the two
implementations on a common mesh. Both share transport error.
Across 42,000 layered steps, including 14,400 matched intervals,
maximum absolute divergence stayed below 1.53 × 10⁻¹³ s⁻¹. The
largest independently summed net volume rate was below
6.23 × 10⁻¹⁸ m³/s.

## Reproduction

```sh
cargo test --locked --no-default-features --lib layered::
cargo test --locked --release --no-default-features --test voxel_layered --test voxel_layered_top --example voxel_layered_plate
cargo build --locked --release --no-default-features --example voxel_layered_plate
target/release/examples/voxel_layered_plate 36 48 .08 2 3 .0025 lid
target/release/examples/voxel_layered_plate 36 48 .08 2 3 .0025 pressure
target/release/examples/voxel_layered_plate 36 48 .08 2 3 .0025 similarity
target/release/examples/voxel_layered_plate 18 24 .08 0 3 .00125 pair-similarity
```

Use `pair` for the extruded startup against the uniform solver.
Both paired modes require g = 0. Omitting the final argument
retains the original lid output format.
