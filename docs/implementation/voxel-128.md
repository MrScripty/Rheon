# Running and checking the 128³ voxel solver

The filled, incompressible voxel solver can advance 2,097,152 cells around
immersed objects. The [desktop guide](../../src/bin/desktop/README.md#run-a-128³-voxel-scene)
covers creating a scene, setting a recording budget and reopening the fields.
For a high density contrast in a sealed domain, start with **CPU multigrid PCG**.
Existing runs and constructors retain their selected method.

## Open the sample in the desktop

The [compressed draft](../../examples/scenes/water-air-box-128.json.gz)
is a 1 m cube with a water patch, air, a fixed box and Earth gravity.
From the repository root, extract it and launch the app.

```sh
gzip -dk examples/scenes/water-air-box-128.json.gz
cargo run --release --locked --features desktop --bin rheon-desktop
```

In **Scene → Draft → Initial contents → Draft file**, enter
`examples/scenes/water-air-box-128.json` and choose **Load draft**.
Choose **Disable emitter for contents** if prompted. Select **CPU multigrid
PCG** under **Pressure solver**, then **Use 1 interval · 81 MiB/record**
if the current record cap is too low. The default 1,024 MiB database cap
is sufficient. Choose **Simulate contents**. The draft stores the physics and initial
paint. Pressure backend and recording budgets are execution choices.

![Rheon desktop showing the accepted water patch and the outline of the fixed box](voxel-128-desktop.png)

A native Linux run under Xvfb with Mesa software rendering advanced 1 ms
in 57 pressure iterations. Maximum corrected divergence was 4.27e-11 s⁻¹.
The initial and accepted publications occupied a 151,969,792-byte SQLite
archive. Loading the draft in a fresh desktop process and repeating the
step reproduced all 11 stored field payloads byte for byte. This painted
draft differs from the timing fixture below.

## Reproduce the pressure comparison

```sh
cargo build --locked --release --features parallel --example solve_speed_lab
target/release/examples/solve_speed_lab voxel-mg 128 6 3 obstacle
target/release/examples/solve_speed_lab voxel-mg 128 6 1 mirrored
target/release/examples/solve_speed_lab voxel 128 6 1 mirrored
```

The arguments select solver, grid, requested CPU worker count, accepted steps
and scenario. The lab includes transport, viscosity, gravity, pressure,
load calculation and acceptance in each timed step. Setup, fingerprinting,
rendering and archive I/O are outside the timer. The worker pool applies to
parallel kernels. Several stages and reductions are serial.

The two obstacle cases use a 1 m cube with a fixed 0.25 m box at its centre.
Water occupies half the remaining space. Air occupies the other half.
Gravity acts along negative Y at 9.81 m/s². In `obstacle` water starts at low X.
In `mirrored` air starts at low X so **both methods pin pressure in cell zero**.
The physical step is 0.002 s. Every case requires full residual L2 below
`max(1e-12, 1e-11 × ||rhs||₂)`, predicted and actual divergence at most
`1e-8 s⁻¹`, and at most 2,000 PCG iterations.

### Whole-step comparison

Three alternating release launches per backend on the mirrored case, Intel
Core Ultra 9 275HX, Linux x86-64, Rust 1.92.0, six requested workers. Other
builds were active on this host, so the ranges matter. The field fingerprint
was repeatable within each backend. The two methods take different floating
point paths.

| Method | Iterations | Median seconds (range) | Max divergence, s⁻¹ | True residual L2 | Host arrays, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU Jacobi PCG | 1,534 | 51.23 (44.34–57.85) | 3.34e-10 | 9.03e-13 | 659.38 |
| CPU multigrid PCG | 54 | 9.28 (6.40–12.22) | 2.57e-11 | 9.18e-13 | 677.66 |

The ratio of medians was **5.5×**. Both methods returned a Y pressure force
of −12.0082733118 N. This ratio applies to this particular first step. Demand
on transport, heat transfer, output and convergence varies with the case.

In the water-first `obstacle` run, multigrid accepted three steps to 0.006 s in
168 total iterations. Maximum measured divergence was 5.78e-11 s⁻¹. Both
reported phase masses were unchanged between the first and third steps.
The measured wall times were 10.54, 14.27 and 8.63 s.

### Why the reference matters

CPU Jacobi and CUDA Jacobi keep the original closed-box pressure reference
at cell zero. At 64³ in the water-first case, the original CPU solve exhausted
2,000 iterations. At 128³ CUDA Jacobi also exhausted the iteration budget
on this orientation. In water, the reference can leave an offset of thousands
of pascals in the air field. Subtracting neighbouring pressures then loses
resolution in the phase with the largest inverse-density coefficient.

The [multigrid path](../../src/pressure/multigrid.rs) uses the first lightest
fluid cell in storage order for sealed domains. It restores the missing
component of the **preconditioner input** as the negative sum of the other
components, then subtracts the reference correction on return. These maps
are transposes. Neither operation changes the physical right-hand side.
Pressure outlets keep their prescribed absolute reference. The full residual
always includes every row, and a separate check differentiates the corrected
face velocities before the step is published. Re-reference pressures when
comparing fields across methods or timesteps. The chosen reference can move.

The multigrid hierarchy sums the conductances of all edges crossing each
2 × 2 × 2 block boundary. This is the Galerkin operator for a constant
correction within each aggregate. A periodic seam appears once, a blocked
face contributes zero, and a pressure boundary contributes its diagonal.
On the GPU each descent and ascent uses damped Jacobi with weight 0.9, and the
smallest grid 16 fixed sweeps. On the CPU every level relaxes the cells of a
checkerboard, one color after the other, and the smallest grid gets three sweeps in
each order. The CPU cycle works in [single precision](solve-speed.md). The coarse
correction multiplier is 1.7. The runs below used weight 2/3, multiplier 1.6 and Jacobi sweeps
on every level, so they needed more iterations.
These are preconditioner choices. The fine equations retain the original
face densities and topology. Two fluid regions in the same coarse block can
share a coarse correction, so narrow passages and large aspect ratios may
still converge slowly. The hierarchy reuses storage and rebuilds weights on
each nontrivial projection.

## Geometry and load checks

```sh
cargo test --locked --release --no-default-features --test voxel_solid_mask_contract multigrid_128 -- --ignored --nocapture
cargo test --locked --release --no-default-features --test voxel_multigrid_contract
```

A closed convex cylinder with 256 triangles was previously above the
rasterization limit. The [row clipping implementation](../../src/mesh_collision.rs)
used at most `ny × nz × (nx + triangles)` plane tests, with the original
128 million test ceiling and contact tolerance. The cylinder occupied
321,536 cells. Median time to build the mask was 3.36 ms over nine release
runs after one warmup. This excludes mesh validation and fluid stepping.

With half the cylinder in each phase and gravity along negative Z, the
128³ pressure force was 751.588016170731 N. Displaced **voxel** volume
predicts 751.588016170658 N. Peak face speed was 1.16e-13 m/s, and the
pressure solve took 54 iterations. Array storage including mask and fluid
connectivity was 725,046,480 bytes.

The exact circular cylinder of radius 0.3125 m and height 0.5 m would
displace `π × 0.3125² × 0.5 = 0.15339808 m³` and give 751.96923 N.
The simulated volume is 0.15332031 m³. The combined polygon and voxel
geometry error in buoyancy is therefore **−0.051%** for this placement.
Whole-cell occupancy represents a curved wall as stair steps. CAD accuracy requires
mesh refinement against continuum geometry and the desired load or pressure
loss. Explicit masks support concavities with a clear outer layer and one
connected fluid region. Compressible gas transport remains a
[separate model](../api/compressible.md#nonreacting-gas-mixtures).

## CUDA and recording

```sh
RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 cargo test --locked --release --features cuda --test voxel_cuda_pressure_contract cuda_128 -- --ignored --nocapture
RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 cargo test --locked --release --features desktop,cuda --bin rheon-desktop voxel_128 -- --include-ignored --nocapture
```

These commands show the host compiler used with CUDA 12.0 here. A compatible
compiler on PATH can be used without the environment override. The CUDA
build uses one lower-face weight per direction, a boundary diagonal and the
Jacobi diagonal. The stencil and five iteration vectors occupy 160 MiB of
device arrays at 128³, down from 256 MiB for the old layout with its size cap
raised. Runtime and cuBLAS allocations are separate.

An RTX 5090 Laptop GPU ran a 128³ two-liquid heat-transfer channel with an
immersed box, velocity inlet, pressure outlet and periodic Y faces. It took
1,064 iterations with full residual L2 9.54e-13 and actual divergence
7.23e-12 s⁻¹. This experiment used different physics from the CPU timing
fixture. CUDA accelerates pressure and leaves the other timestep stages on
the host.

The desktop workflow test saves and reloads a 128³ thermal draft with a
mask, checks refusal of undersized recording budgets, runs an interval at
zero gravity, reopens the saved revision and decodes the full-resolution
fields. Preview resolution can shrink to fit the selected timeline budget.
One accepted isothermal record needs over 80 MiB before database overhead.

## CUDA multigrid results

The desktop now offers **CUDA multigrid PCG** alongside **CUDA pressure**
(Jacobi). The [device implementation](../../native/cuda/src/multigrid.cuh)
builds the Galerkin hierarchy from the uploaded weights. It performs
restriction, smoothing, interpolation and gauge correction in the solver's
private CUDA stream. The host checks the downloaded result with the full
operator and measures divergence from the corrected velocities. A device
failure returns an error and leaves the last accepted state intact.

Reproduce the following timings in a CUDA-enabled build. This host uses
GCC 12 with CUDA 12.0.

```sh
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12
cargo build --locked --release --features cuda,parallel --example solve_speed_lab
for method in voxel-mg voxel-cuda voxel-cuda-mg voxel-cuda-mg voxel-mg voxel-cuda voxel-cuda voxel-cuda-mg voxel-mg
do
    target/release/examples/solve_speed_lab "$method" 128 6 1 mirrored
done
target/release/examples/solve_speed_lab voxel-cuda-mg 128 6 2 obstacle
```

These are fresh 128³ runs of the same mirrored case and tolerances as
above. All three methods share the same executable. The Core Ultra 9
275HX and RTX 5090 Laptop GPU ran three launches per backend in rotating
order with other project builds paused. Each time includes one accepted
2 ms timestep. Setup, GPU context creation, rendering, field hashing and
recording are outside the timer.

| Method | PCG iterations | Median seconds (range) | Maximum divergence, s⁻¹ | Residual L2 | Device arrays, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU multigrid | 54 | 5.86 (5.81–6.26) | 2.57e-11 | 9.18e-13 | 0 |
| CUDA Jacobi | 1,534 | 4.62 (4.27–4.62) | 3.34e-10 | 9.04e-13 | 160 |
| CUDA multigrid | 54 | 3.59 (3.44–3.96) | 2.92e-11 | 9.81e-13 | 178.29 |

CUDA multigrid reduced median whole-step time by **22% relative to CUDA
Jacobi** and **39% relative to CPU multigrid** in this case. The Y pressure
load was −12.0082733118 N across all three. A V-cycle costs more than one
Jacobi application, and the CPU still advances transport and viscosity.
For a run with water at cell zero (`obstacle`), CUDA multigrid accepted
two steps with 111 total pressure iterations, maximum divergence
4.72e-11 s⁻¹ and zero reported phase mass change between endpoints.

Device numerical arrays use 80 bytes per fine cell and 64 bytes per coarse
cell, 186,946,048 bytes in total at 128³ for multigrid. Runtime, driver and
cuBLAS storage are additional. Both CUDA variants require 691,404,800 host
array bytes in this fixture. In the separate thermal channel above, the
multigrid variant required 54 iterations and reached 2.76e-11 s⁻¹ maximum
divergence. Hardware checks also cover an odd periodic grid with a moving
pressure reference, interruption during pressure, and scratch reuse.

The native desktop replayed the 128³ sample three times with CUDA
multigrid. Each step took 57 iterations and all 11 stored field payloads
matched byte for byte. A CPU-only desktop opened and audited the CUDA
archive. A CPU multigrid rerun differed by at most 1.43e-13 Pa in pressure
and 3.03e-15 m/s in velocity. See the [desktop guide](../../src/bin/desktop/README.md)
for replay controls and the [cut-cell guide](voxel-cut-cells.md) for
fractional CAD geometry in desktop and headless simulations.
