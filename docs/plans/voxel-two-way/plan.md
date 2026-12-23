# Two-way coupling for the wall grid

One integration owner in the existing working tree. Preserve one-way
nesting by default, the single-grid simulation and all acceptance gates.

1. Let the fine momentum predictor participate in the global pressure
   solve. Restrict open-face rates at 2:1 and transfer the previous
   pressure consistently for both absolute and incremental projection.
   Use existing candidate storage and publish the two levels together.
2. Keep the interface flux check, growth indicator and rollback. Check
   feedback in exterior cells, pressure gauge invariance, hydrostatic
   buoyancy, partial and whole coverage, growth, cancellation and CPU
   versus CUDA. Check actual composite momentum in the periodic example.
3. Expose an opt-in example flag and inspect transient forces alongside
   endpoint shear in the offline comparison. Compare the bracket at
   matched spacing and time against independent uniform results. Document
   the tradeoffs and limitations. No desktop format or kernel changes planned.

Completed. See the [execution record](execution-ledger.md) and [findings](issues.md).
