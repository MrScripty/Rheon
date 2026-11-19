# Fluid Output Representation

Rheon's backend must produce renderer-agnostic 3D data. It should not produce a
final view, camera projection, or display-specific render. Consumers such as
Bevy, Godot, offline renderers, or export tools should decide how to display or
convert the data.

## Core Requirement

The backend output must describe a 3D fluid object that can be viewed from any
arbitrary camera angle in a 3D environment.

2D images, 2D fields, and camera-specific buffers may be useful derived outputs,
but they are not suitable as the canonical backend representation.

The README's 2D reference-image use case describes a downstream rendered result.
That flattening step is outside the fluid simulator backend boundary.

## Recommended Contract

Use a sparse implicit 3D sample field as the primary backend output:

1. `FluidSampleField3D`: primary canonical output.
2. `VolumeField3D`: optional derived/cache output.
3. `SurfaceMesh`: optional derived liquid-surface output.

This keeps simulation memory and compute primarily dependent on occupied fluid
samples instead of the total world volume. It also avoids low-resolution voxel
blockiness by letting each sample describe a smooth region of influence.

## Primary Output: `FluidSampleField3D`

The primary output should be a point cloud of fluid samples. Each sample stores
enough information for consumers to reconstruct a natural-looking implicit 3D
fluid field by blending neighboring samples with a known kernel.

Required field metadata:

- World transform.
- Domain bounds or broadphase bounds.
- Frame index.
- Simulation time.
- Deterministic seed or source scene revision.
- Reconstruction kernel identifier.
- Attribute list and formats.
- Spatial index metadata, if included in the frame.

Recommended sample attributes:

- `position`: 3D sample position.
- `velocity`: 3D sample velocity.
- `radius` or `support_radius`: influence distance for reconstruction.
- `density`: local fluid density or opacity contribution.
- `material_id`: material or fluid class identifier.
- `mass`: optional at first, but required once samples can have different local
  density or split/merge behavior.
- `color`: optional simulation color or dye.
- `age`: optional lifetime/fade control.
- `temperature`: optional smoke/fire behavior channel.
- `anisotropy`: optional ellipsoid orientation/shape for smoother surfaces.
- `normal` or `curvature`: optional reconstruction hints for surface rendering.
- `lod_level`: optional adaptive-density tier.
- `parent_id` or `source_id`: optional lineage marker for split/merge
  diagnostics.
- `refinement_state`: optional adaptive-density transition state.
- `refinement_weight`: optional blend value for hiding split/merge transitions.

Recommended reconstruction metadata:

- Kernel type, such as cubic spline, Gaussian, metaball, or project-specific
  polynomial kernel.
- Kernel normalization rules.
- Blend mode for density/material/color.
- Threshold semantics for deriving an opaque liquid surface.
- Units for radius and density.

Why this should be primary:

- It is camera-independent.
- It is sparse: empty world space does not require stored voxels.
- It can look smoother than low-resolution voxels because each sample has a
  continuous influence shape.
- It fits SPH, PBF, FLIP, MPM, and other particle-oriented solvers naturally.
- It lets renderers choose particles, splats, metaballs, ray-marched implicit
  fields, rasterized volumes, or derived meshes.
- It keeps the simulator focused on fluid state rather than renderer-specific
  interpretation.

Memory and compute shape:

- Core state memory is primarily `O(n)` where `n` is the number of samples.
- Core neighbor-based simulation work is roughly `O(n * k)` where `k` is the
  average nearby-neighbor count inside the support radius.
- A spatial hash, grid, or BVH is required so neighbor lookup does not become
  `O(n^2)`.
- Derived voxel volumes or images may still depend on requested output
  resolution, but that is not the primary simulation cost.

## Screen-Space Budget Input

The backend may use camera and viewport information from a frontend or export
tool to choose an efficient simulation density. This does not make the output
camera-specific; it only constrains how much detail the backend chooses to
simulate for a particular render target.

A budgeted frame remains a 3D sample field, but it may be intentionally less
detailed than ideal from another camera. Use a conservative multi-camera budget
or disable screen-space downsampling when unknown future viewpoints matter more
than efficiency.

Recommended budget input:

- Viewport width and height in pixels.
- Visible screen-space fraction of the fluid, normalized from `0.0` to `1.0`.
- Target samples per visible pixel, usually at or below `1.0`.
- Minimum and maximum sample counts.
- Minimum world-space density for off-camera, distant, or low-coverage regions.
- Off-camera simulation policy.
- Camera transform and projection when local importance is needed.
- Optional camera path or lookahead time for animated exports.
- Optional screen-space importance tiles for local adaptive density.

For a first implementation, use the budget to choose a global sample count:

```text
target_sample_count =
  clamp(width_px * height_px * visible_fraction * target_samples_per_pixel,
        min_sample_count,
        max_sample_count)
```

Local adaptive density should come later. It requires sample split/merge,
per-sample mass, varying support radius, temporal hysteresis, and deterministic
budget history so Rust and Zig outputs remain comparable.

Off-camera fluid should keep a coarse persistent state by default. The sample
field can be lower detail outside the render camera, but it should retain enough
mass, velocity, material, and connectivity to refine plausibly if the camera
moves into that region.

## Optional Output: `VolumeField3D`

A 3D volume field remains useful, but it should be a derived/cache output rather
than the canonical backend representation.

Recommended channels:

- `density`: scalar fluid density or opacity source.
- `velocity`: 3D vector field.
- `material_id`: material or fluid class identifier.
- `color`: optional simulation color or dye.
- `temperature`: optional smoke/fire control channel.
- `age`: optional lifetime/fade control channel.
- `sdf` or `level_set`: optional liquid surface or boundary distance field.
- `pressure`: optional debug/export channel.
- `divergence`: optional debug/export channel.

Why volumes should be optional:

- They are easy for renderers and exporters to consume.
- They support ray marching, slicing, meshing, and renderer-native volume assets.
- They are good for smoke, mist, ink, dye, and soft volumetric distribution.
- Dense volume memory scales with domain resolution, including empty space.
- Low-resolution volumes can look blocky without filtering or reconstruction.

Early implementation note:

- A small derived dense volume can be useful for tests, debug views, and export
  experiments.
- The canonical frame should still contain samples so a later implementation can
  avoid storing empty space.

## Optional Output: `SurfaceMesh`

A mesh is useful for opaque liquid surfaces and downstream 3D tools, but it
should be derived from the sample field or a derived volume/level set rather
than required for every solver.

Recommended mesh fields:

- Vertex positions.
- Normals.
- Triangle indices.
- Material IDs or groups.
- Optional velocity at vertices.
- Optional source frame metadata.

Why meshes should be optional:

- They are directly consumable by many 3D engines.
- They are useful for liquid-like objects where a visible surface matters.
- They discard volumetric density information that is useful for smoke, mist,
  and transparent fluid.
- Surface reconstruction can be expensive and solver-specific.

## Representations To Avoid As Canonical Output

### Camera-Specific Images

Rendered color, depth, alpha, and normal images are useful export products, but
they depend on a camera and renderer. They should be generated by consumers or
by explicit export tools, not by the backend's core simulation contract.

### 2D Fields

2D fields are useful for demos and certain water-surface effects, but they do
not satisfy arbitrary-angle 3D environment use. They may be derived from the 3D
sample field for previews, testing, or special cases.

### Mesh-Only Output

Mesh-only output is too narrow for smoke, density fields, and transparent fluid.
It also hides important simulation channels such as velocity and density.

### Voxel-Only Output

Voxel-only output makes simulation memory scale with the represented volume
rather than occupied fluid. It also risks blocky results at the low resolutions
Rheon is likely to target.

## Frame Contract Direction

A future frame contract should look conceptually like this:

```text
FluidFrame
  metadata
    frame_index
    simulation_time
    source_scene_id
    seed
    simulation_budget_used
  sample_fields[]
    transform
    bounds
    reconstruction_kernel
    attributes[]
    optional_spatial_index
  volume_fields[]
    transform
    bounds
    voxel_size
    storage_layout
    channels[]
  surface_meshes[]
    transform
    attributes[]
```

The exact Rust and Zig types should be defined later, but this shape captures
the ownership rule: the backend owns simulation data, while consumers own
rendering.

## Decision Criteria For Output Formats

Prefer output formats that:

- Preserve 3D spatial meaning independent of camera angle.
- Keep simulation memory tied to occupied fluid, not empty world volume.
- Support screen-space simulation budgeting so the backend does not produce
  substantially more samples than a render target can use.
- Preserve a configurable minimum density outside the current render camera so
  later camera moves can be refined without obvious artifacts.
- Can be consumed by both Bevy and Godot.
- Can be produced by both Rust and Zig implementations.
- Preserve simulation channels needed by renderers and exporters, not just final
  visual output.
- Support deterministic frame comparisons for parity tests.
- Allow renderers to choose their own display technique.
- Define reconstruction semantics clearly enough that consumers can render the
  same frame in recognizably equivalent ways.

## Initial Recommendation

Start with `FluidSampleField3D` as the canonical backend output.

Required first-frame attributes:

- `position`
- `velocity`
- `support_radius`
- `density`
- `material_id`

Add `color`, `age`, and `anisotropy` once scene authoring and rendering need
them.

Add `mass`, `lod_level`, and per-sample `support_radius` when adaptive local
density is implemented.

Add derived `VolumeField3D` and `SurfaceMesh` outputs only when consumers need
them for rendering, export, testing, or debugging.

See `screen-space-density.md` for the viewport feedback and adaptive-density
design direction.
