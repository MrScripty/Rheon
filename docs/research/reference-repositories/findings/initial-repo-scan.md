# Initial Repository Scan

Initial scan date: 2026-06-06.

This is the first pass across every top-level reference repository. It records
observed ideas and Rheon implications without copying source code.

## `physics/fluid-simulation-rust`

- Observed: Rust workspace split into a simulation crate and a web host. The
  solver follows Stable Fluids/Navier-Stokes stages with density, velocity,
  diffusion, advection, projection, divergence, and pressure/Poisson buffers.
- Controls: mouse-driven density and velocity sources, clear, time-step setter,
  diffusion setter.
- Rheon implication: strong model for keeping a headless simulation core
  separate from a host frontend. The public API shape around add-source,
  simulate, and read-back methods is relevant to Rust/Zig parity contracts.

## `physics/godot-fluid-sim`

- Observed: Godot 3D droplet approximation using RigidBody3D nodes or direct
  PhysicsServer/RenderingServer RIDs. A C# or C++ droplet server applies
  pairwise cohesive forces to sell surface tension and viscosity.
- Controls: server type, object type, generation interval, droplet count, gravity
  direction, scene-vs-RID performance mode.
- Rheon implication: useful Godot reference for engine-host lifecycle and
  performance tradeoffs. Less suitable as Rheon's core solver because it depends
  on Godot physics behavior and pairwise droplet costs.

## `physics/Fluid-Simulation`

- Observed: C++ grid fluid project with density fields, velocity fields,
  borders, colliders, user interaction, vorticity, and several solver variants.
- Controls: mouse-driven interaction, object dragging, borders, colliders,
  reset, and resolution/scenario setup.
- Rheon implication: useful concept source for treating obstacles, borders,
  colliders, and user forces as first-class scene elements in the shared scene
  schema.

## `physics/FluidSimulator`

- Observed: C++ Position Based Fluids/Particles rewrite focused on CPU/CUDA
  parity, CUDA kernels, runtime flags, and simple visualization/output.
- Controls: backend selection, scene file, output directory, steps per second,
  FPS, duration, debug printing, `s_corr`, XSPH viscosity, vorticity confinement,
  plane restitution, and friction.
- Rheon implication: high-value reference for parity discipline. Rust and Zig
  implementations should share scene inputs, feature flags, and output fixtures
  so solver behavior can be compared.

## `physics/sph-fluid-simualtion-rust`

- Observed: Rust/Piston particle solver with fixed particle arrays, Rayon
  parallel loops, cell manager for neighbor lookup, smoothing kernels,
  pressure/density/viscosity interactions, obstacles, gravity, and an external
  attractor.
- Controls: gravity toggle, dam break trigger, mouse attractor, obstacle
  boundaries, speed-colored particle rendering.
- Rheon implication: useful Rust module vocabulary for particles, cell
  management, obstacles, external attractors, and rendering separation.

## `physics/FluidSim`

- Observed: C++ PIC/FLIP simulator for smoke and liquid based on Bridson-style
  fluid simulation references. It can switch between 2D and 3D liquid with a
  compile-time define.
- Controls: run smoke or liquid scene variants.
- Rheon implication: good reference for a later liquid-focused solver, but more
  complex than the first low-memory sample-field pass.

## `physics/SPH-3D-Fluid-Simulation`

- Observed: 3D SPH using particles rather than an Eulerian grid.
- Controls: animation toggle, dam break, cube, faucet scenarios, tumble mode,
  gravity toggle, grid visibility, surface coloring, FPS output.
- Rheon implication: useful list of presets and debug views for a particle
  solver frontend.

## `physics/Fluid-simulator`

- Observed: simple two-dimensional particle fluid approximation rendered with
  metaball-like visuals. The README explicitly says the goal is real-time
  approximation rather than accuracy.
- Controls: mouse attraction, mouse repulsion, presets edited in source.
- Rheon implication: the "approximation that looks useful" mindset matches
  Rheon's low-fidelity 3D simulation goal. Runtime presets should replace
  compile-time defines.

## `physics/FluidSimulation`

- Observed: Position Based Fluids implementation with OpenMP and CUDA results,
  reporting 10k CPU particles and 64k CUDA particles in the README.
- Controls: not deeply documented in the first pass.
- Rheon implication: PBF is a candidate if Rheon needs stable liquid blobs or
  splashes beyond simpler sample-field behavior.

## `physics/GPU-GEMS-3D-Fluid-Simulation`

- Observed: Unity implementation based on GPU Gems 3D fluid simulation using
  compute buffers and a simplified ray-traced cube renderer.
- Controls: not deeply documented in the first pass.
- Rheon implication: useful for GPU grid-fluid rendering and for understanding
  texture/buffer tradeoffs when full 3D fields are needed.

## `physics/GridFluidSim3D`

- Observed: C++ PIC/FLIP 3D liquid simulator with a configurable
  `FluidSimulation` object, implicit fluid points, body forces, initialization,
  update loop, mesh output, save/load, diffuse particles, OpenCL acceleration,
  and Python bindings.
- Controls: C++ and Python API configuration, fluid points, body forces, grid
  dimensions, cell size, frame count, timestep, save/load state.
- Rheon implication: strong architecture reference for a headless simulation API,
  examples, state snapshots, and export passes. Mesh export may be heavier than
  Rheon's initial sample-field output.

## `physics/Fluid-Simulation-CPU`

- Observed: C++20 SPH with zero heap allocations in critical paths, adaptive CFL
  time stepping, spatial hashing, multithreading, and custom image output.
- Controls: tunable physical parameters are emphasized by the README.
- Rheon implication: useful CPU performance principles for both Rust and Zig:
  preallocate simulation state, keep critical loops allocation-free, track CFL
  stability, and expose diagnostics.

## `physics/fluid-simulator-v2`

- Observed: Java/LibGDX simulator containing MPM, viscoelastic SPH, customized
  SPH/liquid, and PBF solvers. A config file selects the solver.
- Controls: solver selection, gravity, emitter size, resolution/radius, timestep,
  plasticity, viscoelasticity, Box2D interaction, slow motion, smoke, particle
  render, lines/shapes, attraction, repulsion, ring creation, reset.
- Rheon implication: high-value control-surface reference. Rheon should define
  a solver-neutral control schema and only expose controls supported by the
  active solver.

## `physics/fluidSim`

- Observed: C++/OpenGL GPU Gems 2D fluid simulation with explicit shader stages
  for advection, divergence, Jacobi pressure solve, pressure boundary, and
  pressure-gradient subtraction.
- Controls: not deeply documented in the first pass.
- Rheon implication: useful reference for ordering GPU grid-fluid passes and for
  representing intermediate fields as named render/storage targets.

## `physics/Fluid_Simulation`

- Observed: C++ MAC grid implementation with semi-Lagrangian advection,
  Runge-Kutta/Euler tracing, PIC, FLIP, PIC/FLIP blending, conjugate-gradient
  pressure solve, Dirichlet boundaries, marker particles, and velocity extension.
- Controls: method/scenario examples visible through README outputs.
- Rheon implication: important algorithm comparison reference. It supports the
  decision to treat advection scheme and PIC/FLIP blend as solver parameters,
  not UI-specific behavior.

## `physics/Height-fluid-water-simulation`

- Observed: Unity height-map water using shaders. One shader updates height
  positions into a texture, another renders the water surface.
- Controls: mouse clicking and moving objects in water.
- Rheon implication: strong candidate pattern for cheap 2.5D water surfaces, but
  not a canonical backend output for arbitrary-angle 3D fluid.

## `physics/GPU-GEMS-2D-Fluid-Simulation`

- Observed: Unity GPU Gems 2D grid fluid. The README calls out many per-frame
  blits and notes that Jacobi iterations dominate the work and trade quality for
  performance.
- Controls: not deeply documented in the first pass.
- Rheon implication: useful for defining explicit quality/performance knobs such
  as pressure iterations and grid resolution.

## `physics/fluid_sim`

- Observed: C++/CUDA SPH with spatial hashing, density, pressure, viscosity,
  surface tension, gravity, boundary collisions, and tunable parameters.
- Controls: smoothing radius, grid resolution, stiffness, rest density,
  viscosity, surface tension, gravity, restitution, friction, damping, neighbor
  counts, density, and pressure diagnostics.
- Rheon implication: useful parameter set for a particle solver and for debug
  overlays that reveal why a simulation is unstable.

## `physics/fluid-simulation`

- Observed: Python/JS Stable Fluids implementation for active localization of
  gas leaks, based on Jos Stam's real-time fluid dynamics method.
- Controls: not deeply documented in the first pass.
- Rheon implication: useful smoke/gas reference and reminder that grid fluids
  can serve non-visual planning workflows when they expose field data.

## `physics/Fluid-Sim`

- Observed: Unity SPH and rendering project inspired by Seb Lague, with
  references to SPH, viscoelastic fluids, GPU particle methods, screen-space
  fluid rendering, spray, foam, and bubbles.
- Controls: not deeply documented in the first pass.
- Rheon implication: useful rendering reference for particle-liquid visuals if
  Rheon later needs derived surface, spray, foam, or bubble outputs.

## `physics/godot-fluid-simulation`

- Observed: Godot GPU compute addon with storage textures for velocity,
  pressure, color, divergence, input forces, input colors, and temp buffers.
  Compute passes include apply forces, apply colors, advection, diffusion,
  projection, boundary, and color advection. Initialization and cleanup are run
  on the render thread.
- Controls: demo writes force and color input images from mouse motion and
  supports scene reload/quit.
- Rheon implication: very high-value Godot reference. Rheon's Godot frontend can
  host compute resources, but shared solver behavior still needs a contract so
  Godot does not become the source of truth.

## `physics/SPH-Fluid-Simulator`

- Observed: C++/OpenGL SPH reference with clear documentation of spatial hashing
  and multithreading.
- Controls: interactive program, details not deeply scanned beyond README.
- Rheon implication: useful explanatory reference for documenting a particle
  solver and its neighbor-search invariants.

## `physics/digital-twins-for-fluid-simulation`

- Observed: NVIDIA Omniverse digital twin blueprint with separated web frontend,
  rendering application, AI inference service, deployment profiles, and explicit
  runtime controls.
- Controls: lite profile exposes velocity and spoiler; standard profile adds
  rims and mirrors.
- Rheon implication: architecture reference for separating UI, rendering host,
  solver/inference service, and deployment profiles. Algorithmically less
  relevant to Rheon's local low-memory simulation core.

## `physics/fluid-simulator`

- Observed: Java/LibGDX viscoelastic particle fluid based on Clavet et al.
- Controls: parameter tuning with keyboard, HUD, reset, attraction, repulsion,
  ring creation, particle creation, and deletion around cursor.
- Rheon implication: useful low-cost liquid control patterns and pointer-based
  authoring interactions.

## `physics/VkFluidSim`

- Observed: C++/Vulkan SPH/WCSPH with compute shaders, all simulation buffers on
  GPU, JSON scene configuration, volume-map boundary objects, ImGui controls,
  and future plans for IISPH/DFSPH, glTF, solid/viscoelastic fluids, and export.
- Controls: run/pause/reset, camera controls, simulation parameters, gravity,
  smoothing radius, wall damping, pressure multiplier, viscosity, target density,
  wall stiffness, stiffness, exponent, scene files.
- Rheon implication: strong reference for scene schemas, GPU-resident buffers,
  debug UI, boundary objects, and explicit parameter panels.

## `physics/fluidgeo-simulator`

- Observed: Fortran FEM fluid-geomechanics coupling for unconventional petroleum
  reservoirs.
- Controls: not relevant in the first pass.
- Rheon implication: low immediate relevance. Keep only as a possible reference
  for FEM-style coupling concepts if Rheon ever expands beyond visual fluid
  authoring.

## `physics/TVD_Fluid_Simulator`

- Observed: C++ fluid simulator focused on Total Variation Diminishing
  convection schemes and flux limiters.
- Controls: run scripts and plotting workflow.
- Rheon implication: useful if Rheon later needs higher-quality grid advection
  while preserving sharp features at low resolution.

## `physics2/Fluid-Simulation`

- Observed: Zig rewrite scaffold for a fluid simulation app, with native
  lifecycle functions, platform abstraction, Metal support, shader library
  grouping, and start/update/draw exports. The solver appears early or
  incomplete in this local copy.
- Controls: not yet meaningful in the first pass.
- Rheon implication: high-value Zig architecture reference for native runtime
  organization, platform-specific graphics isolation, and exported lifecycle
  functions, but not currently a solver reference.

## `physics2/FluidSimulation`

- Observed: TypeScript/WebGL mixed grid-particle fluid simulation. It solves
  incompressible Navier-Stokes on a lower-resolution velocity grid, advects
  Lagrangian particles through the field, and exports SVG/G-code trail paths.
- Controls: swipe/cursor forces, freeze/export workflow, particle count, trail
  length, trail subsampling, regenerate, SVG segment length, G-code size,
  retract/draw height, feed rate, bidirectional path optimization.
- Rheon implication: useful downstream-export reference. It treats fluid
  simulation as a generator for artifacts, but its 2D export workflow belongs
  outside Rheon's backend simulator boundary.
