# Rising gas and the initial interface

The [geometric volume-of-fluid solver](voxel-geometric-transport.md)
can initialize a sphere with fractional cells and use constant surface
tension on full-cell grids. The tests below separate initialization,
advection, buoyancy and coupled motion. These are local numerical
checks from 21 December 2026. Cup capture remains an experimental
output for the Surrogate Lab.

## Starting a spherical gas pocket

For a sphere entirely inside a region of full, submerged cells, compute
the gas fraction from the physical geometry. The following example
uses the gas volume of the original Lab charge. The grid origin is zero.
The liquid surface and solid mask must be applied separately.

```rust
let volume_m3 = 228.0 / 12.0_f64.powi(3);
let radius_m = (3.0 * volume_m3 / (4.0 * std::f64::consts::PI)).cbrt();
let mut water = rheon::voxel_material::sphere_fractions(
    &grid, [0.75, 5.5 / 12.0, 0.75], radius_m, memory_limit,
)?;
for f in &mut water {
    *f = 1.0 - *f;
}
```

The [initializer](../../src/voxel_material/sphere.rs) computes a
rectangle–disk intersection at each integration point. A change in
which edges the disk touches splits the integral. A transformed
24-point Gauss–Legendre rule integrates the sections across each
partial cell. Fully inside or outside cells take their exact limits.
No rescaling is applied to the field. The [volume tests](../../tests/voxel_sphere_fractions.rs)
use the analytic volume of a sphere and of clipped spherical caps on
a grid with unequal spacings. They also check a subvoxel sphere and
the volume within each original Lab cell after subdivision.

## What changes with resolution

The [original cup](voxel-geometric-transport.md#transfer-at-matched-physical-sizes)
occupies the same physical space on the three grids. Each original
voxel is subdivided into 1, 8 or 27 cells. Both initial bubbles have
131.944 L of gas centered at (0.75, 5.5/12, 0.75) m. The stepped
charge preserves each original binary flag. The sphere fills cells
by volume. Gas inside the cup is the sum of all gas fractions times
cell volume in the original cavity, including traces below 1%.

| Cells/m | Grid | Stepped bubble at 0.5 s | Spherical bubble at 0.5 s | Sphere with 0.072 N/m at 0.5 s |
|---:|---|---:|---:|---:|
| 12 | 18 × 22 × 18 | 30.377 L | 42.095 L | 42.095 L |
| 24 | 36 × 44 × 36 | 14.643 L | 38.786 L | 38.769 L |
| 36 | 54 × 66 × 54 | 21.019 L | 37.066 L | 37.037 L |

With tension disabled the range across grids decreased from 15.734 L
to 5.029 L when starting with the sphere. At 36 cells/m the stepped
run took 632 accepted intervals and the sphere took 316. Geometry
changed both flow and step size. These counts cannot establish a
general speedup. The spherical result still changed 4.4% between
24 and 36 cells/m. Partial cells in the spherical run occupied 6.91%,
3.62% and 2.57% of the fluid domain respectively at 0.5 s.

Surface tension had a smaller effect than the starting shape for these
large pockets at these resolutions. At 24 cells/m it changed the stepped
result by 0.104 L. The spherical tension controls at 12 and 24 cells/m
used an independent 48-point integration of the initial gas field.
The 36 cells/m tension control used the Rust initializer. At 12 and
24 cells/m the two initializers reproduced the zero-tension cup volumes
to within 10⁻⁹ L. The coefficient 0.072 N/m follows the existing
capillary tests. All 26 runs used host geometric transport and multigrid
pressure. The largest accepted divergence was under 6 × 10⁻⁸ s⁻¹.
The maximum reported volume change of either phase was under
2.1 × 10⁻¹⁵ m³.

### Radial spread during free rise

Remove the cup and fill the vacated cells with water. Compute the
gas-weighted root mean square distance to the vertical centerline
below y = 16/12 m. Include the within-cell second moment of a uniform
cell average. At 0.4 s the measured region still contains at least
131.81 L of the initial gas in every run.

| Cells/m | Stepped radius | Spherical radius | Gas in original cup region, stepped | Gas in original cup region, spherical |
|---:|---:|---:|---:|---:|
| 12 | 304.0 mm | 279.0 mm | 74.00 L | 80.50 L |
| 24 | 336.9 mm | 288.6 mm | 63.92 L | 80.42 L |
| 36 | 346.5 mm | 290.7 mm | 62.62 L | 79.12 L |

The finer stepped runs spread gas farther sideways even before
accounting for the solid. To compare the full distribution, sum
gas volumes back into the original cells below layer 16. At 0.4 s,
half the sum of absolute differences between neighboring resolutions
in the cup runs was 26.70 then 13.09 L for the stepped charge and
9.75 then 2.66 L for the sphere. The corresponding free-rise values
were 27.71 then 12.14 L and 11.47 then 3.41 L.

Use a fractional sphere when the intended initial shape is spherical.
Retain binary fields when the steps are intentional. These are different
physical initial conditions. The original observations do not determine
which is appropriate for a particular experiment. Additional resolution,
later time histories and an independent measurement of capture are
needed for a reference dataset.

## Independent checks

### Reversible 3D deformation

The [transport test](../../src/voxel_material/transport/geometric/deformation_tests.rs)
uses the sphere and velocity law in
[Cifani, section 2.4.3](https://ris.utwente.nl/ws/portalfiles/portal/16818240/PCifani_phd_thesis.pdf#page=40).
An exactly reversing divergence-free field stretches the sphere and
returns it to its initial position. Face velocities are area averages.
Each half of the test uses 5N equal increments of integrated flow time
for a grid N cells wide. The return error is the integral of the absolute
fraction difference divided by initial sphere volume. A displaced
region contributes both missing and excess fluid, so this error can
exceed one.

| Grid | Scheme | Relative return error |
|---|---|---:|
| 16³ | PLIC | 1.0686 |
| 32³ | PLIC | 0.5408 |
| 32³ | Donor | 1.7636 |

Geometric transport reduced this error by 49.4% on refinement and
by 69.3% against donor transport at 32³. Maximum volume drift was
3.47 × 10⁻¹⁸ m³. The remaining return error is substantial. The
prescribed flow omits pressure and momentum feedback.

### Initial acceleration of a sphere

For a spherical pocket initially at rest in an unbounded fluid the
upward acceleration is `2g (ρ_liquid − ρ_gas) / (ρ_liquid + 2ρ_gas)`.
See [Bothe et al., equation 3.32](https://arxiv.org/pdf/2411.10916#page=10).
The [regression](../../tests/voxel_geometric_buoyancy.rs) uses
independent midpoint quadrature for the initial fraction and averages
the first projected vertical velocities by gas volume. With Rheon's
water and air the analytical result is 19.5492 m/s².

| Cube width in bubble diameters | Cells per diameter | Acceleration, m/s² | Relative error |
|---:|---:|---:|---:|
| 4 | 8 | 17.3187 | 11.41% |
| 6 | 8 | 17.6563 | 9.68% |
| 6 | 16 | 18.9570 | 3.03% |

The box-size control separates some of the effect of finite walls
from the effect of spatial resolution. This comparison tests the
first projection only.

### Coupled rise with surface tension

[Hysing et al., test case 1 and Table XII](https://www.karlin.mff.cuni.cz/~hron/NMMO403/1934_ftp.pdf)
specify a planar rising bubble with moderate deformation. The
[example](../../examples/voxel_rising_bubble.rs) repeats the same
initial disk on four free-slip planes. The domain is 1 × 2 m, the
disk starts at (0.5, 0.5) m with radius 0.25 m, gravity is 0.98 m/s²
and surface tension is 24.5 N/m. Densities are 1000 and 100 kg/m³.
Dynamic viscosities are 10 and 1 Pa·s. The top and bottom are no-slip,
and the vertical sides are free-slip. This is a numerical benchmark
with different properties from the Lab water and air.

The original height stencil switched to filtered normals at a free-slip
end even when all planes were identical. On a grid 24 cells wide this
produced a peak spurious transverse speed of 0.00436 m/s by 0.05 s.
[Capillary curvature](../../src/voxel_material/capillarity.rs) now
repeats the end column when an exact free-slip span qualifies on
geometric runs with no prescribed angle on that axis. The projection
still checks the full residual. The benchmark measured zero transverse
speed through 3 s. Existing donor recordings keep their original
stencil.

Heights and rise speeds use gas-weighted cell centers and face-pair
averages. Peak speed is sampled on every accepted step. Circularity
is the perimeter of an equal-area disk divided by the length of the
linearly interpolated 50% contour. Its minimum is sampled every
0.05 s. The reference row uses the first group in Table XII. The
coarser sampling and contour approximation affect the shape metric.

| Cells across | Height at 3 s, m | Peak speed, m/s | Peak time, s | Minimum circularity |
|---|---:|---:|---:|---:|
| Reference | 1.0813 | 0.2417 | 0.9213 | 0.9013 |
| 16 | 1.09971 | 0.23599 | 1.1000 | 0.8475 |
| 24 | 1.09076 | 0.23824 | 0.9604 | 0.9125 |
| 32 | 1.08602 | 0.23832 | 0.9734 | 0.9096 |
| 40 | 1.08267 | 0.23787 | 0.9356 | 0.9085 |
| 48 | 1.08165 | 0.23925 | 0.9430 | Not sampled |

Halving the requested time step at 40 cells changed final height to
1.08287 m and peak speed to 0.23819 m/s. At 48 cells the height error
was 0.03% and peak speed error was 1.01%. Peak speed did not improve
monotonically. The run at 48 cells predates the contour measurement.
The six runs repeated with contour sampling reproduced the common
fields of the histories exactly.

### Wetting and capillary waves

The [capillarity suite](../../tests/voxel_capillarity_contract.rs)
checks that the same initial hemisphere spreads at 60° and retracts
at 120°. The prescribed angle acts on the outer wall curvature. A
cancelled trial preserves the accepted history. A separate wave test
measured the first equilibrium crossing at 0.146108 s against the
finite-depth linear prediction of 0.141311 s. The 3.39% discrepancy
includes discretization and finite-amplitude effects.

## Reproduction

```sh
cargo test --locked --release --no-default-features --test voxel_sphere_fractions
cargo test --locked --release --no-default-features --test voxel_geometric_buoyancy -- --include-ignored --nocapture
cargo test --locked --release --no-default-features --lib deformation_tests -- --ignored --nocapture
cargo test --locked --release --no-default-features --test voxel_capillarity_contract
cargo test --locked --release --no-default-features --example voxel_rising_bubble -- --include-ignored
cargo run --locked --release --no-default-features --example voxel_rising_bubble -- 40 1
```

The two example arguments are the width in cells and the divisor of
the nominal step `3h²` in benchmark units. Try 2 for a time refinement.
A sample boundary or a stability limit can shorten the step.
