# Coupling findings

## Resolved

- An incremental predictor already includes pressure. Adding its
  gradient again changes the pressure forcing. Restrict the balanced
  predictor and express the old fine pressure in the coarse gradient
  operator. A new fine grid starts without history. A sealed gas
  recovers its hydrostatic head even where the solid removes some
  samples. Independent pressure offsets leave the projected flow
  unchanged within the test tolerance.
- Feedback suppresses the difference between mean normal velocities.
  At 16³ with 16 intervals, this left only about 3 µm/s discrepancy
  at the final time. Use the four reconstructed subface speeds as
  additional growth indicators on the coupled path. Keep the original
  one-way criterion for reproducibility.
- Adding the two levels' inventories double counts the interior.
  The independent momentum calculation integrates fine cells and the
  exterior only. The report exposes the difference from surface loads
  through time, including intervals when the representation changes.

## Remaining

- The coupled fixed block reduces pressure and shear discrepancies
  against uniform 128³. Adaptive growth also improves both measures
  against one-way operation, with larger transient discrepancies at
  growth. The force balance includes the effect of remapping and of
  a fresh pressure solve. A separate before/after integral at the
  transfer itself would distinguish those effects.
- Global projection uses a single exchange and the previous pressure.
  Further work includes synchronization of momentum transported across
  the interface and a shared pressure correction across levels. Compare
  with an independent transient wake case before any claim of physical
  validation. See the [bracket measurements](../../implementation/voxel-wall-refinement.md#two-way-bracket-study).
