# Execution record

2026-12-12, Linux x86-64, Rust 1.92, GCC 12 CUDA host compiler and
GeForce RTX 5090 Laptop GPU. One integration owner preserved the
pre-existing working tree. Study exports are local in
`.generated/two-way/` and excluded from source control.

## Implementation

- Split trial prediction from projection while keeping the existing
  candidate arrays and joint commit gate. Added opt-in two-way transfer,
  a predictor change diagnostic and subface checks for growth. No new
  device buffers, CUDA kernels or desktop formats.
- Added a composite momentum audit and optional force histories to
  `voxel_wall_refinement`. The local report validates accepted step
  times and can display pressure, viscous, total and inferred forces
  with growth indicators and a largest-difference control.
- Compared the periodic bracket on 64³ with fixed and adaptive blocks
  against uniform 128³. The new one-way and uniform wall CSVs reproduce
  the earlier incremental exports byte for byte. Repeated all five
  runs with histories and compared their wall exports with the
  original timing pass byte for byte. Checked the assembled report's
  160 intervals, forces, impulses and expansion flags against the CSVs.
  The [study](../../implementation/voxel-wall-refinement.md#two-way-bracket-study)
  includes methods, timings and measured limitations.

## Verification

- The release library and 19 voxel integration binaries passed 278
  regular tests with `cuda,parallel`. The separate run of opt-in
  integration tests passed 31 tests. The release refinement library
  filter passed five tests including two opt-in checks for the bracket
  impulse and CPU/CUDA growth. Other ignored library studies were
  outside this selection.
- Repeated all ten refinement integration tests after extending the
  independent pressure and rate check to all covered interior X faces,
  including fractional apertures. Checked cancellation, transfer,
  hydrostatics, partial periodic seams, full coverage, pressure gauge
  offsets and exterior velocity changes. CUDA Compute Sanitizer
  reported zero errors on a 16³ two-way case growing to 32³.
- Checked the library and example without default features and the
  desktop with CUDA. Ran Clippy with warnings denied for the library,
  tests and example with CUDA and parallel features and separately
  for the desktop, library, example and refinement integration test.
  A range loop in an existing cut-wall verification test used the
  index to access the accumulated areas. Iterated those areas directly
  and reran the affected test. Formatting and Git whitespace checks passed.
- Five comparison-reader tests passed. Checked the no-history report
  and history controls in Chromium including keyboard access, run
  selection, a jump to an expansion step and 320 and 390 pixel widths.
  The example rejects duplicate flags, uniform feedback, output path
  collisions and overwriting existing history files.
