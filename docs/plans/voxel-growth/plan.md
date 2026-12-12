# Momentum and pressure when the wall grid grows

One integration owner. Keep the fixed-grid, one-way and uniform
comparisons, stability gates, joint publication and allocation limits.

1. Measure the instantaneous change in composite momentum across a
   spatial transfer at fixed physical time. Separate it from the change
   in the next accepted interval. Reproduce the two growth events.
2. Isolate the effect of transferring pressure history and the effect
   of changing the velocity representation. Choose a correction based
   on the measured contributions. Preserve normal rates and divergence.
3. Check closed and periodic cases, shared time, cancellation, gauges,
   partial and complete extent, CPU and CUDA. Compare force histories,
   impulses and wall stresses against the retained 128³ study. Record
   residual limits in the guide and [findings](issues.md).

Completed. See the [execution record](execution-ledger.md) and
[expansion comparison](../../implementation/voxel-wall-refinement.md#force-balance-during-expansion).
