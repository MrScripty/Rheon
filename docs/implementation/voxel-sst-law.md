# Pointwise k–ω SST closure

The [SST kernel](../../src/voxel_material/viscosity/sst.rs) evaluates
eddy viscosity, local sources and scalar diffusivities at a fluid
point in a constant-density incompressible mean flow. It uses
**SST-2003m** as defined by the NASA Langley
[Turbulence Modeling Resource (TMR)](https://tmbwg.github.io/turbmodels/sst.html).
The TMR [moved to GitHub](https://tmbwg.github.io/turbmodels/) in 2026.

For a stress comparison at fixed values of k and νt, see the
[quadratic stress study](voxel-quadratic-stress.md). The separate
`sst::reynolds_stress` function reports covariance, the raw deviator,
the fraction retained for realizability and the resulting production.
It leaves the SST source calculation here unchanged.

## What the caller supplies

`sst::evaluate(&SstPoint)` expects SI quantities. Supply positive molecular
kinematic viscosity ν (m²/s), density ρ (kg/m³), specific dissipation
rate ω (s⁻¹) and distance d (m) to the nearest solid wall. Turbulent
kinetic energy per unit mass k (m²/s²) may be zero. The remaining inputs
are ∇k (m/s²), ∇ω (1/(m s)) and the mean velocity gradient G (s⁻¹),
with Gᵢⱼ = ∂uᵢ/∂xⱼ. The caller checks incompressibility.

The *m* convention uses production per unit mass νt S² and leaves
the isotropic turbulent stress −2ρk I/3 out of the explicit momentum
stress. For incompressible flow the isotropic gradient can be carried
in a modified pressure p* = p + 2ρk/3. With this choice use 2ρνt E
for the modeled stress and subtract 2ρk/3 to recover mean static
pressure. Account for this shift only once when computing loads.

## Local calculation

The SST-2003 section of the [TMR equations](https://tmbwg.github.io/turbmodels/sst.html)
corrects the ω production in equation 1 of
[Menter, Kuntz and Langtry (2003)](https://cfd.spb.ru/agarbaruk/doc/2003_Menter%2C%20Kuntz%2C%20Langtry_Ten%20years%20of%20industrial%20experience%20with%20the%20SST%20turbulence%20model.pdf#page=2).
Use the **limited** k production in both equations. The eddy viscosity
limiter uses strain magnitude S. Set β* = 0.09 and a₁ = 0.31.

```text
E  = (G + Gᵀ)/2
S² = 2 Σᵢⱼ Eᵢⱼ²
X  = 2 σω₂ (∇k · ∇ω)/ω
C  = max(X, 10⁻¹⁰/ρ)
A  = √k / (β* ω d)
B  = 500 ν / (ω d²)
F₁ = tanh(min(max(A, B), 4 σω₂ k / (C d²))⁴)
F₂ = tanh(max(2 A, B)²)
```

C is the TMR denominator CD divided by density. In this SI convention
the floor on CD is 10⁻¹⁰ kg/(m³ s²). Only F₁ uses the floor. X retains
its sign in the ω source. For each row of the table use
φ = F₁ φ₁ + (1 − F₁) φ₂.

| Coefficient | Inner φ₁ | Outer φ₂ |
| --- | ---: | ---: |
| σk | 0.85 | 1.0 |
| σω | 0.5 | 0.856 |
| β | 0.075 | 0.0828 |
| γ | 5/9 | 0.44 |

For k > 0, the limited production P is the smaller of νt S² and
10 β* ω k. Dividing by νt and cancelling k gives the common factor
L below. This also defines its continuous limit at k = 0 without
dividing by zero or adding background turbulence.

```text
r   = max(ω, S F₂/a₁)
νt  = k/r
L   = min(S², 10 β* ω r)
P   = νt L
Qk  = P − β* ω k
Qω  = γ L − β ω² + (1 − F₁) X
Dk  = ν + σk νt
Dω  = ν + σω νt
```

`SstTerms::k_source()` returns Qk (m²/s³).
`SstTerms::omega_source()` returns Qω (s⁻²), including signed
cross-diffusion. Each destruction field stores a nonnegative loss
magnitude. The two diffusivities already include molecular viscosity.
For either scalar q, the conservative equation is

```text
∂ₜ(ρ q) + ∇·(ρ u q) = ∇·(ρ Dq ∇q) + ρ Qq
```

## Smooth wall

At a no-slip wall prescribe k = 0. The separate function
`sst::wall_omega(nu, first_distance)` gives the finite wall value
60 ν / (β₁ d₁²) in s⁻¹ from the
[TMR boundary condition](https://tmbwg.github.io/turbmodels/sst.html).
Here d₁ measures the distance from the wall to the first fluid
solution point, as in [NASA’s wall treatment, equation 5](https://ntrs.nasa.gov/api/citations/20070031073/downloads/20070031073.pdf#page=3).
For a flat wall on a uniform cell face this distance is half the cell
width. This is a mesh-dependent approximation to the singular wall
limit. Keep the boundary value separate from the first interior ω.
The interior kernel rejects d = 0.

## Scope of the checks

Nonfinite data and invalid signs return `SstError::InvalidInput`.
The kernel reports `NumericalRange` for nonfinite blend arguments,
nonfinite sources or diffusivities, or loss of required positive
viscosity and destruction terms. It applies no k or ω floor.

The [inline tests](../../src/voxel_material/viscosity/sst.rs) cover
shear, rigid rotation, pure extension, both signs of cross-diffusion,
the density dependence of the CD floor, the zero-energy limit, wall
spacing and input rejection. A mixed-gradient check uses independent
decimal evaluations with S² = 0.1 and blend arguments 0.72 and 2.
These checks verify local algebra only. The [plane channel tests](voxel-sst-channel.md)
cover scalar transport, gradient reconstruction, positivity and equilibrium
at flat walls. The [open plate comparison](voxel-sst-plate.md) tests
production against the work of the staggered stresses. Wall distance
on embedded geometry and the resulting CAD
loads still need separate verification and physical validation.
