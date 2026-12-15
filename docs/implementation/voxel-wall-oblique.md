# Wall forces and viscous work on a prism and a bracket

The original measurements below use full-cell traction. The
[planar traction sweep](voxel-planar-traction.md#plate-prism-and-bracket-checks)
repeats these tests with the experimental forces.

**A closed energy balance can still give the wrong dissipation.**
At 128 × 128 × 12 the solver underestimated wall force by up to 6.66%
on the inclined prism and 4.17% on the concave bracket. Dissipation
errors reached 4.53% and 3.98% respectively. The discrete force and
work balances closed within 10⁻¹² N and 10⁻¹² W in those same tests.

The [manufactured fields](../../src/voxel_material/viscosity/cut/reconstruction/geometry_tests.rs)
give an independent reference for both the wall traction and viscous
loss across the entire fluid volume. They complement the [flat-wall
study](voxel-wall-alignment.md), which measures loss between the wall
and the first velocity sample. Neither study supplies a physical
reference for the [simulated bracket startup](voxel-bracket-resolution.md).

## Coverage of the wet-average rule

The [wet-average option](voxel-averaged-traction.md) only changes
eligible planar columns. At 32 × 32 × 12 with an 11/16-cell shift,
all 0.353553 m² of the loaded incline retained the ordinary rule.
Each tip had an additional 0.0107422 m² of axial fragments in
cells also cut by the incline. All those fragments retained the
same sample cell, distance and shear. Matched shear RMS error on
the inclined face was 16.49% for all three methods.

On the bracket, 0.208333 m² of 0.325600 m² of loaded surface
used the alternative rule. With the original point-sampled field,
RMS error was 15.84% for ordinary, 9.78% for planar and 12.28% for
wet averages. This is a coverage and operator check. The field
uses point values throughout. The CPU and
CUDA updates agreed on both fixtures.

Run `cargo test --locked --release --features cuda,parallel --lib geometry_tests::averaged_geometry -- --include-ignored --nocapture --test-threads=1`
on a CUDA machine, or omit `--include-ignored` and use
`--no-default-features` for the two CPU cases.

## Results

The table reports the largest error in each column over three grid
positions. The 1 m cube has N × N × 12 cells. With h = 1/N m, the
origin shifts by −φh along both X and Y for φ = 0, 11/16 and 7/8.
The solid stays fixed. The velocity has no axial variation, so only
the transverse grid is refined.

| Solid | N | Matched RMS | Worst patch | Quadratic RMS | Force error | Dissipation error |
|---|---:|---:|---:|---:|---:|---:|
| Prism | 16 | 30.47% | 50.17% | 16.88% | 46.85% | 9.45% |
| Prism | 32 | 16.49% | 27.39% | 4.20% | 25.26% | 10.84% |
| Prism | 64 | 8.57% | 14.27% | 1.05% | 13.08% | 7.18% |
| Prism | 128 | 4.36% | 7.29% | 0.26% | 6.66% | 4.53% |
| Bracket | 16 | 23.33% | 37.25% | 7.40% | 26.54% | 7.35% |
| Bracket | 32 | 15.84% | 27.87% | 3.14% | 17.69% | 10.18% |
| Bracket | 64 | 5.56% | 16.74% | 0.66% | 7.09% | 4.90% |
| Bracket | 128 | 3.08% | 9.88% | 0.26% | 4.17% | 3.98% |

The matched traction comes from the force operator. The worst patch
and area-weighted RMS compare the Z traction at each patch centroid
with the analytical value there, normalized by the exact peak over the
loaded surface. The [quadratic fit](voxel-validation.md#quadratic-wall-reconstruction)
covered that entire surface. Its lower RMS describes an endpoint
estimate. Only the matched force enters the energy and momentum checks.
Force and dissipation errors use their separate analytical integrals.

Grid position matters even with exactly prescribed velocities. At
N = 64 shifting the bracket grid from φ = 0 to 11/16 changes the
dissipation error from −3.19% to +4.90%. Both geometries show a
larger worst dissipation error at N = 32 than at N = 16.
Across all 24 runs the matched axial force was too low. No shear
leaked onto the unloaded faces. Use the table to track this particular
discretization error, without treating it as an uncertainty estimate
for an engineering part.

Some cut geometries cannot represent connected fluid within each cell.
An additional N = 16 test shifts only X by −3h/8. At a sharp prism
tip, the solid separates two portions of fluid in a single cell.
The geometry constructor returns `UnresolvedCell`. This case has
no velocity, force or energy result.

## Analytical fields

Use density 2 kg/m³, dynamic viscosity μ = 0.02 Pa·s, velocity scale
U = 1 m/s and a periodic Z direction. The other outer faces have free
slip. The axial velocity w depends only on x and y, so the field is
divergence-free. It vanishes on the entire fixed solid, including both
end caps. Use these two dimensionless polynomials, each extended by
zero outside its stated interval.

| Function | Interval | Integral | Integral of square | Integral of squared derivative |
|---|---|---:|---:|---:|
| A(s) = (27/4)s(1−s)² | [0, 1] | 9/16 | 243/560 | 243/40 |
| B(v) = (1−v²)² | [−1, 1] | 16/15 | 256/315 | 256/105 |

### Oblique prism

Extrude the triangle x ≥ 0.25, y ≥ 0.25, x + y ≤ 1 from z = 0.25
to 0.75, with coordinates in metres. For H = 0.375 m and L = 0.5 m
set s = (x + y − 1 m)/H, v = (x − y)/L and w = U A(s) B(v).
Only the face at x + y = 1 m carries shear. Its outward normal is
(1, 1, 0)/√2, so the fluid traction on that face points along +Z
with magnitude μ U √2 A′(0⁺) B(v)/H.

### Concave bracket

Use the [example mesh](../../examples/scenes/cut-bracket.obj).
With W = 0.37 m, set s = (x − 0.42 m)/W, v = (y − 0.42 m)/W and
w = U A(s) A(v). The two loaded inner faces meet at x = y = 0.42 m.
The Z traction is μ U A′(0⁺) A(v)/W on the x face. Exchange s and v
for the y face. The prescribed traction smoothly approaches zero at
the corner. A singular corner flow would require a separate test.

### Integrated references

Integrate traction over the loaded faces and
`μ [(∂w/∂x)² + (∂w/∂y)²]` over the fluid. The compact support lies
outside the solid footprint, so each transverse integral extends
through the full 1 m axial period. For the prism the area element
is `(HL/2) ds dv` and the two coordinate gradients are orthogonal.
For the bracket the area element is `W² ds dv`. The integrals above
give the following values without using the clipped mesh.

| Solid | Loaded area (m²) | Peak traction (Pa) | Z force (N) | Dissipation (W) |
|---|---:|---:|---:|---:|
| Prism | 0.35355339 | 0.50911688 | 0.096000 | 0.14752653 |
| Bracket | 0.32560000 | 0.36486486 | 0.066825 | 0.10544464 |

The extension of A across zero has a slope jump in open fluid beyond
the end caps. The squared gradient is integrable. This check measures
the instantaneous loss for the prescribed field, including that jump.
It does not predict a subsequent physical transient.

## Work and the velocity update

The fixture samples the field at staggered face positions and assembles
the complete viscous operator. It independently sums the surface
traction, the opposite fluid forces and their work rate. The fixed
solid does zero mechanical work. The power removed from the fluid
must equal the discrete dissipation.

At N = 32 the test also takes one explicit viscous step with the time
step set to one eighth of the reciprocal spectral bound. It calculates
each active face mass m from half the wet volume of each adjacent
cell, multiplied by density, counting the periodic seam once. With
initial speed component u and measured change Δu, it checks

- `Σ m Δu = −Δt F` for each component of the solid reaction F,
- `Σ m u Δu = −Δt D` for the reported dissipation rate D,
- `ΔE = −Δt D + ½ Σ m (Δu)²` for the change in kinetic energy.

The positive quadratic term matters when comparing the measured
energy loss with the work of the viscous force.

On an NVIDIA GeForce RTX 5090 Laptop GPU, all six shape and shift
combinations passed these checks on both CPU and CUDA. The maximum
velocity discrepancy was 5.55 × 10⁻¹⁷ m/s and the largest relative
dissipation discrepancy was 6.55 × 10⁻¹⁵. Wall force,
torque and shear summaries agreed exactly. CUDA assembles the bulk
terms and both paths use the same host wall calculation.

The [transient plate study](voxel-wall-transient.md) measures how
the applied shear error accumulates as the velocity evolves.

## Reproduce the checks

Run the CPU tests, including the optional N = 128 sweep, with

```bash
cargo test --locked --no-default-features --lib geometry_tests::manufactured_geometry -- --include-ignored --nocapture
```

For the hardware comparison on Linux x86-64 with CUDA and GCC 12, run

```bash
RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 cargo test --locked --features cuda,parallel --lib manufactured_geometry_cuda_parity -- --ignored --nocapture
```
