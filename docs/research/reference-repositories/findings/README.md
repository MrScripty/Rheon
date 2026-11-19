# Findings

## Purpose

This directory contains written findings from systematic research passes over
the local reference repositories.

## Contents

| File | Description |
|------|-------------|
| `adaptive-density-reference-scan.md` | Scan for camera-driven variable simulation density, split/merge refinement, and closest partial reference matches. |
| `algorithm-patterns.md` | Cross-repo algorithm families and Rheon fit analysis. |
| `architecture-patterns.md` | Cross-repo architecture patterns relevant to Rust, Zig, Bevy, and Godot. |
| `control-patterns.md` | Simulation control patterns observed across reference repos. |
| `initial-repo-scan.md` | First-pass repo-by-repo findings for every top-level reference repo. |
| `sample-field-target-reanalysis.md` | Reanalysis focused on `FluidSampleField3D`, particle/sample solvers, spatial indexing, and reconstruction outputs. |

## Problem

The reference corpus is too large to analyze in memory. Findings need to be
captured as durable, themed Markdown files that can be extended by later passes.

## Constraints

- Findings should summarize ideas and implications, not copy source code.
- Each finding should identify the reference repositories that informed it.
- Rheon-specific implications should be explicit.

## Decision

Group findings by research pass or theme. Add deeper per-repo findings only when
a repository becomes directly relevant to implementation planning.

## Alternatives Rejected

- One finding file per repo from the first pass: rejected for now because many
  repos only need lightweight classification before deeper priority analysis.
- One large findings file for all research: rejected because it would become
  hard to update incrementally.

## Invariants

- Finding files use lowercase, hyphen-separated names.
- Each finding separates observations from Rheon implications.
- No reference source code is copied into these files.

## Revisit Triggers

- A reference repo is selected for a deep-dive file.
- A solver family is selected for prototype implementation.
- New control, architecture, or export patterns are identified.

## Dependencies

**Internal:** `../inventory.md`, `../analysis-template.md`.

**External:** Local reference repositories listed in `../inventory.md`.

## Related ADRs

- None identified yet.
- Reason: Findings are pre-implementation research artifacts.
- Revisit trigger: A finding becomes the basis for an implementation decision.

## Usage Examples

Use these findings to prepare ADRs, implementation plans, parity fixtures, and
shared scene/export contracts.

## API Consumer Contract

- None.
- Reason: Findings do not expose runtime APIs.
- Revisit trigger: A finding is promoted into a formal contract.

## Structured Producer Contract

- New findings must include source paths or repository names.
- New findings must include Rheon-specific implications.
- Deep-dive findings should follow `../analysis-template.md`.
