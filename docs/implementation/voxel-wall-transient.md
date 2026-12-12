# Applied shear impulse on a finite plate

The [transient test](../../src/voxel_material/viscosity/cut/reconstruction/alignment/transient.rs)
evolves the velocity through successive viscous updates. It complements
the [prism and bracket checks](voxel-wall-oblique.md), which prescribe
the velocity at each resolution.

**A shift of just 1/64 of a cell increased the impulse error from
8.01% to 38.69%** on the 16 × 64 × 16 grid. The shifted grid places
the wall inside a cell, so the first completely wet velocity sample
moves from 0.5 to 1.484375 cell widths away.

The [planar traction option](voxel-planar-traction.md#plate-prism-and-bracket-checks)
reduces these two errors to 2.62% and 2.15%. The largest remaining
error at N = 64 occurs at a shift of 7/8 of a cell.

## Measured underprediction of X impulse

The grid has 16 × N × 16 cells. The Y origin moves by −φ/N m while
the plate stays fixed. Each full-cell result compares the accumulated tangential
reaction with the exact integral over the same physical interval.

| N | φ = 0 | φ = 1/64 | φ = 1/2 | φ = 7/8 |
|---:|---:|---:|---:|---:|
| 16 | 41.14% | 89.13% | 71.33% | 50.12% |
| 32 | 20.70% | 58.87% | 43.83% | 27.49% |
| 64 | 8.01% | 38.69% | 29.28% | 14.78% |

At N = 64 the source impulse also has a discretization error, ranging
from −6.59% to +1.16%. At φ = 1/64 it was −0.35%. These results include
the accumulated velocity error, source sampling and time integration.
Only the Y resolution changes. The tests bound regressions for this
fixture and leave substantial uncertainty in under-resolved loads.

## Exact reference

The solid spans x and z from 0.25 to 0.75 m and y from 0.25 to 0.5 m.
Its upper face carries a compact vortex. Use H = 0.375 m, W = 0.25 m,
U = 5 m/s, decay rate λ = 1 s⁻¹, density ρ = 2 kg/m³ and viscosity
μ = 0.02 Pa·s. Define s = (y − 0.5 m)/H, r = (x − 0.5 m)/W and
q = (z − 0.5 m)/W.

For F(s) = s²(1−s)⁴ on [0,1] and G(r) = (1−r²)⁴ on [−1,1], extend
both by zero. The streamfunction ψ = U H F(s) G(r) G(q) exp(−λt)
gives the divergence-free velocity **u** = (∂ψ/∂y, −∂ψ/∂x, 0).
It vanishes on every solid face. With zero pressure gradient, the
acceleration source is −λ**u** − (μ/ρ)∇²**u**.

Only the upper face carries exact traction. Since F″(0⁺) = 2 and
the integral of G is 256/315, the total X force starts at
`2 μ U (256 W / 315)² / H` and decays exponentially. The exact
impulse on the solid over 0.0125 s is **0.0002734866102 N·s**.
The exact net fluid momentum stays zero because the streamfunction
vanishes on the boundary. The source therefore supplies that same
impulse to the fluid.

## Momentum check

The unit cube has periodic X and Z boundaries and free slip at the
Y boundaries. Sample initial velocity and forcing at staggered face
centres, extending by zero inside the solid. Apply viscosity and add
the analytical source at each step's start time. The time step divides
the interval evenly, using at least four steps and a maximum product
of step size and spectral bound of 0.8.

Sum each active face's momentum using density times half the adjacent
wet volumes. Count each periodic seam once. The change in momentum
equals the integrated source plus the reaction from constrained normal
faces minus the tangential impulse on the solid. A wet cell with one
fixed normal face and opposite speed u contributes a force on the
fluid of `−2 μ Vwet u / h²` from its normal strain. This contribution
is separate from the tangential shear report.

The largest measured momentum residual across all twelve cases was
below 4 × 10⁻¹⁸ N·s. The test also integrates the pre-update surface
tractions and checks the total against the applied tangential impulse
within 10⁻¹³ N·s. Advection and pressure projection are outside this check.

```bash
cargo test --locked --no-default-features --lib evolved_plate_impulse -- --include-ignored --nocapture
```
