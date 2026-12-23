# Execution ledger

2026-12-11. P, V, D, G and U in progress. Starting point is the paused
production workspace on f68c1327, including uncommitted model changes.

## Integration evidence

- H satisfied. All ten gas mixture contracts passed, including the stationary
  contact in three orientations, species advection, LLF fallback and the
  independent Sod flux jump. The original LLF branch remains the default.
- P satisfied. The multigrid unit test checks every coarse action against
  restricted fine fluxes and checks positive and symmetric corrections.
  Periodic manufactured error stayed below 6.46e-11 Pa. Cancellation, exact
  budget, a moving box, surface tension, open faces and a concave solid
  passed. Seeded-pressure feature combinations passed the focused tests.
- V, G and D satisfied. [Reproduction and timing evidence](../../implementation/voxel-128.md)
  covers accepted CPU steps, voxelized buoyancy and hardware CUDA. Both wake
  examples also completed a 1 s smoke test with CPU multigrid.
- U satisfied. Xvfb and Mesa software rendering exercised native 128³
  authoring, recording, cold draft reload, replay and archived inspection.
  All 11 field payloads matched on replay. The optimized CPU-only desktop
  passed 318 active tests and the CUDA build passed 319. Both suites
  excluded 15 opt-in checks. Separate targeted runs exercised the 128³
  desktop workflow, CUDA and high-resolution slice rendering.
- The core release suite passed 891 tests across 105 targets, with 24
  ignored by default. Separate 128³ and device runs covered the large
  cylinder, thermal GPU case and GPU contrasts. Strict Clippy passed on
  the core, tests, three examples, and desktop.

The final focused release run included all ten gas mixture tests and both
coupled multigrid contracts. The full core run preceded the additional Sod
interface oracle. Formatting and whitespace checks passed. The [measurement
report](../../implementation/voxel-128.md) records the active limits.

Both optional force recording tests also passed with the final CUDA-linked
release test binary in fresh, isolated SQLite roots. The older 512 MiB
virtual address limit could not map cuBLAS. These targeted runs allowed
4 GiB address space for library mappings, with a 30 s wall limit, 25 s
CPU limit and 8 MiB file limit. They used 39,510 and 49,152 bytes of disk.
The rebuilt release lab reproduced the mirrored 128³ fingerprint
`b7abaceda4c2b5b0` in 54 multigrid iterations.
