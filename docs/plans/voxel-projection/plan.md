# Pressure, cut transport and wall reconstruction

One integration owner. Retain donor defaults, earlier recordings and the
measured vortex and impulse criteria. Verify on Linux x86-64 and exercise
the actual CUDA adapter. Preserve unrelated local edits.

1. Measure centered incremental pressure correction with the existing vortex,
   including the combined predictor and projection loss. Check gauge,
   variable density, retry and recording behavior.
2. Accelerate centered momentum in ordinary cut-cell interiors on CUDA.
   Verify field agreement, resource accounting, cancellation, archive flags
   and wall time at 128³. Keep local substeps on donor transport.
3. Improve reconstruction on irregular solid walls. Check manufactured
   gradients, curved geometry and a coupled bracket, separating postprocessing
   from changes to the momentum operator.

The three implementation steps are complete. See the
[execution record](execution-ledger.md) and [remaining engineering limits](issues.md).
