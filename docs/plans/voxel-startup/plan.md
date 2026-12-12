# Initial pressure on a two-way cut grid

One integration owner. Preserve the accepted initial rest state, the
existing stability limits, the one-way and full-domain paths and
the single-grid reference. Avoid new grid allocations.

1. Reproduce the force imbalance at startup. Measure provisional
   pressure exchanges at the requested timestep. Use the predicted
   velocity once and discard intermediate projections before publishing
   one interval. Check contraction, sensitivity and cost.
2. Keep the ordinary step gates, shared clock, rollback and growth.
   Check pressure and momentum directly, including hydrostatics, full
   and partial coverage, first-step cancellation and CPU/CUDA agreement.
3. Repeat the bracket study against uniform 128³ and the previous
   matched runs. Inspect the initial forces, the full histories and
   endpoint shear. Document the measured tradeoffs and [limits](issues.md).
