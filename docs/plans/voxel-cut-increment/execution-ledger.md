# Execution record

2026-12-12 on Linux x86-64 with Rust 1.92, GCC 12 as CUDA host compiler
and a GeForce RTX 5090 Laptop GPU. One integration owner kept the
pre-existing solver and desktop changes intact. Local fields and reports
are under `.generated/incremental-pressure/` and excluded from version control.

## Solver and engineering checks

- Matched pressure impulse and velocity correction in the three momentum
  stages. Added accumulated pressure for cut-cell loads, timestep trials,
  spatial growth and saved data. Checked the known hydrostatic head,
  dry rows, torque and buoyancy, midpoint history and cancellation.
- Ran the CPU/CUDA impulse comparison and CUDA multigrid bracket study
  through 128³. Repeated both methods at 64³ with 16, 32 and 64 intervals.
  See the [force and sensitivity tables](../../implementation/voxel-validation.md#incremental-pressure-on-the-bracket).
- Repeated the 128³ reference and growing 64³ case with the new method.
  Matched wall patch geometry and endpoint times against the earlier
  centered runs. Checked the generated report in Chromium. See the
  [block study](../../implementation/voxel-wall-refinement.md#incremental-pressure-comparison).
- Compared host and CUDA bulk on the 128³ Water/Air bracket in both
  orders. All four wall CSVs and non-timing step diagnostics agreed.
  [Commands and timing](../../implementation/voxel-cut-cells.md#incremental-pressure-at-128³)
  identify the parts of the solver included in the comparison.

## CUDA and desktop

- Kept raw CUDA calls in the native provider. The existing synchronous
  foreign call now receives eight validated parameters including the
  face coefficients. The solver reuses completed phase residual scratch
  for the masked previous pressure. No new device allocations are needed.
- Ran five provider checks in an isolated copy of the native crate
  under Compute Sanitizer. Memcheck reported zero errors there and in
  four 16³ collapse steps. Racecheck reported zero hazards in a nested
  run growing through the periodic seams. These checks apply to the
  exercised kernels and do not cover every possible device or input.
- Opened the embedded periodic bracket in a private Xvfb display. Fixed
  the clipped transport label, rebuilt and selected CUDA multigrid. The
  actual app advanced 32 intervals to 62.5 ms. Inspected force history,
  the peak shear location and the completed-step divergence readout.
  The worker tests save and reopen the draft and runs without the source
  mesh. A separate test exercises a CUDA-to-CPU rerun.
- Checked the library and both examples without default features,
  the desktop without CUDA and the release desktop with CUDA.
  Formatting, Git whitespace and Clippy with warnings denied passed for
  the checked targets, including the native provider.

## Test coverage

- The release library and 19 voxel integration binaries with
  `cuda,parallel` passed 274 regular tests. The separate integration
  run passed 31 opt-in tests. The two release library studies selected
  for this change were the bracket parity check and incremental CUDA
  refinement through 128³. Other long library studies were outside
  this test selection.
- The final desktop release build with `desktop,cuda` passed all 330
  regular tests. The 128³ bracket cold-open and CUDA bulk replay checks
  passed separately. The debug desktop voxel filter passed 88 tests.
  An independent particle-emitter lifecycle test exceeded the original
  ten-second worker wait in the debug suite and passed in release.
  After the concurrent builds and studies finished, the isolated debug
  check passed in 9.35 seconds with two Rayon threads. No test timeout
  or solver acceptance threshold was changed.
