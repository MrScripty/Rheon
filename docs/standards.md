# Standards Adoption

Rheon follows the standards library at:

`/media/jeremy/OrangeCream/Linux Software/repos/owned/developer-tooling/Coding-Standards/`

These standards are the source of truth for software design, implementation,
documentation, testing, dependency management, interop, and release decisions.

## Most Relevant Standards

The following standards should be consulted before implementation decisions:

- `CODING-STANDARDS.md`: separation of concerns, simplicity, layering, service
  independence, state ownership, and source directory documentation.
- `ARCHITECTURE-PATTERNS.md`: package roles, dependency direction, immutable
  contracts, composition roots, and multi-layer architecture.
- `DOCUMENTATION-STANDARDS.md`: docs layout, directory README requirements,
  algorithm documentation, and decision traceability.
- `TESTING-STANDARDS.md`: vertical test strategy, cross-layer verification, and
  behavior-focused test placement.
- `DEPENDENCY-STANDARDS.md`: dependency evaluation, minimization, versioning,
  and audit expectations.
- `SECURITY-STANDARDS.md`: validation, path safety, input handling, and boundary
  safety.
- `CONCURRENCY-STANDARDS.md`: async/threading ownership, lifecycle, cancellation,
  and synchronization expectations.
- `CROSS-PLATFORM-STANDARDS.md`: platform abstraction and verification for
  desktop targets.
- `INTEROP-STANDARDS.md`: validation and lifecycle rules for data crossing
  language, runtime, or process boundaries.
- `LANGUAGE-BINDINGS-STANDARDS.md`: architecture for exposing a core library to
  host runtimes or generated bindings.
- `FRONTEND-STANDARDS.md`: frontend rendering, state synchronization, UI testing,
  and accessibility-related test implications.
- `languages/rust/RUST-STANDARDS.md`: Rust-specific API, tooling, unsafe,
  interop, release, and dependency standards.

## Rheon-Specific Application

Rheon should apply these standards as follows:

- Keep simulation contracts separate from Rust, Zig, Bevy, and Godot runtime
  glue.
- Define shared scene, solver, and export contracts before parallel Rust and Zig
  implementations diverge.
- Keep Bevy and Godot frontends as hosts over shared behavior, not independent
  product definitions.
- Treat Rust/Zig and engine boundaries as interop boundaries with explicit data,
  ownership, lifecycle, and thread rules.
- Keep source directory README files current as crates, Zig packages, and engine
  projects are added.
- Use docs, ADRs, plans, and tests to preserve decision traceability.

## Zig Standards Gap

The current standards library includes Rust-specific standards but no Zig-specific
standards document. Until one exists, Zig code should follow the generic coding,
architecture, tooling, testing, security, dependency, interop, and documentation
standards. Add or adopt Zig-specific standards before relying on Zig-specific
patterns that need project-wide consistency.

## Frontend Parity

The Bevy 0.18 and Godot 4.6 frontends must follow the frontend standards while
also satisfying the parity contract in `docs/frontend.md`. UI behavior,
appearance, scene editing, preview controls, and export behavior should remain
consistent across both engines.
