# Live desktop viewer

Run `cargo run --locked --release --features desktop --bin rheon-desktop`.
The desktop keeps the existing CPU solver and egui/eframe renderer. It displays
transparent pressure-colored voxel volumes, the rotating emitter, the unit box
and sampled worker positions. Occupancy threshold changes only the preview.

The default material scene uses water, a 1 m cube, initial vacuum and Earth
gravity. Domain, Fluid material, Emitter, Simulation physics, Preview quality,
Numerical history storage, CPU workers, Viewport,
Diagnostics and Results have independently collapsible sections. Material controls
run the bounded particle preview; Simulation physics can select the original carrier
mode for pressure-solver comparisons. Source sizes and positions are in metres.
See [physical units and material model limits](../../../docs/material-fluids.md).

## Navigation

| Input over the 3D view | Action |
| --- | --- |
| Left drag or middle drag | Orbit |
| Shift + left/middle drag | Pan |
| Ctrl + left/middle drag | Zoom |
| Mouse wheel | Zoom |
| Native two-finger scroll | Orbit |
| Shift + two-finger scroll | Pan |
| Pinch or Ctrl + scroll | Zoom |
| 1 / 3 / 7 | Front / right / top |
| 5 | Perspective / orthographic |
| Home or F | Frame scene |

Alt is not required, avoiding Linux window-manager drag conflicts. Enable
**Touchpad scroll / two-finger orbit** if the OS reports touchpad scrolling as
ordinary wheel events. Native pinch/rotate gestures work when supplied by the OS.
Mouse navigation retains Blender's middle-drag and Shift-pan conventions;
left-drag offers the same controls for touchpads without a middle button.

## Pressure colors and transparency

Every displayed occupied sample participates in the pressure volume, including
enclosed voxels. Samples blend from back to front so internal clusters remain
visible. **Viewport & navigation → Volume opacity** adjusts transparency;
opacity accounts for estimated occupied depth to keep sparse jets visible.
The viewport renders every stored voxel at its native position, including
previews above 48³. It applies no further grid downsampling. Camera-facing samples
approximate a volume; they are not reconstructed solid voxel surfaces. Dense
high-resolution frames require more renderer memory and time; the preview RAM
budget excludes cached geometry and renderer allocations.

The **Pressure (Pa)** legend shares the volume's blue/cyan/green/yellow/red
palette, labels low, middle and high physical pressures, and normalizes over
the displayed samples for each selected frame and occupancy threshold. Uniform
pressure uses the middle color and a uniform-pressure label; an empty view says
there are no visible voxels. Colors across different frames can represent
different pressures, so compare their legend values. Transparency blends colors
with deeper samples and the background; the legend shows unblended colors.

Carrier frames capture fixed-box projection pressure immediately after an
accepted step, relative to the solver's zero gauge. Material frames recompute
pressure at accepted particle positions using the solver's density kernel and
material equation of state. Gas pressure is absolute; liquid pressure is the
nonnegative reduced-stiffness preview pressure. Pressure remains separate from
occupancy and emitter pressure heads. Pressure at a pooled voxel comes from its
strongest occupancy contributor, with higher-pressure ties preserving peaks.

## Ownership and live results

The desktop owns one joinable worker, an immutable run request, and a scoped
Rayon pool. That worker exclusively owns numerical state. It captures step zero
and each successfully committed step before beginning the next. `history.rs`
publishes immutable `Arc<PreviewFrame>` values under a short mutex; painting
does not hold that lock or borrow simulation fields. Cancellation/failure leaves
accepted frames available. Close cancels and waits for the worker; Drop joins
as a backstop. New runs replace the previous timeline after worker startup succeeds.

<<<<<<< Updated upstream
History defaults to a 96 MiB preview-payload/metadata budget; the Simulation
section allows up to 4096 MiB. Numerical density and preview resolution have
independent controls. New physical sampling/density requests support at most
1000 samples/m; carrier axis counts support up to 10000, subject to the existing
192 MiB retained-array budget. Particle samples retain their own 4–64/side limit.
Counts and density are different: 16 cells at 1000/m occupy 0.016 m per side.
New count-mode requests also check realized density; historical frozen specs
retain their recorded exact geometry when cold-opened/rerun.

Preview has three modes: the unchanged adaptive mode (at most 512/axis, reduced
explicitly to fit all frames), exact density 1–1000/m, and exact edge 1–10000.
For a fixed physical extent, density requests use ceil(side×density), report
realized spacing/density and reject rounding above 1000/m. Exact edge mode also
checks realized density. Exact requests either fit every constructor/accepted
frame and track or fail before worker/output allocation; they never silently
reduce resolution. Carrier preview conservatively max-resamples source cells,
replicating appearance for finer voxels without changing physical fields;
material previews splat physical parcels.

The sidebar reports actual preview count/density and checked history payload.
It also reports scan visits and worst-case surface payload. Appearance has a
separate policy: at most 512³ voxel visits and 262144 exposed faces. Exceeding
these bounds explicitly makes Appearance unavailable; numerical fields, stored
preview, recording, Inspector and exports retain their resolution. Actual mesh
allocations are fallible and bounded. See [density and resource contracts](../../../docs/api/domain-density.md).
Simulation arrays, recording, renderer/UI/GPU/allocator overhead, thread stacks
and process RSS are separate; these are payload/work estimates, not RSS or
elapsed-time guarantees.
=======
Preview history defaults to a 96 MiB payload and metadata budget;
**Preview quality (appearance only)** allows selecting up to 65,536 MiB. Material preview requests support up to 512³
cells with one occupancy byte and one linearly quantized pressure byte, plus
physical pressure endpoints per frame. Both fields count against the history
budget. **Stored and displayed** reports the actual resolution; a visible message
explains any budget-driven reduction. Increase preview RAM or reduce simulation
steps to retain the requested resolution. New settings require a new run.
Carrier previews max-pool concentration over source cells;
material previews splat physical parcels. The sidebar reports actual stored
resolution and planned bytes for a single track before starting; comparisons
share the same preview budget across both tracks. Long runs reduce resolution to
fit the selected budget while retaining every accepted step. This is a visualization rather
than a retained full-resolution numerical checkpoint. Simulation budgets,
allocator overhead, thread stacks, transient particle-pressure samples, renderer
meshes and process RSS are separate.
>>>>>>> Stashed changes

**Simulation physics → Particle sampling / side** controls physical particle
spacing (longest domain side divided by the sample count). More samples change
the numerical problem. **Preview quality → Preview voxels / side** controls only
the image derived from those particles. In carrier mode, **Solver cells / side**
controls the physical grid and the requested preview grid together. Liquid solver
stiffness, time step and maximum particle count are physics controls.

**Numerical history storage** defaults to **RAM only**. All accepted numerical
publications remain selectable and exportable without creating a recording
directory, database, journal or temporary file. Reset, a successful new run or app
close releases the history; explicit VTK/CSV exports still write requested files.
**Disk archive** retains the existing persistent SQLite path and cold reopen
workflow. The numerical RAM/disk budget applies per track and is separate from
the preview RAM budget. Both modes keep every accepted publication and stop the
worker at storage limits, preserving the committed prefix. SQLite journal,
allocator and solver overhead are outside those budgets. See the
[recording API](../../../docs/api/recording.md) for lifecycle and field contracts.

`viewport.rs` owns only camera, display settings and cached volume geometry.
Scrubbing holds the selected accepted step while new steps arrive; Follow live
returns to the newest step and current solver track. Playback uses recorded
simulation timestamps and an adjustable speed. Solver comparisons retain
separate tracks because their adaptive steps may reach different times.

Each frame records wall time around the actual simulation step, excluding
preview capture, rendering and worker startup. The active step also displays
elapsed calculation time. Summary compute time sums accepted step durations.

## Worker boxes

The optional `work-observation` feature enables `CalculationObserver`. Scoped
thread-local bindings connect real kernel visits to one cache-aligned atomic
marker per Rayon worker. Markers include actual voxel coordinate, stage and
active/idle state; they never alter numerical fields. Face visits map to their
adjacent bounded cell. The UI samples these markers at its repaint rate.
Bright orange boxes show active workers; dim boxes retain their last visited
cell while idle. Unused workers have no invented coordinate. Boxes appear only
in Follow live during a run, keeping historical frames free of current markers.

An eight-worker pool supplies eight marker slots, but serial reductions, SGS
dependencies, small grids and scheduling can leave some workers idle. Multiple
workers can also visit the same cell. The display cannot show every individual
visit between screen refreshes. Disable **Orange worker voxel boxes** before
starting when measuring performance without observer overhead. The no-observation
core compiles these probes away.

## Work coverage and batching

Occupied voxels visualize pressure within appearance concentration in carrier
fluid; clear cells still belong to the pressure domain. Tracer interpolation skips provably zero
regions using exact donor support, expanded by velocity-bounded displacement
and interpolation support. It does not threshold small concentrations or crop
the pressure boundary to the display. The accepted frame records its actual
nonzero tracer-cell count, before preview quantization, and the sidebar reports
that count alongside the full carrier-domain explanation.

Each run also owns `CpuScheduler`, which measures whole joined passes and
learns among bounded batch sizes based on array length and available workers.
It periodically retunes; Rayon's existing scheduler handles work stealing.
SGS separately calibrates 4³ versus 8³ tiles using identical scratch-only
sweeps and schedules only the tiles ready in each dependency wave.
**Adaptive worker batches** shows the last completed plan for each kernel,
including SGS sweep size. Job counts span the whole pass and do not imply
that all SGS jobs can run simultaneously. Cumulative wall times and their
shares cover recorded kernels, including serial reductions; validation,
preview capture and other unrecorded work are excluded from those shares.
Stats remain inspectable after
completion and are replaced when a new run starts. Timing feedback and markers
are run-owned and do not modify numerical state.

See [scheduling ownership and measurements](../../../evidence/scheduling/README.md).

## Cylinder emitter

`Simulation::step_with_emitter` prescribes outward momentum and appearance
concentration at the two end disks. The default cylinder lies horizontally,
rotates about world Y at one revolution per simulated second, and has independent
end pressure heads of 0.12 and 0.08 Pa. The radial profile falls smoothly to zero
at the rim and is stronger on the upper side. Acceleration derives from pressure
head divided by density and nozzle depth; the normal pressure projection still
enforces the carrier's fixed-box divergence gates.

The pose is sampled at each step's midpoint. Rotation follows accepted
simulation time, and the timestep is capped to resolve at least eight intervals
per revolution, in addition to the existing CFL limit. Cancellation or rejection
publishes neither candidate fields nor emitter time. The current cylinder is a
source visualization, not a solid collision boundary. Appearance concentration
is not a conservative liquid-volume field; arbitrary solid interaction in this carrier path and free-surface
coupling require separate solver work. The separate particle material path supports
the static mesh collision milestone described below.

## Verification

Desktop tests exercise the actual egui input path for primary-drag orbit/pan/zoom
without Alt and native touchpad scroll/pinch. A gated real worker proves that
accepted frames appear before join and scrubbing survives background work.
History tests check adaptive long-run budgets and ordered publication.
Pressure tests check carrier capture in pascals, initial gas snapshots,
quantization, signed/zero/uniform ranges, enclosed volume samples, bounded mesh
native-resolution geometry, transparency changes and legend updates through the actual egui renderer.
An analytic gas fixture checks accepted pressure sampling after cancellation.
Emitter contracts check vertical-axis rotation, both projected jets, bounded
concentration, invalid-input/cancellation rollback and retry. Observation tests
check actual worker coordinates, idle cleanup, thread-local ownership and
bitwise equality with unobserved simulation. Existing numerical and parallel
contracts remain applicable to both preserved pressure implementations.

Prior verification on 2026-10-12: 361 tests passed in the full release desktop
suite, including the material pressure-energy and floor-rebound regressions,
particle thread-count replay and real 256³ preview capture. Focused core-only
pressure-energy and floor-rebound regressions also passed.
Desktop and core-only all-target Clippy passed with warnings denied, formatting
and diff checks passed, and both release binaries built.
Native Linux interaction verified primary-drag orbit, Shift-pan and Ctrl-zoom
without moving the window, plus live accepted geometry, worker markers and
per-step timing in the default 180-step demo.

## Quantitative obstacle projection lab

Select **Obstacle projection lab** above the viewport for a separate accepted
stationary obstacle projection: native pressure slices in Pa, reconstructed
speed and scaled velocity arrows, masked solid cells, and click probes. This
small bounded operator experiment uses actual solver output; it is independent
of the particle scene and live timeline. The lab has its own camera and framing.
See [model, acceptance criteria and remaining CAD milestones](../../../docs/implementation/cad-obstacle-lab.md).

## Quantitative views and interchange

The top tabs separate **Appearance** timeline playback, **Particles** latest raw
material state, the fixed **Obstacle lab**, and a live **Transport session** using
the public API. Settings and Inspector share a scrollable left dock. Particle
speed colors use the full latest-state range; click a displayed point to select
its run-local ID in Inspector. At most 8192 points are drawn, with deterministic
sampling; the inspector and export retain all points. Arrow length is velocity
multiplied by the displayed time scale. No pre-integration particle pressure is
colored onto later accepted positions.

Transport Run/Pause/Advance controls step a bounded 64-cell API session. Fraction,
speed and accepted pressure slices/probes come from that publication. Constructor
pressure is unavailable. The display uses physical origin/spacing and preserves
aspect ratio; **Frame view** and **Orthographic** adjust only the camera. This is a
separate full-box transport case, not an obstacle/free-surface or SPH coupling.

**VTK grid export** saves the current transport snapshot as `.vti`; **VTK particle
export** in Inspector saves latest accepted positions as `.vtp`. Enter a new file
path; existing files are never overwritten. Files default to `.generated/` and
are not repository source. Exports are synchronous and report success only after
flush; particle capture may pause while its coherent latest state is written.
See [VTK contract](../../../docs/api/vtk-interchange.md) for fields and stages.

## Imported static collision mesh

The **Collision mesh (OBJ / glTF / GLB)** section accepts a local path, metres per
source unit, and XYZ translation in metres. Select **Validated convex watertight
solid** or explicitly select **Two-sided surface barrier** for an open surface.
Import/apply validates geometry and domain bounds before replacing the accepted
mesh. Failed imports retain the previous mesh. The native viewer accepts at most
12,000 triangles (the library's bounded import limit is larger); simplify a larger
model before importing. External URLs are never downloaded.

Amber wireframe shows accepted collision vertices through fluid (x-ray), not a
pressure visualization. The unit-box outline represents the physical domain,
whose side length is shown by the domain controls. Input placement and path edits
remain drafts until Import/apply. Applying/removing geometry clears the timeline.
During and after a run, the viewport uses the immutable mesh and domain from that
run; draft edits cannot relabel recorded results. Reset timeline keeps the accepted
mesh; Simulate starts a fresh run. Geometry edits are disabled while a worker runs.

Collision is supported only by the liquid/gas particle material simulation. The
original grid carrier rejects mesh requests. Convex solids exclude initial interior
particles. Preview voxels can straddle the boundary even when particle centers do not cross.
Collision response acts on particle centers: it does not model finite
particle radius, calibrated pressure/shear, resolved no-slip walls or two-way
moving-body forces. Importing an arbitrary visual asset does not establish physical
validity. See [format and physics restrictions](../../../docs/collision-meshes.md).

For reproducible native viewing, pass `--collision-mesh /absolute/path/model.obj`
and optionally `--collision-policy surface` (default `solid`). `--collision-run`
starts the real default material solver for 180 steps. Import errors fail startup
instead of silently rendering an uncollidable visual model. These options do not
replace the interactive controls or imply performance on a GPU.
<<<<<<< Updated upstream

## Native / trained AI comparison

Use **Compare Rheon / trained AI** or the dedicated `rheon-ai-compare` binary for
fresh paired water simulations, native warm-up and a signed voxel error legend.
See [deployment, context, controls and diagnostic limits](../../../docs/ai-pressure-comparison.md).
=======
Pressure-volume verification on 2026-10-12: the full release desktop feature
suite passed, followed by all 25 desktop tests after final opacity and gas
capture checks. The analytic accepted-pressure test also passed without default
features. Desktop and core-only all-target Clippy passed with warnings denied;
formatting, diff checks and the release desktop build passed. A native Linux
run displayed transparent internal samples and the uniform-zero-pressure
legend for the default emitted-water scene.
>>>>>>> Stashed changes
