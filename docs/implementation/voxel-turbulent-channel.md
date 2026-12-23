# Turbulent channel flow

**The mean velocity can look accurate while the wall force and
fluctuations are still far off.** On the 32 × 32 × 24 grid in the
reference domain, mean velocity differed from the published profile
by 3.42% RMS. Wall stress was 27.71% low and the streamwise variance
profile differed by 82.77%. These short runs are a diagnostic for
numerical development. They give no uncertainty bound for a turbulent
CAD load.

The [longer GPU study](voxel-channel-transport.md) follows this test
with separate changes to tangential and normal resolution, including
128³, and records momentum fluxes at each height.

The [channel driver](../../examples/voxel_turbulent_channel.rs)
uses the incompressible voxel integrator with a single fluid, centered
transport, two stationary walls and periodic tangential directions.
It can use a fixed mean pressure gradient or maintain a prescribed flow
rate. The [WALE model](voxel-wale-law.md) and the direct pressure method
are optional. They apply only to the uncut channel through Rust.
No CAD defaults, desktop controls or recording formats changed.

## What refinement improves

[Lee and Moser (2015)](https://doi.org/10.1017/jfm.2015.268) provide a
direct numerical simulation (DNS) of a plane channel at friction
Reynolds number 182.088. The [reference and data checks](../../tools/channel_dns.md)
describe the source, interpolation, mesh and scales. Rheon uses a 1 m
half-height, density 1 kg/m³ and a reference friction velocity of
1 m/s. The viscosity is 1/182.088 m²/s. One second here corresponds to
one half-height divided by the reference friction velocity. The target
mean wall stress is 1 Pa, and the prescribed bulk speed is
15.690975649174892 m/s. All comparisons retain the same reference
scale even when the simulated stress changes.

### Matched flow rate and domain

The following cases use 8π × 2 × 3π m, the reference bulk speed,
seed 1, amplitude 1, direct pressure and a maximum requested step
of 0.005 s. They average 6–12 s, including exactly 12 half-second
blocks. The first pair omits subgrid stress. The second uses WALE with
Cw = 0.5. Percentages for velocity and fluctuations are RMS differences
relative to the sampled DNS profiles. The stress column is signed
bias against 1 Pa. Since bulk speed is fixed it is also the bias in
friction coefficient.

| Case | X × Y × Z | Mean U | Variance u′² | Covariance u′v′ | Wall stress |
|---|---|---:|---:|---:|---:|
| matched24 | 24 × 24 × 16 | 5.83% | 89.69% | 53.06% | −40.02% |
| matched32 | 32 × 32 × 24 | 3.42% | 82.77% | 34.83% | −27.71% |
| matchedwale24 | 24 × 24 × 16 | 8.27% | 82.02% | 65.34% | −45.64% |
| boxwale32 | 32 × 32 × 24 | 5.02% | 80.06% | 47.33% | −35.75% |

The finer grid's first sample is 5.69 wall units from the wall.
Tangential cell widths are still about 143 and 72 wall units. The
original reference used 1024 × 192 × 512 points and sampled for
31.9 friction times **after** transition. The measured difference
includes under-resolution, time integration, initial conditions,
sampling and the effect of the turbulence model. Two grids and one
short interval cannot separate these effects or establish an order
of convergence.

A useful wall diagnostic applies the linear wall slope to the first
point of each mean profile. In these units its numerical value in Pa
is U⁺/y⁺. At 32 cells across the gap this gives 0.951 Pa for the
reference velocity and 0.721 Pa for Rheon's accepted velocities.
The actual applied mean was 0.723 Pa. It uses velocities after
advection, before diffusion and pressure correction. The first
difference shows that resolving the near-wall velocity matters even
if the slope rule improves. These probes do not correct the force.

### Smaller domain and a prescribed pressure gradient

Here the domain is 4π × 2 × 2π m. At a fixed drive of 1 Pa/m the bulk
flow can accelerate. The table covers 8–16 s without a subgrid model.
The grids also change the step limit and, for the third row, the
pressure backend. Compare these sensitivity checks with the controlled
pairs above.

| Case | Grid | Step limit | Bulk bias | Wall stress | Friction bias | Mean U | Variance u′² | Covariance u′v′ |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| base16 | 16 × 16 × 16 | 8 ms | +5.31% | 0.929 Pa | −16.19% | 5.03% | 83.29% | 9.55% |
| base24 | 24 × 24 × 16 | 6 ms | +3.84% | 0.958 Pa | −11.12% | 3.84% | 71.28% | 4.89% |
| base32 | 32 × 32 × 24 | 5 ms | +0.76% | 0.979 Pa | −3.57% | 1.18% | 47.30% | 4.91% |

Over 4–8 s, changing from 32 × 32 × 24 to 32 × 48 × 32 reduced mean
velocity error from 1.22% to 1.07%. Streamwise variance error rose
from 38.69% to 46.79%. The wall and spanwise spacings changed while
the streamwise spacing stayed fixed. The step limit fell from 5 to 4 ms.
With WALE at Cw = 0.5 the same change increased mean velocity error
from 2.20% to 2.75% and friction deficit from 13.94% to 16.00%.
The 48-row case gained 0.527 m/s in bulk speed in those four seconds.
It was still developing.

Several checks indicate the flow is still adjusting.

- On base32 the bulk speed rose by 0.169 m/s over 8–16 s. Friction
  bias was −2.55% over 8–12 s and −4.59% over 12–16 s. At fixed
  pressure the mean stress is constrained by the bulk acceleration.
- At 24 × 24 × 16, halving the step limit changed the 4–8 s friction
  bias from −12.20% to −8.09%. Changing the seed from 1 to 43 changed
  the 8–16 s variance error from 71.28% to 67.04%.
- At 16³ the bulk bias rose from +5.31% over 8–16 s to +8.66% over
  20–40 s. Running longer does not remove the coarse-grid error.
- The quiet control keeps the initial profile but removes the
  perturbations. It gives zero resolved shear covariance and drifts
  toward faster parallel flow. Temporal drift can still produce a
  positive streamwise variance.

### Fixed flow rate in the smaller domain

The following cases change only Cw on 24 × 24 × 16 over 8–16 s.
A uniform impulse enforces the target speed at every step. Matching
this speed is an input constraint. The required pressure gradient,
friction and fluctuations are predictions.

| Case | Cw | Mean U | Variance u′² | Covariance u′v′ | Friction bias |
|---|---:|---:|---:|---:|---:|
| flux24 | Off | 2.11% | 59.37% | 8.58% | −8.23% |
| fluxwa25 | 0.25 | 1.39% | 52.17% | 13.69% | −11.09% |
| fluxwale24 | 0.5 | 1.68% | 46.66% | 23.64% | −16.38% |

Adding WALE reduced the difference in streamwise variance here, while
friction and covariance moved farther from the reference. Enlarging the
domain at the same counts without WALE (box24) gave a friction bias of
−40.40%. This also increases cell widths and the wavelengths of the
initial perturbations. A smaller domain can omit large flow structures.
Choosing a coefficient or box by mean velocity alone would be misleading.

## Numerical controls

For fully developed parallel flow at Reτ = 10, the continuum profile
is U(y) = Reτ y(2 − y)/2, with mean Reτ/3. At the cell centres the
discrete equilibrium adds Reτ h²/8 to that profile, where h = 2/Ny.
The driver starts there to check equilibrium preservation. Averaging
these values gives a bulk bias of 2/Ny². The 8, 16, 32 and 64 row
controls measured +3.125%, +0.781%, +0.195% and +0.049% respectively.
The wall stress stayed at 1 Pa and WALE gave zero eddy viscosity.
This test covers straight parallel shear. It has no turbulent mixing.

The channel pressure method uses a real Fourier basis on each periodic
axis and a cosine basis across the gap. It inverts the eigenvalues of
the actual discrete operator with the constant mode removed and checks
the residual and physical divergence. Its dense transforms require
work proportional to the cell count times the sum of the three axis
lengths in cells. Arbitrary cut geometry breaks this separation.

In two 128³ one-step process timings, CPU multigrid took 17.86–18.76 s,
the CPU direct method 7.16–8.14 s and CUDA multigrid 5.45–5.48 s.
They used 207 iterations, one direct correction and 205 iterations
respectively. The largest difference in exported velocity moments from
CPU multigrid was below 1.4 × 10⁻¹² in that step. These are complete
process times on an Intel Core Ultra 9 275HX with an RTX 5090 Laptop
GPU, three Rayon threads and concurrent work. Startup, field setup and
CSV output are included. Measure steady throughput separately for a
chosen case. `cuda-mg` accelerates pressure and bulk viscous stress. The
WALE gradient, advection and statistics still run on the host.

## Sampling and accounting

The [initial field](../../examples/voxel_turbulent_channel/seed.rs)
uses a smoothed Reichardt profile plus the discrete curl of seeded
edge potentials. The perturbations preserve the periodic seams and
zero normal wall speeds. Only initial conditions use the wall law.
The constant-flow option scales the initial velocities to the prescribed
mean and recomputes the uniform drive after advection and viscosity
on every trial. It counts each periodic face once.

The [eddy viscosity field](../../src/voxel_material/viscosity/eddy.rs)
uses staggered normal derivatives and centred cross derivatives with
odd reflection at each wall. The filter width is the cube root of
cell volume. Bulk dynamic viscosity includes ρνt. Wall traction uses
molecular viscosity. Each retry rebuilds the field. A second stress
rejection targets 95% of the new explicit bound. Every trial must still
pass stability, work and projection checks.

[Plane statistics](../../examples/voxel_turbulent_channel/statistics.rs)
use velocities interpolated to cell centres and trapezoidal integration
over accepted times. The [comparison](../../tools/channel_compare.py)
averages raw moments over complete equal-duration blocks, removes the
mean at each height, then reflects the upper wall, reversing the sign
of u′v′. The reference is interpolated at those heights. Errors divide
the RMS difference by the RMS reference at the same points. The
reported variances and covariance contain only resolved fluctuations.
Filtering and sample averaging can remove energy that is present in
the pointwise DNS data.

Wall stress is the mean of the two integrated streamwise reactions
divided by one wall area. The friction coefficient uses twice this
stress divided by density and the square of the time-mean bulk speed.
For half-height H and density ρ, the momentum check is
ρ ΔU_bulk = Δt (mean driving pressure gradient − mean wall stress/H).
Here the drive is positive along the flow. The checker also accounts
for staggered kinetic energy, drive work, viscous dissipation, the
explicit update correction and energy changes in transport and
projection. The latter changes follow from stage differences.
The energy sum checks accounting and cannot establish physical accuracy.

## Replay

Run from the repository root with Python 3.10 or later. The first
command creates an output directory. Fetching the two reference
profiles is the only network step after building the Rust dependencies.

```sh
out=$(mktemp -d)
cargo build --locked --release --example voxel_turbulent_channel
driver=target/release/examples/voxel_turbulent_channel
"$driver" cpu-mg 8 32 8 10 laminar 0 0 .001 .04 2 > "$out/laminar32.csv"
python3 -B tools/channel_compare.py "$out/laminar32.csv"
python3 -B tools/channel_dns.py --fetch "$out/lm180"
for n in 24 32; do
  if [ "$n" = 24 ]; then nz=16; else nz=24; fi
  "$driver" modal "$n" "$n" "$nz" 182.088 rolls 1 1 .005 .5 24 \
    --bulk=15.690975649174892 --full-box > "$out/matched$n.csv"
done
python3 -B tools/channel_compare.py "$out/matched32.csv" --dns "$out/lm180" --start 6
python3 -B tools/channel_report.py "$out" "$out/lm180" "$out"/matched*.csv
PYTHONPATH=tools python3 -B -S -m unittest discover -s tools -p 'test_channel*.py'
```

Open `index.html` in the output directory. The report compares the
last half of each multi-block turbulent history and includes the whole
laminar run in the CSV tables. For a common clock use `sensitivity.csv`
or pass explicit `--start` and `--end` times at block boundaries.
Append `--wale=0.5` to a driver command to enable the model.
Omit `--full-box` for the smaller domain. Omit `--bulk` for a
1 Pa/m drive. Build with `--features cuda,parallel` on a supported system
to use `cuda-mg`. Use `cpu-mg` for CPU multigrid or `modal` for the
CPU channel-only direct solve. For an empty channel, `cuda-fft`
runs the full step on the device and exports a layer momentum budget.
