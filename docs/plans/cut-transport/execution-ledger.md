# Execution ledger

2026-12-12. A reproduced. With CPU transport and CUDA multigrid, the
reference 128³ cylinder accepted 2, 2, 1.85871, 1.43318 and 1.26006 ms
from five requests for 2 ms. The last three repeated projection. The
smallest fraction of a full fluid cell was 5.7355e-5.

B. A contraction pulse passes two short cells and a full cell with
independently calculated transfer, staggered speed and momentum integral.
Eight-way subdivision and excessive-work rejection followed by reuse passed.
The first seven 128³ intervals with local integration reached 14 ms, each
using one projection. At step seven the two transport stages used three
substeps each, with zero reported phase mass change.

C. The [128³ comparison and refinement results](../../implementation/voxel-cut-cells.md#falling-column-at-128³)
use the same 10 ms target on the same falling water column. With affinity
fixed to CPU 4, one default run needed 11 attempts and 50.71 seconds,
one local run took 5 attempts and 23.25 seconds and the combined kernels
took 11.53 and 11.88 seconds. Local transport charged 723,712 additional
host array bytes. The 16³ volume-weighted phase error fell by 57% when
halving the step. Also exercised an imported OBJ and a machine with CUDA
devices hidden. A missing device caused an explicit allocation failure.

D. Device viscosity matched the odd periodic channel with an open inlet
and outlet, including spectral bounds, dissipation, wall reaction and
energy. Repeated GPU velocities were bitwise identical. Exact allocation,
repeated enable, cancellation after native work and reuse passed.

E. The multi-step hydrostatic case reproduced the failure in both the
original and accelerated paths. With revised closure, peak speed stayed
below 9.86e-10 m/s for five 2 ms intervals at 128³. The 32³ regression
exercises the second pass through the flux tree.

F. The GPU interior transport and GPU viscosity share 220,200,960 bytes
at 128³. Replacing only donor momentum produced identical endpoint arrays
and matching Courant and mass defect maxima in the three-step 16³ test.
All three native tests passed, including a prescribed transfer with a
deliberate continuity mismatch, shape rejection and cross-thread reuse.
Compute Sanitizer reported zero memory, initialization, synchronization
or race errors on the open and periodic channel and zero memory errors
on the local cylinder. The combined release hardware suite passed 35
tests across geometry, projection, multigrid, cut cells and local transport.

Final verification on 2026-12-12. The 128³ five-interval combined CUDA
run also passed Compute Sanitizer memcheck. The default release suite
passed 922 enabled tests across 109 binaries with 32 opt-in tests skipped.
The release desktop build with CUDA passed 319 enabled tests, three
separate CUDA runs and the opt-in 128³ thermal-mask save/load/run/cold-open
case. All 27 voxel recording tests passed including the CUDA checks.
The desktop still uses whole-cell geometry. Formatting, whitespace,
strict Clippy for the CUDA library, tests and example, focused CPU-only
Clippy and the standalone native interop crate all passed.
