# Execution record

2026-12-12. Linux x86-64, Rust 1.92, GCC 12 as the CUDA host compiler
and a GeForce RTX 5090 Laptop GPU. One integration owner preserved
the existing working tree. Exports are local under `.generated/growth/`
and excluded from version control.

## Numerical work

- Added an independent before/after momentum diagnostic on the
  replacement grid. The reaction still integrates each accepted domain
  without adjusting its force by the diagnostic.
- Reproduced the earlier two-way 32-step pressure restart on a 64³
  parent. Its wall CSV matched the prior result byte for byte. Kept
  the same integrator, geometry, tolerances and growth settings for
  pressure-only, balanced transfer and final periodic support.
  Repeated the last case and checked both wall and history CSVs.
- Preserved fine pressures, matched the new shell to the old gauge
  and checked the old face velocities through partial and complete
  growth. Added corrections on fresh boundary pairs and on complete
  periodic lines in the shell. No additional grid arrays or CUDA
  kernels. Both candidates still commit together.
- Compared CPU and CUDA in a separate centered 24³ run, growing four
  times. The same steps expanded. Maximum absolute differences were
  below 5 × 10⁻¹⁶ N in the force columns and 6 × 10⁻¹⁸ Pa in the
  shear components on 3,870 patches. Compute Sanitizer reported zero
  errors in a 24³ incremental run through full 48³ coverage.
- Compared the original and updated one-way growing case and fixed
  two-way case at 16³ with six intervals. The corresponding wall and
  history CSVs matched byte for byte using the same diagnostic columns.

## Reports and verification

- The [force study](../../implementation/voxel-wall-refinement.md#force-balance-during-expansion)
  describes the test and its limitations. Compared all 160 displayed
  intervals, force columns, impulses, growth flags and transfer jumps
  to the CSVs. Exercised run selection, both expansion buttons, keyboard
  controls and maps in Chromium. Checked desktop, 390 px and 320 px
  layouts. Reader tests cover the old schema and invalid transfers.
- All 280 regular tests in the release library and 19 voxel
  integration binaries passed with CUDA and parallel features. The
  separate opt-in integration run passed 31 tests. The refinement
  library filter passed seven tests including the two selected opt-in
  studies. Other long library studies were outside this selection.
- Checked the example and library without default features and the
  desktop with CUDA. Ran Clippy with warnings denied for the library,
  integration tests, example and desktop. The library documentation
  check found existing bracketed notation interpreted as broken links
  and one unlinked URL. Formatted those comments and reran Rustdoc
  with warnings denied. Verified formatting and Git whitespace.
- Confirmed the updated viewer opens a prior adaptive history and
  marks the transfer breakdown as unavailable. Six comparison tests
  passed. The first 16-interval sensitivity run stopped before a
  complete history was flushed. The replacement run started at rest
  with a fresh file. Only complete runs enter the results. Compared all
  accepted step indices, times, durations and growth flags between
  the restart and final versions for 26, 32 and 64 accepted steps.
  All matched within each pair. The final study reports both transient
  and integrated discrepancies.
