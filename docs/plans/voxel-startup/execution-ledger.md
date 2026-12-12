# Execution record

2026-12-12, Linux x86-64, Rust 1.92, GCC 12 as CUDA host compiler,
GeForce RTX 5090 Laptop GPU. Kept the prior work and exports intact.
The [study](../../implementation/voxel-wall-refinement.md#first-step-pressure-exchange)
gives the commands and measured limits. New exports and the interactive
report are local under `.generated/startup/`.

## Numerical work

- Reproduced the first-interval discrepancy. Probed 0, 1, 2, 3, 4, 6
  and 8 preliminary pairs for 16³, 32³ and 64³ parents with padding
  two and for a 64³ parent with padding four. Used the original
  timestep and instrumented only the trial changes and short run
  length. Selected two passes, retained a zero-pass control and
  removed the temporary instrumentation.
- Reused the solver projection, transport rate and pressure workspaces.
  Verified the covered face identity using independent runs with zero,
  one and two passes for all three momentum methods. Checked first-step
  cancellation, retry from rest, hydrostatic pressure, whole coverage,
  unchanged payload and the single accepted clock.
- Repeated the 32-step fixed and adaptive cases with both settings and
  ran a fresh 128³ reference. Previous zero-pass force histories and
  the uniform history matched across all shared columns. The uniform
  wall file was identical. Separate one-way and uniform CPU histories
  at 16³ matched the previous executable byte for byte.
- Repeated the adaptive comparison with 16 and 64 requested steps.
  Times, step lengths and expansion flags matched the lagged runs for
  all 26, 32 and 64 accepted intervals.
- Compared CPU and CUDA on the 24³ incremental bracket through full
  48³ coverage. Maximum absolute differences were below 4 × 10⁻¹⁶ N
  in the force columns and 4 × 10⁻¹⁸ Pa in the three shear components
  on 3,870 patches. Compute Sanitizer reported zero errors.

## Verification

- Checked the actual report in Chromium. All 160 force table rows and
  all four pairs of history and pressure scores matched the CSVs at
  displayed precision. Exercised run selection, expansion markers,
  first, last and peak buttons, keyboard controls and both maps.
  Checked desktop, 390 px and 320 px widths with histories and in the
  wall-only view. Seven comparison tests passed.
- Checked the no-default-features library and example and desktop with
  CUDA. Clippy and Rustdoc passed with warnings denied. Checked
  formatting, whitespace and rejection of invalid startup arguments.
- The release library and 19 voxel integration targets passed 282
  regular tests with CUDA and parallel features. The separate opt-in
  integration run passed 31 tests. All eight refinement library tests
  passed including two opt-in checks. Other long-running library
  studies were outside this selection.
