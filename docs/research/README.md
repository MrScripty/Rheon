# Research

## Purpose

This directory contains research notes that inform Rheon's simulation,
architecture, frontend, and export design.

## Contents

| File/Folder | Description |
|-------------|-------------|
| `decision-guidelines.md` | Project-specific criteria for choosing simulation algorithms and architecture. |
| `output-representation.md` | Renderer-agnostic 3D fluid output contract direction. |
| `reference-repositories/` | Systematic analysis of external reference repositories. |
| `screen-space-density.md` | Viewport-budget and adaptive-density design direction. |

## Problem

Rheon will draw ideas from a large set of simulation references without copying
their code. The reference corpus is too large to keep in memory, so findings
must be written down as stable Markdown artifacts.

## Constraints

- Findings should describe ideas, architecture, controls, and tradeoffs rather
  than copying implementation code.
- Each repo should be analyzed against Rheon's product constraints:
  renderer-agnostic 3D output, useful 3D fluid data, real-time iteration, low
  memory use, deterministic output, and shared Rust/Zig behavior.
- Research notes should stay organized enough to support later ADRs and
  implementation plans.

## Decision

Keep reference-repo research under `reference-repositories/`, with an inventory,
analysis template, and finding files grouped by pass.

## Alternatives Rejected

- Ad hoc notes in chat: rejected because the corpus is too large for reliable
  context retention.
- A single undifferentiated research file: rejected because algorithm, control,
  architecture, and per-repo findings need separate update paths.

## Invariants

- Research findings must identify source repositories by local path.
- Design implications must be written in Rheon's terms, not as general fluid
  simulation commentary.
- No reference source code should be copied into Rheon research notes.

## Revisit Triggers

- A new reference directory is added.
- A repo receives a deeper pass that changes its classification.
- Rheon selects its first solver architecture.
- Rust and Zig implementation contracts are drafted.

## Dependencies

**Internal:** `docs/research/decision-guidelines.md`, `docs/research/output-representation.md`, `docs/research/screen-space-density.md`.

**External:** Local reference repositories under `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/`.

## Related ADRs

- None identified yet.
- Reason: Research is still pre-implementation.
- Revisit trigger: A solver, scene schema, export format, or frontend contract is selected.

## Usage Examples

Use these notes when drafting implementation plans, ADRs, shared scene schemas,
solver contracts, Bevy/Godot parity tests, and Rust/Zig parity tests.

## API Consumer Contract

- None.
- Reason: This directory does not expose runtime APIs.
- Revisit trigger: Research findings are converted into a public scene or solver
  contract.

## Structured Producer Contract

- New findings should use lowercase, hyphen-separated file names.
- Each finding should include source paths, observed ideas, Rheon implications,
  and follow-up questions.
- Findings should distinguish observed facts from Rheon design recommendations.
