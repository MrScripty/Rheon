# Execution ledger

2026-12-12. Started with the uncommitted 128³ work on f68c1327.
Existing CPU and CUDA Jacobi paths and CPU multigrid remain available.

- D accepted. Device V-cycle, odd periodic grids, pressure outlets, dry
  cells, a changing reference, cancellation, release hardware and full
  residual checks passed. Compute Sanitizer reported no errors in memcheck,
  racecheck or synccheck on the odd changing-reference case and no memcheck
  errors in the 128³ water-first obstacle case. See [measurements](../../implementation/voxel-128.md#cuda-multigrid-results).
- U accepted. Native Xvfb and Mesa sessions on Linux used an RTX 5090 Laptop
  GPU. Three 128³ CUDA runs produced identical archived field bytes. A
  CPU-only cold audit and CPU multigrid rerun agreed within the documented
  tolerances. New RVM16 and frozen input v18 identify CUDA multigrid.
  RVM15/v17 CPU multigrid still round-trips. The desktop shows device bytes
  separately. Recording refuses cut cells before publication.
- G accepted. Seven geometry contracts passed including the large cylinder,
  local closure, a translated anisotropic aperture, analytical second
  moments, bounded allocation, unresolved slivers and disconnected pockets.
- V accepted. The 128³ cylinder and moving water column, the imported OBJ,
  single-face heat and mass transfer, analytical buoyancy, oblique shear,
  open/periodic evolution, exact admission and rollback passed. The
  [cut-cell guide](../../implementation/voxel-cut-cells.md) gives the
  configuration, assumptions and results.
- R accepted. The release core suite ran 915 tests across 108 test binaries
  with 30 opt-in tests skipped. The cut-cell Courant update and strengthened
  endpoint test were checked separately afterward. A hardware release run
  including opt-in tests passed 7 geometry, 13 CUDA pressure, 5 cut-cell
  evolution and 3 multigrid contracts. The desktop passed 319 enabled tests
  and 3 extra CUDA checks. All 27 voxel recording tests passed including
  3 device tests. The CPU-only focused suite passed. Cargo formatting,
  strict Clippy on the affected targets and whitespace checks passed.
