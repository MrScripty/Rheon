# Momentum transport and local traction

One integration owner on Linux x86-64 with Rust 1.92. Preserve the current
default, startup options, recording identities and previous readback.
The scope is an experimental method and measured engineering checks.
Qualification of general turbulent flow and unresolved wall peaks stays
open in [E2 and E3](issues.md).

| Milestone | Status | Evidence |
|---|---|---|
| Attribute energy loss to transport, viscosity and projection using identical vortex criteria | Accepted | [Energy study](../../implementation/voxel-validation.md#energy-loss-by-stage) |
| Integrate centered three-stage momentum with matched mass flux, bounded scratch, cancellation and distinct replay identity | Accepted | [Numerics](../../../src/voxel_material/README.md#centered-ssprk3-experimental) and [formats](../../api/recording.md#fixed-cut-cell-solids) |
| Measure local traction on oblique walls and a concave bracket, and retain the 1% transient impulse criterion | Accepted | [Gradient study](../../implementation/voxel-validation.md#local-shear-on-cut-walls) and [coupled measurements](../../implementation/voxel-validation.md#centered-transport-on-the-same-bracket) |
| Exercise 128³, verify worker-independent fields, expose the loads and histories, and check saved runs | Accepted | [Cut-cell comparison](../../implementation/voxel-cut-cells.md#centered-transport-at-128³) and [desktop walkthrough](../../../src/bin/desktop/README.md#open-an-example) |

Acceptance status is `satisfied` for this scope. The
[execution ledger](execution-ledger.md) records verification, environment
and change ownership. [Findings](issues.md) identify remaining limitations
and the evidence needed to revisit them.
