# Decisions and limits

## Time accuracy

A stable interval can still give a large error in the pressure load.
The controller compares two integrations starting at the same accepted
state. The fine pair owns the conservative fields. Its final pressure
belongs to the second subinterval. Extrapolated force and torque are
diagnostics. The tolerance test is local and does not certify a load
history. Validate the grid, timestep and observable against an independent
reference before using a result for design.

The example exposes four absolute SI tolerances. A single threshold would
mix units and could hide a load error behind a small phase discrepancy.
The controller is opt-in for fixed isothermal cut geometry. A normal
archive interval binds one accepted pressure evaluation to one pair of
state times. An adaptive pair contains two evaluations. It stays outside
the single-interval desktop recording path.

## Scalar arithmetic

The 128³ collapse at 0.125 ms failed at step 49. Instrumentation showed
that the device continuity check had passed. An induced-volume allowance
in the host phase audit was about 4.85e-309 m³. Strict normal-only
multiplication rejected this positive subnormal. Reducing the interval
again could make the product even smaller.

Retain finite subnormal donor contributions and add an absolute spacing
allowance when the relative fraction bound reaches gradual underflow.
Round a positive physical error allowance outward to at least the smallest
normal double. Keep the per-cell fraction range, the whole-domain mass
reference and the independent continuity and pressure gates. A phase
with a positive but unrepresentable total volume still fails. Snapshot
creation and offline verification share the solver's cut-volume reduction
so a long run cannot pass the solver and then fail on a tiny individual
contribution in the archive.

## CAD admission and replay

One indexed, closed, consistently wound solid can have a reentrant corner
or a through-hole. Reject disconnected shells, self-intersections and
unresolved local fluid regions. The fluid-corner test is sufficient and
can reject connected regions. Use the specialized convex constructor for
validated convex meshes. Thin features and wall-shear sampling can require
additional resolution. No mesh welding, body motion or surface tension
was introduced for these geometries.

RVM17 stores the placed mesh with every snapshot. The storage cost
buys independent offline access without following a path or requiring
GPU hardware. Existing formats retain their previous meanings. Mesh
loading and reconstruction are synchronous in the desktop. The display
limits outlines to 4096 triangles while simulation uses the full mesh.

## Timing

The paired GPU timings in the [guide](../../implementation/voxel-cut-cells.md)
use identical local intervals on the same shared host. The first
sequence precedes the scalar underflow correction. A second sequence
compares the integrated changes against the original baseline. The long
verification runs share
the CPU and GPU with compilation and other tests. Their elapsed times
are unsuitable for a speed comparison.
