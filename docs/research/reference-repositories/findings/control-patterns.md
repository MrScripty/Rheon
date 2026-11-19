# Simulation Control Patterns

Initial scan date: 2026-06-06.

These patterns summarize how the reference repositories expose simulation
control. Rheon should turn these into solver-neutral scene and UI contracts
where possible.

## Source And Emitter Controls

Observed controls:

- Add density or color at a cursor position.
- Add velocity or force based on cursor motion.
- Generate droplets or particles at fixed intervals.
- Configure emitter size, count, and spawn region.
- Populate a screen or domain with drops.
- Create rings, droplets, fluid balls, boxes, faucets, and dam-break setups.

Rheon implication:

- Define emitters as scene entities with shape, rate, material, velocity, color,
  mask, seed, and active state.
- Keep input gestures separate from emitter definitions so Bevy and Godot remain
  identical.

## Force Controls

Observed controls:

- Mouse attraction.
- Mouse repulsion.
- Cursor drag forces.
- Gravity toggle and gravity magnitude.
- Gravity direction changes.
- Body forces.
- Tumble or camera-coupled gravity.

Rheon implication:

- Represent forces as explicit scene modifiers: point attractor, point repulsor,
  directional force, gravity vector, drag brush, and flow path.
- Avoid hidden engine-owned force behavior because Rust and Zig outputs need
  parity.

## Material Controls

Observed controls:

- Viscosity.
- Surface tension.
- Rest density or target density.
- Pressure multiplier or stiffness.
- Near-pressure multiplier.
- Damping.
- Friction.
- Restitution.
- Plasticity.
- Viscoelasticity.
- Bulk viscosity.
- Smoothing radius.
- Cell size or grid resolution.

Rheon implication:

- Define material presets as data, not frontend state.
- Show only controls supported by the active solver while preserving a shared
  material vocabulary.

## Solver Controls

Observed controls:

- Solver selection through config files.
- Runtime flags for `s_corr`, XSPH, and vorticity confinement.
- Pressure/Jacobi iteration count.
- Timestep and steps per second.
- PIC/FLIP blend.
- Advection scheme.
- CPU/GPU backend.
- Scene file selection.

Rheon implication:

- Separate solver selection from scene content.
- Treat solver features as capabilities so the UI can render consistent controls
  while unsupported controls are disabled or hidden.
- Include solver settings in saved scene or preset files when they affect output.

## Scenario And Preset Controls

Observed controls:

- Dam break.
- Cube.
- Faucet.
- Smoke mode.
- Liquid mode.
- Obstacle scenes.
- JSON scene files.
- Python/C++ example scripts.
- Config-property solver selection.

Rheon implication:

- Ship shared example scenes and fixtures from the start.
- Use the same fixtures for Rust/Zig parity and Bevy/Godot UI parity.

## Debug Controls

Observed controls:

- FPS output.
- Neighbor counts.
- Density and pressure inspection.
- Grid visibility.
- Surface particle coloring.
- Render modes for particles, lines, shapes, smoke, density, and divergence.
- GPU timing breakdowns.
- ImGui parameter panels.

Rheon implication:

- Debug views should be part of the shared frontend specification, not
  engine-specific extras.
- Add diagnostics early because solver tuning will be difficult without them.

## Export Controls

Observed controls:

- Mesh sequence export.
- Save/load simulation state.
- SVG and G-code export from particle trails.
- Output directories for frame/volume data.
- Export trail length, subsampling, segment length, dimensions, draw height,
  retract height, and feed rate.

Rheon implication:

- Export should be a first-class workflow, not an afterthought.
- Initial downstream exports should be derived from canonical 3D sample output
  and may include density/color, alpha mask, velocity, depth-like maps, object
  masks, and particle trail/path outputs.

## UI Contract Direction

Rheon should define a shared control schema with these groups:

- Scene.
- Solver.
- Emitters.
- Forces.
- Materials.
- Obstacles.
- Playback.
- Camera.
- Debug.
- Export.

Bevy and Godot should render this shared schema with the same visual layout,
labels, ranges, defaults, validation, and disabled states.
