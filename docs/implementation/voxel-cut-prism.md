# Transient loads on a square prism with inclined cut faces

With the part at 45°, doubling in-plane density from 64 to 128
voxels/m reduced the error in the local viscous force during the
hold from 16.72% to 4.92% RMS. The mean surface drag bias rose from
+2.16% to +5.08%. At 64/m a shear deficit masked part of the excess
pressure load. The shear deficit mostly disappeared at 128/m.

This is a **numerical check of laminar startup at Reynolds number
6.25**. The three-dimensional material solver runs on a 2N × N × 4
grid. The independent calculation uses the symmetry of this particular
flow. The finest grid is 256 × 128 × 4. The study gives no physical
error bound for a three-dimensional CAD wake, a turbulent boundary
layer or a peak stress at a sharp edge.

## How density changes the answer

All rows below use the original position, 512 equal time steps of
0.244140625 ms and centered momentum transport. CPU multigrid runs
through 64/m and CUDA multigrid at 128/m. The percentages are signed
errors in the interval means except for the final column. That column
divides the RMS error in the X component of viscous traction by its
reference RMS over eight wall sections and every interval of the hold.

| Angle | Voxels/m | Ramp drag | Hold pressure | Hold shear | Hold surface drag | Hold momentum drag | Hold local viscous RMS |
|---|---:|---:|---:|---:|---:|---:|---:|
| 0° | 16 | −13.00 | −21.90 | −13.69 | −19.10 | −12.21 | 20.13 |
| 0° | 32 | −7.27 | −3.49 | +8.74 | +0.69 | +5.07 | 9.74 |
| 0° | 64 | −2.80 | −3.98 | +4.71 | −1.01 | +1.91 | 5.48 |
| 0° | 128 | −1.13 | −3.90 | +1.98 | −1.90 | +0.19 | 2.38 |
| 45° | 16 | −15.09 | −11.95 | −41.95 | −22.05 | −40.03 | 49.83 |
| 45° | 32 | −11.80 | +8.02 | −13.46 | +0.79 | −7.38 | 24.68 |
| 45° | 64 | −6.28 | +8.99 | −11.32 | +2.16 | +8.51 | 16.72 |
| 45° | 128 | −1.24 | +7.74 | −0.16 | +5.08 | +2.07 | 4.92 |

The aligned control uses cut geometry even when the walls land exactly
on cell faces. The [earlier box study](voxel-prism-drag.md) uses a
different wall treatment. Rotating the cross section changes its
projected width, so each orientation has its own reference.

Donor cell at 45° and 128/m gave −0.89% ramp bias and +7.73% hold
bias. Its hold pressure bias was +11.18% and shear bias +0.93%.
The centered scheme gave a closer hold load and a larger ramp error.
These measurements leave the production defaults unchanged.

### Time step and position

At 64/m and 45°, 128, 256 and 512 steps give mean hold biases of
+2.10%, +2.14% and +2.16%. Over the same sequence the ramp biases
are −6.21%, −6.25% and −6.28%. At 32/m the hold biases are +0.87%,
+0.82% and +0.79%. Time refinement alone has little effect here.

At 64/m and 128 steps, moving the inclined prism by −¼, 0 and +¼
cell gives hold biases of +1.80%, +2.10% and −0.24% against references
at the corresponding physical positions. The local viscous RMS errors
are 12.06%, 16.78% and 24.72%. The smallest total bias coincides with
the largest local error. Even with no translation, a 56/m run at 128
steps gives +21.16% hold bias. The fractional position of an oblique
wall changes as the grid is refined. Use several densities and offsets
to check the quantity that matters for a design.

## Where the load differs

The inclined 128/m hold gives the following mean X forces in mN.
The fitted reference integrates pressure and symmetric viscous stress
directly and uses the reaction at constrained velocity nodes for the
total. Its two estimates agree to 0.0020% in the hold.

| Estimate | Pressure | Viscous | Drag |
|---|---:|---:|---:|
| Fitted reference | 111.810 | 56.738 | 168.545 |
| Rheon surface | 120.466 | 56.648 | 177.114 |
| Rheon momentum | 111.728 | 60.190 | 172.042 |

The surface estimate integrates pressure and tangential wall stress.
The momentum estimate uses the pressure gradient applied to the
fluid, adds the normal and constrained viscous forces to the shear,
then subtracts signed transport across blocked links. Here those three
additional terms are +3.542, 0 and −0.124 mN before the subtraction.
The applied pressure bias is only −0.074%. The pressure sampled on
the wall warrants a separate check before changing the projection.

Each section combines two mirror patches for a total of 0.125 m².
For the inclined part the sections run from the upstream tip to the
downstream tip. Sections 4 and 5 straddle the two outer corners. They
account for 4.55 mN of the 8.66 mN excess surface pressure load.
Their mean viscous errors are −0.00471 and +0.00641 Pa. For the
aligned part, sections 1 and 2 run from the upstream centre to the
corners, 3 and 4 from the downstream corners to the centre, and
5 through 8 along both horizontal sides in the flow direction.
[Patch splitting](../../examples/voxel_cut_prism/bands.rs) apportions
each mean force by overlap. This conserves the integral and cannot
recover variations inside an individual patch.

## Geometry, time and conservation

Use the [same duct and ramp](voxel-prism-drag.md#geometry-and-clock)
as the box comparison. The 0.25 m square section is centred at
(0.75 + shift / N, 0.5) m and spans a 1 m Z period. A positive shift
in cells moves it downstream. At 45° the section is a diamond with
half-diagonal √2 / 8 m. In the 2 × 1 × 1 m duct the inlet rises from
rest to 0.25 m/s over 62.5 ms and holds for another 62.5 ms. The
outlet has a zero pressure datum. Density is 1 kg/m³ and dynamic
viscosity is 0.01 Pa·s. The Y walls have free slip.

[CutCellGeometry::from_periodic_prism](../../src/cut_cell.rs)
accepts a convex closed extrusion with caps on exactly one pair of
period planes and a cell of clearance on the four remaining sides.
Use the same periodic axis in the simulation. The
[clipper](../../src/cut_cell/prism.rs) splits the cross section at
grid lines once, computes rectangular wall patches including their
second moments and repeats them in every layer. The original caps
contribute neither wall loads nor wall distance. Disconnected fluid
pockets in one cell remain unsupported. For example, a half-cell X
shift at 64/m leaves two separate pockets around the inclined tip.
Ordinary closed mesh clearance rules are unchanged.

This constructor is available in Rust and the example. Desktop
import and RVM17, RVM19 and RVM21 cannot express this periodic
geometry. Recording rejects it before publication. Ordinary fixed
[cut mesh recording](../api/recording.md#fixed-cut-cell-solids)
remains available.

The [span check](../../src/voxel_material/span.rs) requires equal
planes, zero span velocity and compatible material and opening data.
For those inputs, the solver closes the flux correction per plane.
Averaging pressure across the span requires another successful full
residual and divergence check. A small disturbance across the seam
keeps the three-dimensional solve active.

For the baseline [viscous wall rule](../../src/voxel_material/viscosity/cut.rs),
choosing just one of two equally close samples broke reflection
symmetry. On this periodic geometry, share wall area when both
the Euclidean and normal distances agree to roundoff. Each sample
contributes its own nonnegative strain energy to the same force
and stability calculation. At 24/m and 128 steps peak absolute lift
fell from 6.995 × 10⁻⁵ N to 1.530 × 10⁻¹² N. This corrects a symmetry
defect. It also changes the drag. At 64/m and 512 steps the inclined
hold bias went from +0.36% to +2.16%.

The [driver](../../examples/voxel_cut_prism/history.rs) checks the
mass, prescribed inflow, accepted clock, wall force partitions and
impulse balance. The momentum stored using wet half-cell masses and
the integral of aperture-weighted section flux are checked separately.
Over 9,984 accepted steps in 37 runs, maximum divergence was below
1.97 × 10⁻⁹ s⁻¹, peak absolute lift below 2.97 × 10⁻¹¹ N and maximum
momentum defect below 1.23 × 10⁻¹⁶ N·s. For matched inclined cases
at 32/m with 128 steps and 64/m with 512 steps, CPU and CUDA agreed
within 1.80 × 10⁻¹³ N across the six force histories and 16 wall
contributions. The 128/m CPU and CUDA cases use different schemes
or geometry and do not form a matched pair.

## Independent fitted calculation

The [inclined finite elements](../../tools/diamond_fem.py) use velocity
of degree two and pressure of degree one in each element coordinate.
Map the lower half of the domain with `y = t h(x)` for `0 ≤ t ≤ 1` and
`h(x) = 0.5 − max(0, √2 / 8 − |x − centre|)`. The fitted grid has
9d × 2d elements with nodes concentrated near the roof and corners.
A 4 × 4 Gauss rule integrates the volume terms. The mapped stiffness
contains a reciprocal height, so this quadrature is approximate.
Eight-point integration on the split wall segments keeps the full
symmetric stress, including any residual normal viscous stress from
the discrete velocity. The continuum no-slip incompressible solution
has zero normal viscous stress on the straight walls.

The [coupled time integrator](../../tools/prism_reference.py) solves
for endpoint velocity and interval pressure with Crank–Nicolson
viscosity and extrapolated midpoint advection. It checks the solid
reaction against global momentum. The [tests](../../tools/test_diamond_fem.py)
include an accelerating empty duct and prescribed polynomial fields.
The [comparison](../../tools/cut_prism_history.py) averages reference
intervals onto matching production times. It checks the minimum wet
fraction against an independent area integral and rejects mismatched
shapes, offsets or clocks.

At grading 3.5 and 512 steps, the inclined mean hold reaction in mN
is 168.5841, 168.5578, 168.5489 and 168.5452 for d = 12, 16, 20 and
24. At d = 16, doubling the step count gives 168.5575 mN. At d = 12
changing grading from 2.5 to 3.5 moves hold pressure from 111.0464
to 111.7606 mN and viscous force from 57.6686 to 56.8361 mN. The
total changes little. Component and local comparisons have their own
discretization uncertainty. Use d = 24 at the original location and
d = 16 at each translated position, grading 3.5 and 512 steps.

## Reproduce a comparison

The [example](../../examples/voxel_cut_prism.rs) accepts CPU or CUDA
multigrid, an in-plane density from 8 to 128 in multiples of 8, an
even step count, momentum scheme, orientation and optional signed X
shift in cells. The fitted calculation needs NumPy and SciPy. Use a
matching physical shift in metres. A run that shortens the requested
step for stability cannot be used on this clock.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
cargo build --locked --release --features cuda,parallel --example voxel_cut_prism
driver=target/release/examples/voxel_cut_prism
python3 -B tools/cut_prism_reference.py diamond 24 512 --grading 3.5 > fitted.csv
"$driver" cuda-mg 128 512 centered diamond > inclined.csv
python3 -B -S tools/cut_prism_history.py fitted.csv inclined.csv > inclined.json
python3 -B tools/cut_prism_reference.py diamond 16 512 --grading 3.5 --shift-m=-0.00390625 > moved.csv
"$driver" cpu-mg 64 128 centered diamond -0.25 > shifted.csv
python3 -B -S tools/cut_prism_history.py moved.csv shifted.csv > shifted.json
cargo test --locked --features cuda,parallel --example voxel_cut_prism --test voxel_cut_span_contract --test voxel_periodic_prism_contract --test voxel_prism_distance_contract -- --include-ignored
```

The [pressure and velocity comparison](voxel-prism-pressure.md)
uses these same histories as controls. It separates pressure sampling
from field error and tests an opt-in no-slip rule on partly open
faces. The two outer corners still dominate the remaining surface
pressure error. The [open bracket](voxel-inlet-inertia.md) needs a
separate comparison before changing general CAD wall rules.
