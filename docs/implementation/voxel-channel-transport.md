# Momentum transport in a turbulent channel

**A plausible drag value can hide a large error in turbulent fluctuations.**
On the 64 × 32 × 36 grid, friction was 0.51% below the reference
while streamwise velocity variance differed by 46.89% RMS. Refining
across the gap alone moved friction farther from the reference. Measure
the load, fluctuations and local velocity separately.

This extends the [first channel study](voxel-turbulent-channel.md).
The experimental [GPU solver](../../src/voxel_material/step/resident.rs)
handles one fluid with periodic X and Z and two stationary Y walls.
It has no embedded geometry. Keep using the general voxel solver for
parts with cut faces. Neither this benchmark nor its runtime establishes
the accuracy or speed of a turbulent CAD calculation.

## Comparison at fixed bulk speed

The reference is LM180 from [Lee and Moser (2015)](https://doi.org/10.1017/jfm.2015.268).
Use the [source and units](../../tools/channel_dns.md) for the
data checks. Rheon uses the same dimensionless box, 8π × 2 × 3π m,
with fluid density 1 kg/m³, kinematic viscosity 1/182.088 m²/s and
bulk speed 15.690975649174892 m/s. The reference friction velocity
is 1 m/s and the reference wall stress is 1 Pa. All comparisons keep
these scales fixed, even when the simulated stress changes.

Each run lasts 56 s. Record 112 half-second blocks and compare the last
64, from 24 to 56 s. Split this interval at 40 s to check for drift.
Unless specified, use seed 1, roll amplitude 1 and a 3 ms step limit.
The accepted step can be shorter because of advection, diffusion or
the next block boundary. WALE uses Cw = 0.5, the [wall-adapting local
eddy viscosity](voxel-wale-law.md) of [Nicoud and Ducros (1999)](https://doi.org/10.1023/A:1009995426001).

Friction is the signed relative bias in twice the mean of the two wall
stresses divided by density and bulk speed squared. At fixed flow it
equals the relative wall stress bias. The three profile errors are RMS
differences divided by the RMS of the reference. Each row compares
with the DNS profile averaged across the same wall-normal slab. Positive
v points away from the nearer wall after reflection.

| Case | X × Y × Z | Friction | Mean U | Variance u′² | Covariance u′v′ |
|---|---|---:|---:|---:|---:|
| coarse | 32 × 32 × 24 | −26.27% | 2.71% | 84.84% | 33.25% |
| normal | 32 × 48 × 24 | −29.68% | 3.69% | 78.17% | 38.25% |
| tangent | 64 × 32 × 36 | −0.51% | 1.84% | 46.89% | 4.90% |
| both | 64 × 48 × 36 | −11.16% | 1.56% | 44.52% | 13.30% |
| tall | 64 × 64 × 36 | −12.95% | 1.74% | 42.24% | 15.51% |
| medium | 96 × 48 × 54 | +6.91% | 1.16% | 37.10% | 11.33% |
| dense | 128 × 64 × 72 | +10.87% | 0.95% | 26.65% | 15.52% |
| cube128 | 128 × 128 × 128 | +13.62% | 1.25% | 15.29% | 18.10% |
| both_wale | 64 × 48 × 36 | −17.61% | 1.96% | 48.69% | 24.30% |
| medium_wale | 96 × 48 × 54 | −3.64% | 0.85% | 34.66% | 7.31% |
| dense_wale | 128 × 64 × 72 | −1.80% | 0.81% | 21.44% | 4.88% |

The results support refining along the walls as well as across the
gap. WALE reduced the absolute friction error on the two finer
rectangular grids and increased it on 64 × 48 × 36. The grids are
anisotropic. Even at 128³, X, Y and Z spacings are about 35.75, 2.85
and 13.41 reference wall units respectively. Equal counts per axis
give different physical resolutions in this box.

### Sensitivity

- Halving the step limit at 64 × 48 × 36 without WALE changed friction
  bias from −11.16% to −10.61%. Finer grids and WALE need separate
  time studies because their stability limits differ.
- A second phase seed, 43, gave biases of −0.36%, −11.36% and +6.90%
  on the tangent, both and medium grids without WALE. With WALE on the
  both grid the two seeds gave −17.61% and −16.40%. There is one
  realization on each of the largest grids.
- On dense_wale the later 16 s mean drive changed by about −0.008 Pa/m.
  The two variance profiles differed by 0.99% of the reference RMS.
  On coarse they differed by 12.13%. Two intervals only diagnose
  sensitivity. They do not establish stationarity or a confidence bound.
- For a domain check, use `--tile-seed` on both boxes. Restrict the
  [initial curl](../../examples/voxel_turbulent_channel/seed.rs) to
  waves that fit both periodic domains and keep the physical wavelengths
  and voxel widths fixed. On 4π × 2 × 2π m with 32 × 32 × 24 cells
  friction bias was +0.37%. On 8π × 2 × 3π m with 64 × 32 × 36 it was
  −0.16%. This comparison uses repeated initial data. It cannot
  establish domain independence for arbitrary disturbances.

The [sampling comparison](../../tools/channel_sampling.md) integrates
the piecewise-linear reference profile over each slab. It also checks
a point sample at the centre and a pooled variance that includes
variation in mean velocity across the slab. A one-point DNS profile
cannot specify the covariance after averaging a 3D velocity field over
voxels. Interpret the variance discrepancy as a difference in resolved
statistics. At 128³, comparing the variance at the midpoint gives
15.11% error, the slab average gives 15.29% and pooling gives 12.41%.
The difference from the reference includes spatial filtering, numerical error, initial
conditions, sampling and model effects.

## Where the stress goes

Measure each flux at the interface where the discretization uses it.
Positive stress transports X momentum toward decreasing Y. Let σ be
the sum of molecular, modeled and advective stress. The advective
term uses the actual three Runge–Kutta transfers, including their
weights and sign. A covariance evaluated at cell centres after projection
can differ from that flux. The solver obtains modeled stress by
subtracting the molecular contribution from the effective viscous stress.
Both walls carry only the molecular contribution.

For unit density, row height h, acceleration a and row mean U, check

```text
U_after − U_before = Δt [a + (σ_upper − σ_lower) / h] + ΔU_pressure
```

The pressure increment is measured and retained in the balance. After
folding the channel, the lower and upper wall forces contribute with
the same sign. [The analysis](../../tools/channel_flux.py) reconstructs
stress from storage, drive and pressure, starting at the walls. It
also compares with the nominal equilibrium stress 1 − y, where y is
distance from the nearer wall in metres. Agreement with the discrete
balance verifies accounting. The nominal stress comparison measures
physical disagreement with the reference.

Integrate each folded profile by trapezoids and divide by the nominal
integral of 0.5 Pa·m. For the reference use −⟨u′v′⟩ for advective stress
in these units and the remainder of 1 − y for molecular stress.

| 64 rows | Molecular | Modeled | Advective |
|---|---:|---:|---:|
| Reference | 0.2001 | 0 | 0.7999 |
| dense | 0.1996 | 0 | 0.9095 |
| dense_wale | 0.2005 | 0.0166 | 0.7653 |

On 128³ without WALE the molecular and advective integrals were
0.1977 and 0.9388. The difference in the advective term from the
corresponding DNS integral of 0.7999 accounts for most of the excess
stress. The reference uses a one-point covariance and the simulation
uses the transported momentum, so this comparison cannot by itself
distinguish a discretization error from a change in the underlying flow.

Most of the change with WALE is in resolved transport. Simply adding a
modeled stress to a stored unmodeled flow would miss this response.

## GPU implementation and checks

The `cuda-fft` backend keeps staggered velocity, pressure, advection,
viscous stress and reductions on the first CUDA device. It returns
plane sums and scalar diagnostics during a step. The uniform pressure
operator admits an even extension across Y, followed by a real 3D
Fourier transform on Nx × 2Ny × Nz. The [inverse](../../native/cuda/src/channel_pressure.cuh)
uses the discrete stencil eigenvalues, removes the constant mode
and normalizes by twice the physical voxel count. It uses
[NVIDIA cuFFT](https://docs.nvidia.com/cuda/archive/12.0.0/cufft/index.html).
The stepper checks the original pressure residual including the gauge
row, divergence, momentum and work before accepting a trial. Cancellation
and failed trials leave the prior fields and clock available.

The [GPU contract tests](../../tests/voxel_resident_channel_contract.rs)
compare both odd and even rectangular grids against the CPU pressure
modes, including every face and pressure, the applied tractions,
energy and seven plane moments. An independent check uses

```text
u(y,z,0) = sin(π y / 2) [1 + 0.25 cos(2π z / 2.5)],   v = w = 0
```

With no drive, each mode decays by exp(−ν |k|² t) at ν = 0.125 m²/s.
The test also checks the discrete sine eigenvalues at every wall
traction evaluation and the final discrete velocity. The applied
traction uses the velocity before diffusion. On 8 × N × N with
Δt = 1/N² s, integration to 0.125 s gave the following errors.

| N | Final velocity, relative L2 | Peak relative error in applied shear |
|---:|---:|---:|
| 8 | 0.07978% | 0.64131% |
| 16 | 0.01999% | 0.16056% |
| 32 | 0.00500% | 0.04015% |
| 64 | 0.00125% | 0.01004% |

This measures joint space and time refinement of two smooth decay
modes. Turbulent loads require a separate convergence study.

### Runtime

On an Intel Core Ultra 9 275HX and GeForce RTX 5090 Laptop GPU with
three Rayon threads, two 128³ WALE steps of 0.5 ms each took
13.70–16.66 s with CPU pressure modes, 10.26–10.91 s with CUDA multigrid
and 0.99–1.02 s with the resident FFT solver. The test used the same
domain, velocity seed and flow target. Each backend ran twice in
opposite orders. These process times include initialization, GPU setup
where applicable, and CSV output. Other CPU work overlapped some runs.

The resident solver completed a separate 200-step WALE run in 3.55 s.
The full 56 s channel run at 128³ **without WALE** took 560.27 s for
47,444 accepted steps. Its reported device arrays and FFT workspace
used 491,321,384 bytes, excluding driver and context memory.
The different pressure operator and device-resident transport both
contribute to the speed difference. The FFT method cannot be applied
directly to the spatially varying operator around a cut mesh.

## Reproduce

Use Linux x86-64 with a supported CUDA toolkit, cuBLAS and cuFFT.
Choose a compatible host C++ compiler for nvcc. The commands below
use the one installed on the test machine. The reference download is
the only network step in the analysis. Use an existing verified copy
to work offline.

```sh
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12
cargo build --locked --release --features cuda,parallel --example voxel_turbulent_channel
cargo test --locked --release --features cuda,parallel --test voxel_resident_channel_contract -- --include-ignored
run=target/release/examples/voxel_turbulent_channel
out=$(mktemp -d)
python3 -B tools/channel_dns.py --fetch "$out/lm180"
"$run" cuda-fft 128 64 72 182.088 rolls 1 1 .003 .5 112 \
  --bulk=15.690975649174892 --full-box > "$out/dense.csv"
"$run" cuda-fft 128 64 72 182.088 rolls 1 1 .003 .5 112 \
  --bulk=15.690975649174892 --full-box --wale=0.5 > "$out/dense_wale.csv"
python3 -B -S tools/channel_flux.py "$out/report" "$out/lm180" "$out"/*.csv
```

Open `index.html` for the momentum budget and `profiles.html` for
velocity statistics. The profiles view uses the midpoint comparison.
The budget view uses slab averages. Copy this document into the report
as `method.md` for the local method link. Supply `--start` and `--end`
in seconds at block boundaries with an even number of blocks for another window. The report requires
complete, fixed-flow `cuda-fft` histories with equal block durations.

The [resolution study](voxel-channel-resolution.md) uses the same driver
to compare WALE across time steps, independent starts and longer averaging
windows. It also measures fluctuations inside boxes of equal physical size.
