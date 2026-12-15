# Transient pressure drag and wall shear on a square cylinder

Increasing the grid density from 16 to 128 voxels/m reduced the mean
drag error during acceleration from 12.83% to 1.05% with centered
transport. During the constant-speed hold, pressure and shear errors
partly cancelled. With centered transport the mean hold drag was closer to
the reference at 64 voxels/m than at 128.

This is a **numerical comparison for laminar flow around a fixed,
grid-aligned solid**. The three-dimensional solver evolves all velocity
components. The solution has a symmetry that permits an independent
two-dimensional calculation. The finest production grid here has
256 × 128 × 4 cells, with 32 across the part. The
[open CAD bracket](voxel-inlet-inertia.md) has a different geometry,
wall treatment and unresolved uncertainty in its total load.

## Refinement at fixed time step

All runs below use 512 equal steps of 0.244140625 ms. Each column gives
a percentage relative to the independent calculation in the same
window. The first four rows use centered transport on CPU. The last two
use donor cell on CPU at 64/m and CUDA at 128/m. The surface load sums
the pressure and tangential shear on the solid.

| Transport | Voxels/m | Cells across part | Ramp drag bias | Hold pressure bias | Hold shear bias | Hold drag bias | Hold RMS drag error |
|---|---:|---:|---:|---:|---:|---:|---:|
| Centered | 16 | 4 | −12.83 | −20.16 | −13.67 | −17.95 | 20.73 |
| Centered | 32 | 8 | −7.12 | −2.42 | +8.96 | +1.47 | 2.17 |
| Centered | 64 | 16 | −2.69 | −3.30 | +4.97 | −0.48 | 1.52 |
| Centered | 128 | 32 | −1.05 | −3.49 | +2.14 | −1.58 | 1.58 |
| Donor cell | 64 | 16 | −2.32 | +1.12 | +5.48 | +2.59 | 3.14 |
| Donor cell | 128 | 32 | −0.83 | −1.15 | +2.34 | +0.02 | 0.41 |

The donor-cell result at 128/m illustrates cancellation. Its pressure
force is about 1.256 mN low and shear about 1.334 mN high during the
hold. The independent surface sum also differs slightly from the
reference reaction. A mean total error of +0.02% cannot support that
accuracy claim for the components or for a new part.

The second estimate uses the force transferred through the discrete
momentum equations. With centered transport at 128/m the hold pressure
bias is −6.46%, the viscous bias is +13.25% and the total bias is
+0.34%. With donor cell the corresponding biases are −4.19%, +13.66%
and +1.97%. Keep the two estimates separate. The differences warrant
further study near the corners and where normal velocity is constrained.
Keep donor cell as the default.

Changing the time step alone has a smaller effect on this test. At
64/m, centered transport with 128, 256 and 512 steps gives ramp drag
biases of −2.61%, −2.66% and −2.69% and hold biases of −0.68%, −0.55%
and −0.48%. Moving the prism 0.25 m upstream changes the physical
problem. At 64/m and 128 steps the shifted biases are −2.61% and
−0.71% against a separately fitted reference. Both placements keep
the faces aligned with grid planes.

## Geometry and clock

Use a 2 m × 1 m × 1 m duct with X along the flow, free slip on both
Y walls and a periodic Z span. The no-slip prism fills the span and
occupies X from 0.625 to 0.875 m and Y from 0.375 to 0.625 m. A signed
integer shift moves the prism in X by that many cells. Density is
1 kg/m³, dynamic viscosity is 0.01 Pa·s and gravity is zero. Starting
from rest, the inlet speed is `0.25 s² (3 − 2s)` m/s with
`s = min(t / 0.0625 s, 1)`. The ramp and hold last 62.5 ms each.
Reynolds number based on the final speed and part width is 6.25.
The hold starts while the boundary layers are still developing.

The [production driver](../../examples/voxel_prism_drag.rs) uses
ordinary staggered material steps, an integrated inlet ramp, a zero
pressure outlet and CPU or CUDA multigrid PCG. It integrates the
incoming volume over each interval and enforces endpoint velocity in
the projection. Incoming fluid carries zero transverse momentum.
The driver checks the accepted clock, phase masses, inlet integral,
outlet exchange, transverse loads and all three momentum balances.
It discards the whole history on failure. At 128/m the stability check
shortened the requested step for 128 and 256 steps. Use 512 here.
Pressure tolerances are 10⁻¹⁰ relative and 10⁻¹² absolute with a
10⁻⁷ s⁻¹ divergence limit and a 2,000 iteration ceiling.

## Independent reference

The [finite elements](../../tools/prism_fem.py) cover the lower half
of the duct up to the symmetry plane at Y = 0.5 m. Double the forces
for the full part. Use continuous biquadratic velocity and bilinear
pressure on fitted rectangles. For a division count `d`, the X
intervals split at the front, centre and rear have 2d, d, d and 3d
elements. The two Y intervals have 2d and d. Removing the part leaves
19d² elements. Grade each interval toward the adjacent corner using
a power of the normalized distance.

The [time integrator](../../tools/prism_reference.py) solves velocity
and pressure together. With mass M, symmetric strain stiffness K and
weak divergence B, solve the following equations on the free rows
after lifting the prescribed velocities.

```text
(M/Δt + K/2) u₁ − Bᵀ p = (M/Δt − K/2) u₀ − C(1.5 u₀ − 0.5 u₋₁)
                     B u₁ = 0
```

M uses consistent mass and K integrates twice the dynamic viscosity
times the strain tensor contraction. Advection uses four Gauss points
per coordinate. At the inlet only normal velocity is prescribed. Add
the incoming speed times the tangential velocity and test function
integrated on that edge to remove incoming transverse momentum from
the advective formulation. Omitting this term changed mean hold
drag by 0.0214 mN at d = 12, grading 3 and 512 steps. The change
was 0.506 mN for the shifted prism at those same settings. The outlet has
zero natural traction. Flux integration uses the two endpoints.
An empty duct recovers plug flow with interval pressure
`(2 − x) (U₁ − U₀) / Δt` and no load.

Reverse the sign of the summed X residual on constrained prism
nodes for drag on the part. The [NGSolve force calculation](https://docu.ngsolve.org/release/i-tutorials/unit-3.2-navierstokes/navierstokes.html)
illustrates the use of a weak residual for obstacle loads. The geometry,
time integration and reference data here are specific to Rheon.
Check the reaction independently using the inlet reaction, stored
momentum and convection. Integrate pressure on the upstream face
minus pressure on the rear face and integrate `−μ(∂y u + ∂x v)` on
the underside using interval midpoint velocity. These direct
components are sensitive to resolution at sharp corners.

### Reference refinement

The following means are in mN over one metre of span. All five
calculations use grading 3.5 and 512 steps at the original position.
The last column subtracts the hold reaction from the direct hold sum
and divides by the reaction.

| d | Ramp reaction | Hold pressure | Hold shear | Hold reaction | Hold difference |
|---:|---:|---:|---:|---:|---:|
| 8 | 784.290 | 108.340 | 57.169 | 165.895 | −0.2322% |
| 12 | 784.261 | 108.588 | 57.121 | 165.887 | −0.1072% |
| 16 | 784.255 | 108.678 | 57.104 | 165.885 | −0.0619% |
| 20 | 784.253 | 108.722 | 57.096 | 165.884 | −0.0405% |
| 24 | 784.252 | 108.745 | 57.091 | 165.884 | −0.0286% |

At d = 24 reducing grading to 2.5 changes hold pressure to 108.493 mN
and shear to 57.145 mN. The reaction still rounds to 165.884 mN.
At d = 12 and grading 3, increasing the step count from 64 to 1,024
moves mean hold reaction from 165.907 to 165.885 mN. At d = 20 and
grading 3.5 both 512 and 1,024 steps give 165.884 mN to this precision.
Use d = 24 and 512 intervals for comparisons, with grading 3.5 for the
original position and 3 for the shifted prism. The shifted hold
reaction goes from 167.042 to 167.041 mN from d = 12 to 24 and the
direct discrepancy falls from 0.2100% to 0.0676%. These sensitivities
are numerical checks. They do not bound experimental uncertainty.

## Load accounting and checks

The [comparison tool](../../tools/prism_history.py) requires complete
histories at the same physical location. It averages whole reference
intervals into each production interval. It checks the clock, opening
volumes, divergence, impulse on the prescribed inlet half cell,
integrated momentum and continuity between steps. Positive drag acts
on the prism in the flow direction.

```text
surface drag = pressure + shear
applied viscous force = shear + normal reaction + constrained shear correction
applied drag = applied pressure + applied viscous force − blocked advection
```

Applied pressure uses the actual discrete pressure gradient. An
independent check reconstructs the applied impulse from initial minus
final X momentum, boundary transport on the staggered grid, the
prescribed velocity change and exterior pressure and viscous impulses.
The two pressure estimates and two viscous estimates share the
respective direct reference components. Both totals use the reference
reaction. Signed bias divides the mean error by the absolute reference
mean. Relative RMS error divides RMS interval error by reference RMS.

Across 33 runs and 6,912 accepted steps, the largest divergence was
3.84 × 10⁻¹¹ s⁻¹ and the largest absolute component of the momentum
defect was 1.16 × 10⁻¹⁶ N·s. There was no reverse outlet flow.
Peak absolute lift was 1.73 × 10⁻¹² N and spanwise force was zero.
Four paired CPU and CUDA histories agreed within 2.57 × 10⁻¹² N for
all six force measures. This tests implementation agreement. The
independent calculation tests the spatial and temporal approximations.

### Preserving span symmetry

Early runs generated a tiny nonzero span velocity for exactly repeated
inputs. Subsequent products underflowed, interrupting both CPU and
CUDA runs. The [symmetry check](../../src/voxel_material/span.rs)
requires a spanning box, a pressure opening, identical material and
velocity planes, zero span velocity and no nested interface. Close
fluxes separately at the outlet of each plane. For ordinary pressure
with identical right hand sides and face densities, try averaging the
computed pressure across the span. Accept that candidate only after
evaluating the full three-dimensional residual and predicted divergence
against the original tolerances. Otherwise use the original solve.
Check actual divergence after correction as usual.

The [regression tests](../../tests/voxel_prism_span_contract.rs)
rotate the span through the three axes, reverse the inlet, and check
that real variation in velocity or density still produces span flow.
Arithmetic checks now allow representable subnormal terms in selected
momentum and viscous calculations. A product lost entirely to underflow
still fails the guarded multiplication. For the 29 histories that
completed before the changes, the largest change in interval surface
drag was below 2.72 × 10⁻¹² N.

## Reproduce the comparison

The reference uses Python 3.12, NumPy 2.3.5 and SciPy 1.16.3 in this
study. The comparison script uses only the Python standard library.
Start with a small CPU case. Its reference mesh is deliberately coarse.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 RAYON_NUM_THREADS=3
cargo build --locked --release --features parallel --example voxel_prism_drag
driver=target/release/examples/voxel_prism_drag
"$driver" cpu-mg 32 32 centered > prism.csv
python3 -B tools/prism_reference.py 6 128 > reference.csv
python3 -B -S tools/prism_history.py reference.csv prism.csv > comparison.json
python3 -B -m unittest discover -s tools -p 'test_prism*.py'
cargo test --locked --release --features parallel --example voxel_prism_drag --test voxel_prism_span_contract
```

For the finest grid and translated check, use a CUDA build on a
supported NVIDIA machine. A CPU build can use `cpu-mg` for both.

```sh
cargo build --locked --release --features cuda,parallel --example voxel_prism_drag
driver=target/release/examples/voxel_prism_drag
python3 -B tools/prism_reference.py 24 512 --grading 3.5 > fine.csv
"$driver" cuda-mg 128 512 centered > gpu.csv
python3 -B -S tools/prism_history.py fine.csv gpu.csv > gpu.json
python3 -B tools/prism_reference.py 24 512 --grading 3 --shift-m=-0.25 > moved.csv
"$driver" cpu-mg 64 128 centered -16 > shifted.csv
python3 -B -S tools/prism_history.py moved.csv shifted.csv > shifted.json
cargo test --locked --release --features cuda,parallel --example voxel_prism_drag --test voxel_prism_span_contract -- --include-ignored
```

The [inclined cut prism study](voxel-cut-prism.md) repeats this
comparison at 0° and 45° with fractional shifts and eight separate
wall sections. At 45° the local viscous error falls with refinement
while the hold pressure bias remains substantial. Three-dimensional
CAD wakes and turbulence require separate validation.
