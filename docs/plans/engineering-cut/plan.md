# Timestep accuracy, CUDA preparation and CAD runs

Revision 1 on f68c132 with the existing working tree. One integration
owner (root) owns this plan, shared contracts and final verification.
The four operations below have independent write sets and no prerequisites.
Keep this plan immutable during execution. Check its SHA-256 at admission
and completion. Report any conflicting change before integration.

* T and G, root. In the material stepper and cut cell geometry add bounded
  accuracy control with rollback and a closed mesh constructor admitting
  resolved concavity. Preserve the original fixed-step and convex contracts.
  Verify refinement, loads, cancellation, resource use, topology and CAD
  rejection. Own the headless example, integration tests and final guide.
* K, kernels. In native/cuda, material transport and pressure and supporting
  kernel modules, move more transport and projection preparation onto the
  GPU. Preserve mass, divergence, error and rollback gates. Compare with
  CPU, odd shapes and 128³. Own dedicated kernel tests.
* R, recording. In the recording library and its tests implement bounded
  versioned cut-cell field records. Preserve old readers, reject inconsistent
  inputs and check actual SQLite round trips and corruption. Capture mesh
  content, never a live source path, for offline geometry reconstruction.
* U, desktop. In src/bin and desktop tests add fractional geometry import,
  launch, view and replay. Use the shared CAD and recording contracts below.
  Test native actions and cold reopening in isolation, including CPU-only.

The target is Linux x86-64, existing Rust 1.92, optional CUDA device 0
and egui desktop. Preserve unsupported-feature errors. Use named standard
widgets, keyboard and pointer operation and visible validation feedback.
The existing draft and SQLite owners remain the only publishers. No
migration of prior archives, lockfile changes or commits. Report evidence
to root for serial current-state integration. Test runners share the repo.

## Shared contract

CutCellGeometry::from_closed_mesh(grid: &GridGeometry, mesh: &CollisionMesh,
limit: usize) accepts a TwoSidedSurface mesh after independent solid checks.
Existing from_convex_mesh stays available. cut.source_mesh() returns
&CollisionMesh with original vertices and triangles. MeshPolicy derives Eq.
Desktop opts into the from_closed_mesh path. Geometry deterministically
rebuilds from those vertices and triangles. Root adds simulation getters
uses_local_transport(), uses_cuda_viscosity(), uses_cuda_momentum() -> bool.
U and R agree on archive types and validation directly and notify root.
Root owns step.rs edits and example wiring for K. Use existing opt-in
enable_cuda_bulk. No change to step() semantics or report fields.
