# Docs

## Purpose

This directory contains project-level documentation for Rheon's architecture,
research, standards adoption, and implementation planning.

## Contents

| File/Folder | Description |
|-------------|-------------|
| `frontend.md` | Frontend target and parity requirements for Bevy and Godot GUIs. |
| `research/` | Research notes that guide simulation and architecture decisions. |
| `standards.md` | Adopted software design standards and how they apply to Rheon. |

## Problem

Rheon is planned as a multi-language, multi-frontend project. Centralized
documentation keeps architectural decisions, research criteria, and standards
visible before implementation begins.

## Constraints

- Rust and Zig implementations must stay aligned in behavior.
- Bevy and Godot frontends must stay aligned in appearance and function.
- Simulation choices should optimize useful AI guidance images rather than
  high-fidelity physics for its own sake.
- Documentation should follow the standards library adopted by the project.

## Decision

Keep project-level Markdown under `docs/`, with specialized subdirectories for
research, plans, ADRs, reports, and refactors as the project grows.

## Alternatives Rejected

- Root-level scattered Markdown files: rejected because it makes design history
  harder to navigate as the repo grows.

## Invariants

- Project-level planning and design docs live under `docs/`.
- Source directories will receive their own `README.md` files when source trees
  are added.
- Research notes must tie recommendations back to Rheon's product constraints.

## Revisit Triggers

- A substantial implementation plan needs `docs/plans/`.
- A durable architectural decision needs `docs/adr/`.
- A large audit or investigation needs `docs/reports/`.
- Source directories are added and need directory-level documentation.

## Dependencies

**Internal:** None.

**External:** Coding standards at `/media/jeremy/OrangeCream/Linux Software/repos/owned/developer-tooling/Coding-Standards/`.

## Related ADRs

- None identified yet.
- Reason: Rheon is still in early project setup.
- Revisit trigger: The first implementation architecture is selected.

## Usage Examples

Read this directory before adding implementation code so new crates, Zig
modules, and frontend projects follow the documented constraints.

## API Consumer Contract

- None.
- Reason: This directory does not expose runtime APIs.
- Revisit trigger: Documentation begins defining generated schemas or external
  public API contracts.

## Structured Producer Contract

- New project-level Markdown should use lowercase, hyphen-separated file names.
- New long-lived decisions should be represented as ADRs once `docs/adr/`
  exists.
- New implementation plans should live under `docs/plans/` once staged work
  begins.
