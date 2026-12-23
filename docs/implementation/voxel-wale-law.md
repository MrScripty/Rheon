# Local WALE eddy viscosity

The [WALE kernel](../../src/voxel_material/viscosity/wale.rs) evaluates
the wall-adapting local eddy viscosity at one point. It follows
[Nicoud and Ducros (1999)](https://doi.org/10.1023/A:1009995426001),
[equations 10 and 13](https://www.gibbs.science/teaching/les/handouts/nicoud_ducros_1999.pdf#page=10).
The caller supplies a resolved velocity gradient in s⁻¹, a positive
filter width Δ in metres and a dimensionless coefficient Cw.
The authors used Cw = 0.5 for their pipe calculation and discuss grid
sensitivity in [section 3.1](https://www.gibbs.science/teaching/les/handouts/nicoud_ducros_1999.pdf#page=15).
That value is a starting point for testing on a different grid.

## Calculation

Let Gᵢⱼ = ∂uᵢ/∂xⱼ. Form the matrix product G² = G G and take the
symmetric part of each tensor. Only the second tensor loses its trace.
The colon denotes a sum of products over all nine entries.

```text
S = (G + Gᵀ) / 2
D = (G² + (G²)ᵀ) / 2 − I tr(G²) / 3
a = S:S
b = D:D
νt = (Cw Δ)² b^(3/2) / (a^(5/2) + b^(5/4))
```

The ratio has units of inverse time. Multiplying by a squared length
gives a kinematic viscosity in m²/s. Dynamic viscosity gains ρνt.
The kernel factors out the largest absolute gradient entry before
forming G² and restores that scale using the ratio's linear dependence
on the magnitude of G. This avoids high powers of the physical rates
and preserves scaling without an additive denominator floor.
The zero gradient gives zero by continuity. Cw = 0 also gives zero.
Nonfinite inputs, a nonpositive width or a negative coefficient give
NaN. The solver must reject nonfinite results.

## Verification scope

For parallel shear G² vanishes, including the gradient of a laminar
channel profile. Rigid rotation has nonzero νt and zero strain, so
the model dissipates no energy there. For the divergence-free field
u = (y, 0, xy) at x = 0 in nondimensional coordinates, a = (1 + y²)/2
and b = y²/2. At fixed Cw Δ = 1 this gives νt / y³ → 2 as the wall
at y = 0 is approached. The unit tests check these cases, rotation of
the coordinate frame, a mixed gradient with known contractions and
extreme rates. They verify the algebra in isolation. See the
[channel study](voxel-turbulent-channel.md) for tests of the discrete
gradient and stress transfer, plus sensitivity to the model coefficient
and grid. The filter width and turbulent predictions remain experimental.
