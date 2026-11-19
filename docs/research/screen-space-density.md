# Screen-Space Simulation Density

Design note date: 2026-06-06.

Rheon should avoid simulating detail that cannot be seen in the final render.
The simulation density should be informed by how much screen space the fluid
occupies from the camera that will render the image or animation.

This is a budget input to the backend, not a change to the output ownership
rule. The backend still produces renderer-agnostic 3D data. Frontends and export
tools provide camera and viewport hints so the backend can choose an efficient
sample density.

A budgeted frame remains 3D data, but its density is optimized for the target
camera or camera path. If a frame must support unknown future cameras, use a
conservative multi-camera budget or disable screen-space downsampling.

## Goal

Use roughly no more than one meaningful fluid sample per visible pixel, unless a
scene or export explicitly asks for oversampling.

The intent is to maximize the value of every simulated point:

- Nearby visible regions can receive more samples.
- Distant or small screen-space regions can use fewer samples.
- Off-screen regions should keep at least a coarse persistent state unless scene
  rules explicitly allow pausing or culling.
- Derived voxel volumes should use a similar pixel-budget rule instead of dense
  world-space resolution by default.

## Frontend Budget Feedback

The Bevy and Godot frontends should compute or provide the same visibility
budget input for the backend.

Recommended input:

```text
SimulationViewBudget
  viewport_width_px
  viewport_height_px
  visible_screen_fraction
  target_samples_per_pixel
  min_sample_count
  max_sample_count
  min_samples_per_world_volume
  off_camera_policy
  camera_transform
  projection
  view_frustum
  frame_index
  simulation_time
  lookahead_time
  optional_camera_path
  optional_importance_tiles[]
```

Minimum first version:

- `viewport_width_px`
- `viewport_height_px`
- `visible_screen_fraction`: normalized `0.0` to `1.0`
- `target_samples_per_pixel`: default at or below `1.0`
- `min_sample_count`
- `max_sample_count`
- `min_samples_per_world_volume`: density floor for areas that are small,
  distant, or outside the render camera.
- `off_camera_policy`: default `coarse_simulate`.

The frontend can estimate `visible_screen_fraction` by projecting the fluid
bounds, using a visibility pass, or using a conservative bounding proxy. Exact
pixel coverage is not required for the first version.

## Global Density Rule

The simplest policy is a global sample budget:

```text
pixel_budget = viewport_width_px
             * viewport_height_px
             * visible_screen_fraction
             * target_samples_per_pixel

target_sample_count = clamp(pixel_budget, min_sample_count, max_sample_count)
```

For `FluidSampleField3D`, the backend uses `target_sample_count` to choose an
initial particle/sample spacing and support radius. For a derived
`VolumeField3D`, the backend or consumer can use the same budget to choose voxel
count or texture resolution.

This should be the first implementation target because it keeps the solver
close to uniform-resolution SPH/PBF behavior.

## Off-Camera Simulation

Screen-space budgeting must not mean that off-camera fluid disappears from the
simulation. Fluid outside the render camera can still move into view, influence
visible fluid, cast derived shadows/reflections in a renderer, or become visible
after a camera cut.

Recommended default policy:

- Keep all active fluid in the simulation domain.
- Apply a minimum world-space density floor even when screen-space coverage is
  zero.
- Simulate off-camera regions at coarse density or reduced update frequency
  only when that does not break visible behavior.
- Keep boundary, emitter, obstacle, and force interactions active for off-camera
  fluid.
- Record when a region is coarse, sleeping, or fully active for diagnostics.

Suggested off-camera policies:

```text
coarse_simulate  Keep minimum density and continue stepping.
reduced_rate     Step less frequently, then catch up before visibility.
sleep_cached     Freeze only when isolated from visible or soon-visible fluid.
full_simulate    Ignore screen-space downsampling for protected regions.
culled           Allowed only for effects that cannot return to visibility.
```

`coarse_simulate` should be the default. `culled` should be opt-in because it
destroys state that may be needed if the camera moves.

## Minimum Density Floor

Rheon needs enough off-camera and distant structure to refine plausibly when a
camera moves into that region. A density floor prevents the simulator from
collapsing a large volume into too few samples to branch from.

The floor can be defined as one or more scene settings:

```text
AdaptiveDensityFloor
  min_sample_count
  min_samples_per_world_volume
  min_samples_per_emitter
  min_samples_per_material_region
  max_lod_level
```

The floor should be high enough to preserve coarse shape, velocity, material,
and connectivity. It does not need to preserve full physical detail.

## Dynamic Density Over Time

Camera animation and fluid movement can change screen-space coverage while the
simulation runs. Rheon should support density changes over time, but the changes
must be temporally stable.

Required controls:

- Hysteresis: density should change only after the new budget differs by a
  meaningful threshold.
- Rate limits: sample count should not change too much in one simulation step.
- Lookahead: if the frontend has a camera path, send a short future window so
  the backend can pre-refine before the camera arrives.
- Stable seeds: split positions and merge choices should be deterministic for a
  scene seed and budget history.
- Recorded budgets: exports should record the budget inputs used for each frame
  so Rust and Zig runs can be compared.

Without these controls, adaptive density will create visual popping, unstable
neighbor counts, and nondeterministic parity results.

## Refinement Branching

When a region needs higher resolution, Rheon should refine the existing coarse
samples rather than restarting the simulation. This is branching in the sample
topology: one coarse sample can become several child samples that approximate
the same local fluid state at a smaller spacing.

Recommended split sequence:

1. Select samples whose current `lod_level`, projected size, or local importance
   is too coarse.
2. Generate child offsets in a deterministic blue-noise, lattice, or kernel
   pattern inside the parent support radius.
3. Assign each child a fraction of the parent mass or density contribution.
4. Give children velocities from the parent plus an optional interpolated local
   velocity gradient or seeded micro-variation.
5. Reduce child support radii toward the target spacing.
6. Keep the parent as a fading carrier for a short transition window or replace
   it only after children have relaxed.
7. Run one or more local relaxation steps to remove clumps and holes before the
   refined region becomes visually important.

This will not be perfectly physically accurate, but it can be visually plausible
if mass, momentum, material, and coarse shape are preserved.

Recommended merge sequence:

1. Select compatible child samples whose projected contribution is below the
   current budget.
2. Combine them into a parent at the mass-weighted center.
3. Preserve total mass or density contribution.
4. Preserve momentum by using mass-weighted velocity.
5. Increase support radius enough to cover the merged region without holes.
6. Fade or relax the transition to avoid a visible pop.

Do not split or merge directly at the visible surface if it can be avoided. Bias
refinement to happen slightly before visibility using camera lookahead, and hide
late refinement with density/opacity ramps or reconstruction smoothing.

## Spatially Varying Density

The long-term target is local density adaptation: areas that occupy more screen
space should get finer samples than areas that are distant or less visible.
A small close fluid region may deserve more samples than a much larger distant
region if it covers more pixels in the final camera.

This requires an importance field over the simulation:

```text
SampleImportance
  world_region
  screen_coverage
  desired_sample_spacing
  desired_support_radius
  priority
```

The frontend can provide `importance_tiles` or the backend can derive local
importance by projecting the sample bounds into camera space. A tile-based
screen-space importance map is likely more practical than a per-pixel map.

Spatially varying density should affect:

- Sample spacing.
- Support radius.
- Neighbor-search cell size or multilevel index selection.
- Derived volume voxel spacing.
- Optional mesh reconstruction resolution.

## Split And Merge Invariants

Variable density means samples must branch and merge. These operations should
preserve simulation meaning instead of merely adding or deleting points.

Splitting one sample into several child samples should preserve:

- Total mass or density contribution.
- Center of mass.
- Momentum.
- Material ID.
- Age and color where applicable.
- Deterministic child placement.

Merging nearby compatible samples should preserve:

- Total mass or density contribution.
- Center of mass.
- Momentum.
- Material ID compatibility.
- A support radius large enough to avoid visible holes.

Recommended sample metadata for adaptive density:

- `mass`: needed when samples have different sizes.
- `support_radius`: may vary per sample once adaptation is local.
- `lod_level`: discrete resolution tier.
- `parent_id` or `source_id`: optional diagnostic for split/merge tracking.
- `importance`: optional diagnostic for budget decisions.
- `refinement_state`: optional transition state such as stable, splitting,
  merging, relaxing, or sleeping.
- `refinement_weight`: optional blend factor used to hide split/merge
  transitions.

## Solver Implications

Uniform-resolution SPH/PBF assumes similar particle spacing and neighbor counts.
Local adaptive density complicates density estimation, pressure correction,
stability, and boundary handling.

Implementation order should be:

1. Uniform sample field with fixed support radius.
2. Global screen-space sample budget that changes only between runs or at slow,
   rate-limited intervals.
3. Global dynamic resampling with strict hysteresis and deterministic fixtures.
4. Minimum-density off-camera simulation with diagnostics.
5. Local adaptive density with per-sample mass and support radius.
6. Advanced split/merge using local importance fields and future camera paths.

This preserves momentum while still allowing the project to move toward the
larger design goal.

## Backend Boundary

The backend may use camera and viewport information to decide how much detail to
simulate, but it should not output camera-specific images as its canonical
result.

Good backend inputs:

- Viewport resolution.
- Screen-space coverage.
- Camera path for an export.
- Importance tiles.
- Sample count and memory limits.
- Minimum world-space density floor.
- Off-camera simulation policy.

Good backend outputs:

- `FluidSampleField3D` with adaptive sample metadata.
- Diagnostics showing budget, visible coverage, sample count, split count, merge
  count, and neighbor-count distribution.
- Recorded budget metadata for reproducibility.
- Optional derived `VolumeField3D` or `SurfaceMesh` when requested.

Avoid as canonical backend output:

- Final color images.
- Camera-specific depth buffers.
- Screen-space-only particles.
- A representation that cannot be viewed from a different camera after the
  frame is produced.

## Open Questions

- Should the first `FluidSampleField3D` contract require `mass`, or keep it
  optional until local adaptive density starts?
- Should screen-space budgets be part of the scene file, export job, or runtime
  frontend state?
- What hysteresis thresholds avoid popping without wasting too many samples?
- How should parity tests compare frames when adaptive split/merge changes
  sample identity?
- What default density floor is enough to refine plausibly without wasting the
  budget?
