# Transient drag, wall shear and turbulence checks

The [production timestep studies](../../src/voxel_material/step/validation.rs)
exercise the incompressible voxel solver. The square bar has an exact
viscous solution. The bracket provides a momentum balance for a fixed
concave part. Taylor–Green decay tests whether the solver captures the
timing and strength of energy loss. These cases do not establish general
engineering accuracy for CAD, turbulent boundary layers or compressible gas.

## Run the studies

Run these CPU commands from the repository root with Rust 1.99.1. The first
includes the larger grids and can take tens of minutes. The second isolates
local cut-wall stresses.

```sh
cargo test --locked --release --lib voxel_material::step::validation -- --include-ignored --test-threads=1 --nocapture
cargo test --locked --release --lib voxel_material::viscosity::cut:: -- --nocapture
```

On x86-64 Linux with a supported NVIDIA GPU and the repo's CUDA toolchain,
run this additional comparison.

```sh
cargo test --locked --release --features cuda --lib bracket_impulse_cuda_parity -- --ignored --nocapture
RAYON_NUM_THREADS=8 cargo test --locked --release --features cuda,parallel --lib centered_cuda_bracket_refinement -- --ignored --nocapture
```

The normal library suite includes the two coarser bar grids and a short
vortex decay. The longer studies check invariants and print measurements.
Read the `meets_one_percent_impulse_criterion` and `meets_peak_criteria`
fields for the engineering targets. A completed test can report a missed
target. These screening tolerances are local choices for this study.

The timestep studies use binary64, unit density, one occupied phase, zero surface
tension, fixed geometry and CPU multigrid unless specified. The two
analytical starting fields are sampled on the staggered velocity faces in
test code. Each subsequent step uses the production transport, viscous
stress and projection. The fixtures do not alter desktop draft or archive
formats.

## Axial flow past a square bar

In a periodic metre cube the bar spans X and covers the square
`1/4 ≤ y,z ≤ 3/4`. The only nonzero velocity is
`u = −cos(2πy) cos(2πz) A(t)` in m/s. It vanishes on all four surfaces
and has zero divergence and zero convective acceleration. Substitution
in the diffusion equation gives `A(t) = exp(−8π²νt)` for ν = 0.05 m²/s.
The pressure gradient vanishes. At transverse position s on each wall
the exact X-directed reaction is `−2πμ cos(2πs) A(t)` Pa. Integrating
four half-metre-wide faces gives `8μ A(t)` N, with μ = 0.05 Pa·s.

The test runs to 0.25 s. At every interval start it reconstructs shear
from the adjacent velocity and half-cell distance, compares the samples
to the exact gradient and checks their integral against the solid load.
Drag errors are relative to the exact instantaneous force. Shear errors
are normalized by the instantaneous peak stress to avoid division near
the corners. Both columns report the worst error over the history.

| Grid | Steps | Drag error | Wall shear error | Largest impulse defect (N·s) |
|---|---:|---:|---:|---:|
| 4 × 8 × 8 | 16 | 2.001% | 2.356% | 1.28e−16 |
| 4 × 16 × 16 | 64 | 0.506% | 0.629% | 6.68e−16 |
| 4 × 32 × 32 | 256 | 0.127% | 0.160% | 1.11e−15 |

Doubling transverse resolution and quartering the timestep reduced both
errors by about four. The fine run met the 0.5% targets. This verifies a
smooth, grid-aligned laminar mode. It does not test pressure drag,
separation or a curved cut wall.

## Bracket impulse

The [example OBJ](../../examples/scenes/cut-bracket.obj) displaces
0.08778 m³. To isolate forces, this study replaces the desktop example's
inlet, outlet and Water/Air distribution with a periodic metre cube of
one fluid initially at rest, μ = 0.001 Pa·s. A uniform 1 m/s² acceleration
drives X flow for 0.0625 s. The baseline uses donor-cell momentum with local transport substeps.

Integrate the reported pressure and shear loads over the accepted intervals.
Independently sum the fluid momentum using the wet cell volume times
density times the average of the two adjacent X-face speeds, including
blocked faces at zero speed. The implied solid impulse is
`J = M a Δt − (P_end − P_start)`. The signed gap is
`(J_pressure + J_shear) / J − 1`. This tests internal consistency between
the reconstructed surface force and a volume integral. It supplies no
external drag coefficient.

| Cells per side | Steps | Pressure (N·s) | Shear (N·s) | Implied J (N·s) | Gap |
|---:|---:|---:|---:|---:|---:|
| 8 | 16 | 3.22572e−3 | 1.46993e−5 | 2.99909e−3 | +8.047% |
| 16 | 16 | 3.73185e−3 | 3.09964e−5 | 3.61929e−3 | +3.966% |
| 16 | 32 | 3.73381e−3 | 3.20201e−5 | 3.62200e−3 | +3.971% |
| 24 | 32 | 4.07344e−3 | 5.45346e−5 | 4.07270e−3 | +1.357% |
| 32 | 32 | 4.14176e−3 | 4.45731e−5 | 4.23908e−3 | −1.244% |
| 48 | 32 | 4.12878e−3 | 1.14155e−4 | 4.21441e−3 | +0.677% |
| 64 | 32 | 4.20560e−3 | 1.08443e−4 | 4.30522e−3 | +0.205% |

Only 48³ and 64³ met the 1% impulse target. At 16³ halving the timestep
barely changed the gap. CUDA multigrid with GPU bulk transport and viscosity
agreed with CPU multigrid to within 1e−8 relative for both impulse components
and the inferred reaction at 16³ over 16 steps. The total is pressure
dominated. The shear impulse more than doubled from 32³ to 48³, then fell
about 5% at 64³. A small total gap gives little assurance about local stress
near the reentrant corner.

### Centered transport on the same bracket

The centered study uses ordinary cut cells without local substeps, the
same forcing and the same 32 intervals. Peak shear is the maximum of
the viscous stage's patch magnitudes over all intervals. Pressure and
shear impulses are the signed X components.

| Grid | Pressure (N·s) | Shear (N·s) | Implied J (N·s) | Gap | Peak shear (Pa) |
|---:|---:|---:|---:|---:|---:|
| 16³ | 3.72301e−3 | 3.20244e−5 | 3.61399e−3 | +3.903% | 0.001519 |
| 32³ | 4.13099e−3 | 4.45790e−5 | 4.23024e−3 | −1.292% | 0.002512 |
| 48³ | 4.11845e−3 | 1.14192e−4 | 4.20594e−3 | +0.635% | 0.007928 |
| 64³ | 4.19702e−3 | 1.08465e−4 | 4.29752e−3 | +0.185% | 0.011731 |
| 128³ | 4.27643e−3 | 1.66817e−4 | 4.45464e−3 | −0.256% | 0.019145 |

**Peak stress remains unresolved.** From 48³ to 64³ the integrated
shear impulse fell 5.0% while the largest local stress rose 48%. From
64³ to 128³ the shear impulse rose 54%, peak stress rose 63% and total
reported impulse rose 3.2%. All three resolutions met the 1% internal
balance check. This does not give a 1% drag accuracy bound.
At 16³ over 16 steps,
CPU and CUDA multigrid agreed within 1e−8 relative on the pressure
impulse, shear impulse, implied impulse and peak stress for both methods.
The current parity test enables GPU bulk transport and viscosity for both schemes.

### Incremental pressure on the bracket

Run the same single-fluid periodic test through 62.5 ms using the
[cut-cell pressure predictor](../../src/voxel_material/README.md#incremental-pressure-experimental).
The pressure solve returns a correction. The reported surface load and
recording use accumulated pressure. The desktop's **Periodic bracket**
is a separate 16³ demonstration with the built-in air properties.

```sh
RAYON_NUM_THREADS=8 cargo test --locked --release --features cuda,parallel --lib -- --ignored --nocapture --test-threads=1 bracket_impulse_cuda_parity incremental_cuda_bracket_refinement
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
for mode in centered incremental
do
    for steps in 16 32 64
    do
        target/release/examples/voxel_wall_refinement cuda-mg 64 uniform --steps="$steps" --momentum="$mode"
    done
done
```

Each grid below took 32 steps. The pressure and shear columns are
X impulses. The signed gap compares their sum with the reaction inferred
from the volume integral above. The last column is the peak reported
by the viscous updates over the run.

| Grid | Pressure (N·s) | Shear (N·s) | Implied J (N·s) | Gap | Peak shear (Pa) |
|---:|---:|---:|---:|---:|---:|
| 16³ | 3.72547e−3 | 3.40221e−5 | 3.61802e−3 | +3.910% | 0.001567 |
| 32³ | 4.13514e−3 | 4.73469e−5 | 4.23701e−3 | −1.287% | 0.002593 |
| 48³ | 4.12578e−3 | 1.21172e−4 | 4.21958e−3 | +0.649% | 0.008181 |
| 64³ | 4.20595e−3 | 1.15040e−4 | 4.31211e−3 | +0.206% | 0.012126 |
| 128³ | 4.29353e−3 | 1.76554e−4 | 4.47876e−3 | −0.194% | 0.019898 |

The 48³, 64³ and 128³ grids met the existing 1% internal balance
criterion. The finest surface total was 8.67 × 10⁻⁶ N·s below the
volume estimate. The two estimates use different discrete operators.
Local volume flux conservation and a small global discrepancy do not
prove exact equality of surface and volume reactions. Relative to
centered SSPRK3 at 128³, pressure impulse increased 0.40%, shear
impulse 5.84% and peak stress 3.93%. Peak stress is still grid sensitive.

At fixed 64³ resolution, repeat with the same spatial operators and
change the number of intervals. All runs reached 62.5 ms without
shortening any requested interval.

| Method | Steps | Pressure (mN·s) | Shear (mN·s) | Peak shear (mPa) |
|---|---:|---:|---:|---:|
| Centered | 16 | 4.19333 | 0.105390 | 11.426 |
| Centered | 32 | 4.19702 | 0.108465 | 11.731 |
| Centered | 64 | 4.19886 | 0.109996 | 11.882 |
| Incremental | 16 | 4.21079 | 0.118188 | 12.230 |
| Incremental | 32 | 4.20595 | 0.115040 | 12.126 |
| Incremental | 64 | 4.20337 | 0.113327 | 12.078 |

Halving the interval from 32 to 64 steps changed peak shear by −0.40%
with incremental pressure and +1.29% with centered pressure. The viscous
impulse changed by −1.49% and +1.41% respectively. There is no consistent
advantage across all loads. Neither method is a physical reference.

Two-layer hydrostatics on an anisotropic 12 × 10 × 8 grid with a
sloping octahedron checks the pressure at each wet cell against
the integrated density head. Four different intervals exercised all
four CPU and CUDA pressure choices. The checks require pressure within
10⁻⁶ Pa, speed below 10⁻⁸ m/s and shear below 10⁻⁸ Pa. At 16³ over
16 intervals, CPU and CUDA multigrid also agreed within 10⁻⁸ relative
on pressure impulse, shear impulse, momentum reaction and peak shear.
The [nested study](voxel-wall-refinement.md#incremental-pressure-comparison)
separates this time integration change from the effect of a coarse outer grid.
The [two-way comparison](voxel-wall-refinement.md#two-way-bracket-study)
holds the pressure method and fine block fixed while varying feedback.
Two [startup pressure exchanges](voxel-wall-refinement.md#first-step-pressure-exchange)
reduced the adaptive run's first-step surface force difference from
+0.9995 to −0.0017 mN relative to uniform 128³. The discrepancy in
the integrated pressure impulse increased. Inspect both measures.
The [expansion study](voxel-wall-refinement.md#force-balance-during-expansion)
separates the momentum change during transfer from the force gap
during the following advance.

## Local shear on cut walls

The [local tests](../../src/voxel_material/viscosity/cut.rs) prescribe
velocity on the staggered grid and exercise the viscous operator directly.
On an oblique planar wall, a linear tangential profile recovered all
three traction components, mean magnitude and peak magnitude within
1e−12 Pa. The solid reaction and opposite fluid force agreed within
1e−13 N per component.

On the bracket, sample the manufactured axial profile
`u_z = 4 max(x − 0.42, 0) max(y − 0.42, 0)` in SI units with μ = 0.2 Pa·s.
It vanishes on both inner walls at x or y = 0.42 m. The other horizontal
coordinate s ranges from 0.42 to 0.79 m. The exact stress on the solid is
`τ_z = 0.8 (s − 0.42)` Pa. It integrates to 0.0481888 N across the two
walls of height 0.44 m. The analytical profile is linear along each wall,
so its value at a planar fragment's centroid gives its exact area average.

| Grid | Area-weighted RMS | Worst patch | Integrated force error |
|---:|---:|---:|---:|
| 12³ | 10.60% | 28.84% | 10.81% |
| 24³ | 3.54% | 15.11% | 2.29% |
| 48³ | 1.15% | 6.66% | 0.51% |

Both stress errors use the analytical maximum 0.296 Pa as denominator,
including near the zero at the corner. The force error uses the exact
integral. The fixture checks the traction direction, covered area, and
agreement of the reconstructed force with the actual momentum operator.
The manufactured field tests only the two inner walls. It supplies no
accuracy bound on a transient corner peak, a turbulent wake or a new part.
For field export see [cut-cell output](voxel-cut-cells.md#run-a-case).

### Quadratic wall reconstruction

The [optional fit](../../src/voxel_material/viscosity/cut/reconstruction.rs)
uses the actual staggered positions of each velocity component. Fit
three linear and six quadratic terms with zero intercept at the patch
centroid. In grid units the weight is `1/(1 + |dx|²)²`. A streaming QR
factorization solves the overdetermined system. Multiply the normal
derivative by the patch viscosity and remove its normal component.

Only samples outside the supporting plane with two adjacent full cells
of matching viscosity enter the fit. Concave meshes also require a
clear segment from the centroid. The search covers three cells along
each axis and extends to four for a component lacking independent
samples. Require at least ten samples and each absolute triangular
diagonal above one millionth of the largest. This screens deficient
fits and cannot guarantee accuracy on noisy or unresolved fields.
The [export](voxel-cut-cells.md#run-a-case) marks unavailable fits.
The momentum operator, recorded loads and live peak marker still use
the matched viscous stencil.

| Bracket grid | Matched RMS | Fitted RMS | Worst fitted patch |
|---:|---:|---:|---:|
| 12³ | 10.60% | 0.860% | 4.54% |
| 24³ | 3.54% | 0.270% | 2.83% |
| 48³ | 1.15% | 0.0304% | 0.94% |

The fit covered 0.3256 m² at every resolution in this prescribed test.
The linear oblique-plane check also passed to 1e−12 Pa.

For a curved reference, inscribe a regular polygon with 2N sides in
a cylinder of radius 0.25 m. Prescribe axial speed
`4 max(r − 0.25, 0)` m/s with r in metres, μ = 0.2 Pa·s. Compare
traction in the central band 0.375 ≤ z < 0.625 m with the smooth
cylinder value 0.8 Pa. This includes the geometry approximation.
The mesh facets and the Cartesian grid both refine.

| Grid | Facets around circumference | Matched RMS | Fitted RMS |
|---:|---:|---:|---:|
| 16³ | 32 | 3.58% | 1.74% |
| 32³ | 64 | 2.19% | 0.866% |
| 48³ | 96 | 1.54% | 0.595% |

In the short [128³ Water/Air collapse](voxel-cut-cells.md#gpu-momentum-comparison),
25,337 of 25,694 patches supported a fit at 0.75 ms. The other 357
rows had blank fit values. The matched columns agreed with the original
export on every row. Actual wall resolution must be assessed separately.

### Endpoint stress on the simulated bracket

For the 32-interval CUDA refinement above, compare the same inner wall
at x = 0.42 m facing +X. Both estimates cover its full area of 0.1628 m²
at t = 0.0625 s. Values below are magnitudes in mPa at the projected
endpoint. The earlier table reports the maximum over all walls and times
during the viscous update.

| Grid | Matched mean | Fitted mean | Matched peak | Fitted peak |
|---:|---:|---:|---:|---:|
| 16³ | 0.509 | 0.583 | 0.764 | 0.877 |
| 32³ | 0.891 | 1.422 | 1.752 | 2.663 |
| 48³ | 1.092 | 1.798 | 2.219 | 3.669 |
| 64³ | 3.286 | 3.539 | 9.006 | 9.471 |
| 128³ | 4.388 | 5.100 | 15.227 | 17.997 |

Both methods are sensitive to grid spacing. A polynomial fit cannot
recover a missing near-wall velocity profile. Check an area average
over a specified physical region, establish a reference with a resolved
boundary layer and study sensitivity to a finite edge radius before
using peak traction in a design decision.

The [near-wall refinement study](voxel-wall-refinement.md#bracket-measurements)
repeats this case on a 64³ parent with a 2:1 nested grid. At four cells
of padding, the area-weighted relative difference in endpoint shear
vectors across the bracket was 1.412% against the 128³ reference.
The X pressure impulse differed by +3.14%. These are one-way results
for centered transport. With incremental pressure and two-way transfer,
the shear field difference was 0.051% and the pressure impulse differed
by −0.063% against the matching uniform incremental run. These values
include two preliminary pressure exchanges on the first interval.
Check the separate pressure
and shear contributions when choosing the block extent.

## Decaying Taylor–Green vortex at Re = 1600

Use a periodic cube of side 2π, ν = 1/1600, initial velocity
`(sin x cos y cos z, −cos x sin y cos z, 0)` and dimensionless end time 10.
See the [high-order workshop benchmark](https://how5.cenaero.be/sites/how5.cenaero.be/files/2025-01/BS1_TaylorGreenVortexRe1600_0.pdf)
for the flow definition. The incompressible comparison uses the
[van Rees et al. spectral curve digitized by AeroSim](https://docs.aerosim.io/nassu/validation/turbulence/01_taylor_green_vortex_3d/01_taylor_green_vortex_3d.html#dns-reference-data-van-rees-et-al-2011).
Its approximate peak loss rate is 0.01289 at t = 8.86. The screening
criteria are ±10% in rate and ±0.5 in time.

Compute specific kinetic energy as half the sum of squared face speeds
over unique periodic faces divided by the cell count. The initial value
is 0.125. Sample energy every 0.25 units of time and assign the mean
loss rate over each window to its midpoint. The viscous column integrates
the discrete strain dissipation divided by mass. The total energy decrease
also includes transport, projection and time integration effects.

| Grid | Transport | Δt | Energy at 10 | Integrated viscous loss | Peak rate | Peak time |
|---|---|---:|---:|---:|---:|---:|
| 16³ | Donor cell | 1/16 | 0.020534 | 0.003097 | 0.027817 | 0.125 |
| 16³ | Limited linear | 1/16 | 0.046429 | 0.006222 | 0.011145 | 4.125 |
| 16³ | Limited linear | 1/32 | 0.047874 | 0.006370 | 0.011205 | 4.375 |
| 32³ | Limited linear | 1/32 | 0.051566 | 0.010945 | 0.012280 | 5.875 |
| 32³ | Limited linear | 1/64 | 0.052713 | 0.011265 | 0.012325 | 5.875 |
| 48³ | Limited linear | 1/32 | 0.055922 | 0.014713 | 0.012092 | 5.875 |

All donor and limited runs missed the timing target. Halving the timestep
at 32³ changed the limited peak magnitude by less than 0.4% and left
its measured time unchanged. The 48³ limited peak was about 6.2% below
the reference and 2.985 time units early.

### Energy loss by stage

The [centered SSPRK3 method](../../src/voxel_material/README.md#centered-ssprk3-experimental)
uses less dissipative momentum fluxes. The comparison keeps the domain,
viscosity, pressure tolerance, peak criteria and sample times fixed.
For each step, subtract the specific kinetic energies at entry to
viscosity, exit from viscosity and after projection from their respective
preceding values. The unforced test has no intervening gravity or surface
tension work. The actual viscous change differs slightly from the
integrated strain loss above because the finite velocity increment has
a quadratic kinetic energy term. Summed stage losses reproduce the
observed decrease from 0.125 to within 1e−12.

| Grid | Method | Requested Δt | Steps | Transport | Viscous update | Projection | Energy at 10 | Peak rate | Peak time |
|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 16³ | Limited | 1/32 | 320 | 0.065984 | 0.006369 | 0.004773 | 0.047874 | 0.011205 | 4.375 |
| 16³ | Centered | 1/32 | 320 | 9.48e−7 | 0.015344 | 0.007661 | 0.101994 | 0.003490 | 7.625 |
| 32³ | Limited | 1/32 | 320 | 0.052584 | 0.010942 | 0.009907 | 0.051566 | 0.012280 | 5.875 |
| 32³ | Centered | 1/32 | 320 | 1.01e−5 | 0.032384 | 0.014767 | 0.077839 | 0.008448 | 9.875 |
| 48³ | Limited | 1/32 | 320 | 0.039956 | 0.014705 | 0.014417 | 0.055922 | 0.012092 | 5.875 |
| 48³ | Centered | 1/32 | 320 | 2.94e−5 | 0.040197 | 0.019540 | 0.065234 | 0.010910 | 8.875 |
| 48³ | Centered | 1/64 | 640 | 4.89e−6 | 0.045739 | 0.011049 | 0.068207 | 0.011615 | 8.625 |
| 64³ | Centered | 1/32 | 343 | 4.91e−5 | 0.039683 | 0.020002 | 0.065267 | 0.010508 | 8.625 |

At 32³ the limited scheme lost 71.6% of its energy decrease during
transport. Centered transport contributed about 0.02% on the same grid.
The measured centered maximum at 32³ is in the last sample window,
so the actual maximum could occur after the study ends.

At 48³ centered transport met the timing target for both timesteps.
At 1/32 the peak rate was 15.36% low. Halving the timestep reduced
projection loss by 43% and brought the rate to 9.89% below the reference.
That result barely meets both screening criteria.

At 64³, requesting 1/32 required 343 accepted steps, including shortened
steps to satisfy stability limits and hit the exact 0.25 sample times.
Initially this case exhausted the eight retries at interval 151 because
each attempt found a different violating cell. Centered transport now
uses the global volume Courant maximum, with an initial target of 0.475
on regular grids and a hard limit of 0.5. The run reached time 10 with
maximum divergence 1.09e−10. The peak rate was **18.48% low** despite
meeting the timing target. This refinement changes the accepted step
sequence, so it cannot isolate spatial error. Projection accounts for
about a third of the lost energy in this baseline.

### Incremental pressure

The [new predictor](../../src/voxel_material/README.md#incremental-pressure-experimental)
includes pressure work, so compare the sum of predictor and projection
losses as well as the individual stages. The viscous column here is the
actual energy change. Signed entries are losses in specific energy
over t = 0 to 10. Reproduce with the following command.

```sh
RAYON_NUM_THREADS=6 cargo test --locked --release --lib --features parallel voxel_material::step::validation::incremental_ -- --ignored --nocapture --test-threads=3
```

| Grid | Cap | Steps | Predictor | Viscosity | Projection | Final energy | Peak rate | Time |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 16³ | 1/32 | 320 | −7.06e−6 | 0.016186 | 3.57e−5 | 0.108786 | 0.002731 | 8.375 |
| 32³ | 1/32 | 320 | 6.13e−6 | 0.038357 | 6.72e−5 | 0.086570 | 0.008893 | 9.875 |
| 48³ | 1/32 | 326 | 1.03e−5 | 0.051969 | 1.11e−4 | 0.072909 | 0.011826 | 8.625 |
| 48³ | 1/64 | 640 | 8.30e−7 | 0.052272 | 1.98e−5 | 0.072707 | 0.011813 | 8.625 |
| 64³ | 1/32 | 364 | 2.95e−5 | 0.052874 | 1.08e−4 | 0.071989 | 0.011847 | 8.375 |

The two coarsest grids failed the peak-rate screen. The 32³ peak again
fell in the final window. At 48³ both caps met the rate and time criteria.
Halving the cap changed the rate by 0.11% at this sampling interval.
At 64³ the rate was 8.1% low and the peak arrived 0.485 early, close
to the 0.5 time tolerance. Combined predictor and projection loss fell
from about 0.02005 to 0.000137. Maximum divergence was 1.13e−11.
The runs use different accepted step sequences. Finer temporal sampling
and grid refinement are still needed to assess convergence. This
periodic decay test establishes no accuracy bound for a turbulent wake,
a turbulence closure or a CAD wall stress.
