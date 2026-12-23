# Execution ledger

2026-12-12 on Linux x86-64, Rust 1.92.0, CUDA 12.0 with g++-12 and RTX
5090 Laptop GPU. Revision 1 of [the plan](plan.md) was verified before
and after the parallel work. SHA-256 was
`81c8ea67084b4723d971d737b733748999659b656b7fe6c55abe9492d350009d`.
The baseline already contained solver, manifest and lockfile edits.
Integration retained that work.

## Geometry and time control

The analytic checks compare every wet volume and aperture of the concave
L bracket to a box difference, repeat after winding reversal and check
force and torque under oblique gravity. A polygonal sleeve verifies
through-flow area at every Z plane when the volume centroid is inside
the bore. Open, reversed-face, intersecting and disconnected meshes fail.
The 128³ bracket displaced 0.08778 m³ in the CUDA collapse case. The
desktop CPU multigrid case also completed and reopened at that resolution.

The temporal tests compare accepted fields with two independently
advanced endpoints. They cover allocation limits, invalid tolerances,
unattainable tolerances, retries, cancellation during each trial, reuse
and refinement against a smaller-step reference. CPU and CUDA checks
were run. [The example and measurements](../../implementation/voxel-cut-cells.md#automatic-timestep-selection)
describe the clock and pressure conventions.

## CUDA

Odd dimensions, mixed open and periodic boundaries, zero initial pressure,
conservation, cancelled projection and reuse were checked against the host
assembly. The same five 2 ms intervals at 128³ averaged 12.35 s before and
9.45 s after moving the phase and projection work onto the GPU. Printed
fields matched after removing timing columns. The six native CUDA tests
passed Compute Sanitizer memcheck, racecheck, initcheck and synccheck.
They include a one-unit and an eight-unit binary64 subnormal donor.

## Recording and desktop

The writer and reader validate the embedded geometry digest and flags.
Typed decoding independently reconstructs apertures, phase masses and
divergence. Tests cover direct corruption, SQLite readback, old records,
thermal and mixed boundary settings, and device-to-host replay.

The release desktop suites passed 322 CPU tests and 323 with CUDA at
their respective checkpoints. All six cut-bracket tests were exercised
including the opt-in 128³ CPU and CUDA bulk cases. Five final debug
archive and cut tests passed after the archive banner edit. Native
Xvfb and Mesa testing covered keyboard navigation, pointer actions,
incompatible local transport, saving and restoring without the original
mesh, a 68% wet probe, reopening from a fresh process and switching to
CPU multigrid. Rerunning the saved recipe reproduced all 36 stored field
arrays byte for byte. A normal WM_DELETE_WINDOW request exited cleanly.

## Final integration

The 128³, 0.125 ms rerun reached 10 ms in 80 accepted solves. The peak
reported divergence was 1.1317e-10 s⁻¹ with no reported phase mass change
from the first endpoint. The final pressure force along X was 3.10294 N.
The adaptive rerun reproduced the initial 14 accepted pairs, 48 trials,
3.10575 N raw load and 3.11111 N estimate. The terminal half interval
was 0.01406 ms. The 128³ cylinder hydrostatic error was 1.0675e-10 N.
Compute Sanitizer memcheck found zero errors during a three-step 128³
bracket collapse.

Two host regressions exercise a subnormal residual allowance and a donor
whose represented fraction is a small multiple of the minimum binary64
spacing. The archive also preserves those samples across publication
and decoding. The 10 release integration binaries in the CUDA verification
set passed all 81 tests with opt-in tests included. The integrated CUDA
desktop suite passed 323 tests, followed by all six cut-bracket cases.
The final release build included the desktop and example. Strict Clippy,
Cargo formatting for both crates and Git whitespace checks passed.

A second CPU 5 comparison ran the original bulk build, the integrated
build twice and the original once more. Average time for five accepted
steps went from 20.76 to 15.87 seconds. All printed step results except
time matched. The [sample draft](../../../examples/scenes/cut-bracket.json)
contains the exact 12 vertices and 20 triangles of the OBJ used in the
native simulation and replay test.

The 128³ bracket check used the same closed shell and 2 ms hydrostatic
request with local transport on CPU multigrid and with CUDA bulk on CUDA
multigrid. The predicted 430.304341177627 N compared with 430.304341177649 N
on CPU and 430.304341177647 N on CUDA.

## Default regression coverage

An interrupted broad release build was replaced by a batched run of the
default library, binary and integration tests. The final audit matched
Cargo's complete list of 113 test executables and each executable's
listed test count. It found 939 passed, zero failures and 36 ignored.
Of those passes, 922 ran in the unoptimized test profile. The material
and grid geometry reference suites contributed 17 more in release mode.
Their release and debug test names matched exactly. Redundant unoptimized
copies were stopped after release confirmation. Projection session and
submarine Stokes tests passed in both profiles. These counts overlap with
the separately reported opt-in CUDA checks and should not be added to them.
