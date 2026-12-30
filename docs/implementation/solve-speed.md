# CPU solve speed

The filled-box Water/Air projection builds its face weights and Jacobi diagonal
once per pressure solve. Those coefficients occupy the velocity and divergence
scratch arrays until the pressure solve finishes. The stencil walks contiguous
X rows and retains the original six-term sum order. The correction uses the
current attempt's face densities.

The uniform sealed-box Jacobi path uses its existing boundary diagonal table
directly. Each X row looks up the left, interior and right entries once using
its shared Y and Z boundary conditions.

The periodic compressible solver derives the five flux primitive values once
per accepted cell during the first CFL sweep. Every face and retry uses those
values for the current step. The candidate buffer accumulates the flux divergence
before being updated and validated in place. The managed payload is normally
128 bytes per cell.

## Reproduce the CPU measurements

Build both trees with `cargo build --locked --release --features work-observation --example
solve_speed_lab --example cpu_pressure_lab`. The baseline is
`5cfc816c6bee61fa88062a052cd2bb144729ca65`. Copy the example to the baseline
checkout and use independent Cargo target directories. Run the binaries
directly in alternating order. The lab reports each step separately, accepted
time, managed capacity, pressure iterations, attempts and a fingerprint of
accepted fields with selected reports. [Benchmark source](../../examples/solve_speed_lab.rs)

```sh
taskset -c 2-5 target/release/examples/solve_speed_lab voxel 32 4 5 motion
taskset -c 2 target/release/examples/solve_speed_lab gas 32 1 50 acoustic
taskset -c 2-5 target/release/examples/cpu_pressure_lab 32 4 8 adaptive jacobi-pcg-v1
```

The voxel fixture is the CPU Water/Air step using the desktop pressure
tolerances. The motion case starts with a vertical interface transverse to
gravity. The hydrostatic case starts with layers normal to gravity. The rest
case has zero gravity and zero liquid fraction. The gas fixture uses a
periodic acoustic perturbation, with a density and pressure discontinuity in
the shock case. Step timings exclude setup, field fingerprints, rendering and
recording.

Kenoma's CPU direct solver reuses symbolic analysis within a solve
(`07098f58f`). Its CUDA solver keeps the reduced stiffness on the device
(`35e46645`) and profiles the remaining copies (`b12e4aa2`). Rheon's CPU
changes apply the same principle to the fixed data in its own discretizations.
Device residency and faster pressure convergence are separate lines of work
described in the [Rheon GPU roadmap](../research-book/chapters/39-gpu-validation-and-roadmap.md).

## Results

Linux x86-64, Intel Core Ultra 9 275HX, Rust 1.92.0, release optimization
and the pinned Cargo dependencies. Single-worker workloads ran on one
performance core and four-worker workloads on four performance cores. Each
workload has six baseline/candidate pairs. The table reports medians of the
whole-step seconds summed over the listed steps. Speedup uses the median
paired ratio, with the range of observed paired ratios in brackets.

| Workload | Grid | Workers | Steps | Baseline (s) | Candidate (s) | Speedup |
|---|---|---:|---:|---:|---:|---:|
| Water/Air motion | 16³ | 1 | 8 | 0.6350 | 0.1717 | 3.66× [3.53, 3.77] |
| Water/Air motion | 24×16×12 | 1 | 5 | 0.5132 | 0.1290 | 3.97× [3.82, 4.05] |
| Water/Air motion | 36×18×27 | 4 | 5 | 1.5678 | 0.5827 | 2.71× [2.57, 2.87] |
| Water/Air motion | 32³ | 4 | 5 | 3.6941 | 1.1639 | 3.17× [3.00, 3.34] |
| Water/Air hydrostatic | 16³ | 1 | 12 | 0.8548 | 0.2395 | 3.56× [3.32, 3.63] |
| Water/Air rest | 32³ | 4 | 12 | 0.5622 | 0.5569 | 1.02× [0.91, 1.05] |
| Compressible acoustic | 32³ | 1 | 50 | 0.5576 | 0.3072 | 1.82× [1.73, 1.89] |
| Compressible shock | 64×48×1 | 1 | 150 | 0.1357 | 0.0742 | 1.81× [1.75, 1.84] |
| Compressible acoustic | 1×48×24 | 1 | 150 | 0.0499 | 0.0277 | 1.75× [1.55, 2.33] |
| Single-fluid Jacobi, fixed | 24³ | 1 | 16 | 1.1221 | 1.0380 | 1.08× [1.07, 1.11] |
| Single-fluid Jacobi, adaptive | 32³ | 4 | 8 | 1.1923 | 1.1209 | 1.08× [1.05, 1.15] |
| Single-fluid Jacobi, fixed | 16×32×8 | 1 | 16 | 0.3408 | 0.3143 | 1.08× [1.01, 1.12] |
| Single-fluid SGS, observed | 16³ | 1 | 12 | 0.1803 | 0.1794 | 1.00× [0.93, 1.13] |

Every completed pair matched fingerprints of accepted fields and the recorded
diagnostics, the accepted physical time, managed array bytes, and available
attempt and pressure iteration counts. The 40×24×24 Water/Air hydrostatic
fixture hit the same 2,000-iteration pressure limit in both builds. Its
rejection is outside the timing comparison.

The 32³ Water/Air motion case still used 2,194 pressure iterations across five
steps in each build. Its measured gain comes from reducing the work per
iteration.

The independent compressible verifier passed the 16³, 24³ and 32³ acoustic
refinement suite in both builds, checking 171 accepted steps across its full
fixture set. Baseline and candidate exported identical conservative fields
and reports apart from wall-clock fields. The original 8³, 12³ and 20³
acoustic suite reproduced its existing refinement-order rejection in both
builds. [Compressible validation contract](../api/compressible.md#disposable-native-reference-output-v1-and-prospective-refinement)

## Multigrid cycle in single precision

The [multigrid cycle](../../src/pressure/multigrid.rs) of the voxel solver only
proposes the next search direction. The conjugate gradients around it apply the
whole operator, update the pressure and test the residual in double precision. An
error of the cycle can cost iterations, but it cannot change what a solve accepts.
On the CPU the cycle therefore takes a simpler form:

- It works in single precision, which halves the data it has to move. Conductances
  and residuals are scaled to one first, so any units fit.
- The finest level is a level like the others. It leaves out the links that split
  voxels add. The operator around the cycle still has them.
- Every level relaxes the cells of a checkerboard, one color after the other. Both
  colors have their own arrays. A sweep updates one of them in place from the other,
  in plain loops along X without a test per cell.
- The first color starts from zero, so its first sweep needs no neighbors. Right after
  its sweep the second color has no residual, so nobody computes it.
- Edges across the seam of a periodic axis are a short list of their own.

A solve needs about 37 bytes per voxel for the levels, compared to 9 before.

Least of three runs each on four CPU threads of the same laptop, in turns:

| Scene | Iterations before | After | CPU time before (s) | After (s) |
| --- | ---: | ---: | ---: | ---: |
| [Wing](voxel-wing.md), 48 voxels per chord, 1 s | 11.2 | 10.2 | 104 | 97 |
| [Floating box](voxel-float.md), 100 voxels/m, 0.4 s | 20.2 | 19.0 | 54.6 | 45.9 |
| [Pump](voxel-pump.md), 48 voxels, 0.1 turns | 24.4 | 22.5 | 107 | 92 |
| [Stirred tank](voxel-stirred-tank.md), 32 voxels, 0.15 turns | 13.3 | 12.2 | 19.0 | 17.3 |
| [Washer](voxel-washer.md), 64 voxels/m, 0.15 s | 23.4 | 21.6 | 18.8 | 17.4 |

The iterations are the mean of the last solve of each step.
