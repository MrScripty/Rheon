# Reference Repository Inventory

Initial scan date: 2026-06-06.

This inventory lists top-level repositories found in the two local reference
directories. Classifications are first-pass research signals based on README
files, manifests, source layout, shader names, and targeted keyword searches.

## Source Directories

- `physics`: `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics`
- `physics2`: `/media/jeremy/OrangeCream/Linux Software/repos/reference/graphics-3d/physics2`

## Repositories In `physics`

| Repository | Initial Classification | Rheon Relevance |
|------------|------------------------|-----------------|
| `fluid-simulation-rust` | Rust workspace, Stable Fluids/Navier-Stokes, web host. | High: Rust core/host split and grid solver API ideas. |
| `godot-fluid-sim` | Godot 3D droplet approximation using RigidBody3D plus C#/C++ cohesion server. | High: Godot host, RID performance, server lifecycle ideas. |
| `Fluid-Simulation` | C++/Visual Studio 2D grid fluid with density, borders, colliders, interaction. | Medium: grid interaction, collision, and border concepts. |
| `FluidSimulator` | C++ PBF/PBD rewrite with CPU/CUDA parity and runtime flags. | High: parity strategy and particle solver options. |
| `sph-fluid-simualtion-rust` | Rust/Piston SPH-style particle simulation with spatial cells and obstacles. | High: Rust particle architecture, controls, obstacles. |
| `FluidSim` | C++ PIC/FLIP simulator for smoke and liquid. | High: PIC/FLIP architecture and smoke/liquid split. |
| `SPH-3D-Fluid-Simulation` | C++/OpenGL real-time 3D SPH. | Medium: scenario controls and SPH basics. |
| `Fluid-simulator` | Simple 2D particle/metaball fluid approximation. | Medium: low-fidelity fluid shaping and mouse controls. |
| `FluidSimulation` | C++ PBF with OpenMP and CUDA. | High: PBF performance and CPU/GPU comparison. |
| `GPU-GEMS-3D-Fluid-Simulation` | Unity GPU Gems 3D grid fluid. | Medium: 3D grid rendering and GPU buffer tradeoffs. |
| `GridFluidSim3D` | C++ PIC/FLIP 3D liquid simulator with mesh export and Python bindings. | High: scene API, export, save/load, and binding architecture. |
| `Fluid-Simulation-CPU` | C++20 multithreaded SPH with zero-allocation critical path and CFL timestep. | High: CPU performance design and diagnostics. |
| `fluid-simulator-v2` | Java/LibGDX solver catalog: MPM, SPH, custom liquid SPH, PBF. | High: solver selection and control surface ideas. |
| `fluidSim` | C++/OpenGL GPU Gems 2D fluid. | Medium: shader-stage ordering and render-to-texture pipeline. |
| `Fluid_Simulation` | C++ MAC grid with semi-Lagrangian, PIC, FLIP, CG pressure solve. | High: algorithm comparison and grid/PIC/FLIP details. |
| `Height-fluid-water-simulation` | Unity height-map water simulation in shaders. | Medium: low-memory 2.5D water reference. |
| `GPU-GEMS-2D-Fluid-Simulation` | Unity GPU Gems 2D grid fluid with Jacobi pressure solve. | High: GPU grid budget and iteration-quality tradeoff. |
| `fluid_sim` | C++/CUDA SPH with tunable physical parameters. | Medium: parameter set and debug diagnostics. |
| `fluid-simulation` | Python/JS Stable Fluids gas-leak localization simulation. | Medium: smoke/gas field and research workflow. |
| `Fluid-Sim` | Unity SPH/rendering project inspired by Seb Lague. | Medium: SPH rendering and foam/spray references. |
| `godot-fluid-simulation` | Godot GPU compute addon using storage textures and shader passes. | High: Godot 4-style compute pipeline and source textures. |
| `SPH-Fluid-Simulator` | C++/OpenGL SPH with spatial hashing and multithreading. | Medium: clear SPH concepts and neighbor search explanation. |
| `digital-twins-for-fluid-simulation` | NVIDIA Omniverse digital twin workflow with frontend/render/inference services. | Medium: architecture, deployment profiles, UI parameter workflow. |
| `fluid-simulator` | Java/LibGDX viscoelastic particle fluid. | Medium: interactive controls and low-cost particle liquid. |
| `VkFluidSim` | C++/Vulkan SPH/WCSPH with JSON scenes, volume-map boundaries, ImGui. | High: scene config, GPU buffers, debug UI, boundary objects. |
| `fluidgeo-simulator` | Fortran FEM fluid-geomechanics coupling. | Low: specialized FEM reservoir simulation. |
| `TVD_Fluid_Simulator` | C++ TVD convection scheme simulator. | Medium: advection/convection method research. |

## Repositories In `physics2`

| Repository | Initial Classification | Rheon Relevance |
|------------|------------------------|-----------------|
| `Fluid-Simulation` | Zig native-platform rewrite scaffold with Metal/web targets. | High: Zig structure and native runtime abstraction. |
| `FluidSimulation` | TypeScript/WebGL mixed grid-particle Stable Fluids with SVG/G-code export. | High: export workflow and grid-particle artifact design. |

## First-Pass Priority

Highest priority for immediate Rheon design:

- `fluid-simulation-rust`
- `godot-fluid-simulation`
- `physics2/Fluid-Simulation`
- `physics2/FluidSimulation`
- `GridFluidSim3D`
- `Fluid_Simulation`
- `VkFluidSim`
- `fluid-simulator-v2`
- `FluidSimulator`

Reason: these repos most directly inform Rust/Zig implementation structure,
Godot frontend feasibility, export behavior, shared scene contracts, and the
likely first solver families.

## Sample-Field Target Priority

After selecting `FluidSampleField3D` as the primary backend output, prioritize
references that naturally produce 3D particle/sample state and separate
simulation state from rendering:

- `sph-fluid-simualtion-rust`
- `SPH-Fluid-Simulator`
- `Fluid-Simulation-CPU`
- `FluidSimulator`
- `VkFluidSim`
- `GridFluidSim3D`
- `Fluid-Sim`

Reason: these repos most directly inform sample attributes, spatial indexing,
kernel metadata, particle-to-volume conversion, particle-to-mesh conversion,
and renderer-agnostic frame output.

Detailed finding: `findings/sample-field-target-reanalysis.md`.
