# Growth of the separated shear layer

**The predicted layer is already too thin one step height downstream.**
Every mesh and inlet tested here puts the slow edge too high at that
station. By four heights the baseline puts the strongest shear 0.3 H
above its measured position and underestimates its magnitude by 34%.
A traveling inlet disturbance produces measurable temporal stresses
but accounts for little of this difference.

This extends the [intermediate wake sections](voxel-wake-sections.md).
It uses the experimental [graded incompressible solver](voxel-layered.md)
and the [parallel-wall Driver and Seegmiller measurements](voxel-backstep-reference.md).
It does not change the water and air demos or validate loads on CAD walls.

## Measure the growth

Use step height H = 1 m, density 1 kg/m³, reference speed 1 m/s and
Reynolds number 36,000. The inlet is 4 H upstream. The outlet is 14 H
downstream. The baseline uses four X cells per H, 20 layers below the
lip and 64 above, one periodic plane, limited momentum and donor k and
ω advection. The [both-wall inlet](voxel-inlet-gaps.md) supplies
7.599585 m³/s over a span of 1 H.

The [profile comparison](../../tools/backstep_growth.py) uses eight
measured heights from 1.10 to 2 H at the lip and 19 from 0.10 to 2 H
at each downstream station. Average over the span and over the integer
seconds in each 40 s window, excluding the left endpoint. Interpolate
velocity from cell heights and shear from interior edges onto those
measured heights. Use the distance between rising crossings at 20% and
70% of the reference speed for width. Ambiguous or missing crossings
stay blank. Peak shear is the largest positive value at the sampled
heights. The independent CFL3D SSTm results provide U and shear at
three stations. The reference files supply no corresponding CFL3D V.

Across all 19 runs in the last window, the width at 1 H is
0.181–0.195 H and the lower crossing is at least 0.896 H, compared
with 0.856 H measured. At 4 H all modeled peaks lie between
5.39 and 8.13 mPa.

The table uses the last window, 80–120 s. Widths are in H. Shear is
positive for downward transport of X momentum, in mPa. Rheon entries
give the modeled shear. The three-dimensional comparisons below also
account for resolved velocity correlations.

| x/H | Measured width | Rheon | CFL3D | Measured peak | Rheon | CFL3D |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | — | — | — | 1.27 | 1.13 | — |
| 1 | 0.241 | 0.185 | 0.178 | 7.05 | 5.92 | 5.59 |
| 1.5 | 0.299 | 0.232 | — | 6.96 | 6.15 | — |
| 2 | 0.356 | 0.285 | — | 6.89 | 6.53 | — |
| 2.5 | 0.413 | 0.333 | — | 7.42 | 7.46 | — |
| 3 | 0.453 | 0.373 | — | 10.16 | 7.73 | — |
| 4 | 0.531 | 0.446 | 0.430 | 12.02 | 7.96 | 8.09 |
| 5 | 0.643 | 0.524 | — | 11.50 | 7.96 | — |
| 5.5 | 0.704 | 0.566 | — | 10.01 | 7.66 | — |
| 6 | 0.812 | 0.614 | 0.575 | 8.24 | 7.32 | 8.28 |

At 4 H the measured 20% crossing is at 0.528 H, compared with 0.645
in Rheon and 0.635 in CFL3D. The 70% crossing is at 1.059 H, compared
with 1.091 and 1.064 H. Both computations place peak shear at 0.7 H.
The experiment places it at 0.4 H. The estimated downward transport
at lip height, shear minus the product of mean U and V at unit density,
is 44.48 mPa in Rheon and 63.83 mPa in the experiment. At 1 H these
values are 12.88 and 22.98 mPa. Treat the measured V with the
[continuity caveat](voxel-wake-sections.md#compare-the-same-heights-at-each-station).

## Isolate mesh, time and inlet effects

Twelve single-plane runs cross donor and limited momentum with 8 and
20 lower layers. Each combination uses the same 6,480 intervals at
four X cells per H and the same 12,960 half intervals at both four
and eight cells per H. At 4 H with limited momentum and 20 lower
layers, halving the time steps changes width from 0.44615 to 0.44586 H.
Doubling X resolution on that clock gives 0.45430 H and increases peak
shear from 7.97 to 8.13 mPa. With eight lower layers, donor momentum
on the coarser X grid gives a width close to the measurement at 0.538 H
but a peak of just 5.39 mPa. A good width alone can mask transport error.

The remaining seven runs keep the baseline X and Y mesh and standard
clock. All use a periodic span of 1 H. The initial disturbance adds a
divergence-free transverse velocity at startup. The steady axial modes
multiply the initial and incoming U by `1 + A cos(2πk/Nz)` at plane k.
They preserve volume flow but increase incoming axial momentum by the
factor `1 + A²/2`. The last two runs prescribe transverse velocities
at the inlet with a streamfunction on the Y and Z edges,

```text
ψ = (V₀ Lz / 2π) sin²(π(y/H − 1)) sin(2π(z/Lz − f t))   for 1 < y/H < 2
ψ = 0                                                  elsewhere
δV = Δz ψ / Δz,  δW = −Δy ψ / Δy
```

Use V₀ = 0.05 m/s. Adjacent panels use the same edge values so the
increment has zero discrete divergence on the graded mesh. The
[drive](../../examples/voxel_graded_backstep/vortex.rs) takes the
analytic average of the traveling phase over each attempted step
and supplies the same traces to both advection stages through
`advance_with_tangents`. A retry recomputes the phase. Only accepted
steps appear in `inlet_vortex.csv`. Neither drive changes U, k or ω.

The [span analysis](../../tools/graded_growth_span.py) subtracts each
plane's time mean before computing the temporal covariance, then
averages it over planes. The covariance of the plane means describes
fixed spatial variation. These two contributions sum to the covariance
over space and time. The report's combined shear adds the negative of
that covariance to the modeled shear at unit density. The applied
advective flux already carries resolved motion. Adding the same
covariance to that flux would count it twice.

The last two columns give RMS shear in mPa over the 19 heights at
4 H in the final window. A fixed pattern can make the wake visibly
three-dimensional while generating little time variation.

| Planes and inlet | Width/H | Modeled peak, mPa | Fixed RMS | Temporal RMS |
|---|---:|---:|---:|---:|
| 4 uniform | 0.44615 | 7.964 | <0.00001 | 0.00003 |
| 4 initial 0.02 m/s | 0.44615 | 7.964 | <0.00001 | 0.00003 |
| 4 axial 2% | 0.44627 | 7.970 | 0.00107 | 0.00003 |
| 8 axial 2% | 0.44628 | 7.971 | 0.00081 | 0.00003 |
| 4 axial 10% | 0.44933 | 8.107 | 0.02053 | 0.00003 |
| 4 fixed transverse | 0.44593 | 8.056 | 0.04288 | 0.00003 |
| 4 traveling at 0.25 Hz | 0.44629 | 8.001 | <0.00001 | 0.00893 |

Sampling once per second gives four phases per cycle of the imposed
traveling wave. The last window contains ten cycles. These ordered
disturbances and short periodic spans cannot establish convergence
of turbulence statistics. Early temporal fluctuations also contain
startup transients.

## Can a scalar eddy viscosity match both stresses?

The [anisotropy check](../../tools/backstep_anisotropy.py) uses only
the measured mean velocities and second moments. Subtracting the two
normal stresses eliminates the isotropic term. With the chosen units
a nonnegative eddy viscosity would give

```text
N = (uu − vv)/2 = −νt A        A = ∂U/∂x − ∂V/∂y
S = −uv         =  νt B        B = ∂U/∂y + ∂V/∂x
```

Here uu, vv and uv are the measured velocity covariances. At each
interior location, project (N, S) onto the ray along (−A, B), allowing
a separate viscosity at each point. At x/H = 4 and y/H = 0.4, measured
N is +6.985 mPa and S is +12.020 mPa. With A = 0.315 and B = 1.0885
in s⁻¹, matching shear exactly forces N to −3.48 mPa.

Of 119 interior locations, 42 have a normal stress sign conflict and
one has a shear sign conflict across every tested derivative stencil.
Within the 33 points at 20–70% reference speed, these counts are 20
and zero. The 1,716 stencil combinations vary X and Y independently
using local nonuniform quadratics, adjacent secants and wider quadratics
where available. Sign checks include printed precision. They omit
experimental uncertainty and spatial sampling error.

The joint residual norm divided by the measured two-stress norm is
0.620 with centred derivatives. Choosing the smallest or largest
residual separately at each location gives 0.580 to 0.663. Within
the layer the centred value is 0.499. Each knot has equal weight.
Subtracting the traveling case's final temporal stresses before the
fit changes the all-point ratio to 0.6197, keeping the original
denominator. That sensitivity test combines measured gradients with
simulated fluctuations. It is not an error estimate for a full
simulation. A scalar coefficient change alone cannot resolve the
observed sign conflicts on this mean field.

## Reproduce

Use new study and report directories and allow 2 GiB for the data.
The first three commands after creating the workspace fetch pinned
measurements and CFD profiles. Reuse existing inputs for offline work.

```sh
set -eu
work=$(mktemp -d)
python3 -BS tools/backstep_reference.py --fetch "$work/ref"
python3 -BS tools/backstep_wake.py "$work/ref" --fetch
python3 -BS tools/backstep_cfl3d.py --fetch "$work/cfl"
cargo build --locked --release --no-default-features --example voxel_graded_backstep
bin=target/release/examples/voxel_graded_backstep
python3 -BS tools/graded_growth_study.py "$work/ref" "$work/study" --run "$bin" --jobs 5
python3 -BS tools/graded_growth_study.py "$work/ref" "$work/study" --compare "$work/report" --cfl3d "$work/cfl" --jobs 5
python3 -BS tools/backstep_anisotropy.py "$work/ref" > "$work/anisotropy.csv"
python3 -BS tools/backstep_anisotropy.py "$work/ref" --stencils > "$work/stencils.csv"
cargo test --locked --release --no-default-features --example voxel_graded_backstep --test voxel_layered_span --test voxel_layered_balance --test voxel_layered_inlet_modes --test voxel_layered_tangents
python3 -BS -m unittest discover -s tools -p 'test_graded*.py'
python3 -BS -m unittest discover -s tools -p 'test_backstep*.py'
```

Open `report/index.html` locally. Choose a case, window and station.
The [driver](../../tools/graded_growth_study.py) also writes
`stations.csv` (570 rows), `profiles.csv` (10,203 rows) and
`stress_fit.csv` (114 rows). The
[comparison](../../tools/graded_growth_compare.py) checks the inlet,
accepted clock, phases, budgets, overlap with the original stations
and agreement between individual planes and their span means.
With `--growth`, the example requires even X spacing counts per H.
At the lip it samples only above the ledge. No values are extrapolated
through solid cells or across gaps in the measurements.
