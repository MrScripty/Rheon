# GPU multigrid and stationary cut cells

Accepted on 2026-12-12. The user requested GPU multigrid followed by conservative cut-cell
geometry. The first stage must retain existing pressure and publication
checks. The second stage must use the geometry in the evolution equations.
Start from the uncommitted 128³ implementation. Preserve existing work.

## Owners and acceptance

- D, real GPU integration. Native CUDA owner implements the V-cycle in
  native/cuda and the adapter. Root wires pressure, topology, examples and
  acceptance. Compare against CPU multigrid with the same divergence gates
  on closed, periodic and open grids, solids, cancellation and 128³ flow.
- U, native and automated desktop. Desktop owner wires backend selection,
  resource admission, immutable versioned recipe and archive. Check cold
  inspection and replay with and without CUDA availability.
- G, focused CPU. Mesh owner prepares bounded convex clipping and verifies
  volumes, apertures and wall integrals against independent geometry.
- V, integrated CPU and GPU. After the pressure backend works, root wires
  cut-cell fluxes, pressure, volume and loads into production evolution.
  Exercise motion, rest, force and mass budgets with fractional cells.
  Keep unsupported model and archive combinations explicit.
- R, regression. Root checks older backends, builds and documents the
  supported operating envelope with measured examples.

The pressure operator owns physical coefficients. The device owns only
scratch and a private stream. A failed or cancelled attempt cannot publish.
A static cut-cell geometry is immutable and shared. Authoring can select
GPU multigrid independently of geometry. A whole-cell archive lacks
fractional geometry, so it must not accept a cut-cell run. Existing
Jacobi and multigrid configurations must remain readable. Revisit the
design if thin features break connectivity, a budget omits owned arrays
or a speed gain depends on relaxing acceptance.

All five stages passed. See the [ledger](execution-ledger.md)
and [issues](issues.md).
