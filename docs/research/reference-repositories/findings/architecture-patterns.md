# Architecture Patterns

Initial scan date: 2026-06-06.

These patterns summarize architecture ideas from the reference repositories and
map them to Rheon's Rust/Zig and Bevy/Godot goals.

## Headless Core With Host Frontends

Observed in:

- `physics/fluid-simulation-rust`
- `physics/GridFluidSim3D`
- `physics2/FluidSimulation`

Pattern:

- Keep simulation state and update logic separate from display code.
- Host frontends translate input into source/force commands.
- The core exposes read-back or export methods.

Rheon implication:

- The shared scene, solver, and export contracts should be defined before Bevy
  or Godot-specific UI code.
- Rust and Zig implementations should expose equivalent headless APIs.

## Engine Host As Adapter

Observed in:

- `physics/godot-fluid-sim`
- `physics/godot-fluid-simulation`
- `physics2/Fluid-Simulation`

Pattern:

- Engine or platform code owns rendering resources, thread callbacks, windows,
  and lifecycle cleanup.
- Simulation concepts are pushed into engine resources through adapters.

Rheon implication:

- Bevy and Godot should be adapter layers over Rheon contracts.
- Godot render-thread and RID lifecycles need explicit ownership rules.
- Engine-owned state must not become the canonical simulation state.

## CPU/GPU And Language Parity

Observed in:

- `physics/FluidSimulator`
- `physics/FluidSimulation`
- `physics/godot-fluid-sim`

Pattern:

- Multiple implementations are expected to produce equivalent behavior.
- Runtime flags and shared scenes make comparisons possible.

Rheon implication:

- Rust and Zig should share fixtures, seeds, scene files, solver settings, and
  output comparisons.
- Parity tests should compare canonical sample fields and derived exported
  fields, not only screenshots.

## Scene Schemas

Observed in:

- `physics/VkFluidSim`
- `physics/GridFluidSim3D`
- `physics/FluidSimulator`

Pattern:

- Scenes define fluid blocks, boundary objects, solver parameters, body forces,
  and output behavior.
- JSON or scripting APIs configure repeatable simulation runs.

Rheon implication:

- Define Rheon's scene schema early.
- Include emitters, forces, obstacles, materials, solver settings, camera,
  export passes, and deterministic seed.

## GPU Pass Pipelines

Observed in:

- `physics/godot-fluid-simulation`
- `physics/fluidSim`
- `physics/GPU-GEMS-2D-Fluid-Simulation`
- `physics2/FluidSimulation`

Pattern:

- Intermediate fields are represented as textures or storage buffers.
- Pass order is explicit and named.
- Ping-pong buffers handle iterative solves.
- Iteration counts are quality/performance knobs.

Rheon implication:

- Model GPU passes as a solver backend detail, but expose stable field names for
  export and diagnostics.
- Keep pass order and intermediate fields documented for testing.

## Snapshot And Export Pipelines

Observed in:

- `physics/GridFluidSim3D`
- `physics2/FluidSimulation`
- `physics/FluidSimulator`

Pattern:

- Simulation can output mesh frames, path data, state snapshots, or volume/frame
  data for external use.

Rheon implication:

- Because Rheon's backend is consumed by external renderers and exporters,
  output contracts are part of the core product surface.
- Export contracts should be shared across Rust/Zig and Bevy/Godot.

## Diagnostics And Debug UI

Observed in:

- `physics/VkFluidSim`
- `physics/fluid_sim`
- `physics/SPH-3D-Fluid-Simulation`
- `physics/godot-fluid-simulation`

Pattern:

- Debug panels expose timing, density, pressure, neighbor counts, grid views,
  and parameter values.

Rheon implication:

- Debug views should be designed alongside the solver, not added after tuning
  becomes painful.
- Diagnostics should be available headlessly where possible.

## Performance Architecture

Observed in:

- `physics/Fluid-Simulation-CPU`
- `physics/SPH-Fluid-Simulator`
- `physics/sph-fluid-simualtion-rust`
- `physics/VkFluidSim`

Pattern:

- Preallocated state.
- Spatial hashing or grids for neighbor search.
- Thread pools or data-parallel loops.
- GPU-resident buffers where appropriate.
- Fixed data layouts for critical paths.

Rheon implication:

- Avoid allocation in solver update loops.
- Define field and particle layouts explicitly.
- Use deterministic data ordering where parity tests require it.

## Initial Architecture Direction

Recommended first design target:

- Shared scene and solver contracts.
- Rust and Zig headless implementations.
- Bevy and Godot adapter frontends.
- Implicit 3D sample field backend first.
- Renderer-agnostic frame output and diagnostics as core contracts.
- Fixture-based parity tests across language and frontend boundaries.
