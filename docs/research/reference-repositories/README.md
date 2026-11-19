# Reference Repositories

## Purpose

This directory records systematic research of local fluid simulation reference
repositories that can inform Rheon's algorithms, controls, architecture, and
export design.

## Contents

| File/Folder | Description |
|-------------|-------------|
| `analysis-template.md` | Standard structure for future per-repo deep-dive notes. |
| `inventory.md` | Top-level inventory of reference repos and initial classification. |
| `findings/` | Research findings grouped by pass or theme. |

## Problem

The reference directories contain many repositories across Rust, Zig, Godot,
C++, CUDA, Vulkan, WebGL, Unity, Java, Fortran, and Python. Rheon needs the
ideas and tradeoffs from these projects without copying code or losing context.

## Constraints

- The reference corpus is too large to load into one model context.
- Findings must be written incrementally and remain useful after context
  compaction.
- Rheon will implement matching behavior in Rust and Zig, with Bevy and Godot
  frontends that remain visually and functionally identical.
- The research should focus on reusable design ideas, not source replication.

## Decision

Use a staged research process:

1. Inventory top-level repositories.
2. Perform a lightweight first pass using README files, manifests, source
   layout, shader names, and targeted keyword searches.
3. Write repo-by-repo initial findings.
4. Extract cross-cutting algorithm, control, and architecture patterns.
5. Deep-dive priority repos into separate finding files when implementation
   planning needs more detail.

## Alternatives Rejected

- Loading all source into memory: rejected because it exceeds useful context and
  encourages unfocused analysis.
- Copying reference code into Rheon: rejected because Rheon needs independent
  Rust/Zig implementations and clean contracts.

## Invariants

- Every finding names the reference path it came from.
- Every finding states how the idea could help or harm Rheon's goals.
- Source code may be inspected for architecture and behavior, but not copied.

## Revisit Triggers

- A reference repo is selected for a deeper design pass.
- A solver family is chosen for the first prototype.
- Rheon defines a shared scene or solver schema.
- A new reference repo is added to either source directory.

## Dependencies

**Internal:** `../decision-guidelines.md`, `../../frontend.md`, `../../standards.md`.

**External:**

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics2`

## Related ADRs

- None identified yet.
- Reason: This is exploratory research.
- Revisit trigger: Initial prototype architecture is selected.

## Usage Examples

Before implementing a solver, read:

- `inventory.md`
- `findings/initial-repo-scan.md`
- `findings/sample-field-target-reanalysis.md`
- The algorithm-specific finding file relevant to that solver family.

## API Consumer Contract

- None.
- Reason: This directory does not define runtime APIs.
- Revisit trigger: Findings become formal scene, solver, or frontend contracts.

## Structured Producer Contract

- Keep initial findings concise.
- Add deeper per-repo findings only when the repo becomes directly relevant.
- Record both useful patterns and reasons a reference may not fit Rheon.
