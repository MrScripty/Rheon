# Five pressure-solver experiments

Run these programs directly from Python. They own their arrays, fixtures, checks and dependencies in this directory. The Rheon Cargo workspace, desktop application and native CPU and CUDA backends have no dependency on them. A run prints verified results to standard output.

| Method argument | Computation | Default 3D fixture |
|---|---|---|
| `transform` | Transform each horizontal plane into cosine modes, solve one tridiagonal system through depth per mode, then invert the transform. Retain every mode. | Flat layers at densities of 1,000 and 1.2 kg/m³ |
| `multigrid` | Use a geometric V-cycle to precondition conjugate-gradient corrections. Coarse face conductances reflect the density interface. Use binary64 throughout. | Off-center sphere of density 1,000 in fluid of density 1.2 kg/m³ |
| `mixed` | Use the same hierarchy and stopping rules as `multigrid`. Store the inner hierarchy and perform its corrections in binary32. Recompute the outer residual and accumulate pressure in binary64. | Identical sphere, pressure and predictor |
| `qtt` | Split each cosine-mode index into binary digits. Encode the right-hand side and Laplacian symbol as tensor trains. Perform CG products, sums and dot products on the compressed cores, then reconstruct all voxel pressures. | Uniform density, three distinct known 3D pressure modes |
| `interface` | Solve for pressure divided by density. Use full 3D cosine transforms for the uniform part and GMRES on faces where the density changes. | Same sphere as `mixed` |

See [the interface derivation, matched 128³ trials and pressure reference investigation](alternatives.md).

The [engineering study](engineering.md) extends the interface method to a velocity inlet, pressure outlet and fixed voxel obstacles. It compares the initial projection with Rheon's CPU solver and discusses other approaches for CAD and compressible gas.

## Run

With a Python environment containing NumPy and SciPy, run from the repository root.

```sh
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python3 -B experiments/pressure_128/run.py --size 128 --repeat 3
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python3 -B experiments/pressure_128/objects.py --size 128
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python3 -B -m unittest discover -s experiments/pressure_128
```

Alternatively, uv can supply an isolated script environment using the dependencies declared in the runner.

```sh
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 uv run --no-project --script experiments/pressure_128/run.py --size 128
```

The default size is 32. Select one method with `--method mixed`, for example. For a matched comparison of the tensor train and the direct transform, run each with `--fixture uniform`. The `all` run uses the cases from the table and reverses method order on alternate trials. For a density reversal or a four-cell transition, use `--method interface --fixture bubble` or `--method interface --fixture diffuse`.

## What a passing result establishes

Each fixture is a sealed unit cube with cell-centered pressure and staggered face velocities. The known 3D pressure is used to manufacture a predictor by adding a pressure gradient to a nonzero divergence-free velocity. The pressure RHS comes from the divergence of this predictor. The sphere and layer cases use a reproducible pressure field with both smooth and cell-scale variation. Density stays fixed during each projection.

The integrated pressure stencil has one contribution per internal face, with coefficient `h / face_density`. Each face density is the arithmetic mean of its two adjacent cell densities. These choices follow the [Rheon pressure operator](../../src/operator.rs) and [voxel face-density assembly](../../src/voxel_material/pressure.rs). All methods receive the assembled RHS. The known pressure and divergence-free velocity are used to generate and check the fixture.

Each output line from `run.py` requires all four checks on the reconstructed 3D grid to pass.

| Check | Limit |
|---|---:|
| Relative L2 norm of the full pressure residual | 1e-11 |
| Maximum pressure error after matching the constant gauge | 1e-7 Pa |
| Maximum corrected face-velocity error against the known discrete curl | 1e-8 m/s |
| Maximum actual divergence from the corrected faces at a 0.002 s interval | 1e-8 s⁻¹ |

The tests also exercise a wrong pressure, gauge shifts, multigrid transfer adjointness, and inputs outside the transform and tensor-train assumptions. The rank-16 tensor train rejects a compatible broadband RHS that exceeds its compression tolerance. Its reported core count covers the pressure vector only. Encoding the RHS and symbol, transforming coordinates, reconstructing pressure and verifying the result use dense arrays.

The solve timer includes hierarchy construction or encoding, the linear solve and pressure reconstruction. Fixture generation and final 3D verification run outside that timer. These measurements cover one frozen pressure projection problem per case. Production CPU/CUDA timing, moving-interface timesteps, transport and general 3D flow need separate comparisons.

## Recorded 128³ runs

The original four experiments ran three trials per method on one Intel Core Ultra 9 275HX core with Python 3.12.9, NumPy 2.5.4 and SciPy 1.18.1, with one BLAS thread. All twelve projections passed the four full-grid checks. Times are local observations of the Python prototypes.

| Method | Solve seconds, in trial order | Median | Maximum corrected divergence (s⁻¹) |
|---|---|---:|---:|
| Transform | 0.085, 0.086, 0.091 | 0.086 s | 1.84e-13 |
| Multigrid | 34.452, 32.665, 31.807 | 32.665 s | 1.79e-10 |
| Mixed precision | 21.568, 18.514, 16.850 | 18.514 s | 1.79e-10 |
| Tensor train | 0.860, 0.842, 0.849 | 0.849 s | 7.15e-12 |

On the identical sphere fixture, the mixed-precision and binary64 solves each took 149 V-cycles across seven outer corrections. The median paired speedup was 1.76×, with a range of 1.60–1.89×. The tensor train solved its three-mode fixture in three CG iterations and stored 308 binary64 values in the pressure cores. On that same uniform fixture, a separate direct-transform run had a median solve time of 0.085 s over three trials. The tensor train demonstrated compression on this input, while the direct transform solved it faster.
