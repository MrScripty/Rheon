# Live desktop viewer

Run `cargo run --locked --release --features desktop --bin rheon-desktop`.
The desktop uses the CPU solver by default and renders through egui/eframe. It displays
perspective voxel concentration surfaces, the rotating emitter, the unit box
and sampled worker positions. Surface threshold changes only the preview.

The default material scene uses water, a 1 m cube, initial vacuum and Earth
gravity. Domain, Fluid material, Emitter, Simulation, CPU workers, Viewport,
Diagnostics and Results have independently collapsible sections. Material controls
run the bounded particle preview; Simulation can select the original carrier
mode for pressure-solver comparisons. Source sizes and positions are in metres.
See [physical units and material model limits](../../../docs/material-fluids.md).

## Open an example

To try the new pressure method, choose **Examples → Periodic bracket ·
incremental pressure** and **Simulate contents**. This 16³ demonstration
uses air initially at rest, periodic boundaries on all axes, acceleration
of 1 m/s² along X and 32 requested intervals through 62.5 ms. The desktop
uses its air properties. The [grid study](../../../docs/implementation/voxel-validation.md#incremental-pressure-on-the-bracket)
uses a separate model fluid. The original **Open bracket** shortcut
continues to load the short Water/Air case.

1. Select **Open bracket** in the top bar, or choose **Examples → Cut-cell bracket**.
   Loading a voxel draft switches off the default particle emitter. Example
   data is bundled with the app, including the solid mesh.
2. Drag to rotate the solid. **Frame view** resets the camera. Select **Paint
   slice** to see the fluid layers and edit cells. **Orbit solid** returns to
   inspection without changing the draft.
3. Select **Simulate contents**. The short bracket run ends after two steps.
   Scrub the timeline to read the selected interval's pressure and viscous
   forces. **Load history** plots total force in newtons along the selected
   X, Y or Z axis, **Peak shear** in pascals or the dimensionless
   **Peak y+**. Each horizontal segment
   spans one accepted interval. Hover for its value and end time. Click
   to pause and select that step. Step zero shows the initial state.
   Exterior no-slip wall values
   are full-face means. Net solid shear is a force in newtons.
   **Cut surface shear** shows the area-weighted mean and maximum patch
   stress magnitudes in pascals during the viscous update. **Mark peak
   shear** points to the most stressed patch, including one on the far
   side. The reported XYZ coordinates are its centroid in metres.
   **Wall spacing** reports [y+](../../../docs/implementation/voxel-wall-units.md)
   at the velocity samples used in that interval. Use **Mark peak y+**
   to locate the largest spacing in viscous units. Its location can differ
   from the peak shear. A zero peak has no marker. Check several grids
   before using a corner stress. These details are available in live playback and after rerunning
   a saved setup. Archives retain the integrated loads.
4. Select **Edit draft** to change settings or choose another example. The
   **Results & archives** section contains **Saved run sets**, comparisons,
   numerical archives and the workflow inspector.

| [Start](../../../docs/native-app-review/bracket/start.png) | [Inspect the bracket](../../../docs/native-app-review/bracket/solid.png) | [Read interval forces](../../../docs/native-app-review/bracket/forces.png) |
|---|---|---|
| ![Rheon toolbar with Open bracket](../../../docs/native-app-review/bracket/start.png) | ![Bracket in orbit mode with Simulate contents enabled](../../../docs/native-app-review/bracket/solid.png) | ![Step two with the force and flow readouts](../../../docs/native-app-review/bracket/forces.png) |

Use **Open draft…** to paste a local JSON path and press Enter, or drop
a JSON draft onto the idle window. The top bar asks before replacing an
existing contents document. Use **Draft file** in the scene panel to save a
revision under a new name. Replacing the draft clears its undo history.

```sh
cargo run --locked --release --features desktop --bin rheon-desktop -- --example bracket
target/release/rheon-desktop --example periodic-bracket
target/release/rheon-desktop --draft examples/scenes/cut-bracket.json
```

Other example names are `octahedron` and `translation`. The startup options
load a draft for inspection. They do not start a worker or write a recording.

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

## Ownership and live results

The desktop owns one joinable worker, an immutable run request, and a scoped
Rayon pool. That worker exclusively owns numerical state. It captures step zero
and each successfully committed step before beginning the next. `history.rs`
publishes immutable `Arc<PreviewFrame>` values under a short mutex; painting
does not hold that lock or borrow simulation fields. Cancellation/failure leaves
accepted frames available. Close cancels and waits for the worker; Drop joins
as a backstop. New runs replace the previous timeline after worker startup succeeds.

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

`viewport.rs` owns only camera, display settings and cached surface geometry.
Scrubbing holds the selected accepted step while new steps arrive; Follow live
returns to the newest step and current solver track. Playback uses recorded
simulation timestamps and an adjustable speed. Solver comparisons retain
separate tracks because their adaptive steps may reach different times.

Each frame records wall time around the actual simulation step, excluding
preview capture, rendering and worker startup. The active step also displays
elapsed calculation time. Summary compute time sums accepted step durations.

## Run a 128³ voxel scene

1. Open **Scene**, select **Draft**, and check **Set voxel resolution**.
   The count starts at 128 per axis. Choose **New initial contents** to use
   the current domain size. The editor allows 4–128 cells per axis and up
   to 1000 cells/m. A 128³ cube therefore needs at least 0.128 m per side.
2. Choose **Fill domain with Air**, then use **Replace** to paint Water.
   Disable the particle emitter. Add a box or import a solid under
   **Immersed solid** if desired.
3. For a large grid with a strong density contrast, try **CPU multigrid PCG**
   or **CUDA multigrid PCG** under **Pressure solver**. Choose the interval
   count and maximum step.
4. Check the solver and database estimates. **Recording and preview** lets
   you set the directory and caps. A suggested button can shorten the run
   and raise the per-record cap to fit the database estimate. For example,
   a 1024 MiB cap and 128³ isothermal grid offer 11 intervals at 81 MiB per
   record. Select **Simulate contents** to begin.
5. Open the finished revision in **Saved run sets** and select **Inspect
   member 1** to browse the archived fields.

The adaptive timeline can reduce its display resolution within 16–96 MiB.
The archive preserves the original binary64 fields for the initial state
and every accepted interval. One 128³ step needs just over 80 MiB for the
fraction, pressure and face velocities, or just over 96 MiB with temperature.
The field total is a lower bound. SQLite pages, controls, metadata and the
rollback journal require extra storage. Disk exhaustion can still end a run
after an accepted prefix.

The desktop checks a 384 MiB host payload budget up to 32³ cells and
2048 MiB above that size. It includes retained results, the timeline,
recording buffers, preparation and the captured solver budget. New inputs
reserve at least 128 MiB for solver arrays, increasing with geometry and
physics to cover the largest supported pressure workspace so comparisons can
use the same budget. GPU memory, SQLite runtime, allocator and display costs
are separate. Drafts, frozen inputs and voxel manifests each allow 8 MiB.

## Import a fixed solid with cut cells

Choose **Open bracket** to load [cut-bracket.json](../../../examples/scenes/cut-bracket.json).
Select **Simulate contents**. This 8³ example runs two 1 ms intervals with an
embedded bracket, heat transfer, periodic X faces, a Y inlet and a pressure
outlet. Keep local substeps off for heat transfer. Use the following steps
to bring in your own mesh.

1. In a filled voxel draft, open **Immersed solid → Import solid mesh**.
   Enter a local OBJ, glTF or GLB path, scale in metres per source unit and
   translation in metres. For a 1 m cube, try
   [the concave bracket](../../../examples/scenes/cut-bracket.obj) at scale 1
   and zero translation.
2. Select **Import cut cells**. The solver clips the placed triangles against
   grid cells to compute fluid volume, open face area and solid wall patches.
   Use one closed, consistently wound shell with a full cell of clearance
   from every domain wall. The solver requires connected fluid. If a cell
   cannot resolve the geometry, refine the grid or adjust placement and
   import again. A failed import keeps the previous solid.
3. Leave the solid fixed and surface tension at zero. **Local transport
   substeps** lets the solver take extra phase and momentum steps near small
   fluid volumes. Enable this only with donor-cell momentum, no heat transfer
   and no miscible diffusion. With a CUDA pressure solver this choice also
   enables GPU viscosity and momentum transport for the interior.
4. Choose **Simulate contents**. The gold outline shows the placed surface
   with at most 4096 triangles displayed. The solver uses every triangle.
   The appearance preview shows the share of each complete cell occupied by
   Water or Liquid A. The Inspector reports phase fractions within the fluid.
   Choose **Fluid volume fraction** in **Slice field** and probe cells for
   the available volume in cubic metres and fluid and solid percentages.
   **Solid loads** shows the pressure and shear forces and torques.

**Save draft** and saved run sets include the placed triangles and local
substep choice. The donor and limited cut drafts use version 7, frozen input
version 19 and RVM17. Centered uses draft version 8 and RVM19 for
cut geometry or RVM18 for other grids. With local substeps off, selecting
CUDA pressure on a centered cut mesh also enables GPU momentum and
viscosity (frozen input 22). Earlier frozen inputs keep host momentum
(version 20). For a closed or periodic model with fixed whole cells,
**SSPRK3 · incremental pressure** uses draft 9, frozen input 21 and RVM20.
For fixed cut meshes it uses draft 10, frozen input 23 and RVM21.
The CUDA pressure choices also enable GPU bulk transport in this case.

Cut publications store
the mesh, phase masses and transport settings. Reopening or rerunning needs no source file. The reader reconstructs
the cut geometry from the archived mesh and checks the phase masses against
the resulting volumes. The run budget includes space for this reconstruction.
Mesh import, draft loading and archive inspection run synchronously. Dense
meshes and long recordings can take time to open.

## CPU and CUDA pressure

The **Pressure solver** menu in **Voxel materials** selects where the pressure
iterations run. **CPU pressure** uses Jacobi PCG by default. **CPU multigrid
PCG** is also available in the default build. To enable CUDA
pressure on x86-64 Linux, install the NVIDIA CUDA Toolkit and use an NVIDIA
device with compute capability 7.5 or later and a working CUDA driver.

```sh
cargo run --locked --release --features desktop,cuda --bin rheon-desktop
```

**CUDA pressure** runs Jacobi PCG. **CUDA multigrid PCG** uses a multigrid
cycle on the device to precondition each pressure iteration. The CPU handles
the remaining physics except for the additional GPU work enabled by local
cut-cell substeps. It performs the final residual and divergence checks. Rheon uses the first
CUDA-visible device. If the device cannot start, the run reports the
initialization error before creating a new archive.

The setup panel shows GPU arrays separately from the host solver budget.
At 128³, Jacobi needs 160 MiB on the device. Multigrid needs about
179 MiB including the coarse grids. With local cut-cell substeps, multigrid
needs about 389 MiB total on the device. Allow extra memory for the CUDA
runtime, driver and cuBLAS.

Load an editable draft and choose a pressure option before
selecting **Simulate contents**. In **Saved run sets**, **Rerun saved set from zero**
uses the recorded recipe. The other **Rerun with** buttons create a new run
with the same scene and the chosen pressure solver.
The saved recipe and archive identify the backend. A CPU-only desktop can
inspect either CUDA archive and rerun the saved recipe on the CPU. For
sealed domains, compare pressure differences or align the reference first.
Both multigrid solvers set pressure to zero at the first lightest fluid cell.
Both Jacobi solvers use cell zero. Open runs use prescribed face pressure.

## Periodic Water/Air

In **Draft Initial contents**, fill the domain with Air and paint Water where
needed. Select the axes under **Periodic face pairs**. For example, select X
to wrap the left and right faces and keep free-slip walls on Y and Z. Select
all three axes for a fully periodic box. Start the Water/Air run and use
**Follow live** to see accepted steps, or scrub the timeline and inspect a
velocity or pressure slice.

**Pause simulation** holds the Water/Air solver at the next accepted interval
boundary so you can inspect the current state. **Resume simulation** continues
from that state. **Cancel simulation** also works while paused and retains the
recorded prefix.

The run set captures the face pairs with the initial contents and execution
settings. Reopening the recording preserves the face layout and accepted
fields. Rerun uses the saved face pairs even if the current Draft controls
have changed. This mode uses the filled incompressible Water/Air model.
[Numerical scope](../../../src/voxel_material/README.md)

Set **Surface tension** in N/m in the same setup panel. The Water/Air preset
sets 0.072 N/m. Zero disables the force. The capillary timestep limit can
shorten accepted steps automatically, and the coefficient is saved with the
run for inspection and replay.

With positive surface tension, expand **Wall contact angles** and enable
wetting on a solid face to enter its angle in degrees through water. Each
enabled face has its own value. For example, with X and Z periodic, a Y− wall
can be set to 60° and a Y+ wall to 120°. The setup disables new wetting
assignments on periodic faces. If a configured wall becomes periodic, clear
its wetting setting or restore the solid wall before starting. The run set
captures these angles, and the recording inspector reports them under
**Wall contact angles**.

Expand **Heat transfer** and enable **Solve temperature** to set initial
temperatures for painted Water and Air, specific heats, and thermal
conductivities. The defaults use approximate room-temperature coefficients.
Set an optional fixed temperature for each solid wall. The remaining solid
walls are insulated, and periodic faces exchange heat with their partners.
With **Follow live** enabled, open the **Numerical inspector** and select the
**Temperature** slice. Its color scale spans the temperatures on that layer,
and clicking a cell probes its temperature in kelvin. The saved run retains
the thermal setup and the temperature field at every recorded step. The
inspector also shows liquid fraction, speed, accepted interval pressure,
and vorticity magnitude. The probe shows the selected cell's velocity and
vorticity vectors. Vorticity is reconstructed from differences between fluid
cells, using one-sided differences at walls and wrapping across periodic faces.

Under **No-slip walls**, select the individual exterior solid faces where
the fluid should meet the stationary wall with zero relative tangential speed.
Unselected solid faces allow free slip. The selection is saved with drafts
and recorded runs, and appears in the numerical inspector.

Under **Momentum transport**, select one of four methods. The draft
and run set remember this choice across pressure backends.

- **Donor cell** is the default and supports local transport substeps.
- **Limited linear** reduces smearing of velocity gradients. See the
  [sphere wake benchmark](../../voxel_material/README.md#sphere-wake-at-reynolds-number-100).
- [**Centered SSPRK3**](../../../docs/native-app-review/bracket/centered.png)
  is experimental. It reduces damping of smooth vortices. Use **Turn off
  local substeps** if prompted. With a cut mesh and [CUDA pressure](../../../docs/native-app-review/bracket/centered-cuda.png)
  all three stages use the GPU in full cells and the CPU near surfaces.
  Check for oscillations at sharp changes and compare multiple timesteps.
- **SSPRK3 · incremental pressure** uses the previous pressure in each
  stage to reduce projection losses. It is experimental and available
  for fixed solids with closed or periodic faces. The original bracket
  has an inlet and an outlet, so the option is disabled there. Use the
  **Periodic bracket** example for the same geometry with recirculation.
  See the [vortex measurements](../../../docs/implementation/voxel-validation.md#incremental-pressure).

### Immersed solids

Open **Immersed solid** in the voxel setup to add a box and set its six
grid plane indices. With a periodic face pair enabled, select **Span
periodic X**, **Y**, or **Z** to extend the box across that pair. The
remaining four planes must stay inside the domain. The numerical inspector
shows the span and the loads on the box's exposed side panels. The
[square-cylinder benchmark](../../voxel_material/README.md#square-cylinder-shedding-at-reynolds-number-100)
uses this setup to measure lift, drag, and the wake frequency.

Under **Import solid mesh**, choose a local OBJ, glTF,
or GLB file, set its scale and translation, and select **Import aligned
solid** for a box whose faces land on interior grid planes. Select
**Voxelize convex mesh** to import a closed convex shell with shared
vertices and consistent winding. Rheon occupies cells whose centres fall
inside or on the shell, leaving the outer cell layer fluid. Voxelize again
after changing the grid or the mesh placement.

The 3D view outlines the occupied shape in amber, and the numerical inspector
marks solid cells in slices. The outline samples surface faces on complex
shapes. Expand **Solid loads** to inspect pressure and viscous shear forces
and torques on the selected interval. Drafts and saved runs retain the occupied
cells, so replay needs only the saved scene.

Load the [voxelized octahedron scene](../../../examples/scenes/voxelized-octahedron.json)
through **Examples → Voxelized octahedron**. It includes Water/Air,
heat transfer, an X periodic pair, a Y inlet and pressure outlet, and Z walls.
Choose the pressure solver and select **Simulate contents**.

Set **Intervals** to `500` for a longer live run. With this setting the
desktop paused and resumed the scene on CPU and on an RTX 5090 Laptop GPU
using CUDA pressure. Both runs completed with 501 frames at identical
times through 0.5 s and identical solid occupancy. Across all recorded
frames, the maximum CPU/CUDA differences were `4.92e-15 m/s` in a velocity
component, `2.35e-12 Pa` in pressure, `1.26e-12 K` in temperature, and
`3.89e-16` in liquid fraction.

### Moving boxes

Enable a **Periodic face pair** along an axis and keep the other exterior
faces solid or periodic to use **Prescribed translation** or **Free
translation**. Prescribed motion uses an initial speed and constant
acceleration. Free motion lets you select the free axes, set the mass,
and apply a force. The 3D view shows the box and the liquid in world
coordinates as they wrap across the seam. The numerical slices follow the
box, and the probe reports the selected cell's world position and velocity.
Select an accepted interval to inspect the box displacement, velocity, and,
for free translation, the fluid impulse and combined momentum residual.

Load the [periodic box scene](../../../examples/scenes/periodic-box-translation.json)
through **Examples → Moving box**. Select the pressure solver under **Voxel materials**.

To recreate the scene manually, start with a `4 × 4 × 4`
Water/Air scene in a one-metre cube. Fill with Air and paint cell
`[1, 1, 1]` Water. Make X periodic, place the box between grid planes
`[2, 1, 1]` and `[3, 3, 3]`, and enable **Free translation** along X.
Use a `4 kg` mass, `0.4 m/s` initial X speed, and `8 N` applied X force.
Set gravity to `[0, −1, 0] m/s²`, enable **Solve temperature** under
**Heat transfer**, and set initial Water and Air temperatures to
`303.15 K` and `293.15 K`. Run 32 intervals with a `0.025 s` maximum step.
Select **Follow live** to inspect the 3D scene and the numerical inspector.
The box moves approximately `0.527 m` in X and crosses the periodic seam.
The saved timeline contains the frames where the box spans both sides, and
rerunning its recipe reproduces the fields, pose, and impulse.
**Save draft** also preserves this scene before it runs. Use **Load draft**
to reopen the geometry, Water/Air distribution, boundaries, box and motion,
thermal and capillary settings, gravity, and timestep settings for editing.

### Open faces

Under **Open faces**, select **Velocity inlet** to prescribe an inward speed
or **Prescribed pressure** to let the pressure at that face determine the
flow. Set its incoming liquid fraction and, with heat enabled, temperature.
At least one open face needs a pressure value. The pressure face can admit
backflow, so it also has incoming material settings. Open faces, solid walls,
and periodic pairs can share a scene. The **Open face exchange** inspector
section shows the selected interval's incoming and outgoing phase volumes,
advective momentum, and sensible energy. Saved runs preserve both the face
settings and the measured transfers.

## Binary liquids

In **Voxel materials**, choose **Immiscible liquids** or **Miscible liquids**
under **Fluid model**. Enter the pure densities and dynamic viscosities of
Liquid A and Liquid B, then paint their initial distribution in **Initial
contents**. The blue and amber brush slots correspond to A and B. The 3D
view shows the distribution of A, and the composition slice and cell
probe show both constituents.

Use **Surface tension** for immiscible liquids. For miscible liquids,
set it to zero and enter the **Binary diffusivity** in mm²/s
(`1 mm²/s = 1e-6 m²/s`). Heat transfer uses the specific heat and
conductivity entered for each liquid. Open faces take the incoming
fraction of Liquid A. Save the editable draft to reopen the pair,
properties, and initial distribution. The recorded run retains the
selected coefficients and both constituent masses can be inspected
from the archived composition.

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

Blue voxels visualize appearance concentration in carrier fluid; clear cells
still belong to the pressure domain. Tracer interpolation skips provably zero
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
Emitter contracts check vertical-axis rotation, both projected jets, bounded
concentration, invalid-input/cancellation rollback and retry. Observation tests
check actual worker coordinates, idle cleanup, thread-local ownership and
bitwise equality with unobserved simulation. Existing numerical and parallel
contracts remain applicable to both preserved pressure implementations.

Local verification on 2026-10-12: 361 tests passed in the full release desktop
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

## Native / trained AI comparison

Use **Compare Rheon / trained AI** or the dedicated `rheon-ai-compare` binary for
fresh paired water simulations, native warm-up and a signed voxel error legend.
See [deployment, context, controls and diagnostic limits](../../../docs/ai-pressure-comparison.md).
