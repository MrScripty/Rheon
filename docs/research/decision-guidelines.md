# Simulation Decision Guidelines

These guidelines frame research and implementation choices for Rheon based on
the current README and updated backend requirement: real-time low-resolution 3D
fluid physics that produces renderer-agnostic 3D simulation data for arbitrary
camera angles.

## Core Decision Principle

Choose simulation approaches by asking which option produces the best
controllable 3D fluid object per byte of memory and per millisecond of runtime.
Physical fidelity matters only when it improves the usefulness of the 3D output
data that downstream renderers or export tools consume.

## Evaluation Guidelines

### 3D Output Quality Over Physical Fidelity

Rheon does not need to compete with traditional high-end simulation tools. A
solver should be judged by whether it produces readable shapes, positions,
boundaries, density distribution, and flow direction that remain useful when
viewed from arbitrary camera angles in a 3D environment.

### Renderer-Agnostic Backend Output

The backend should not own final display. It should produce 3D simulation data
that Bevy, Godot, offline renderers, or export tools can consume. Rendered images,
depth maps, normal maps, and other camera-specific passes should be derived from
the 3D output, not treated as the canonical backend state.

The README's 2D diffusion-reference use case belongs to a downstream renderer or
exporter. It is not part of the simulator backend's decision criteria.

### Low-Resolution 3D Behavior

The simulation should remain useful with coarse 3D sample counts. Favor
algorithms that produce stable and interpretable implicit sample fields without
requiring dense high-resolution grids, very large particle counts, or high
sample rates.

### Low Memory Footprint

Memory use should stay small enough to coexist with host application memory
budgets.
Research should account for grid dimensions, particle counts, field storage,
GPU buffers, history buffers, and any extra passes required for rendering or
export.

### Screen-Space Simulation Budgeting

When Rheon is producing data for a known render camera, simulation density
should be informed by viewport resolution and the normalized screen-space area
covered by the fluid. The target should be roughly no more than one meaningful
particle, sample, or voxel per visible pixel unless the user requests
oversampling.

This is a frontend-provided budget hint, not a reason for the backend to emit
camera-specific images. The backend should still output renderer-agnostic 3D
data.

Dynamic density should be approached conservatively. Start with a global sample
budget, then add temporal hysteresis, lookahead for camera animation, and only
later local split/merge behavior for spatially varying density.

Screen-space budgeting must not erase off-camera simulation state. Default to a
minimum world-space density floor outside the render camera so distant or
off-screen fluid can be refined plausibly when the camera moves. Pausing,
sleeping, or culling off-camera fluid should be explicit scene policy, not the
default.

### Real-Time Iteration

Users should be able to adjust a scene and quickly see the result. Favor
approaches with predictable frame times, stable timesteps, simple parameter
tuning, and graceful degradation when scenes become complex.

### Art Direction And Control

The simulation should be easy to direct. Prioritize support for sources, sinks,
obstacles, masks, seeded randomness, attractors, flow paths, viscosity,
turbulence, and repeatable parameter presets.

### Determinism And Reproducibility

The same scene and seed should regenerate equivalent 3D output data.
Determinism supports repeatable rendering/export workflows, regression testing,
presets, and production pipeline integration.

### Modular Architecture

The simulation core should be independent from the standalone GUI. A good
architecture should support a headless library, a demo app, batch export, and
embedding into other design tools.

### Useful 3D Output Channels

Research should consider how each algorithm supports renderer-agnostic 3D output
channels beyond a single visual result, including sample position, support
radius, density, velocity, mass, material IDs, color/dye, temperature, age,
anisotropy, adaptive LOD hints, curvature hints, pressure, and optional derived
volumes or surface meshes.

### Arbitrary Camera Compatibility

The primary output should be meaningful from any view direction. 2D simulations,
camera-specific textures, and screen-space effects may be useful for previews or
derived exports, but they should not drive the core backend design.

## Algorithm Research Priorities

### Eulerian Grid / Stable Fluids

Useful when implemented as a derived 3D volume field for smoke, density, and
velocity output. Pure grid solvers should be evaluated carefully because dense
grids make memory scale with represented volume rather than occupied fluid.

### 2.5D Or Layered Simulation

Potentially valuable as a derived preview or special-case water surface, but it
does not satisfy the primary requirement for arbitrary-angle 3D environments.
Layered fields should not be the canonical backend representation.

### FLIP / PIC Hybrid

Worth researching for liquid-like motion, free surfaces, and splash behavior.
This may offer better positional liquid control than pure grids, but with more
complexity and memory pressure.

### SPH

Useful for particle-based liquid behavior, but should be evaluated carefully for
neighbor-search cost, particle count requirements, boundary handling, and
stability at low resolution. If selected, it should still provide a
renderer-agnostic output contract using implicit samples with explicit support
radius, density, velocity, material, and reconstruction metadata.

Adaptive screen-space density makes SPH more complex because neighbor counts,
sample mass, and support radii may vary. Treat variable-density SPH as a later
stage after a uniform sample-field prototype.

When adaptive SPH/PBF is added, refinement should split coarse samples into
deterministic child samples while preserving mass, center of mass, momentum, and
material identity. Merging should preserve the same quantities in reverse.

### MPM

Relevant for goo, sand, snow, and non-Newtonian materials. It may fit Rheon's
name and long-term goals, but is likely more complex than a first implementation
needs.

### LBM

Potentially useful for parallel grid-based fluid simulation. It should be
compared against stable-fluids-style solvers for memory use, implementation
complexity, and quality at Rheon's target resolution.

## Architecture Research Priorities

Rheon should be designed around a headless simulation core first, with GUI and
export layers built on top.

Potential module boundaries:

- `rheon-core`: scene data, math types, fields, solver traits, shared contracts.
- `rheon-sim`: concrete simulation algorithms.
- `rheon-output`: renderer-agnostic frame contracts, implicit sample fields,
  optional derived volume fields, and optional derived surfaces.
- `rheon-render`: preview rendering and camera-specific derived exports.
- `rheon-gui`: standalone demonstration interface.
- `examples`: reproducible scenes, presets, and reference outputs.

The GUI should not own the simulation model. The same scene definition should be
usable from the demo app, a CLI, a batch renderer, or another design tool.

## Output Representation Direction

The preferred backend output is a hybrid `FluidFrame` contract:

- Primary: `FluidSampleField3D` with position, velocity, support radius,
  density, material, and reconstruction metadata.
- Optional: `VolumeField3D` derived from samples for renderer/export consumers.
- Optional: `SurfaceMesh` for derived opaque liquid surfaces.

See `output-representation.md` for detailed representation guidance.
See `screen-space-density.md` for viewport-budget and adaptive-density design
direction.
