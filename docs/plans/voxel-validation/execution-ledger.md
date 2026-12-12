# Execution record

2026-12-12, Linux x86-64, Rust 1.92, release CUDA build with GCC 12.
Existing local changes were retained. No versioned draft or recording
format changed.

- Opened the saved bracket on the operator display. Used a separate
  Xvfb display, private home and isolated recording directory for input
  and run checks. Verified the top-level example button, inspection,
  two completed intervals, step navigation, return to draft and 900 × 650
  layout. [Screenshots and usage](../../../src/bin/desktop/README.md#open-an-example).
- Ran the desktop binary tests with features `desktop,cuda`. 327 passed,
  18 ignored. The checks
  include all three built-in examples, file paths, invalid arguments,
  replacing and cancelling via dropped files and draft creation.
- Ran `cargo test --locked --release --features cuda --lib --test voxel_no_slip_contract --test voxel_cut_cell_contract --test voxel_solid_contract --test voxel_local_transport_contract`.
  147 passed, 9 ignored. Ran the longer bar, bracket, CUDA parity and
  Taylor–Green tests separately. An interrupted bracket sweep was rerun
  through 64³. The three compared CPU/GPU impulse quantities matched at
  the tested resolution. [Measurements and procedure](../../implementation/voxel-validation.md).
- Checked formatting on the affected Rust files and Git whitespace.
