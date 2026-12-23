# Wall stress and grid refinement in three dimensions

**A better slope at the outer wall reduces velocity error throughout
the sealed bracket simulation. It leaves most of the error in shear on
the part.** At 128³, the largest velocity error fell from 37.08 to
12.90 µm/s. RMS shear error on the bracket went from 8.603% to 8.607%.
The change applies to the stationary walls of the box. It is available
for forced single-fluid comparisons and remains off by default.

These are numerical tests against prescribed laminar flows. A measured
open-flow load, a turbulent boundary layer or a moving part would need
a separate validation case. For the current limits see
[engineering readiness](../plans/engineering-roadmap/plan.md#engineering-readiness).

The [embedded wall comparison](voxel-averaged-traction.md) separates
the stress formula from its velocity inputs. It also checks both
wall changes together on the same bracket.

## The same bracket at seven densities

Repeat the [transient bracket](voxel-cut-stokes.md#a-known-solution-with-reversing-flow)
with the same motion, two placements, transport, time steps, wall
patches and reference integrals. In the table only the **outer** wall
uses the new rule. The part uses ordinary cut-wall traction. Use a
1 m cube, CUDA multigrid and bulk viscosity, donor-cell transport,
the original placement and 16 equal steps over 8 ms.

| Voxels/m | Velocity RMS, % | Peak velocity, µm/s | Pressure RMS, µPa | Part shear RMS, % | Peak part shear, µPa | Part shear force RMS, nN |
|---:|---:|---:|---:|---:|---:|---:|
| 32 | 0.1272 | 19.01 | 30.87 | 25.62 | 24.58 | 126.1 |
| 48 | 0.0857 | 19.24 | 22.64 | 17.06 | 17.89 | 225.7 |
| 64 | 0.0710 | 18.27 | 21.80 | 12.12 | 15.59 | 213.8 |
| 96 | 0.0556 | 13.12 | 21.20 | 9.04 | 10.17 | 80.8 |
| 100 | 0.0504 | 12.84 | 21.17 | 5.79 | 8.31 | 41.7 |
| 128 | 0.0529 | 12.90 | 21.23 | 8.61 | 11.29 | 208.6 |
| 132 | 0.0529 | 12.91 | 21.25 | 8.39 | 10.23 | 98.8 |

Every column after density measures error. Relative RMS divides by
the reference RMS over the cycle. The shear fields use patch areas.
Integrated force uses the vector sum of the applied loads before
taking the norm of the error. Cancellation makes it sensitive to the
distribution of errors. At 128³ the error in the pressure reaction
implied by the update was about 2,394 µN with either rule. The error
from reconstructing pressure on the surface fell from 5.39 to 4.82 µN.

* **Same mesh, different outer rule.** Across all 60 pairs the
  quadratic slope reduced RMS velocity error by 26–55%, peak velocity
  error by 25–68% and RMS pressure error by 12–59%. Peak shear error
  on the part rose by 0.017–0.197%. RMS part shear improved in two
  pairs and integrated shear force in 32. These counts include CPU
  controls, both shifts and shorter and longer steps.
* **Finer mesh, matched cuts.** Increasing density from 32 to 132/m
  preserves each plane's position within a voxel. With the new
  exterior rule all three transport and traction combinations at both
  placements reduced peak and RMS velocity and part shear errors and
  RMS pressure error. Integrated shear force error grew by factors of
  3.12 and 1.42 for the planar traction option. It fell for the four
  ordinary traction comparisons. At 100/m the original part aligns
  with the grid. A comparison from 100 to 128/m also changes the cuts.
* **Same mesh, shorter steps.** At 32³, increasing the step count from
  8 to 16 to 32 reduced RMS pressure error from 44.07 to 30.87 to
  26.41 µPa. Part shear error stayed within 25.61–25.64%. At 128³
  with 16 steps, the new velocity peak is the X face at
  (0.625, 0.417969, 0.503906) m, near the bracket at 4.5 ms.
  The original peak was at the outer wall.

## Two velocity averages and a work bound

On a cubic grid let h be the spacing, V the cell volume and μ the
dynamic viscosity. Use the two tangential velocity averages a and b
moving inward from a stationary no-slip wall. Fitting a quadratic
that vanishes on the wall gives an inward slope (3.5a − 0.5b)/h.
The [wall operator](../../src/voxel_material/viscosity/outer.rs)
applies the resulting force only to the first free face and reports
the opposite force on the wall. At k = μV/h² and δ = b − a the load
is k(3a − δ/2). The ordinary half-cell rule gives 2ka.

The new row is nonsymmetric and its individual work can have either
sign. Consider the entire viscous system with mass M and force −Ku.
Let B be the sum of dissipation in the bulk and on the part. Sum
A = Σka², H = Σkδ² and C = Σkaδ over the exterior samples. Then the
power removed from the fluid is D = uᵀKu = B + 3A − C/2.

1. With two complete uniform layers, δ equals the mixed strain times
   h minus the tangential difference of the first normal velocities,
   up to reflection. A mixed edge contributes to at most two such
   samples, including at corners. Each first normal velocity v
   participates in at most four tangential differences and contributes
   2kv² to the normal strain at the wall. Applying (x − y)² ≤ 2(x² + y²)
   to the strain split and to those differences gives
   H ≤ 4B_mixed + 8B_normal ≤ 8B. Each axis has at least four cells.
2. Use the transpose of the ordinary strain map, with the wall input
   √(2k)a replaced by √(2k)(1.5a − δ/4). This gives exactly Ku. The
   squared input norm is B + 4.5A − 1.5C + H/8. Subtracting it from
   3D gives 2B + 4.5A − H/8 ≥ 0.
3. Let L bound the norm of the original symmetric mass-normalized
   operator by absolute row sums. Then ‖Ku‖² in the inverse mass norm
   is at most 3LD. The explicit update changes kinetic energy by
   −Δt D + Δt² ‖Ku‖²/2 in these units. The solver requires
   3LΔt ≤ 1 for the new rule. It also checks the computed correction
   and total work with floating-point allowances.

This is a sufficient limit for the viscous stage only. It can require
a smaller step. The forced step returns an error without advancing the
clock when a limit is exceeded. Retrying at a different step requires
recomputing the mean acceleration.

## Parallel flow in the material solver

The [channel](../../examples/voxel_wall_channel.rs) uses the
[isolated profile](voxel-cut-stokes.md#isolating-the-outer-wall)
with ρ = 2 kg/m³ and μ = 0.002 Pa·s. A gap of 1 m has N cells across
it and 5 × 4 periodic cells in the transverse plane. Only the profile
varies, so rotating the channel or changing its transverse area should
preserve the stress. The example integrates the profile by quadrature.
The [independent check](../../tools/stokes_channel.py) uses
[polynomial moments](../../tools/stokes_wall.py) and one-dimensional
diffusion to reproduce each interval.

For each axis and backend, use 16, 32, 64 and 128 steps at 32, 64
and 128/m, plus 64 and 128 steps at 256/m. All 84 pairs reduced both
peak and RMS velocity error and both wall stress errors. The two
backends gave identical velocity and wall error summaries. The peak
per-step momentum and energy defects stayed below 2.34 × 10⁻¹⁹ N·s
and 1.75 × 10⁻²¹ J. Pressure, transverse motion and divergence
vanished by symmetry. The test checks the full 3D update but leaves
the need for a nontrivial pressure solve.

| Voxels/m | Steps | Peak velocity error, half-cell / quadratic, µm/s | High-wall peak stress error, half-cell / quadratic, µPa |
|---:|---:|---:|---:|
| 32 | 16 | 39.06 / 20.37 | 829.4 / 325.1 |
| 128 | 16 | 40.86 / 13.97 | 248.5 / 19.9 |
| 128 | 128 | 38.30 / 5.91 | 251.7 / 27.4 |
| 256 | 128 | 30.65 / 2.75 | 128.5 / 4.91 |

## Flow with pressure and transverse motion

The [wave test](../../examples/voxel_wall_wave.rs) fills a
1 × 0.5 × 0.5 m channel. The X walls are stationary. Y and Z are
periodic. Pressure is stationary and velocity reverses. Use the same fluid and a 32 ms period. In SI units let

```text
F = x²(1 − x)²
φ = 4π(y + z)
S = sin(φ) + 0.75
U = 0.08 (6π F cos(φ), −F′ S, −0.5 F′ S)
p = x (0.1 + 0.03 cos(φ))
u = sin(2πt/P) U
```

The three derivatives in the divergence cancel and F and F′ vanish
at both walls. Use the [same interval forcing](voxel-cut-stokes.md#a-known-solution-with-reversing-flow)
as the bracket, including advection. The [analytical reference](../../examples/voxel_wall_wave/exact.rs)
integrates polynomials and Fourier modes over the faces, including
the second harmonic of the product. Sample pressure at cell centres
and remove the mean difference. The endpoint comparison covers the
active velocity components and the two tangential stresses per wall
sample. Count each periodic seam once. The applied force error combines
both tangential components on both walls before taking the RMS in time.
It compares post-transport viscous forces to the exact start of each
interval. A separate tangential impulse balance includes the source
and wall reaction. Periodic fluxes cancel in these directions.

For centered transport with 64 equal steps, the values below are
cycle RMS errors. Each pair gives half-cell / quadratic.

| Voxels/m | Velocity, µm/s | Pressure, µPa | Shear, µPa | Shear force, µN |
|---:|---:|---:|---:|---:|
| 16 | 7.862 / 7.879 | 265.66 / 265.62 | 21.992 / 1.374 | 8.1211 / 0.5196 |
| 32 | 2.819 / 2.816 | 128.50 / 128.48 | 11.263 / 0.384 | 4.1217 / 0.1216 |
| 64 | 1.744 / 1.735 | 114.63 / 114.62 | 5.672 / 0.138 | 2.0616 / 0.0137 |
| 128 | 1.570 / 1.566 | 114.00 / 114.00 | 2.735 / 0.124 | 0.9697 / 0.0274 |

The finer grids clearly help the velocity field. Pressure error
levels off at this time step. At 32/m with the quadratic rule,
increasing from 16 to 128 steps reduced RMS pressure error from 445
to 84 µPa while shear error changed from 0.381 to 0.387 µPa.
The integrated load also behaves differently from local stress.
Between 64 and 128/m at 64 steps, the error in the quadratic wall
force doubled even as shear error fell. With donor-cell transport
the shear error itself rose from 0.124 to 0.142 µPa.

With 128 steps the donor-cell shear error fell from 0.119 to
0.095 µPa between 64 and 128/m. In the centered case at 128/m,
doubling the steps from 64 to 128 reduced RMS pressure error from
114.00 to 57.15 µPa, velocity error from 1.566 to 0.808 µm/s
and shear error from 0.124 to 0.067 µPa. Refine space and time
independently before diagnosing a loss of accuracy.

Across all 30 pairs, the new rule reduced both peak and RMS shear
errors and the RMS force error. RMS velocity improved in 24 pairs,
peak velocity in three and RMS pressure in 14. The largest
tangential impulse defect was below 2.16 × 10⁻¹⁹ N·s. Divergence
was below 1.27 × 10⁻¹² s⁻¹.

## Embedded shear on the exact velocity field

The [traction control](../../examples/voxel_cut_stokes/traction.rs)
uses a single source step from rest. Divide the analytical aperture
averages at unit amplitude by Δt = 1/4096 s. Transport and viscosity
act on zero velocity. Reject the comparison if **any accepted velocity**
differs from its target. No pressure iterations were needed in any
of the 32 samples. Maximum divergence was 6.09 × 10⁻¹⁶ s⁻¹ or less.

Evaluate both instantaneous stress rules on this field, independently
of a preceding flow history. Compare patch stresses to the exact
traction at their centroids. Compare the area integral to the
analytical vector force. Integrating the analytical stresses at the
same centroids isolates surface quadrature error.

| Voxels/m | Ordinary RMS, % | Planar RMS, % | Ordinary force error, nN | Planar force error, nN | Quadrature error, nN |
|---:|---:|---:|---:|---:|---:|
| 32 | 25.60 | 63.31 | 178.48 | 210.05 | 0.869 |
| 64 | 12.11 | 28.92 | 304.90 | 1,802.36 | 0.090 |
| 100 | 5.84 | 2.25 | 71.54 | 32.60 | 0.152 |
| 128 | 8.44 | 16.19 | 295.24 | 655.91 | 0.010 |
| 132 | 8.18 | 44.97 | 145.35 | 641.00 | 0.013 |

These rows use the original placement. Force errors are instantaneous
at unit amplitude. The transient table reports cycle RMS errors in the
applied load. With the exact inputs, the planar rule reduced shear RMS
error only for the unshifted 100/m grid among 14 placements and
densities. For ordinary traction the quarter-cell shift gave 26.63%
at 32/m, 8.13% at 128/m and 8.47% at 132/m.

At 128³ the ordinary rule already gives 8.44% error on the prescribed
velocity field, close to the 8.60% from the full cycle. These norms
cannot be subtracted to assign a percentage of error to each source.
Their proximity and the small quadrature error justify testing how
the embedded stress samples the staggered field at cut planes and
edges. For a fixed geometry and vector field, signed patch differences
are needed to separate errors that cancel.

## Reproducing the comparisons

Use CPU multigrid for a short run. These programs publish complete
cycles only. Keep the two bracket files separate because each has its
own set of method names.

```sh
cargo build --locked --release --no-default-features \
    --example voxel_wall_channel --example voxel_wall_wave --example voxel_cut_stokes
bin=target/release/examples
dir=$(mktemp -d)
"$bin/voxel_wall_channel" cpu-mg 32 16 x > "$dir/channel.csv"
"$bin/voxel_wall_wave" cpu-mg 32 32 donor > "$dir/wave.csv"
"$bin/voxel_cut_stokes" cpu-mg --traction 32 0 > "$dir/traction.csv"
"$bin/voxel_cut_stokes" cpu-mg 32 0 16 material > "$dir/base.csv"
"$bin/voxel_cut_stokes" cpu-mg 32 0 16 outer > "$dir/outer.csv"
python3 -B tools/stokes_channel.py "$dir/channel.csv"
python3 -B tools/stokes_wave.py "$dir/wave.csv"
python3 -B tools/stokes_history.py --material "$dir/base.csv" "$dir/outer.csv"
```

For CUDA, replace `--no-default-features` with `--features cuda,parallel`
and `cpu-mg` with `cuda-mg`. The channels use GPU pressure and bulk
strain with host boundary assembly. The parallel case takes zero
pressure iterations. The bracket keeps the
[original backend selections](../../examples/voxel_cut_stokes/material.rs).
The [forced step](../../src/voxel_material/step/forced.rs) checks
the two periodic copies of each acceleration, counts a seam only once
and restores the duplicate velocity. Setting a nonzero acceleration
on a fixed face, inconsistent seam copies or an unsupported wall
layout returns an error. At 256/m and 32 steps in parallel flow,
and at 128/m and 32 steps for the wave, the quadratic stability
number is 1.179648 and the comparison is rejected.

For the bracket use 16 steps on CUDA at both the original and
quarter-cell X placement for each density in the table. Repeat both
placements on CPU at 32/m. At the original placement add CUDA runs
of 8 steps at 32/m and 32 steps at 32, 48 and 64/m. For peak
coordinates use `donor-peaks` and `outer-peaks` at 32, 64 and 128/m
with 16 steps, original placement and CUDA. Each row reproduces the
donor run before the extra columns.

For the wave use both `donor` and `centered` on CUDA. Use 16, 32,
64 and 128 steps at 16, 32 and 64/m, and 64 and 128 steps at 128/m.
Repeat 32/m and 32 steps on CPU for both transport methods. The
[wave checker](../../tools/stokes_wave.py) tests impulse, energy,
time, stress and component error bounds. These output checks cannot
recover the full velocity and pressure fields. Tests of the analytical
integrals use independent quadrature. The
[wall contracts](../../tests/voxel_outer_wall_contract.rs) additionally
cover mixed strain, exact parabolic profiles, wall forces, reversal,
failed steps, cancellation and CUDA parity.

For the exact-input test, run `--traction N SHIFT_CELLS` on CPU at
each of the seven densities and both placements. Repeat on CUDA at
32/m. The stress is evaluated on the host for either backend.
`force_error_n` compares computed and analytical integrated forces,
`sample_error_n` compares the two patch sums, and
`quadrature_error_n` compares the analytical patch sum to the exact
integral. All three are norms. The `donor` label selects ordinary
stress, with transport inactive at rest.
