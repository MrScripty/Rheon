# Transport during inlet acceleration

The interval-mean option delivered **0.900 L** at both tested timesteps.
With the original [step-start ramp](voxel-inlet-startup.md) the same
bracket received 0.850 L or 0.875 L. The main improvement in load
prediction was a smaller change in viscous impulse under timestep
refinement. The [face comparison](voxel-bracket-faces.md) shows why
spatial resolution still matters.

## Using the solver

Choose one startup before taking a step or wrapping the simulation for
adaptive time integration or refinement.

| Startup | Library | Open bracket example |
|---|---|---|
| Projected initial flow | Constructor default | `--inlet=0.1` |
| Smooth ramp from rest, step start | `enable_inlet_ramp(0.006)?` | Add `--ramp-s=0.006` |
| Smooth ramp from rest, interval mean | `enable_integrated_inlet_ramp(0.006)?` | Add both `--ramp-s=0.006` and `--integrated-inlet` |

The ramp needs a fixed body or no body and at least one velocity inlet.
The duration in seconds must be finite, positive and normal. The
configured option stays visible through `uses_integrated_inlet_ramp()`
after the speed becomes constant. The [recording formats](../api/recording.md)
cannot replay either ramp. The desktop does not select these options.

The new mode needs one extra projection per grid on each attempt that
starts during acceleration. The solver reuses its projection workspace.
Reserve the additional host memory returned by
`VoxelMaterialSimulation::integrated_inlet_payload(grid)?` for each
level, including during growth. At 128³ the uniform bracket used
913,725,672 bytes on the host, up by 84,279,296 bytes. Both runs used
407,147,008 device bytes. Once the ramp ends there is no further
provisional solve. The allocated sample remains available.

## What the mean changes

For target speed U and ramp time T the prescribed speed is
`U s²(3 − 2s)` with `s = min(t/T, 1)`. The exact inlet displacement
from rest is

```text
D(t) = U [T (s³ − s⁴/2) + max(0, t − T)].
```

For each attempted interval of length h the boundary speed for
transport is `[D(t+h) − D(t)] / h`. The [implementation](../../src/voxel_material/step/ramp.rs)
integrates the cubic with Simpson weights 1, 4 and 1 to avoid subtracting
close displacements. It adds any constant-speed tail separately.

1. Copy the accepted fractions and velocities into a private sample.
   Impose the mean speed and project using homogeneous pressure data.
   This keeps the provisional velocity compatible with continuity and
   avoids applying reservoir pressure twice. Check the sampled Courant
   limit before transport, even if the accepted flow is at rest.
2. Transport mass, momentum and thermal energy with consistent volume
   rates. Evaluate explicit viscosity on the transported field. For
   partial coverage, close the parent volume rates before imposing
   interface velocities on the fine sample. The fine solve checks
   coarse and fine flux agreement. Interior blocks inherit this rule
   even before they touch a physical opening.
3. Remove the provisional change in momentum from the mass present at
   the start of the interval. At a face of new mass M₁, the corrected
   velocity before body forces is
   `u_out − (M₀ / M₁)(u_mean − u_start)`. The implementation uses a
   difference of masses to keep the constant-mass case simple.
   Subtracting the velocity shift alone would remove some momentum
   belonging to incoming liquid as it displaced gas.
4. Impose the endpoint inlet speed and apply the physical pressure
   projection. It supplies the complete acceleration from the accepted
   state. A rejected step, a new half step or a changed block uses a
   new sample. Cancellation leaves the last accepted state intact.

The volume integral is exact for this prescribed law up to numerical
roundoff. A uniform plug carries momentum `ρ A h u_mean²` with this
single velocity sample. The integral of the squared speed exceeds
that estimate by `ρ A h` times the speed variance over the interval.
The method does not integrate all nonlinear terms exactly or establish
second-order accuracy of the complete step.

## Checks independent of the bracket

- The [plug tests](../../tests/voxel_channel_contract.rs) accelerated
  8 kg of fluid to 0.25 m/s over 16 ticks of 1/512 s. Steps of 1, 4,
  3, 5, 4 and 2 ticks crossed the ramp end at tick 16. The integrated
  volume through tick 19 was 0.00537109375 m³ and the axial pressure
  impulse including the prescribed half cells was ±2 N·s. CPU tests
  cover all six orientations and CUDA tests both Z directions. The
  largest face pressure error was below 1.2 × 10⁻¹³ Pa.
- In the [unequal-density test](../../tests/voxel_open_momentum_contract.rs)
  the initial gas mass and the added liquid mass give an independent
  impulse on every internal face. Using the new mass for the provisional
  correction produced 8.24 × 10⁻⁸ N·s excess at the first face.
  The corrected impulse agrees within 10⁻¹² N·s.
- The [thermal test](../../tests/voxel_open_boundary_contract.rs)
  advects a warm mixture into colder gas through each inlet orientation.
  Fractions and temperatures agree with a one-dimensional donor update
  within 10⁻¹⁰ and 10⁻⁸ K respectively. The heat budget uses the same
  swept volume as phase transport.
- The [refinement tests](../../tests/voxel_open_refinement_contract/ramp.rs)
  grow an interior block through partial opening coverage to the entire
  domain. Four uneven intervals deliver 0.6165 L. A separate 0.5 s
  request succeeds on its fourth attempt at about 0.06461 s and agrees
  with a fresh uniform run over the accepted duration.

## Bracket comparison

Use the [reproduction script](voxel-inlet-startup.md#reproduce-the-comparisons)
to generate the full set or a six-case CPU sample. The full study
combines four grids, two wall methods, three startup choices and two
timesteps. Across the 16 interval-mean runs the largest absolute
window volume deficit was below 1.27 × 10⁻¹⁶ m³. The largest absolute
window closure on the staggered momentum grid was below 5.60 × 10⁻¹⁷ N·s.

These 128³ results use a 1 m cube, a 0.1 m/s target and a 6 ms ramp.
The next 6 ms form the hold window. Each pair reads from the 1 ms
step to the 0.5 ms step. The percentage uses the 1 ms result as baseline.

| Wall and transport | Startup viscous impulse (µN·s) | Change | Hold mean drag (mN) | Change |
|---|---:|---:|---:|---:|
| Full cell, start | 31.323 → 34.315 | +9.55% | 32.608 → 32.422 | −0.57% |
| Full cell, mean | 37.492 → 37.387 | −0.28% | 32.399 → 32.319 | −0.24% |
| Planar, start | 109.45 → 118.53 | +8.30% | 78.507 → 77.051 | −1.85% |
| Planar, mean | 130.03 → 128.67 | −1.04% | 76.730 → 76.192 | −0.70% |

With mean transport, startup pressure impulse changed by less than
0.008% under step halving for either wall method. The peak sampled
total force still increased by 2.82% and 2.72% respectively. Two
timesteps cannot establish convergence or the true peak.

**Surface load agreement is mixed.** At 1 ms the full-cell startup
surface residual was −14.103 µN·s with step-start transport and
−14.438 µN·s with interval means. The planar residual went from
−13.075 to −13.205 µN·s. Both magnitudes increased slightly. During
hold the respective magnitudes decreased from 3.772 to 3.719 µN·s and
from 1.332 to 1.287 µN·s. These discrepancies use reconstructed loads
in the [momentum balance](voxel-inlet-startup.md#what-the-momentum-audit-measures).
The small discrete closure does not bound errors in a physical load.
