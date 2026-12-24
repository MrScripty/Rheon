# Rheon

Rheon is a 3D fluid simulator in development, written in Rust. Use the
desktop app to inspect the flow and replay a simulation frame by frame.
Use the library or headless examples to run controlled experiments and
generate training data for faster fluid solvers.

See [engineering readiness](docs/plans/engineering-roadmap/plan.md#engineering-readiness)
for measured accuracy, supported flow regimes and open validation work.

## How the projects work together

**Rheon** simulates a scene → [Surrogate Lab](https://github.com/MrScripty/rheon-surrogate-lab) tests faster ways to simulate it → [Tuldok](https://github.com/MrScripty/Tuldok) compares the results.

In a sealed tank of water, Rheon calculates the pressure needed to keep
the flow incompressible. The lab trains a model to predict
that pressure, then checks how much the flow changes when the model
makes repeated predictions. Tuldok plots the time each prediction takes
against its error.

You can [compare a trained model with Rheon's solver](docs/ai-pressure-comparison.md)
in the desktop app. Both runs start from the same state and experience
the same forces. Watching them side by side reveals how a small error
in pressure can change the motion of the water over time.

![Rheon's native fluid laboratory with material controls, 3D view and timeline](docs/native-app-review/material-preview-a552d0a/material-accepted-orbit.jpg)

## Try the live 3D web demo

[Build the local worker and start the playground](docs/implementation/voxel-live.md).
Choose **Solver → Rheon · latest local build** for the 3D dam break,
piston and paddle. These use the Water/Air solver with multigrid
pressure. The dam and paddle use geometric interface transport. Look
for **PLIC** in **Diagnostics**. In the dam, use **Free surface** and
**Camera → Front** to watch the column fall. Switch to **Top** to see
the two passages around the block. CUDA builds can accelerate pressure
on larger dam grids. The piston and paddle use approximate motion on a fixed grid.

## Run the desktop

Install Rust through rustup; the repository selects Rust 1.99.1. From the repository root, with a working desktop graphics environment:

```sh
cargo run --locked --release --features desktop --bin rheon-desktop
```

Choose **Open bracket** at the top of the window, then **Simulate contents**.
Use **Examples** to try another built-in scene. To start directly in the
bracket, append `-- --example bracket` to the command above.

For the default particle scene, select **Simulate**. Orbit with left/middle drag, pan with Shift+drag, and zoom with Ctrl+drag or the wheel. Scrub accepted steps while calculation continues.

The desktop includes material controls, particle inspection, bounded obstacle and transport labs, and VTK export. See the [desktop guide](src/bin/desktop/README.md).

The Water/Air octahedron example combines an immersed solid, heat transfer,
periodic faces, an inlet and outlet, and solid walls. Load it as an initial
contents draft and follow the live timeline to inspect the interior fields.
On a CUDA-enabled Linux system, build with `--features desktop,cuda` to
also run the pressure solve on an NVIDIA GPU. The desktop can rerun the
same saved scene with Jacobi or multigrid pressure on CPU or CUDA.
[Mixed-boundary scene](examples/scenes/voxelized-octahedron.json) ·
[Setup and measured backend agreement](src/bin/desktop/README.md#immersed-solids)

### Run a 128³ Water/Air case

In the [desktop voxel editor](src/bin/desktop/README.md#run-a-128³-voxel-scene),
choose **Set voxel resolution** and **CPU multigrid PCG**. Check the
recording estimate before starting. The [sample draft and instructions](docs/implementation/voxel-128.md#open-the-sample-in-the-desktop)
include a fixed box and a patch of water. One isothermal snapshot uses over
80 MiB for its fields. Multigrid also works on machines without CUDA.

To run three gravity-driven steps around a fixed box without the GUI, use

```sh
cargo run --locked --release --features parallel --example solve_speed_lab -- voxel-mg 128 6 3 obstacle
```

This allocates about 678 MiB of managed simulation arrays. See
[128³ measurements and accuracy checks](docs/implementation/voxel-128.md)
for the CPU comparison, mesh test and GPU requirements.

Use [cut cells](docs/implementation/voxel-cut-cells.md) for a fixed, closed
triangle mesh, including concave parts that the grid resolves. In the
[desktop](src/bin/desktop/README.md#import-a-fixed-solid-with-cut-cells),
choose **Import cut cells** to simulate, inspect and record the geometry.
The [bracket draft](examples/scenes/cut-bracket.json) is embedded in the desktop.
In playback, **Mark peak shear** locates the patch with the largest
viscous stress. For lower damping in smooth flows try **Momentum transport
→ Centered SSPRK3** in the draft, or `--momentum=centered` in the headless
cut-cell example. For a fixed cut mesh, turn off **Local transport substeps**
and choose **CUDA multigrid** to accelerate all three stages in full cells.
For a fixed solid with closed or periodic boundaries, try **Examples →
Periodic bracket · incremental pressure**, then **Simulate contents**.
It loads a 16³ air flow through a periodic box with the new
[pressure update](docs/implementation/voxel-validation.md#incremental-pressure-on-the-bracket).
Both SSPRK3 choices are experimental. Donor cell remains the default.
See [drag, shear and turbulence checks](docs/implementation/voxel-validation.md)
for the measured limits on force and energy predictions.
The [turbulent channel benchmark](docs/implementation/voxel-turbulent-channel.md)
compares mean velocity, friction and fluctuations with a published
reference. The [GPU channel study](docs/implementation/voxel-channel-transport.md)
separates refinement along the walls from refinement across the gap.
It checks the momentum transferred by advection, viscosity and the
turbulence model. The [resolution study](docs/implementation/voxel-channel-resolution.md)
changes the grid and time step separately. At the same time step,
doubling the voxel density on all axes lowered the streamwise variance
error from 51.30% to 22.72% RMS. The [k–ω SST study](docs/implementation/voxel-sst-channel.md)
checks an alternative model for the mean flow. A [wall-resolved
channel profile](docs/implementation/voxel-sst-layers.md) can now
supply a 3D inlet. At 32 layers per half-gap, wall-normal grading
reduced profile error against finer SST from 1.16% to 0.31%.
The [graded 3D CPU solver](docs/implementation/voxel-layered.md)
keeps those layers active in straight ducts and over an
[aligned backward-facing step](docs/implementation/voxel-layered-step.md).
In the 128³ laminar step test it used 1.24 GiB of managed arrays.
On the turbulent step, [limited momentum transport](docs/implementation/voxel-graded-transport.md)
improves pressure recovery but increases the downstream velocity
error at six step heights. It remains an experimental CPU option.
In the [inlet sensitivity study](docs/implementation/voxel-inlet-gaps.md)
changing the unmeasured wall profiles at the same inlet flow rate
reduced streamwise velocity error by 15.8% on the 72-layer grid.
A large local velocity deficit near the floor remains. The graded
solver now reports [molecular and turbulent shear](docs/implementation/voxel-graded-shear.md)
separately at selected locations. [Streamwise transport of k and ω](docs/implementation/voxel-graded-scalars.md)
can be selected independently of momentum transport.
The [wake momentum balance](docs/implementation/voxel-graded-balance.md)
accounts for every accepted interval. At half the step height between
4 and 6 H downstream, the computed transfer toward the floor was
13.10 mPa against 36.88 mPa inferred from measured profiles.
Spanwise invariant cases can use a single periodic plane.
A [pressure opening
above the plate](docs/implementation/voxel-pressure-top.md) lets the
growing layer displace fluid. On a [turbulent plate](docs/implementation/voxel-graded-sst.md)
at 16 × 128 × 4 cells, grading reduced the first downstream friction
deficit from 17.28% to 4.80%. The turbulent kinetic energy error was
still 30.78% RMS there.
SST also runs with
[inlets and pressure outlets](docs/implementation/voxel-sst-plate.md)
around stationary, grid-aligned objects. In the smooth-plate test the mean profile differed
by 4.66% RMS at 80 layers while local skin friction was 36.58% low.
With a [developing turbulent inlet](docs/implementation/voxel-sst-developing.md),
the first downstream friction deficit fell from 38.23% to 16.72% as
the wall-normal grid grew from 40 to 96 layers. At 128 layers it was
16.79%. On the [backward-facing step](docs/implementation/voxel-backward-step.md)
a near match to the measured reattachment location at one instant
coincided with a large underestimate of wall friction. Turbulent
loads on cut CAD surfaces still need development and validation.
SST and WALE remain experimental and outside the desktop. WALE
requires an empty periodic channel. The [laminar inlet study](docs/implementation/voxel-plate-entrance.md)
shows how the choice of incoming profile changes the effect of refinement.
The [square-cylinder startup study](docs/implementation/voxel-prism-drag.md)
compares both pressure and shear with an independent calculation and
shows how errors in the two can cancel in total drag.
On a [prism rotated through 45°](docs/implementation/voxel-cut-prism.md),
raising density from 64 to 128 voxels/m reduced local viscous force
error during the hold from 16.72% to 4.92% RMS. Mean surface drag
error rose from 2.16% to 5.08%. Check both before relying on a load.
The experimental [no-slip treatment on partially open faces](docs/implementation/voxel-prism-pressure.md)
reduced the 128/m local shear error to 3.77% and hold drag error to
4.01%. It is available for periodic prisms in Rust. The follow-up
[corner study](docs/implementation/voxel-prism-corners.md) shows how
moving the part by a quarter voxel changes the predicted drag.
The [two-wall comparison](docs/implementation/voxel-prism-wedge.md)
shows why a small total drag error can hide large pressure and shear
errors.

For a single fluid around a fixed part, try
[near-wall refinement](docs/implementation/voxel-wall-refinement.md)
in the Rust API or headless example. It keeps the outer grid coarse
and doubles resolution around the wall. For the periodic bracket, use
`--two-way --momentum=incremental` with four coarse cells of padding.
The [interface study](docs/implementation/voxel-interface-momentum.md)
compares shared momentum transport and optional pressure iterations on
fixed and growing grids. The [viscous stress study](docs/implementation/voxel-interface-viscosity.md)
explains when to try `--shared-viscosity` and `--coupled-inlet`.
The [subface study](docs/implementation/voxel-subface-pressure.md)
compares pressure and viscous corrections on each of the four fine faces.
Use [balanced inlet initialization](docs/implementation/voxel-growth-momentum.md)
to test momentum conservation as a growing block reaches the outlet.
These options are experimental and disabled by default.
The [comparison guide](docs/implementation/voxel-wall-refinement.md#two-way-bracket-study)
shows how to inspect force histories, momentum balance and shear maps
against a uniform 128³ run in a local browser. Use the
[matched timestep study](docs/implementation/voxel-wall-refinement.md#matched-timestep-study)
to replay a history, compare the pressure exchange settings and inspect
[wall spacing in viscous units](docs/implementation/voxel-wall-units.md).
For an inlet and pressure outlet, try the
[open bracket](docs/implementation/voxel-wall-refinement.md#open-bracket).
Check [grid and timestep sensitivity](docs/implementation/voxel-bracket-resolution.md)
before using shear or force results. The [planar wall study](docs/implementation/voxel-wall-alignment.md)
includes an optional cubic shear estimate and its limits on the bracket.
The [inclined and concave wall checks](docs/implementation/voxel-wall-oblique.md)
measure errors in the forces applied to the fluid. A
[transient plate test](docs/implementation/voxel-wall-transient.md)
shows how a small shift of the grid changes shear impulse.
[Experimental planar traction](docs/implementation/voxel-planar-traction.md)
reduces that sensitivity in the plate test. The open bracket still has
large changes in total impulse under refinement.
The [inlet startup study](docs/implementation/voxel-inlet-startup.md)
separates acceleration from the following constant-speed load. It
compares the surface force with the fluid momentum change, and
checks pressure-driven flow against a transient channel solution.
With a prescribed ramp, `--integrated-inlet` removes the volume deficit
from sampling the start of each step. The [face comparison](docs/implementation/voxel-bracket-faces.md)
locates the remaining drag changes on the bracket. Both studies include
interactive reports that open offline.
The [3D bracket comparison](docs/implementation/voxel-bracket-fitted.md)
checks these loads against a separate calculation with grid planes
on the walls. At 128³ the default wall treatment gave 32.40 mN of
mean drag during the hold. The reference gave 74.21 mN. With experimental
wall strips the estimate rose from 68.46 mN at 128³ to 73.31 mN at 256³.
The [alignment and wall-layer study](docs/implementation/voxel-bracket-alignment.md)
compares fractional shifts of the bracket with whole-cell controls.
Its second report compares shear at six wall-normal spacings with an
analytical solution and shows where refinement initially increases error.
The [local refinement experiment](docs/implementation/voxel-wall-strip.md)
subdivides the fluid next to a finite plate. It tests how layer thickness,
refined depth and the first timestep affect shear and viscous energy loss.
The [3D wall solver](docs/implementation/voxel-wall-strip-coupling.md)
is available for stationary single-fluid cuts on a uniform grid. Use
`--wall-strips=32` in the bracket example to compare applied and
endpoint stresses.
The [upstream pressure study](docs/implementation/voxel-pressure-response.md)
uses `--pressure-response-csv=FILE` to measure how traction on each
wall group affects the pressure on the front of the bracket.
The [wall edge comparison](docs/implementation/voxel-wall-regions.md)
tests extending that refinement to the last complete pair of wall
patches. Use `--edge-strips=32` in place of `--wall-strips=32` and
add `--wall-regions-csv=FILE` to the pressure response run for the
area, shear and pressure breakdown. To compare grids at a
[fixed physical depth](docs/implementation/voxel-wall-depth.md),
add `--strip-depth-m=0.0078125` to either strip method. The
[grid density study](docs/implementation/voxel-wall-depth.md#analytical-checks)
compares velocity, accumulated load and instantaneous shear with
analytical plate solutions as all three axes get finer.
Use [`--strip-forcing`](docs/implementation/voxel-wall-forcing.md)
to experiment with acceleration during each wall solve. The example
compares the same wall geometry at two time steps.
Use the [pressure and voxel density study](docs/implementation/voxel-pressure-balance.md)
to compare force estimates on the same pressure field, check the momentum
reaction and separate voxel alignment from resolution. The uniform
bracket example accepts up to 256³ on 64-bit hosts.
The [pressure work study](docs/implementation/voxel-pressure-work.md)
checks which errors decrease with voxel density. Use the
`voxel_pressure_work` example for a known load and the experimental
`--adjoint-subfaces` option to measure work at a refinement boundary.
The standard gradient remains preferable for hydrostatic equilibrium.
The [gravity study](docs/implementation/voxel-hydrostatic-pressure.md)
compares a known load with and without a pressure head. Try
`voxel_pressure_work cpu-mg 32 --gravity-split` for the sealed bracket,
or `--hydrostatic-subfaces` with two-way pressure passes in the
refinement example. Both modes are experimental.
The [refinement boundary study](docs/implementation/voxel-pressure-moments.md)
compares velocity and drag with a uniform reference at seven voxel
densities. Run `voxel_interface_accuracy cpu-mg 32 2 0` for a small
comparison or try `--moment-subfaces` in the two-way refinement example.
The new transfer improves velocity agreement on the 128³ case. The
existing pressure reconstruction gives a closer drag history.
The [viscous decay study](docs/implementation/voxel-viscous-decay.md)
checks velocity against exact solutions as voxel density increases.
Run `voxel_vortex cpu-mg 32 32 zero-mean 2` for a periodic slab, or
`voxel_oblique_wave cuda-mg 128 uniform` for a full 128³ cube. The
experimental correction removes a spurious sideways impulse. Both
tests still favour uniform grids for velocity accuracy.
The [tangential transport study](docs/implementation/voxel-tangential-transport.md)
separates errors in transport, viscosity and pressure. Use
`voxel_vortex cpu-mg 32 128 skew 2 --rates 0.25` for a first-step
profile. The new rules are limited to smooth periodic tests. Direct
interpolation can amplify shear disturbances.
The [three-cell exchange](docs/implementation/voxel-cycle-transport.md)
reduces smooth-flow velocity errors on a periodic slab. Run
`voxel_interface_accuracy cpu-mg 32 2 1 --periodic-slab` to compare
drag and velocity around a fixed bracket with a uniform 32³ grid.
This experimental option has little effect on the measured startup drag.
The [pressure comparison](docs/implementation/voxel-pressure-span.md)
separates iteration error from the effect of voxel density. Run
`voxel_interface_accuracy cpu-mg 32 2 1 --pressure-study 8 span`
to record loads, velocities, impulse and work over 16 ms. The new
method improves interface velocity on this bracket. Drag agreement
depends on the pressure method and pass count.
The [matched pressure study](docs/implementation/voxel-matched-pressure.md)
adds `--pressure-study 8 matched`. At 128 voxels/m this option reduced
the periodic bracket's peak drag difference from the uniform grid to
1.56 µN. It also increased vortex error and took over twice the time
of the uniform grid in that bracket test. The [cut-wall study](docs/implementation/voxel-wet-mass.md)
explains a separate limit on local acceleration near a solid.
The [3D pressure comparison](docs/implementation/voxel-wet-projection.md)
tests the same bracket with established motion and acceleration from
rest. A new CPU and CUDA pressure option improves the momentum reaction
but can increase startup velocity error. It remains experimental.
The [transient bracket test](docs/implementation/voxel-cut-stokes.md)
compares six methods with a prescribed reversing flow. At 128³ the
standard solver reached 0.095% RMS velocity error and 8.60% RMS
wall shear error. The example can locate the worst errors on the
part and in the surrounding fluid.
The [3D wall comparison](docs/implementation/voxel-outer-wall.md)
checks pressure, velocity and shear against two channels and the
sealed bracket. At 128³ a two-sample slope at the box walls reduced
peak velocity error from 37.08 to 12.90 µm/s. Shear error on the
bracket stayed near 8.6%. Even with the exact velocity field, the
ordinary stress calculation had 8.44% error on this grid. The option
remains experimental.
The [embedded wall study](docs/implementation/voxel-averaged-traction.md)
uses velocities averaged over the fluid part of each face. With
centered transport this reduced shear error from 8.60% to 2.42% at
128³ in the sealed test. Open-flow drag still changed by about 25%
between 96³ and 128³. The desktop keeps ordinary traction.
The [wall footprint experiment](docs/implementation/voxel-wall-footprint.md)
uses `--strip-core` to limit extra wall resolution on selected faces.
Use `--wall-sources-csv=FILE` with the pressure balance to distinguish
where a velocity change starts from where a pressure load appears.
To keep the coupled wall treatment with fewer layers near the edges,
add `--outer-strips=6` to a 128³ run with `--edge-strips=24`,
`--strip-depth-m=.0078125` and `--strip-core=all`. The
[graded wall study](docs/implementation/voxel-graded-wall.md)
compares the effect on known plate shear and bracket drag.
To grow the layer spacing beyond a fine band, try
`--tapered-strips=12 --strip-depth-m=.00390625 --strip-forcing`
on the uniform 128³ bracket. The [wall transition study](docs/implementation/voxel-wall-transition.md)
checks the first three wet layers against an analytical solution and
compares pressure and shear with a deeper band on the open bracket.
The [independent pressure check](docs/implementation/voxel-inlet-inertia.md)
compares the inlet and six near-wall inputs through 256³. It explains
why the small inlet error leaves total drag uncertain.
For a [density and placement comparison](docs/implementation/voxel-first-wet.md),
add `--first-layers=2` to the graded run. This gives the partially
wet first cell at least two fine layers on both sides of the transition.
The default minimum remains one.

For a fixed or growing fine grid, the [bracket grid comparison](docs/implementation/voxel-composite-momentum.md)
shows when the grid expands, how much momentum moves between grids and
how drag compares with a uniform grid at the same fine spacing.

The `voxel_cut_cell` example supports `--adaptive` to control local discrepancies
in phase, speed, pressure force and torque. For isothermal donor transport,
`--cuda-bulk` adds local substeps, GPU phase transport, interior momentum
and viscous strain. Pair it with `cuda-mg` for device pressure assembly
and correction.

```sh
cargo run --locked --release --features cuda,parallel --example solve_speed_lab -- voxel-cuda-mg 128 6 1 obstacle
cargo run --locked --release --features cuda --example voxel_cut_cell -- cuda-mg 128 1 hydrostatic
cargo run --locked --release --features cuda,parallel --example voxel_cut_cell -- cuda-mg 128 32 collapse --cuda-bulk --until-ms=10
cargo run --locked --release --example voxel_cut_cell -- cpu-mg 32 5 collapse examples/scenes/cut-bracket.obj
cargo run --locked --release --features cuda,parallel --example voxel_cut_cell -- cuda-mg 128 80 collapse --cuda-bulk --adaptive --until-ms=10
```

For a headless smoke run with PNG guidance output, use

```sh
cargo run --locked --release --bin rheon -- --output rheon-demo
```

Use a new output directory. [Solver selection and threading](docs/COMPARISON.md) cover Jacobi/SGS comparisons and parallel runs.

## Explore the implementation

- Fixed-box carrier simulation with two pressure implementations
- Liquid/gas particle preview with physical units and static-mesh collision
- Coupled voxel material transport, heat, immersed solids, and per-face boundary conditions
- Compressible single-gas and multicomponent gas solvers with species mass budgets
- Conservative liquid-volume transport, forces and separately scoped boundary/obstacle operators
- A reusable Rust library, research book and worked examples

These components have different physical scopes. The particle preview is approximate; general coupled 3D flow, calibrated boundaries and broader physical validation remain development work.

See [engineering readiness and priorities](docs/plans/engineering-roadmap/plan.md)
for tested uses, limits on load predictions and the remaining validation work.

## Documentation

[Examples](examples/README.md) · [Material model](docs/material-fluids.md) · [Collision meshes](docs/collision-meshes.md) · [Research book](docs/research-book/README.md) · [Roadmap](docs/research-book/implementation/requirements-roadmap.md) · [Implementation reference](docs/implementation-reference.md) · [Screenshot details](docs/native-app-review/material-preview-a552d0a/README.md)

[Voxel models and validation](src/voxel_material/README.md) ·
[Compressible gas models and validation](docs/api/compressible.md)

Licensed under [Apache-2.0](LICENSE).

