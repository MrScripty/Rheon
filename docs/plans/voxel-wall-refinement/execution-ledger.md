# Execution record

2026-12-12 on Linux x86-64 with Rust 1.92.0, GCC 12 for the CUDA host
compiler, and an RTX 5090 Laptop GPU. Used the existing checkout with
its in-progress work intact.

## Implementation

- Added a 2:1 nested cut-cell block with fresh mesh clipping, interface
  volume rates, constrained projection, separate reports and joint
  acceptance. Kept the single-grid defaults and desktop formats.
- Added optional outward growth. The eight-cell transfer uses the
  Walsh–Hadamard transform. Memory admission accounts for both old and
  new blocks. Added checks for cancellation during transfer and at commit.
- Added the headless runner, shared existing cut-wall CSV writer and an
  offline interactive comparison. Ran the uniform 128³, three fixed
  buffer and one growing bracket cases through 0.0625 s. Recorded
  [measurements and commands](../../implementation/voxel-wall-refinement.md).
  Local exports are ignored under `.generated/wall-refinement/`.

## Verification

- Release library and 19 voxel contract binaries with `cuda,parallel`
  passed 271 regular tests. The separately selected ignored integration
  tests passed 28 checks. A subsequent expanded CPU/CUDA growth and
  device refusal test brought the unique count to 300. All seven final
  refinement contracts passed together. The 15 ignored library studies
  were outside this test selection.
- Checked the library and new example without default features and
  the desktop without CUDA. Built the release desktop and both example
  binaries with CUDA. The desktop voxel filter passed 87 regular tests.
  Six selected release checks also passed, covering CUDA scenes, CPU
  replay of CUDA bulk, and 128³ bracket and thermal cold opens.
- Compute Sanitizer reported zero errors on a 16³ CUDA parent, padding
  two and `--grow=4,0.00001 --steps=6`. Tested actual growth in the
  64³ study and CPU/CUDA velocity and pressure force agreement through
  partial expansion in the octahedron contract.
- Four Python controls passed. Also compared native 16³ nested and
  32³ uniform CSVs, refused mismatched times, resolution and an existing
  output path, and checked escaped label content. Inspected the generated
  128³ report and exercised pointer, keyboard, run choice and difference
  display with headless Chromium at 1240 × 940 and 400 × 800.
- Checked formatting and whitespace. Clippy passed with warnings denied
  for the library, desktop, both examples and the new integration suite.
