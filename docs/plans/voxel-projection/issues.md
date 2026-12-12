# Engineering findings

- Carrying pressure into the predictor without moving gravity and
  capillarity ahead of viscosity produced a spurious hydrostatic
  pressure difference of about 8 µPa in the two-layer check. Applying
  the balancing forces before strain whenever the predictor includes
  pressure restored the hydrostatic test on all four backends.
- At 8³, an almost divergence-free predictor failed the sealed RHS
  compatibility test. The sum was 5.22e−15 against a 3.91e−15 budget.
  One compensated, face-by-face reassembly passed the same gate.
  The implementation retains the original tolerance and checks the
  actual corrected divergence. It never shifts the mean.
- The first 3-cell neighborhood missed some bracket corners. Where the
  QR solve lacks independent samples, extending one component to four
  cells recovered complete inner-wall coverage in the homogeneous study.
  In the 128³ two-phase column 357 patches still lacked suitable samples.
  Those optional fit fields remain empty.
- Earlier centered CUDA recordings used CUDA pressure with host momentum.
  A distinct constructor version preserves replay. Local substeps are
  incompatible with centered transport.
- The [128³ impulse check](../../implementation/voxel-validation.md#centered-transport-on-the-same-bracket)
  passed, but the peak stress continues to change with resolution. Use
  resolved wall profiles, finite-radius corners and reference force data
  before making a design claim. The pressure correction needs separate
  derivation and force checks for fractional volumes and open faces.
- The vortex peak timing at 64³ was close to the screening limit. Refine
  the sampling windows and time cap before inferring convergence. There
  is no validated turbulence closure from this test.
