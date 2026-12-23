# Execution record

2026-12-12 on Linux x86-64 with Rust 1.92. CUDA builds used GCC 12 via
`RHEON_CUDA_HOST_CXX=/usr/bin/g++-12`. One integration owner kept the
existing in-progress solver and desktop changes in place. No commit or
external publication was requested or performed.

## Solver and evidence

- Kept donor cell as default and added centered momentum as a versioned
  option. Verified the discrete Fourier update, variable-mass momentum,
  periodic seams, miscible transport, memory refusal, cancellation and
  retry. The initial CUDA-enabled library and 18 voxel test binaries ran
  246 non-ignored tests successfully. Tested the subsequent disjoint row
  update with one and four workers, including first-failure ordering.
- Measured the vortex split on 16³ through 64³ at Re = 1600. Compared
  limited and centered transport up to 48³ and halved the centered time
  cap at 48³. After the failed 64³ trial, added global regular Courant
  selection for centered transport and reran the refinement. The detailed
  [energy budget](../../implementation/voxel-validation.md#energy-loss-by-stage)
  distinguishes the 48³ half-step pass from the 64³ rate miss.
- Verified the oblique wall and the manufactured bracket notch on 12³,
  24³ and 48³. All four explicit release studies selected by
  `bracket_impulse_cuda_parity centered_bracket_drag_study transient_bracket_drag_study transient_bar_fine`
  passed their assertions. The long studies print separate target results.
- Reproduced the 128³ pressure and viscosity run with one and eight workers
  and compared each non-timing field. Validated the CSV for all three
  methods on 16³ and for centered CUDA viscosity and multigrid on 128³.
  The 16³ centered CPU/GPU maximum traction component difference was
  4.34e−19 Pa. The file writer refused an existing file, empty output
  path, and incompatible combinations with local and CUDA bulk transport.
  The 128³ CSV had 25,694 finite rows, unit normals, purely tangential
  tractions and 1.4198 m² total area. The local interactive map was
  rendered in headless Chromium and tested for keyboard, component and
  pointer interaction.

## Desktop, archives and verification

- Added distinct centered solver tags and rejected relabeled headers and
  inconsistent cut fields. Existing encodings retain their meanings.
  Tested frozen bracket and mask reruns, CPU/CUDA pressure on the saved
  octahedron, and timeline force samples against the reopened bracket.
- Checked the native app on a separate Xvfb display with isolated user
  storage. Opened the embedded bracket, simulated both methods, selected
  initial and accepted frames, switched plot series and clicked both
  intervals. [Usage and screenshots](../../../src/bin/desktop/README.md#open-an-example).
- `cargo test --locked --features desktop,cuda --bin rheon-desktop -- --test-threads=1`
  passed 328 tests with 18 ignored. Both opt-in CUDA octahedron tests
  also passed. A parallel debug run and filtered retry hit a separate
  worker deadline under load. See [E5](issues.md#e5--low--desktop-stress-during-builds--observed).
- Checked the core without default features and the desktop without CUDA.
  Clippy passed with warnings denied for the desktop, library and cut
  example with CUDA enabled. Rustfmt checks on all changed Rust sources
  and `git diff --check` passed.
- Ran two hydrostatic intervals at 16³ for each momentum scheme, with
  final buoyancy error 9.54e−11 N. A four-interval centered bracket run
  with adaptive control accepted eight half-steps in 15 trials.
- Built the release desktop and example with `desktop,cuda`. The first
  combined test build was interrupted. The complete retry with
  `RAYON_NUM_THREADS=4` and two test threads passed 587 tests with
  54 ignored by default across 20 binaries. This comprises 150 library,
  328 desktop and 109 voxel integration tests. Five additional opt-in
  CUDA bulk, cut-cell and recording tests passed. The release app
  opened the bracket, completed both steps and showed force history,
  hover values and the peak marker.

To repeat the combined suite on the CUDA host, run

```bash
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12
tests=()
for file in tests/voxel*.rs; do
    tests+=(--test "$(basename "$file" .rs)")
done
RAYON_NUM_THREADS=4 cargo test --locked --release --features desktop,cuda \
    --lib --bin rheon-desktop "${tests[@]}" -- --test-threads=2
```
