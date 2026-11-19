# Sample-Field Target Reanalysis

Reanalysis date: 2026-06-06.

This pass revisits the reference repositories after Rheon narrowed its primary
fluid output target to a sparse implicit 3D sample field. The goal is to find
ideas worth adapting for `FluidSampleField3D`, not to copy implementation code.

## Updated Lens

Rheon's fluid backend should produce renderer-agnostic 3D simulation data. The
backend should not choose particle sprites, screen-space fluid, raymarching,
marching cubes, or engine-specific materials as its canonical output.

The reference repos should now be judged by:

- Whether they naturally produce 3D particle/sample state.
- Whether sample memory scales with occupied fluid rather than world volume.
- Whether they define interpolation kernels, support radii, thresholds, or
  anisotropy that make natural rendering possible.
- Whether their solver state can be separated from exported frame state.
- Whether their architecture can be mirrored in both Rust and Zig.
- Whether derived volumes or meshes can be produced from the same sample frame.

## Highest-Value References

### `physics/sph-fluid-simualtion-rust`

Relevant files:

- `src/fluid_simulation/particle.rs`
- `src/fluid_simulation/smoothed_interaction.rs`
- `src/fluid_simulation/smothing_kernels.rs`
- `src/fluid_simulation/cell_manager.rs`

Observations:

- Minimal particle state is close to Rheon's first output shape: particle ID,
  cell key, position, velocity, and mass.
- Support radius and viscosity live at the interaction level, not per particle.
- Density and forces are computed from neighboring particles using smoothing
  kernels.
- Neighbor search uses a cell lookup table sorted by cell key.

Rheon implications:

- Good small Rust reference for a first CPU prototype.
- Treat `support_radius` as field-level metadata at first, with per-sample
  overrides only when needed.
- Export kernel identity and support radius explicitly so consumers do not have
  to guess how samples blend.

### `physics/SPH-Fluid-Simulator`

Relevant files:

- `src/Particle.h`
- `src/SPHSystem.h`
- `src/sph.cpp`
- `src/neighborTable.cpp`
- `src/kernels/sphGPU.cu`

Observations:

- Particle state includes position, velocity, acceleration, force, density,
  pressure, and hash.
- SPH settings precompute kernel coefficients for poly6, spiky gradient, and
  viscosity behavior.
- The CPU path hashes particles into 3D cells, sorts them by hash, builds a
  hash-to-first-particle table, then searches the 27 neighboring cells.
- The GPU path uses the same broad shape but adds a bounded neighbor list.
- Rendering is separate from simulation and uses instanced spheres.

Rheon implications:

- Confirms the primary sample attributes: position, velocity, density, pressure
  or pressure debug channel, and reconstruction kernel metadata.
- Bounded neighbor counts are worth tracking as diagnostics because GPU-friendly
  implementations often need limits.
- The rendered sphere size is not the canonical sample radius; the sample field
  should separately define simulation support radius and display/reconstruction
  radius semantics.

### `physics/Fluid-Simulation-CPU`

Relevant files:

- `src/Core/Particle.h`
- `src/Core/SpatialHash.h`
- `src/Core/SpatialHash.cpp`
- `src/Physics/SPHSolver.h`
- `src/Utils/Render.h`

Observations:

- The 3D particle carries position, velocity, force, density, pressure, and
  mass.
- The solver supports both 2D and 3D with dimension-specific kernels and
  constants.
- Per-thread neighbor buffers are reserved ahead of time to avoid allocations in
  the update loop.
- 3D rendering creates a screen-space potential field by splatting particles,
  accumulating weights, then thresholding.

Rheon implications:

- The zero-allocation thread-context pattern is useful for Rust and Zig parity.
- The render path is not a backend target, but it reinforces that each sample
  needs defined kernel, threshold, and density semantics.
- Surface tension uses normals and curvature-like terms, supporting optional
  `normal` and `curvature` channels later.

### `physics/FluidSimulator`

Relevant files:

- `core/include/fluid/core.h`
- `core/src/core.cpp`
- `core/src/init.cpp`
- `io/include/fluid/vtk_writer.h`
- `io/src/vtk_writer.cpp`

Observations:

- The current rewrite is a PBF/PBD-oriented particle solver focused on CPU/CUDA
  parity.
- Persistent state is stored as separate position and velocity arrays.
- Solver scratch stores predicted positions, position deltas, lambdas, density,
  vorticity, neighbor indices, prefix sums, and sorted grid entries.
- Scene initialization supports shapes and collision planes, while output can be
  written as VTK PolyData points.
- Optional appearance controls include tensile instability mitigation, XSPH
  viscosity, and vorticity confinement.

Rheon implications:

- Strong architecture reference for separating solver scratch from exported
  frame state.
- A compact frame view can be simpler than the internal solver layout.
- PBF is a strong candidate if SPH tuning feels too unstable for interactive
  use.
- Export should include enough metadata to reproduce a frame without requiring
  the consumer to understand the source scene JSON.

### `physics/VkFluidSim`

Relevant files:

- `src/models/model.h`
- `src/models/wcsph_model.cpp`
- `assets/shaders/simulation/common.slang`
- `assets/shaders/simulation/kernels/kernels_3d.slang`
- `assets/shaders/simulation/wcsph_model.slang`
- `assets/shaders/simulation/spatial_hash/spatial_hash_3d.slang`
- `assets/shaders/draw/particles_3d.slang`
- `assets/shaders/draw/raymarch.slang`
- `src/util/kernel.h`
- `src/util/volume_map.cpp`

Observations:

- Simulation buffers are position, velocity, density, and acceleration.
- Spatial hash buffers are separate from model buffers.
- Kernel coefficients are explicit and shared with shader code.
- The same simulation data can feed particle rendering or density raymarching.
- Volume maps are generated as derived sampled fields using kernels and SDFs.

Rheon implications:

- Excellent reference for keeping simulation, spatial indexing, and drawing as
  separate subsystems.
- `FluidSampleField3D` should define kernel coefficients or a stable kernel ID
  plus versioned formula.
- A `VolumeField3D` should be treated as a derived/cache product, not the
  primary backend cost center.

### `physics/GridFluidSim3D`

Relevant files:

- `src/markerparticle.h`
- `src/implicitpointprimitive.h`
- `src/implicitpointprimitive.cpp`
- `src/isotropicparticlemesher.h`
- `src/anisotropicparticlemesher.h`
- `src/anisotropicparticlemesher.cpp`
- `src/spatialpointgrid.h`
- `src/examples/cpp/example_export_particle_positions.h`

Observations:

- Marker particles carry position and velocity.
- Particle positions can be exported directly as point data.
- Isotropic reconstruction builds scalar fields from uniform-radius particles.
- Anisotropic reconstruction computes local covariance, converts it into an
  anisotropy matrix, and uses ellipsoid-like contributions to smooth surfaces.
- Polygonization can be sliced to control memory cost.

Rheon implications:

- Strong reconstruction reference even if Rheon does not adopt this grid solver
  early.
- Confirms that optional `anisotropy` should be part of the long-term sample
  schema for smoother natural surfaces.
- Derived mesh generation should be allowed to trade speed, memory, and visual
  quality independently from the core solver.

### `physics/Fluid-Sim`

Relevant files:

- `Assets/Scripts/Simulation/FluidSim.cs`
- `Assets/Scripts/Simulation/Compute/FluidSim.compute`
- `Assets/Scripts/Simulation/Compute/FluidMaths3D.hlsl`
- `Assets/Scripts/Helpers/SpatialHash/SpatialHash.cs`
- `Assets/Scripts/Rendering/Marching Cubes/MarchingCubesFluidRenderer.cs`
- `Assets/Scripts/Rendering/Raymarch/RayMarchingTest.cs`

Observations:

- The Unity reference exposes multiple display modes from the same simulation:
  raw particles, screen-space fluid, 3D density texture, raymarching, foam, and
  marching cubes.
- It stores positions, predicted positions, velocities, density/near-density,
  spatial keys, spatial offsets, and sorted indices.
- It can derive a 3D density texture by sampling particle density at grid
  points.
- Foam/spray/bubble particles use neighbor counts, velocity differences,
  lifetime, and scale.

Rheon implications:

- Good frontend architecture reference, not a backend API to copy.
- Reinforces that `FluidSampleField3D` should be enough for several renderers to
  derive their own display products.
- Secondary sample classes such as foam, spray, and bubbles can share the same
  frame shape with different material IDs and lifetime/scale attributes.

## Lower-Priority References Under The New Target

### `physics/fluid-simulator-v2`

This is useful for 2D PBF/SPH/MPM attribute ideas, interaction controls, and
material variation, but it is not a direct model for Rheon's 3D backend. The
rich 2D particle object includes density, near density, pressure, near pressure,
mass, previous position, predicted position, delta position, lambda, constraint,
color channels, and collision state.

Rheon implication: use this for control and material-channel ideas, not for the
core 3D representation.

### `physics/Fluid-simulator`

This simple 2D metaball-style project is not a solver candidate. It is useful
only as a reminder that visual naturalness can come from a lossy particle
blending model when influence radius and blending are well chosen.

Rheon implication: preserve reconstruction semantics as explicit metadata.

### Dense Grid And 2D Stable-Fluids References

The stable-fluids and GPU-Gems-style repositories remain useful for derived
volumes, smoke-like fields, and renderer/export paths. They should not drive
the canonical backend representation because dense memory scales with domain
volume instead of occupied fluid.

## Updated Output Shape

The reanalysis supports this frame direction:

```text
FluidFrame
  metadata
    frame_index
    simulation_time
    source_revision
    deterministic_seed
  sample_fields[]
    transform
    bounds
    sample_count
    reconstruction_kernel
    support_radius
    density_threshold
    attributes
      position
      velocity
      density
      material_id
      optional pressure
      optional mass
      optional age
      optional color
      optional anisotropy
      optional normal
      optional curvature
    optional_spatial_index
      cell_size
      sorted_indices
      cell_offsets
  derived_outputs[]
    optional VolumeField3D
    optional SurfaceMesh
```

## Decision Consequences

- Prioritize a CPU SPH or PBF prototype that outputs `FluidSampleField3D`.
- Keep solver scratch, spatial indexing, and exported frame data separate.
- Use a spatial hash/grid from the beginning; naive all-pairs search should only
  exist in tiny tests.
- Define kernel metadata in the output contract before building Bevy or Godot
  rendering parity.
- Treat derived volume textures, raymarchers, and marching-cubes meshes as
  frontend/export concerns.
- Add optional anisotropy later, but reserve the schema now so smoother
  reconstruction does not require a contract break.
- Track neighbor-count diagnostics because stability, performance, and visual
  quality depend on local sample density.

## Open Questions For The Next Design Pass

- Should `support_radius` initially be uniform per sample field, or should every
  sample store its own radius from the start?
- Should pressure and mass be required output attributes or debug/solver
  attributes?
- What exact kernel IDs and normalization rules should be versioned in the
  first contract?
- Should the optional spatial index be exported for every frame, or only for
  diagnostics and consumers that request it?
- How should Rust and Zig parity tests compare floating-point sample fields:
  exact bitwise, tolerance-based, or invariant-based?
