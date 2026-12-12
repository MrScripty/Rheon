# Execution record

2026-12-12 on Linux x86-64 with Rust 1.92, CUDA 12.0, GCC 12 and an
RTX 5090 Laptop GPU. Retained pre-existing workspace changes.

## Solver and studies

- Ran the release library and all 18 voxel integration targets with
  `--locked --release --features cuda,parallel`. 264 default tests passed,
  including the pressure reference, near-solenoidal predictor and both
  manufactured wall profiles. All 27 normally ignored voxel integration
  tests passed separately on the same build, including the CPU and CUDA
  128³ checks, thermal flow, cancellation and recording paths.
- Ran incremental Taylor–Green studies through t = 10 at 16³, 32³, 48³
  and 64³ plus 48³ at half the cap. The long studies used the initial
  predictor before the hydrostatic ordering and cancellation-error fixes.
  They have zero forcing, and the compatibility gate never failed.
  Short regression tests exercise both fixes on the final implementation.
- Ran CPU and GPU impulse parity and the CUDA centered bracket through
  128³. The long cut sweep used the binary before the compensated
  whole-cell retry, which excludes cut geometries. Repeated parity on
  the final solver. See [study commands and measured errors](../../implementation/voxel-validation.md).
- Ran the 128³ centered Water/Air case eight times with alternating
  host and device transport. Matched every displayed step diagnostic
  except time and compared the CSV files byte for byte. Verified the
  separate fit export row order, all 14 original columns, finite
  magnitudes, tangential directions and absent fits.
  See [timings and setup](../../implementation/voxel-cut-cells.md#gpu-momentum-comparison).
- Ran all four cut provider tests in an isolated copy of the native crate.
  Compute Sanitizer 12.9 memcheck reported no errors in the provider
  tests and four centered 16³ steps. Racecheck reported zero hazards in
  two centered 16³ steps. These checks cover the exercised kernels.

## Desktop and builds

- Built the release desktop and cut example with `desktop,cuda`.
  In an isolated Xvfb session opened `--example bracket`, selected CUDA
  multigrid and centered SSPRK3, checked the unavailable pressure option
  and [GPU guidance](../../native-app-review/bracket/centered-cuda.png),
  and completed the two-step run through the playback screen.
- Verified the original version 20 and new version 22 CUDA constructors,
  cross-backend reruns, the incremental version 9 draft and version 21
  frozen input and the RVM20 recording. Both the subcycled donor and
  centered CUDA bracket reruns on CPU passed.
- Checked the library without default features and the desktop without
  CUDA. Ran Clippy with warnings denied on the library, desktop, cut
  example and native provider. Checked Rust formatting and Git whitespace.
- The final desktop suite with `desktop,cuda` and three test threads passed
  all 329 default tests, with 18 opt-in tests skipped. Ran the CUDA cut
  replay separately. An earlier run timed out in the emitter lifecycle
  test during compilation. Rebuilding the test executable during a retry
  also disrupted subprocess fixtures. Repeated the suite after linking
  had finished without changing time limits or the affected tests.
