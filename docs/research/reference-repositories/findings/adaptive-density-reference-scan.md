# Adaptive-Density Reference Scan

Scan date: 2026-06-06.

This pass looked for reference implementations similar to Rheon's target:
camera-informed, variable-density 3D fluid simulation where simulation samples can
branch or merge over time while preserving enough off-camera state to refine
plausibly when the camera moves.

## Conclusion

No direct match was found in the local reference repositories.

Several repos contain useful adjacent ideas, but they do not implement the full
Rheon target of dynamic 3D sample density driven by screen-space coverage,
minimum off-camera density, and split/merge refinement.

## Closest Partial Matches

### `physics2/FluidSimulation`

Relevant files:

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics2/FluidSimulation/src/constants.ts`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics2/FluidSimulation/src/particles.ts`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics2/FluidSimulation/src/fluid.ts`

Observations:

- Particle count is derived from canvas width, canvas height, and a configured
  particles-per-pixel density, capped by a maximum particle count.
- On resize, particle buffers are recreated and initialized for the new canvas
  size.
- The fluid field textures are resized according to screen dimensions and a scale
  factor.

Why it is not equivalent:

- It is a 2D browser/canvas simulation, not a renderer-agnostic 3D fluid backend.
- Resizing recreates particle state instead of refining existing state.
- There is no off-camera state, 3D arbitrary-view output, or split/merge
  preservation of mass and momentum.

Rheon implication:

- Useful as a simple precedent for a screen-space budget formula.
- Not suitable as the adaptive 3D simulation architecture.

### `physics/Fluid-Sim`

Relevant files:

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/Fluid-Sim/Assets/Scripts/Simulation/FluidSim.cs`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/Fluid-Sim/Assets/Scripts/Simulation/Compute/FluidSim.compute`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/Fluid-Sim/Assets/Scripts/Rendering/ScreenSpace/Smoothing/GaussSmooth/GaussSmooth.cs`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/Fluid-Sim/Assets/Scripts/Rendering/ScreenSpace/Smoothing/GaussSmooth/GaussPass.hlsl`

Observations:

- The simulation allocates particle buffers from the spawned particle count and
  runs fixed-size compute passes over that particle count.
- The solver uses a single smoothing radius and fixed particle buffers for the
  active simulation.
- A 3D density texture can be derived from particles for volumetric rendering.
- Screen-space smoothing can project a world-space blur radius into pixel space,
  with a maximum screen-space radius cap.

Why it is not equivalent:

- Screen-space logic is render smoothing, not solver density control.
- The simulation does not branch or merge particles based on camera coverage.
- The 3D density texture is a derived render product, not the canonical adaptive
  simulation state.

Rheon implication:

- Useful reference for deriving render products from particles and for
  depth-aware smoothing.
- The adaptive-density decision should stay in Rheon's backend budget/refinement
  layer, not in renderer-only blur passes.

### `physics/fluid_sim`

Relevant files:

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/fluid_sim/fluid_sim/fluid_renderer.h`

Observations:

- The screen-space fluid renderer computes a blur kernel radius from world-space
  radius, projection scale, and depth.
- Near particles receive a wider screen-space smoothing kernel than distant
  particles, capped by a maximum blur radius.

Why it is not equivalent:

- This adapts rendering reconstruction, not simulation sample density.
- Particle count and simulation state are not split or merged by visibility.

Rheon implication:

- Good visual reconstruction reference for hiding coarse samples and late
  refinement.
- Not a solver architecture for adaptive density.

### `physics/GridFluidSim3D`

Relevant files:

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/GridFluidSim3D/src/fluidsimulation.h`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/GridFluidSim3D/src/fluidsimulation.cpp`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/GridFluidSim3D/src/fluidbrickgrid.h`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/GridFluidSim3D/src/fluidbrickgrid.cpp`

Observations:

- The solver uses a grid-particle architecture with marker particles, MAC
  velocity fields, pressure solve, and output reconstruction.
- Output reconstruction supports surface subdivision, preview meshes, isotropic
  particle meshing, and anisotropic particle meshing.
- Brick output tracks density/intensity over a brick grid and smooths intensity
  changes over time.
- Marker particles are removed when a grid cell exceeds a maximum particle count.

Why it is not equivalent:

- Surface subdivision and anisotropic meshing are output reconstruction controls,
  not adaptive simulation density.
- Brick-grid density is an output effect and temporal smoothing mechanism, not
  particle split/merge refinement.
- The particle cap removes excess particles; it does not preserve state through
  controlled merge operations.

Rheon implication:

- Strong reference for reconstruction, anisotropy, temporal smoothing, and
  output controls.
- We should treat its adaptive-looking features as render/export-side tools, not
  as direct support for camera-driven solver LOD.

### `physics/digital-twins-for-fluid-simulation`

Relevant files:

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/digital-twins-for-fluid-simulation/docs/developer-guide.md`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/digital-twins-for-fluid-simulation/stages/Base.usda`

Observations:

- The USD domain has refinement variants for regular VTK image-data sampling
  grids.
- Default and higher-resolution variants target different approximate point
  counts.
- Results are pushed into visualization field arrays and rendered as volume,
  slice, or streamline outputs.

Why it is not equivalent:

- Refinement is a predeclared regular sampling-grid choice for inference, not a
  dynamic fluid simulation LOD mechanism.
- There is no local split/merge, per-camera density field, or adaptive off-camera
  simulation state.

Rheon implication:

- Useful reference for declaring refinement levels, cache keys, and visualization
  separation.
- Not a match for runtime adaptive particle/sample density.

### `physics/VkFluidSim`

Relevant files:

- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/VkFluidSim/src/models/model.h`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/VkFluidSim/src/models/model.cpp`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/VkFluidSim/assets/shaders/simulation/wcsph_model.slang`
- `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics/VkFluidSim/src/util/volume_map.cpp`

Observations:

- Simulation uses fixed particle counts, fixed buffers, and a global smoothing
  radius.
- Derived volume maps use kernel support radius and sampled fields.
- Spatial hash and simulation buffers are cleanly separated.

Why it is not equivalent:

- No camera-driven sample budget was found.
- No variable per-particle support radius, adaptive particle split, or adaptive
  merge was found.

Rheon implication:

- Good architecture reference for fixed-resolution SPH buffers and derived volume
  products.
- Adaptive density remains a Rheon-specific design layer on top of this style of
  solver organization.

## Non-Matches Worth Noting

- `physics/fluidgeo-simulator` contains solver coarsening/refinement concepts in
  the numerical linear algebra sense, but not visual or particle density LOD.
- Unity and Godot engine metadata contains many LOD, mesh, and octree references;
  these are engine/rendering systems rather than repo-specific fluid simulation
  density control.
- Several SPH/PBF repos expose smoothing radius or target density controls, but
  the controls are global simulation parameters rather than local adaptive sample
  density.

## Design Consequences For Rheon

- Rheon's adaptive-density system should be treated as original design work,
  informed by references but not directly modeled on one repo.
- First implementation should keep uniform sample spacing and fixed support radius.
- Screen-space budgeting can be global at first: use viewport size, projected
  coverage, min/max sample counts, and a minimum world-space density floor.
- Local variable density should come later, after the first solver exposes
  explicit mass, support radius, LOD level, refinement state, and diagnostics.
- Split/merge operations need Rheon-owned invariants: preserve mass or density
  contribution, center of mass, momentum, material identity, and deterministic
  placement.
- Off-camera fluid should default to coarse simulation rather than culling.

## Practical Ideas To Adapt

- From `physics2/FluidSimulation`: simple pixels-to-particles budget math.
- From `physics/Fluid-Sim`: deriving 3D density textures from particles and using
  depth-aware screen-space smoothing.
- From `physics/fluid_sim`: world-radius-to-screen-radius reconstruction kernels.
- From `physics/GridFluidSim3D`: anisotropic reconstruction and temporal smoothing
  of output intensity.
- From `physics/digital-twins-for-fluid-simulation`: explicit refinement variants,
  field-array separation, and cacheable visualization outputs.
- From `physics/VkFluidSim`: separation of simulation buffers, spatial indexing,
  kernel metadata, and derived volume maps.

## Follow-Up Questions

- What minimum world-space density is enough to refine a distant/off-camera region
  without visible popping?
- Should split/merge be implemented on particles directly, or through an
  intermediate adaptive sample layer derived from a simpler uniform solver?
- Should local adaptive density be allowed during live simulation, or only during
  export/camera-path precomputation until parity behavior is stable?
