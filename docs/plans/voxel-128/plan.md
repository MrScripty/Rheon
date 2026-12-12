# Voxel simulation at 128³

Accepted on 2026-12-11. The user authorized continuing production work and changing the GUI.
Ship a reproducible 128³ incompressible Water/Air workflow on this Linux host.
Keep existing scenes, archive semantics, binary64 checks and CPU defaults.
Subcell cut cells, compressible solid coupling and engineering certification
are outside this increment. The paused branch had a missing HLLC implementation
and mismatched species flux type, so the root owner also completes those
compressible mixture changes to restore the crate build. Keep LLF as default.

## Work and ownership

1. Core pressure and integration (root). Add opt-in multigrid to voxel PCG in
   src/pressure, src/operator.rs and src/voxel_material. Cover the physical
   checks, publish an example and compare against the default CPU path.
2. Device execution (CUDA worker). Bound 128³ native buffers, check CPU
   equivalence on the GPU and measure. Own native/cuda, the CUDA adapter,
   stencil packing, associated budget and tests.
3. Mesh admission (geometry worker). Bound convex mask classification and
   compare cell identities in solid_mask, mesh_collision and solid tests.
4. Desktop workflow (desktop worker). Handle authoring, replay, archive,
   preview, budgets and metadata in desktop, initial_contents and recording.
5. Root integrates release evidence, reviews changes and documents limitations.
   Revisit the design if physical checks fail, caps hide failed publication,
   or a speed improvement fails to materialize.

All six gates satisfied. Next slice is none.

## Design and gates

The pressure workspace owns PCG and its optional hierarchy. The prepared
operator is the common authority for coefficients and topology. Rebuild
coarse coefficients per projection because transport changes density.
Multigrid changes the preconditioner and chooses a light-fluid reference
for sealed pressure fields to reduce cancellation. Models share final residual, face correction
and timestep acceptance. A failed projection cannot advance accepted state.
Backend selection travels with the project and archive. Unknown backends,
unavailable devices and insufficient memory must fail explicitly. Callers
that omit a backend keep the original CPU path. Removing multigrid would
leave PCG intact but require preserving archive identity. Keep the hierarchy
private and use fixed, metered scratch to limit complexity.

| Gate | Kind and environment | Evidence required |
| --- | --- | --- |
| H | Focused automated CPU | Mixture contact, shock interface and shared flux fallback |
| P | Focused automated CPU | Manufactured pressures, masks, budgets and rejection |
| V | Integration automated release CPU | Accepted 128³ moving flow and matched baseline timing |
| D | Integration required real GPU | CUDA pressure agreement, 128³ step and device admission |
| G | Focused automated CPU | Slanted mesh classification and >61 triangles at 128³ |
| U | User workflow native desktop | Create and reopen a 128³ record and check backend selection |

Track progress in [execution ledger](execution-ledger.md) and [issues](issues.md).
