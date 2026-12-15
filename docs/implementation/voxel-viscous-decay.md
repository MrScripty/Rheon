# Viscous decay on uniform and locally refined grids

**The finer grids improved velocity accuracy in both analytic tests.**
A periodic pressure correction also removed an artificial sideways impulse.
It made little difference to the velocity error. On the vortex the uniform
grid remains substantially closer to the exact field at the same peak
density. The zero-mean option remains experimental.

The [follow-up study](voxel-tangential-transport.md) separates the
three contributions to the initial acceleration error and tests
new shared flux and shear calculations against these controls.

## What is being tested

Two solutions of the incompressible constant-density momentum equation
evolve through the actual transport, stress and pressure stages. Both
have density 1 kg/m³ and kinematic viscosity ν = 1/256 m²/s. A mean
flow carries spatial variation across both ends of a refined slab.
Neither problem supplies velocity or pressure data during the run.
With periodic boundaries and no forcing, total momentum must remain
constant. The exact kinetic energy decreases at a known rate.

For each problem run either a uniform fine grid or a grid with half
the fine density in each direction and a 2∶1 block occupying the
middle half of X. The block spans Y and Z. Both levels use centered
momentum transport. The nested cases use shared advection, shared
viscous stress and two-way pressure iteration. They retain the
[shared normal viscous increment](voxel-interface-viscosity.md).
Reported densities refer to the fine spacing. The coarse exterior
is part of the comparison. CUDA runs use device multigrid for the
pressure solves and host updates for transport and viscosity.

The measurement is absolute error from the analytic velocity averaged
over each matching face. Compare directly at the accepted physical
time. Interior and periodic velocities receive half the mass of each
adjacent cell. At an artificial end count one half of the exterior
coarse cell on its face and one half of each fine cell on its own
face. Ignore covered parent cells. Divide the sum of the three
mass-weighted squared errors by total physical mass and take the
square root. This gives the RMS vector error. Peak error is the
largest component error. Interface RMS uses just the fine X velocities
on the two end planes, weighted by face area.

### Translating vortex

In a 1 × 1 × 0.25 m periodic box write

```text
X = 2π(x − U t) + 0.37             U = 0.25 m/s
Y = 2πy + 0.23                     A = 0.5 exp(−8π² ν t)
u = U + A sin(X) cos(Y)
v =   − A cos(X) sin(Y)            w = 0
p = ρ A² [cos(2X) + cos(2Y)] / 4 + constant
```

The translation cancels the mean advection in the time derivative.
The nonlinear acceleration has components πA² sin(2X) and πA² sin(2Y)
and is balanced by the pressure gradient. Each fluctuating component
has Laplacian −8π² times itself. This gives the stated exponential
decay and leaves net momentum (0.0625, 0, 0) N·s.

For spacing h in X and Y, averaging each normal velocity over its
face multiplies A by s(h) = sin(πh)/(πh). Opposite differences then
cancel in the discrete divergence. A parent face is the average of
four fine faces. The physical box has mass M = 0.25 kg. The exact
energies are

```text
K_continuum = M [U²/2 + A²/4]
K_sampled   = M [U²/2 + f A²/4]
f_uniform   = s(h)²
f_nested    = [s(h)² + s(2h)²] / 2
```

The two coefficients account for averaging on each grid. Squared
sines and cosines integrate equally on these half-domain slabs.
Comparing with sampled energy removes the initial averaging error.
Comparing with continuum energy retains it.

### Diagonal traveling wave

The second solution occupies a one-metre cube. All three components
vary in all three directions. With wave vector k = (2, −1, 3) in
cycles/m, mean U = (0.375, 0.125, 0.0625) m/s and amplitude
b = (0.125, 0.0625, −0.0625) m/s, take

```text
u(x,t) = U + b exp(−4π² ν |k|² t) sin(2π k·(x − U t) + 0.37)
```

Since k·b = 0, the fluctuating velocity contributes neither divergence
nor self-advection. The pressure is constant. For a face normal to
axis d multiply b_d by the two transverse factors s(k_j h). The
normal difference supplies the third factor in the divergence, so the
three components still cancel. The sampled energy per unit mass is
|U|²/2 plus one quarter of the squared, decayed, face-averaged amplitude.
Use the mean of both sampled energies for the nested grid.

## Pressure transfer with zero mean

The [moment method](voxel-pressure-moments.md) maps fine variations w
to tangential velocities T w on the uncovered coarse grid. The result
can have a nonzero integral. On a complete periodic row of n equal
coarse faces define

```text
P q = q − (Σ qᵢ / n) 1.
```

This is the orthogonal projection onto zero-mean row velocities.
Subtracting the same constant from each link leaves every local
difference unchanged. The product of a constant and the sum of the
periodic pressure differences is zero. Thus the pressure pairing,
including the reconstructed slope, is unchanged. The removed component
can carry momentum and kinetic energy.

Use P T (w − w_start) for the accumulated change in the coarse
predictor. Apply P after summing the two neighbouring contributions
at each link, once per canonical row. Copy the seam afterward. Use
U_coarse − P T w for the paired energy at each stage, where U_coarse is
the stored velocity. The ordinary moment control uses U_coarse − T w.
The two earlier pressure controls use stored velocity in both columns.

Only a periodic single slab without a solid has this option. Both
transverse axes are complete periodic rows and each active link has
the same mass along the row. Subtracting the same constant on an open
row would alter end fluxes. A wall could interrupt a row, and partial
masses would change the momentum integral. The correction does not
address the normal impulse residual of an incomplete pressure solve.

## Whole-step energy audit

`step_with_periodic_energy` reports momentum and two kinetic energies
before transport, after transport, after viscosity and after projection.
The trial reuses the strain arrays after diffusion to retain the
predictor, and pressure scratch after the interface diagnostics to
accumulate the final returned flux. No extra mesh-sized allocation is
needed. Cancellation or rejection publishes neither the trial velocity
nor its report. Regression tests compare subsequent steps against
a run without the audit.

For each of the two velocity descriptions, let Δu be the change from
the diffused predictor to the accepted endpoint. Record the projection
work W = Σ m Δu·u_end and the nonnegative term Q = Σ m |Δu|²/2.
The pressure stage includes all coarse and fine exchanges. Its net
energy **loss** is Q − W. A uniform periodic pressure gradient does
almost zero work on a solenoidal endpoint. In a nested run, W should
equal the negative of the independently integrated interface residual,
to pressure and floating-point tolerance.

For the stored velocities also check

```text
K_after − K_before
 = (K_transported − K_before)
   − Δt D + W_prescribed + C_explicit
   + W − Q.
```

Here D is the viscous dissipation rate and C_explicit the quadratic
correction for the explicit viscous increment. Prescribed work includes
holding the normal offsets fixed during shared diffusion. The paired
energy has its own measured transport and viscous changes. Applying
the stored strain identity to the paired energy would mix two different
definitions of kinetic energy.

## Measured vortex results

All runs end at 62.5 ms. Fine grids have N × N × 8 cells, or the same
spacing inside the slab. The fine Z count stays fixed because the
solution is independent of Z. The solver and face quadrature remain
three dimensional. The following CPU results use 128 fixed steps of
0.48828125 ms and two additional pressure passes where applicable.

### Final RMS velocity error in mm/s

| N | Uniform | Slope | Gravity split | Moment | Zero mean |
|---:|---:|---:|---:|---:|---:|
| 16 | 0.86576 | 6.48498 | 8.81084 | 6.95463 | 6.95463 |
| 24 | 0.38757 | 4.30031 | 6.55950 | 4.42143 | 4.42143 |
| 32 | 0.21911 | 3.21109 | 5.24947 | 3.25014 | 3.25014 |
| 48 | 0.10011 | 2.00254 | 3.57252 | 2.01013 | 2.01013 |
| 64 | 0.06078 | 1.32924 | 2.48299 | 1.33173 | 1.33173 |
| 96 | 0.03744 | 0.66276 | 1.23415 | 0.66309 | 0.66309 |
| 128 | 0.03223 | 0.37962 | 0.66457 | 0.37961 | 0.37961 |

RMS and peak component errors fell at every density increase for all
five methods. Both interface norms also fell for all four nested
methods. The zero-mean method improved by a factor of 18.3 in global
RMS and 38.0 in interface RMS. Its peak component error at 128/m was
3.729 mm/s. Similar RMS values for the last two columns conceal a
large difference in net impulse.

| N | Peak drift, moment (N·s) | Peak drift, zero mean (N·s) |
|---:|---:|---:|
| 16 | 2.02 × 10⁻⁷ | 3.38 × 10⁻¹⁴ |
| 32 | 1.91 × 10⁻⁸ | 1.05 × 10⁻¹⁵ |
| 64 | 2.37 × 10⁻⁹ | 1.94 × 10⁻¹⁵ |
| 128 | 2.11 × 10⁻¹¹ | 1.04 × 10⁻¹⁶ |

Peak drift is the largest Euclidean difference from the initial
analytical momentum over the whole trajectory. The raw transfer
can do work even when the two boundary contributions nearly cancel
in total momentum.

### Where the energy goes

For the 128/m zero-mean case, the exact continuum loss is 590.929 µJ
and the exact sampled loss is 590.632 µJ. The measured change on
stored velocities gives a loss of 593.109 µJ, 0.42% above the sampled
value. The stages account for 0.453 µJ in transport, 590.426 µJ in
viscosity and 2.231 µJ in projection. The last term contains
2.251 µJ of quadratic velocity correction offset by 0.020 µJ of work.

At 64/m increasing the pass count reduces the work in the paired
metric strongly. The same improvement does not extend to viscous
energy accounting on those velocities.

| Passes | Stored work (nJ) | Paired work (nJ) | Paired minus stored viscous loss (nJ) |
|---:|---:|---:|---:|
| 1 | 302.82 | 171.46 | 22.15 |
| 2 | 117.18 | 24.28 | 22.93 |
| 4 | 79.71 | 5.18 | 23.32 |
| 8 | 70.55 | 0.214 | 23.41 |

The extra iterations solve one part of the pressure problem.
They cannot by themselves make the paired metric describe the
kinetic energy used by transport and stress.

### Halving the time step

At each density, keep the end time fixed. Negative sampled energy
error means the final stored kinetic energy is below that of the
exact face averages. Net projection loss is Q − W accumulated over
the trajectory. These runs use the zero-mean method.

| N | Steps | RMS (mm/s) | Sampled energy error (µJ) | Net projection loss (µJ) |
|---:|---:|---:|---:|---:|
| 32 | 8 | 3.17516 | −35.198 | 32.331 |
| 32 | 16 | 3.20784 | −18.583 | 16.094 |
| 32 | 32 | 3.23047 | −10.276 | 7.853 |
| 32 | 64 | 3.24333 | −6.122 | 3.700 |
| 32 | 128 | 3.25014 | −4.045 | 1.615 |
| 64 | 128 | 1.33173 | −2.951 | 2.100 |
| 64 | 256 | 1.33660 | −1.842 | 0.989 |
| 64 | 512 | 1.33910 | −1.287 | 0.434 |
| 128 | 128 | 0.37961 | −2.477 | 2.231 |
| 128 | 256 | 0.38288 | −1.351 | 1.105 |
| 128 | 512 | 0.38476 | −0.788 | 0.542 |

At 128/m the two successive changes in final kinetic energy are
1.126 and 0.563 µJ. The ratio is close to two, consistent with a
first-order time error in this quantity. The velocity RMS actually
increases slightly as the interval decreases. The uniform 128/m
control improves from 0.03223 to 0.01523 mm/s over the same range.
Thus a smaller time step helps with some errors and leaves a large
difference between the grids. It would be misleading to use energy
agreement alone to assign an order to the velocity field.

## Measured wave results

These CUDA multigrid runs use 16 equal steps of 1/2048 s and end at
7.8125 ms. Here N³ denotes the size of the uniform grid. The local
grid uses an (N/2)³ parent plus a block of N/2 × N × N fine cells.
The last two columns give the final momentum error. The wave output
contains no earlier peak.

| N | Uniform RMS (µm/s) | Moment RMS (µm/s) | Zero-mean RMS (µm/s) | Moment drift (N·s) | Zero-mean drift (N·s) |
|---:|---:|---:|---:|---:|---:|
| 16 | 576.93 | 1479.40 | 1479.30 | 9.94 × 10⁻⁹ | 3.40 × 10⁻¹⁶ |
| 32 | 157.47 | 612.52 | 612.43 | 1.74 × 10⁻⁸ | 8.89 × 10⁻¹⁷ |
| 64 | 40.11 | 234.20 | 234.17 | 1.22 × 10⁻⁸ | 7.25 × 10⁻¹⁶ |
| 128 | 9.95 | 85.81 | 85.80 | 3.88 × 10⁻⁹ | 1.00 × 10⁻¹⁵ |

At 128/m the uniform cube uses 2,097,152 cells. Its reported device
arrays occupy 186.95 MB and the nested arrays 116.84 MB. The latter
save 37.5%. These counters omit driver and process overhead. No
timing claim follows. The peak component errors at that density
are 12.77 µm/s on the uniform grid and 702.80 µm/s on the corrected
nested grid. The sampled energy errors are +0.168 and +0.353 µJ.

### Does local refinement improve on the coarse grid?

Compare each nested case to a uniform run at **half** its peak
density. This keeps the exterior X and Y spacing the same. For
the vortex the two uniform runs both have eight Z layers. The
exact solution is constant in Z. The wave uses isotropic cubes.

At 128/m the corrected local vortex has 0.380 mm/s RMS error and
the uniform 64/m control has 0.0608 mm/s. For the wave the errors
are 85.8 and 40.1 µm/s. Even the coarser uniform controls give
smaller errors in these two comparisons. Each grid is scored
against its own exact face averages. These are smooth solutions
throughout the domain. The ranking need not hold for a flow
with small features concentrated near an object.

## Changing how viscosity acts on small faces

The `damped` mode keeps zero-mean pressure transfer and calls
`enable_subface_viscosity()?` after enabling shared viscosity.
This lets the four fine normal velocities on a coarse face receive
different viscous increments. Both modes continue to exchange
stress across the interface. The vortex runs use 128 fixed steps.

| N | Shared RMS (mm/s) | Damped RMS (mm/s) | Shared interface RMS (mm/s) | Damped interface RMS (mm/s) |
|---:|---:|---:|---:|---:|
| 16 | 6.95463 | 6.80324 | 10.0569 | 8.7245 |
| 32 | 3.25014 | 3.21715 | 3.6299 | 2.7800 |
| 64 | 1.33173 | 1.33328 | 1.0922 | 0.9539 |
| 128 | 0.37961 | 0.38102 | 0.2649 | 0.2576 |

The normal velocity improves at the two end planes at every density,
and the integrated constraint work falls to roundoff. Global RMS
increases slightly at 64 and 128/m. Correcting the normal velocity
alone has limited value for the full field.

For the wave the damped update reduces RMS error by 1.5–2.6% at
16 through 64/m on the original clock. At 128/m the solver reduced
the first 0.48828125 ms step to 0.40079228 ms. The example rejected
this clock change. Repeating **both** modes with 32 steps of
0.244140625 ms to the same end time gives 87.31 µm/s shared and
85.90 µm/s damped. The peak increases from 734.82 to 743.90 µm/s.

## Where the vortex error starts

Use the same half-cell weights to collect errors in each YZ plane
on the first and last accepted steps. The plane widths sum to 1 m.
Integrating the squared component RMS values times each plane width
recovers the full squared RMS. Count the planes within two fine
spacings of either transition at X = 0.25 or 0.75 m, on both sides.
At 128/m these bands cover 6.25% of the volume. Use the same bands
on the uniform grid for comparison.

| Grid at 128/m | Step | RMS (µm/s) | Squared error inside bands | Y share of total squared error |
|---|---:|---:|---:|---:|
| Uniform | 1 | 0.259 | 6.55% | 41.99% |
| Local, shared | 1 | 13.517 | 99.88% | 99.40% |
| Local, damped | 1 | 13.575 | 99.88% | 99.28% |
| Uniform | 128 | 32.23 | 6.51% | 42.15% |
| Local, shared | 128 | 379.61 | 83.16% | 96.98% |
| Local, damped | 128 | 381.02 | 83.14% | 96.99% |

The location and component columns overlap. The two local cases
use the corrected pressure transfer. Their largest component error
starts in the fine cell column next to the upstream transition and
ends next to the downstream transition. Y is tangential to these
boundaries. Improving the interface **normal** error can therefore
leave the dominant error almost untouched. The planes identify the
component and location. Separating the local transport, stress and
pressure increments is still necessary to identify the cause.

## Cross-checks and decision

The main vortex matrix consists of 119 runs with 18,392 accepted
steps. The maximum absolute difference between endpoint pressure
work and the negative interface residual was below 1.96 × 10⁻¹⁶ J
per step in each metric. Accumulated stored energy closed to
2.07 × 10⁻¹⁴ J. Final transverse momentum agreed with integrated
pressure transfer within 9.18 × 10⁻¹⁸ N·s. Budget closure tests
the accounting. The exact velocity and energy tests separately
measure approximation error.

Twenty matched CPU and CUDA trajectories at 16, 32, 64 and 128/m
used the same 128 time steps. At any step, the largest differences
between the reported RMS errors, peak errors and stored energies
were 1.55 × 10⁻¹⁴ m/s, 5.23 × 10⁻¹³ m/s and 1.11 × 10⁻¹⁴ J.
Comparing scalar norms alone cannot establish pointwise agreement.

Keep the standard pressure and viscosity settings. Increasing
voxel density improved velocity accuracy in both smooth problems.
The zero-mean correction removes an unphysical impulse in a
restricted geometry. The local grid still needs better tangential
accuracy at the transition. For these tests a uniform grid is the
better choice when it fits. None of the new tests has an inlet,
a solid, a free surface or turbulent flow. They provide no acceptance
threshold for CAD loads, turbulent drag or wall shear.

## Reproduce

From the checkout with Rust and Python 3.11 or newer, run a small
CPU case. The last command writes the first and final error profiles.

```bash
out=$(mktemp -d)
bin=target/release/examples
cargo build --locked --release --features parallel --example voxel_vortex
"$bin/voxel_vortex" cpu-mg 32 32 zero-mean 2 > "$out/vortex.csv"
python3 -B tools/vortex_decay.py "$out/vortex.csv" > "$out/summary.csv"
"$bin/voxel_vortex" cpu-mg 32 32 zero-mean 2 --profile > "$out/planes.csv"
```

Use a multiple of eight from 16 through 256 and 1 through 4096 equal
steps. The example stops if the solver must shorten an interval.
Use zero passes for `uniform` or 1 through 32 for `slope`, `split`,
`moment`, `zero-mean` and `damped`. To repeat the density table use
128 steps and two passes on the nested grids. For the iteration
study use 1, 2, 4 and 8 passes at 32 and 64/m.

On a CUDA host, use the same backend for all members of a comparison.
The wave accepts 16, 32, 64 or 128 voxels/m with 16 steps by default.
The optional final argument selects 16 or 32 equal steps. For a
CPU wave substitute `cpu-mg` and omit the CUDA feature.

```bash
cargo build --locked --release --features cuda,parallel \
    --example voxel_vortex --example voxel_oblique_wave
for mode in uniform moment zero-mean; do
    "$bin/voxel_oblique_wave" cuda-mg 128 "$mode" > "$out/wave-$mode.csv"
done
python3 -B tools/oblique_wave.py "$out"/wave-*.csv > "$out/cube.csv"
for mode in zero-mean damped; do
    "$bin/voxel_oblique_wave" cuda-mg 128 "$mode" 32 > "$out/pair-$mode.csv"
done
python3 -B tools/oblique_wave.py --steps 32 "$out"/pair-*.csv > "$out/pair.csv"
cargo test --locked --release --features cuda,parallel --lib -- \
    refinement::periodic refinement::energy pressure::transpose
cargo test --locked --release --features cuda,parallel \
    --example voxel_vortex --example voxel_oblique_wave
PYTHONPATH=tools python3 -B -m unittest test_vortex_decay test_oblique_wave
```
