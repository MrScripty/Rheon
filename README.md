# Rheon

Rheon is a 3D fluid simulator in development, written in Rust. Use the
desktop app to inspect the flow and replay a simulation frame by frame.
Use the library or headless examples to run controlled experiments and
generate training data for faster fluid solvers.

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

## Run the desktop

Install Rust through rustup; the repository selects Rust 1.92.0. From the repository root, with a working desktop graphics environment:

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
For a growing block,
[check each expansion](docs/implementation/voxel-wall-refinement.md#force-balance-during-expansion)
to see the effect of transferring momentum before the next interval.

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

## Documentation

[Examples](examples/) · [Material model](docs/material-fluids.md) · [Collision meshes](docs/collision-meshes.md) · [Research book](docs/research-book/README.md) · [Roadmap](docs/research-book/implementation/requirements-roadmap.md) · [Implementation reference](docs/implementation-reference.md) · [Screenshot details](docs/native-app-review/material-preview-a552d0a/README.md)

[Voxel models and validation](src/voxel_material/README.md) ·
[Compressible gas models and validation](docs/api/compressible.md)

Licensed under [Apache-2.0](LICENSE).

