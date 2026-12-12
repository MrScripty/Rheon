# Local transport on small cut cells

Accepted on 2026-12-12. This work continues the GPU multigrid and cut geometry
implementation on f68c1327 with its existing working tree. The reference
integrator remains available. The objective is more simulated time per second on the 128³
water column without compromising shared fluxes, geometry or publication.

## Decision and acceptance

One owner, sequential work. Measure the restrictive cells and choose a
bounded explicit local transport update. Merging would change the pressure
operator and the meaning of archived cell samples. Global substeps repeat
expensive projections. Local donor steps can instead share time-integrated
fluxes and retain the existing projection and viscosity. Bound the work,
charge capacity and reject model combinations lacking a coupled update.
Preserve the full divergence, continuity, conservation and rollback gates.

- A. Reproduce the 128³ step restriction. Inspect phase, staggered mass and
  momentum coupling before choosing the timestep policy.
- B. Implement opt-in local transport, reporting and admission. Check the
  original path at low Courant numbers, local pulses, rollback, excessive
  timestep, closed and open exchange and CPU and GPU agreement.
- C. Compare equal physical time at 128³ and check refinement, resource
  use, stored velocities and mass drift. Run regression and document the
  measured range and limitations.

See the [ledger](execution-ledger.md) and [issues](issues.md).

## Measurement-driven extension

The first equal-time local run spent 10.37 of 22.49 seconds in viscosity.
Add D, opt-in CUDA bulk strain for cut geometry, after B. Retain Rust
ownership of the dual masses, wall loads and energy gates. The native CUDA
library owns the private stream and device buffers. The Rust interop crate
must validate shapes before calling the C ABI. Test against the CPU on
odd periodic, open, closed and small-cell cases. Verify deterministic replay,
admission, cancellation, hardware memory and synchronization before claiming
device support. Keep D optional and retain host reference behavior.

## Follow-up checks

E. Repeat the hydrostatic case beyond its first solve. The common closure
tree routes distant divergence residuals through slivers. Grow its regular
region first and verify the original divergence, buoyancy and speed gates.

F. The second paired run spent 8.20 of 17.03 s in transport after CUDA
strain. Reuse that allocation to offload ordinary interior donor momentum,
leaving phase integration, closure, boundaries and cut faces on the host.
Check against a host update at the same timestep and on the same pressure
backend. Repeat hardware checks and equal-time runs.
