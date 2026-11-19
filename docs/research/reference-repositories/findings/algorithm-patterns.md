# Algorithm Patterns

Initial scan date: 2026-06-06.

These patterns summarize solver ideas found across the reference repositories
and evaluate them against Rheon's goal: real-time, low-memory 3D simulation data
that downstream consumers can render from arbitrary camera angles.

## Stable Fluids / Eulerian Grid

Observed in:

- `physics/fluid-simulation-rust`
- `physics/fluidSim`
- `physics/GPU-GEMS-2D-Fluid-Simulation`
- `physics/GPU-GEMS-3D-Fluid-Simulation`
- `physics/godot-fluid-simulation`
- `physics/fluid-simulation`
- `physics2/FluidSimulation`

Typical stages:

- Add sources.
- Advect velocity and density/color.
- Diffuse fields.
- Compute divergence.
- Solve pressure with Jacobi or another linear solver.
- Subtract pressure gradient to project velocity to divergence-free flow.
- Apply boundaries.

Rheon fit:

- Useful when implemented as a derived 3D volume for smoke, ink, gas, density
  masks, velocity fields, and renderer/export data.
- Memory is predictable because state is a fixed set of grids/textures.
- Easy to expose 3D output channels: density, velocity, divergence, pressure,
  masks, and color.
- Dense grids make memory scale with represented volume rather than occupied
  fluid, so they should not be the canonical low-memory output target.
- Less natural for free-surface liquid unless paired with particles or surface
  reconstruction.

## Mixed Grid-Particle

Observed in:

- `physics2/FluidSimulation`
- `physics/Fluid_Simulation`
- `physics/GridFluidSim3D`

Typical patterns:

- Eulerian grid stores velocity or pressure.
- Particles carry visual trails, fluid markers, or liquid mass.
- PIC/FLIP blending controls stability versus detail.
- Marker particles separate air/fluid regions.

Rheon fit:

- Strong candidate because fields can drive particles, paths, masks, vector
  exports, and derived volumetric density output.
- Useful middle ground between a cheap grid solver and a full particle liquid.
- More complex than a pure particle solver but likely worth revisiting after the
  first sample-field prototype.

## SPH / WCSPH

Observed in:

- `physics/SPH-3D-Fluid-Simulation`
- `physics/SPH-Fluid-Simulator`
- `physics/sph-fluid-simualtion-rust`
- `physics/Fluid-Simulation-CPU`
- `physics/fluid_sim`
- `physics/VkFluidSim`
- `physics/Fluid-Sim`

Typical patterns:

- Particles carry position, velocity, mass, density, and pressure.
- Spatial hash/grid accelerates neighbor search.
- Smoothing kernels compute density, pressure forces, viscosity, and surface
  tension.
- Stability is controlled by timestep, stiffness, neighbor count, smoothing
  radius, damping, and boundary response.

Rheon fit:

- Strong fit for Rheon's primary output target when particles are exposed as
  implicit samples with support radius, density, velocity, material, and
  reconstruction metadata.
- Good for liquid blobs, droplets, splashes, and sparse occupied-fluid storage.
- More memory and tuning sensitive than low-resolution grid methods.
- Needs strong diagnostics and bounded particle counts to stay useful within
  host application memory budgets.

## PBF / PBD

Observed in:

- `physics/FluidSimulator`
- `physics/FluidSimulation`
- `physics/fluid-simulator-v2`

Typical patterns:

- Constraint-style particle correction improves stability across timesteps.
- Options such as `s_corr`, XSPH viscosity, and vorticity confinement tune
  appearance and stability.
- CPU/GPU parity is common in mature references.

Rheon fit:

- Good candidate for stable interactive liquid behavior.
- Worth researching if SPH proves too unstable or parameter-sensitive for
  artist-directed fluid shaping.
- Requires clear parity fixtures for Rust and Zig because iterative correction
  can drift across implementations.

## PIC / FLIP / MAC Grid

Observed in:

- `physics/FluidSim`
- `physics/GridFluidSim3D`
- `physics/Fluid_Simulation`

Typical patterns:

- Staggered MAC grids store velocity.
- Pressure solve enforces incompressibility.
- Particles transfer velocity to/from the grid.
- PIC/FLIP blend controls numerical damping versus detail.

Rheon fit:

- Strong for physically plausible liquid and smoke, especially if export quality
  matters.
- Higher implementation cost than Stable Fluids.
- Good long-term candidate once Rheon has a stable scene schema and output
  contract.

## MPM

Observed in:

- `physics/fluid-simulator-v2`

Typical patterns:

- Particles transfer mass/momentum to a grid, grid updates forces, and particles
  receive updated state.
- Material parameters can represent elastic, plastic, viscous, frictional, and
  sticky behavior.

Rheon fit:

- Relevant to non-Newtonian materials such as mud, goo, sand, snow, or paint.
- Likely too complex for the first implementation.
- Useful as a future solver family if Rheon leans into rheology-themed materials.

## Height-Map / 2.5D Surface Water

Observed in:

- `physics/Height-fluid-water-simulation`

Typical patterns:

- A texture stores height values.
- Shader passes update and render water disturbance.
- Interactions come from mouse input and objects disturbing the surface.

Rheon fit:

- Good low-memory approach for water surfaces and depth-like derived output.
- Does not satisfy the primary arbitrary-angle 3D output requirement by itself,
  but may produce useful special-case surface output or previews.

## TVD / Flux-Limiter Convection

Observed in:

- `physics/TVD_Fluid_Simulator`

Typical patterns:

- Convection schemes use flux limiters to reduce oscillation while preserving
  sharper features.

Rheon fit:

- Useful future research if low-resolution grid advection is too blurry.
- Not a first implementation target unless Stable Fluids output lacks readable
  detail.

## FEM / Engineering CFD

Observed in:

- `physics/fluidgeo-simulator`
- `physics/digital-twins-for-fluid-simulation`

Rheon fit:

- Low immediate relevance for renderer-agnostic fluid simulation.
- Useful architecture inspiration only when separating frontend, renderer,
  solver, inference, and deployment concerns.

## Initial Algorithm Direction

Best first prototype candidate:

- A deterministic `FluidSampleField3D` output with position, velocity, support
  radius, density, and material channels.

Best second candidate:

- A derived `VolumeField3D` or `SurfaceMesh` generated from the sample field for
  renderer/export consumers.

Particle-liquid candidate:

- SPH or PBF should be researched as the first solver family because both
  naturally produce sample-based fluid state.

Targeted follow-up:

- See `sample-field-target-reanalysis.md` for the re-scoped priority list and
  output-contract implications after selecting `FluidSampleField3D`.
