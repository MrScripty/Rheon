# Fixed cut cells in the voxel solver

Use this path when the displaced volume, open cross section or pressure load
of a triangulated part matters. The solver accepts a single closed shell,
including concavities that the grid resolves. It uses the same geometry for
projection, transport, loads, desktop inspection and offline replay.

In a filled voxel draft, choose **Immersed solid → Import solid mesh →
Import cut cells**. Use **Fluid volume fraction** in the Inspector to
probe partial cells. [Desktop instructions](../../src/bin/desktop/README.md#import-a-fixed-solid-with-cut-cells)
cover local substeps, the solver menu and saving. Each [RVM17, RVM19 or RVM21
snapshot](../api/recording.md#fixed-cut-cell-solids) embeds the indexed mesh
and solver flags. Reopening a run rebuilds the geometry without the source
file or GPU. The reader checks the recorded phase masses and aperture-weighted
divergence against the reconstructed geometry.

For a convex extrusion that spans exactly one periodic direction, the
[periodic prism constructor](voxel-cut-prism.md#geometry-time-and-conservation)
excludes the two period caps from wall forces and distance queries.
It requires a matching periodic boundary pair. This Rust API has
separate geometry semantics and cannot be saved in the above formats.

## Run a case

The example uses a sealed, one-metre cube with gravity along negative Z.
`hydrostatic` fills the lower half with water. `collapse` starts water at low
X. Air occupies the rest of the fluid. An optional OBJ, glTF or GLB replaces
the included polygonal cylinder. Use metres, preserve the source axes and
leave one complete cell layer between the part and each domain face.

```sh
cargo run --release --locked --example voxel_cut_cell -- cpu-mg 32 5 collapse examples/scenes/cut-bracket.obj
cargo run --release --locked --features parallel --example voxel_cut_cell -- cpu-mg 128 1 hydrostatic
RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 cargo run --release --locked --features cuda,parallel --example voxel_cut_cell -- cuda-mg 128 32 collapse --cuda-bulk --until-ms=10
```

Select `--momentum=donor` (default), `--momentum=limited`,
`--momentum=centered` or `--momentum=incremental`. Only donor accepts
`--local`. Use `--cuda-bulk` for subcycled donor or either SSPRK3 method.
For SSPRK3 in the desktop, disable **Local transport substeps** and
select **CUDA multigrid**. Incremental pressure requires closed or periodic
faces. See the [impulse comparison](voxel-validation.md#incremental-pressure-on-the-bracket).

```sh
cargo run --release --locked --example voxel_cut_cell -- cpu-mg 16 4 collapse --momentum=centered examples/scenes/cut-bracket.obj
```

During each viscous update the example reports the area-weighted mean
magnitude of shear stress, maximum magnitude in Pa and coordinates of a
peak patch in metres. The peak is grid dependent. For an instantaneous
field, iterate `VoxelMaterialState::cut_wall_shear_pa()` to obtain each
patch and the tangential traction vector on the solid at the current
velocity. The accepted interval uses the intermediate velocity after
advection, so the two samples can differ. See the
[bracket gradient study](voxel-validation.md#local-shear-on-cut-walls).

Add `--wall-csv=bracket.csv` to stream the **final projected state**. Each
row includes time in seconds, zero-based patch and X-fast cell indices,
centroid in metres, outward unit normal from the solid, area in m² and
the XYZ components and magnitude of shear traction on the solid in Pa.
Pressure is excluded. Existing files are never overwritten. A write
failure may leave partial output. Check that the command succeeded and
`wall_csv_rows` matches the geometry's patch count. At 16³ after four
2 ms collapse steps the centered export had 594 patches covering
1.4198 m². The peak at the endpoint was 0.001654 Pa. The last viscous
update sampled an earlier field and reported 0.001240 Pa.

Use `--wall-fit-csv=bracket-fit.csv` for the same endpoint fields plus
`fit_available`, three fitted components in Pa and their magnitude.
Missing fits have `false` and four blank fields. The command prints
the number fitted and unavailable. The two CSV options are mutually
exclusive. In Rust use `state.cut_wall_shear_estimates()`. See the
[reconstruction checks](voxel-validation.md#quadratic-wall-reconstruction)
before interpreting a peak.

Use `--dt-ms=N` for the requested step (default 2 ms). With `--until-ms=N`
the positional step count is a ceiling. The example shortens the final
request to reach the target and fails if the budget is exhausted early.
An accumulated clock error within the addition roundoff bound counts as
reaching the target. The reported clock is the simulation's actual time.

The example accepts even resolutions from 8 to 128 and 1–4,096 steps. It
prints the **accepted** timestep, number of attempts, complete step time,
pressure iterations, maximum velocity component, divergence, pressure load
and phase mass changes relative to the first endpoint. It checks the
built-in cylinder's hydrostatic load against the polygon's analytical
volume. The compiler override is the one used for CUDA 12.0 on the test
host. See [CUDA setup and measurements](voxel-128.md#cuda-multigrid-results).

### Centered transport at 128³

This short Water/Air collapse exercises 25,694 patches of the bracket.
The tank starts sealed and half full of water along X. To reproduce a
timing run, set `RAYON_NUM_THREADS` to 1 or 8 for each process.

```sh
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12
cargo build --locked --release --features desktop,cuda --example voxel_cut_cell
RAYON_NUM_THREADS=8 target/release/examples/voxel_cut_cell cuda-mg 128 3 collapse --dt-ms=0.25 --momentum=centered --cuda-viscosity examples/scenes/cut-bracket.obj
```

With `--cuda-viscosity`, the CPU performs phase and momentum transport. CUDA
accelerates viscosity and multigrid pressure. Host arrays used
829,446,376 bytes and device arrays used 407,147,008 bytes. The example
reports the following sums over three steps, excluding mesh setup and
file export. Measurements are in execution order on a shared machine.

| CPU workers | Phase and momentum (s) | All steps (s) |
|---:|---:|---:|
| 8 | 13.40 | 23.91 |
| 1 | 29.30 | 36.54 |
| 8 | 10.92 | 18.95 |

The eight-worker runs were 1.5–1.9 times faster overall in this sample.
All three reported identical per-step forces, velocity maxima, divergence,
phase mass changes and stress summaries. The largest reported divergence
was 5.03e−12 s⁻¹. No phase mass drift was reported relative to the first
endpoint. A separate odd-grid test compares every phase and velocity bit
at one and four workers, including nonuniform density and all three
momentum schemes. Larger studies need repeated timings on a quiet host.

With `--wall-csv=bracket-128.csv` the final projected field at 0.75 ms
gave an area-weighted mean of 0.4156 mPa and a peak of 1.830 mPa. The
last viscous update reported 0.2771 mPa and 1.220 mPa respectively.
The two samples are at different stages. This is a short performance
case. For the single-fluid impulse and local gradient studies see
[engineering checks](voxel-validation.md).

### GPU momentum comparison

Repeat the command above with `--cuda-bulk` replacing `--cuda-viscosity`.
Measurements below are from the same release executable with
`cuda,parallel`, eight Rayon workers and an RTX 5090 Laptop GPU.
Each sample advances three 0.25 ms steps. The sequence was B A A B,
then A B B A, on a shared machine. Times exclude setup and export.

| Mode | Phase and momentum, mean (s) | Total, mean (s) | Total, range (s) |
|---|---:|---:|---:|
| A · CUDA pressure and viscosity | 8.08 | 15.15 | 13.63–15.80 |
| B · CUDA bulk | 3.25 | 8.65 | 7.67–9.02 |

The observed ratios are 2.48× for transport and 1.75× for the full step
sequence. Bulk also moves pressure assembly and correction to the GPU.
The total gain cannot be assigned to momentum alone. Host and device
array counts were the same for A and B. All eight runs gave the same
printed step diagnostics except time, and the 25,694-row endpoint wall
CSVs matched byte for byte. These times reflect this short case and
machine load.

### Incremental pressure at 128³

The Water/Air collapse uses the fixed bracket, three requested 0.25 ms
steps and incremental pressure. Hold CUDA multigrid and CUDA viscosity
fixed and change the transport path. Bulk mode also uses fused pressure
assembly and correction. These times compare two execution paths for
the same numerical method. They cannot isolate the speed of the pressure
predictor or establish a speedup over centered SSPRK3.

```bash
cargo build --locked --release --features desktop,cuda --example voxel_cut_cell
export RAYON_NUM_THREADS=6
mkdir -p .generated
out=$(mktemp -d .generated/cut-pressure.XXXXXXXX)
for i in 1 2 3 4
do
    case "$i" in
        1|4) device=--cuda-viscosity ;;
        2|3) device=--cuda-bulk ;;
    esac
    target/release/examples/voxel_cut_cell cuda-mg 128 3 collapse --dt-ms=0.25 \
        --momentum=incremental "$device" --wall-csv="$out/$i.csv" examples/scenes/cut-bracket.obj
    cmp "$out/1.csv" "$out/$i.csv"
done
```

| Transport | Three steps, first run (s) | Three steps, second run (s) | Mean transport time (s) |
|---|---:|---:|---:|
| Host | 17.511 | 17.418 | 10.519 |
| CUDA bulk | 8.342 | 8.709 | 3.345 |

The mean total was 17.46 s with host transport and 8.53 s with CUDA
bulk, a 2.05× ratio in this short test on a shared RTX 5090 Laptop GPU.
Both paths retained 829,446,376 host and 407,147,008 device array bytes.
All four endpoint CSVs matched byte for byte across 25,694 patches.
All printed per-step diagnostics agreed apart from timing. Maximum
divergence was 9.21 × 10⁻¹² s⁻¹. The final time was 0.75 ms. A short
agreement check cannot establish long-term transient accuracy.

## Connect an existing simulation

1. Load the indexed surface with `CollisionMesh::new` and
   `MeshPolicy::TwoSidedSurface`. Supply a grid with 4–256 cells per axis.
2. Call `CutCellGeometry::from_closed_mesh(&grid, &mesh, limit_in_bytes)`.
   This checks the shell and charges construction scratch and a compact
   copy of the source with its spatial index. `construction_bytes()` gives
   the peak charge and `allocated_bytes()` the retained charge. Clones share
   immutable arrays. For a validated `MeshPolicy::ConvexSolid` input,
   `from_convex_mesh` retains its specialized connectivity test.
3. Estimate host capacity with
   `VoxelMaterialSimulation::minimum_payload_with_cut_cells(&cut, thermal, backend)`.
   Add `physics.momentum_transport.additional_payload(&grid)` for any
   predictor. This budget includes retained geometry once, the fluid
   connectivity tree, both states and solver scratch. CUDA allocations are
   separate. Use `backend.device_array_bytes(&grid)` to estimate device arrays.
4. Call `VoxelMaterialSimulation::new_with_cut_cells(grid, materials, &fractions, config, physics, backend, &cut)`.
   The initial fractions are relative to each cell's **fluid** volume.
   Supply one value in [0, 1] for every Cartesian cell. Dry entries are
   cleared. Read the geometry through `simulation.state().cut_cell_geometry()`.
   Use `report.dt` and `report.time` for the accepted physical clock.

The body is fixed, impermeable and thermally insulated. Sealed, periodic and
open domain faces, gravity, donor, limited or centered momentum, viscosity,
sensible heat and constant binary diffusivity are supported. Closed and
periodic grids also support incremental pressure. The cut-cell
constructor refuses body motion, a second solid and surface tension.
The model is a filled incompressible mixture. Compressible gas dynamics
use a separate solver.

## Resolving the wall on a smaller grid

For a fixed body in a single fluid, the
[nested-grid example](voxel-wall-refinement.md) resolves the wall
at twice the parent resolution. Use a fixed buffer or let the block
expand in response to flow discrepancies. This spatial refinement
is independent of the local transport substeps described below.

## Choosing the transport and CUDA options

The default uses one transport update everywhere. The following choices
are independent of the pressure backend. Device acceleration requires
an x86-64 Linux CUDA build and a supported first visible GPU.

| Example flags | Rust selection |
| --- | --- |
| `--local` | Use `minimum_payload_with_subcycled_cut_cells(&cut, backend)` and `new_with_subcycled_cut_cells` with the same arguments as the cut-cell constructor. |
| `--cuda-viscosity` | Call `simulation.enable_cuda_viscosity(device_limit)` after either constructor. |
| `--cuda-bulk` | Use the local constructor for donor or the ordinary constructor for either SSPRK3 method. Call `simulation.enable_cuda_bulk(device_limit)`. |

The local option accepts donor momentum with no heat equation and no
relative diffusion. Use the default constructor for limited reconstruction,
heat transfer or miscible transport. A request for an unsupported
combination, insufficient capacity or a failed native call returns an error.
Device failures do not silently switch a running model to CPU execution.

The device limit includes pressure plus
`VoxelMaterialSimulation::cuda_viscosity_device_bytes(&grid)`. The CUDA
operators reuse one allocation with one cell field, four sets of staggered
fields and four doubles per block of 128 cells. At 128³ that is 220,200,960
additional bytes. The sum with CUDA multigrid is 407,147,008 bytes.
Driver, context and library overhead are separate. The example sets each
of its host and device budgets to 1 GiB.

## What the equations conserve

The [geometry builder](../../src/cut_cell.rs) splits oriented triangles at
grid planes. It advances the aperture through each column by the net
projected patch area. One area in m² is stored per Cartesian face. The
divergence theorem applied to the position relative to the cell centre gives
the fluid volume in m³. Summing displaced volume provides an independent
check against the input mesh tetrahedra. A grid-aligned patch belongs to its
wet neighbour. Each fragment stores an outward solid area vector, centroid
and central second moments.

The implementation uses an integrated finite-volume balance, an approach
also used in [Johansen and Colella's embedded-boundary work](https://www.sciencedirect.com/science/article/abs/pii/S0021999198959654).
Here pressure samples stay at Cartesian centres. With open area A, fluid
volume V and centre spacing h, an interior face carries volume rate
`q = A u`. The two cells use opposite signs. Projection uses the symmetric
edge coefficient `A / (ρ_face h)` with the same Cartesian half-cell density
as the velocity correction. The right-hand side uses integrated net flux.
Both predicted divergence and a separate check of the stored velocities
divide by the local V, including the pressure reference cell. Dry rows have
zero velocity and no multigrid transfer. Roundoff closure routes only through
open faces. The correction tree first spans the full-volume cells
reachable from its root. It attaches the remaining cells in a second
breadth-first traversal. This keeps a column's accumulated residual from
being routed through a tiny cell when a full-volume path exists.

Transported phase mass uses the local V. The two staggered half cells
contribute half of their actual fluid mass and half of their integrated
mass fluxes. Diffusion uses `D A / h`, and conduction uses the harmonic
face conductivity times `A / h`. Explicit stability bounds include the
largest local ratio of the sum of `A / h` to V. The advective Courant
gate also uses local volume. An extremely small positive volume can reduce
the timestep. The solver does not merge cells or inflate fluid volumes.

For pressure loads, each patch receives a local affine reconstruction from
connected pressure samples. The second moments integrate the corresponding
quadratic torque about the body's volume centroid. Viscous wall traction is
a first-order tangential estimate from a resolved Cartesian sample on the
fluid side of the local supporting plane. The solver applies its transpose
to the fluid velocities and checks dissipation and the explicit stability
bound. This is a wall approximation. Phase and cell-mass closure alone do
not establish a global momentum balance with the reconstructed pressure
load. Drag, separation, wall stress and transient pressure require
case-specific mesh and timestep refinement.

## Local time integration

For a cell with fluid volume below half a Cartesian volume, compute the
larger of incoming and outgoing volume during the interval, divided by its
fluid volume. The largest such ratio C sets the common substep count
`max(1, ceil(C / 0.5))` for these cells. Ordinary cells take one step.
The cap is eight. A larger requirement triggers a shorter interval.
The solver checks the endpoint fluxes again for the next step.

The [local integrator](../../src/voxel_material/transport/subcycle.rs)
holds the aperture-weighted, divergence-corrected volume rates fixed.
At each substep the small cells read simultaneous donor values. Their
ordinary neighbours supply the initial donor throughout. The mean of
the start-of-substep fractions gives a single integrated liquid flux
`dt × q × mean(F_upwind)` for both sides of every face. This also defines
the shared mixture mass flux. The code checks the subcycled endpoint
against that integral and audits each cell mass and both phase volumes.

Staggered faces incident on small cells use an independently chosen
substep count. Dual mass varies linearly between the two transported mass
endpoints. Using the smaller of these masses bounds the outgoing mass
Courant number throughout the interval. Mean donor speeds give one
momentum transfer for each pair of neighbours. The solver checks the
endpoint momentum, dual mass balance and the 0.5 Courant limit per
update. Pressure and viscosity each run once per attempt. The original
explicit stress bound still applies.

For very long sequences of small steps, nonzero donor fractions can reach
the subnormal range far from the interface. The CPU and CUDA paths retain
gradual underflow for scalar donor arithmetic and use compensated host
reductions. When the usual relative error term becomes subnormal, the
fraction bound also allows one minimum binary64 spacing per operation.
Positive physical error bounds are rounded outward. There is no fraction
cutoff or phase refill. Both the per-step and cumulative phase gates apply.

## GPU work and host checks

The [phase kernels](../../native/cuda/src/cut_phase.cuh) compute the shared
liquid and mixture mass fluxes and the scalar update, including open
reservoirs and periodic seams. The host supplies the corrected volume rates
and small-cell traces and checks the resulting budgets. When bulk transport
and CUDA multigrid are both enabled, the [pressure kernels](../../native/cuda/src/cut_projection.cuh)
form density-weighted face coefficients, the diagonal and the right-hand
side directly in the pressure workspace and apply the pressure correction.
The host still evaluates the physical residual and final divergence.

The [momentum kernel](../../native/cuda/src/cut_momentum.cuh) handles
interior donor faces between two full cells. For centered transport it
requires full cells for the current and all six neighboring dual masses.
With incremental pressure, full cells carry their previous pressure in
the former volume slots. A NaN marks each non-full cell in that scratch
field. The host derives eligibility independently from the actual volumes.
This keeps the device payload unchanged. The kernel adds the pressure
force before each momentum blend. The host computes the
[matched impulse](../../src/voxel_material/README.md#incremental-pressure-experimental)
on partial stencils. Each stage reads its own velocity field.
For the second and third stages
the destination starts with the original speed and each thread consumes
only its own original entry before replacing it. Unsupported entries
are marked invalid. Host and device independently determine coverage.
With relative diffusion the host retains flux assembly. The host uses the same
integrated fluxes for exterior, seam and cut faces and checks the device
continuity and Courant reductions. The [strain kernel](../../native/cuda/src/cut_strain.cuh)
uses the integrated cell viscosities and staggered masses computed in
Rust. Separate stencil colours avoid simultaneous writes, including a
third colour on odd periodic lines. The CPU applies wall shear, the
stability check, velocity update and work and energy checks. Either
stage can discard its candidate before publication. The CPU also owns
flux closure, sparse substeps, gravity and loads. Each GPU pass transfers its inputs and results through a private
stream. All calculations use binary64.

## Geometry limits and validation

The [closed-shell checks](../../src/cut_cell/closed.rs) require one indexed,
consistently oriented manifold without duplicate positions, pinched vertices
or self-intersections. Reversing the whole shell is allowed. There is no
automatic vertex welding. The sweep admits up to eight million candidate
visits and one million triangle intersection tests. Ambiguous intersections
fail validation. Binary64 clipping allows eight million polygon visits. Near-plane coordinates within the conversion tolerance
are treated as incident. Unresolved interior volume fractions near zero or
one (within 4,096 machine epsilons), disconnected fluid pockets within a
cell, loss of global connectivity or failed closure cause a construction
error. Refine or reposition the grid if a thin feature splits a voxel.
For surface input, a partial cell must have a corner strictly on the fluid
side of every non-aligned local wall fragment. This sufficient test can
reject even a connected fluid region, including a whole object inside a
single voxel. The convex constructor can admit some such objects. For
wall shear, a fully wet sample must be visible from the patch within the
local 3 × 3 × 3 neighbourhood. The solver rejects an unresolved sample.

The supplied [L bracket](../../examples/scenes/cut-bracket.obj) displaces
`(0.58² − 0.37²) × 0.44 = 0.08778 m³`. At 128³ the builder recovered
0.087780000000000 m³, 177,632 dry cells, 25,694 patches and a minimum wet
fraction of 0.0576. Half of the displacement lies in each fluid in the
hydrostatic case. The expected upward force is
`9.81 × 0.08778 × (ρ_water + ρ_air) / 2 = 430.304341177627 N`.
At 2 ms CPU and CUDA multigrid gave 430.304341177649 N and
430.304341177647 N respectively. The peak speed component was below
2.8e-13 m/s in both runs.

The [analytic tests](../../tests/cut_closed_mesh_contract.rs)
compare all cell volumes and face areas with independent box intersections,
check reverse winding, test a reoriented notch and reject invalid shells.
A separate polygonal sleeve test checks that the bore stays open and that
each grid plane through the sleeve has the expected annular obstruction.

On a 128³ grid, the 64-sided cylinder has radius 0.3125 m and height
0.5 m. It leaves 310,272 fully dry cells and 44,760 wall fragments. The
smallest wet fraction is 5.7355e-5. The geometry retains 76,437,976 bytes
including the mesh. Construction required 96,168,408 bytes.
CUDA multigrid used 782,137,816 host array bytes including
geometry, plus 186,946,048 device array bytes. CPU multigrid used
801,312,424 host array bytes.

| Check | Result |
| --- | ---: |
| Analytical polygon volume, m³ | 0.153151781764938 |
| Integrated displaced volume, m³ | 0.153151781764938 |
| Expected buoyancy for equal displaced water and air volumes, N | 750.761865488056 |
| Computed buoyancy, CPU and CUDA multigrid, N | 750.761865487949 |
| Hydrostatic pressure iterations on both devices | 54 |
| CUDA peak velocity component after 2 ms, m/s | 1.18e-13 |
| CUDA maximum divergence, s⁻¹ | 1.89e-9 |

Over five 2 ms hydrostatic intervals with `--cuda-bulk`, the maximum
velocity component stayed below 9.86e-10 m/s. Buoyancy error remained below
1.1e-10 N. The earlier one-pass tree gave 1.20e-6 m/s on the second
interval despite meeting the divergence check. The four-interval 32³
regression exercises that failure on the CPU.

The [whole-voxel representation](voxel-128.md#geometry-and-load-checks)
of this same mesh gave 751.588016 N. A mathematically circular cylinder
would give 751.96923 N. The whole-cell error happened to offset some
polygonization error at this placement. The cut-cell check isolates the
error relative to the supplied mesh. Increase the number of sides to
approach a circle.

## Automatic timestep selection

For a fixed isothermal part use `AdaptiveCutCells::new(simulation, tolerance)`.
Reserve `AdaptiveCutCells::additional_payload(&grid)` in the original host
budget for one scratch state. The 128³ cylinder with local substeps and CUDA
multigrid uses 867,140,824 host array bytes with the controller. Desktop
recording still publishes one ordinary step at a time. The controller is
available in the library and [example](../../examples/voxel_cut_cell.rs).

`--adaptive` selects example tolerances of `1e-4,0.01,0.1,0.01`. Override
them with `--adaptive=phase_m3,speed_m_s,force_n,torque_nm`. Choose values
appropriate to the part, units and engineering quantity of interest.

* Compare a full interval with two consecutive half intervals starting at
  the same accepted state. Each trial goes through the usual stability,
  conservation and projection checks.
* Measure volume-weighted absolute fraction difference summed over the
  grid, the largest component difference over all MAC faces and Euclidean
  differences in pressure force and torque about the solid centroid.
* Require every difference to meet its positive absolute tolerance. A
  rejected comparison shrinks the interval and retries from the original
  state, up to eight attempts. Cancellation preserves the last accepted
  fields, report and controller recommendation.
* On success publish the two conservative steps together. Generation
  increases by two. `interval_s` is their combined duration. The `step=`
  line describes the second half, including its pressure and `dt_s`.
  The positional step ceiling counts accepted pairs. `attempts` at the
  end counts all trial solves. `--dt-ms` caps the requested interval.

The [controller](../../src/voxel_material/step/adaptive.rs) reports
`2 × fine − coarse` as an extrapolated pressure-load estimate only. The
accepted state uses the fine fields unchanged. Local differences do not
bound accumulated, spatial or modelling error. The approach costs at least
three solves per accepted pair. It does not change the formal order of
the transport scheme.

## Falling column at 128³

The original kernel measurements cover 10 ms of flow with a 2 ms request on a Core
Ultra 9 275HX and RTX 5090 Laptop GPU. The release example used
`cuda,parallel`, CUDA multigrid and CPU affinity `taskset -c 4`.
Timings sum the step calls, including discarded attempts, device transfers
and acceptance checks. They exclude geometry construction, solver setup
and printing. The table shows individual runs in execution order. The
machine was shared and the times depend on its load.

| Options | Accepted steps | Attempts | Transport, s | Viscosity, s | Total, s |
| --- | ---: | ---: | ---: | ---: | ---: |
| `--cuda-bulk` | 5 | 5 | 4.02 | 2.32 | 11.53 |
| `--local --cuda-viscosity` | 5 | 5 | 6.75 | 2.28 | 13.74 |
| `--local` | 5 | 5 | 6.94 | 10.53 | 23.25 |
| Default | 7 | 11 | 15.37 | 23.34 | 50.71 |
| `--cuda-bulk` repeat | 5 | 5 | 4.10 | 2.35 | 11.88 |

The local model now uses 782,861,528 host array bytes, an increase of
723,712 bytes for sparse cell and face lists. Its last two intervals
used two phase and two momentum substeps each. Both accelerated runs
reported zero change in each phase mass from the first endpoint and
maximum divergence below 1.9e-9 s⁻¹. With identical local timesteps,
adding the two device kernels reduced 23.25 seconds to 11.53–11.88
seconds. The larger gain relative to the default also includes fewer
attempts and a different time discretization.

A second comparison kept local stepping and the device viscosity and
interior momentum kernels enabled in both builds. It measured the added
phase and pressure work on the GPU, including the zero-initial-pressure
shortcut. The runs used CPU 5 in A, B, B, A order on the same shared host.

| Build | Five steps, s | Transport, s | Projection and acceptance, s |
| --- | ---: | ---: | ---: |
| A · earlier bulk | 11.86, 12.84 | 4.27, 4.58 | 4.38, 4.74 |
| B · extended bulk | 9.12, 9.78 | 2.86, 2.90 | 3.00, 3.33 |

Mean elapsed time fell 23.5% in these runs. A second sequence on the
busier machine compared the earlier bulk solver to the integrated build
including gradual underflow. The same affinity, order and inputs gave the
following times.

| Build | Five steps, s | Transport, s | Projection and acceptance, s |
| --- | ---: | ---: | ---: |
| A · earlier bulk | 22.94, 18.57 | 8.56, 6.81 | 7.90, 6.58 |
| B · integrated bulk | 17.36, 14.37 | 6.00, 4.83 | 4.94, 4.27 |

That sequence averaged 20.76 s and 15.87 s, a 23.6% reduction. In both
comparisons the printed physical values matched at every step, with zero
reported phase mass change from step one and maximum divergence below
1.9e-9 s⁻¹. Compare builds within each sequence. Absolute timings vary with
other workloads. These measurements cover one case and one GPU.

**Transient loads are sensitive to the timestep.** At 10 ms the default
stability-limited run reported a streamwise pressure force of 2.845 N. Its last
interval was 0.321 ms. The 2 ms local run gave 2.232 N. The following
fixed-request study keeps the spatial grid and `--cuda-bulk` constant.

| Requested interval, ms | Accepted steps | Final X pressure force, N | Peak component at 10 ms, m/s |
| ---: | ---: | ---: | ---: |
| 2.00 | 5 | 2.23151 | 0.33685 |
| 1.00 | 10 | 2.68085 | 0.34153 |
| 0.50 | 20 | 2.91870 | 0.34300 |
| 0.25 | 40 | 3.04098 | 0.34359 |
| 0.125 | 80 | 3.10294 | 0.34386 |

All five runs reached 10 ms with one attempt per step. The change in
pressure force was 0.122 N from 0.5 to 0.25 ms and 0.062 N from 0.25 to
0.125 ms. The fast 2 ms setting gave a force 28% below the finest result.
A stability limit alone cannot determine a suitable interval for resolving
loads. The 80-step run exercised gradual underflow. It reported zero
phase mass change from the first endpoint and maximum divergence
1.132e-10 s⁻¹.

For the same 10 ms target, `--adaptive` with the example tolerances took
14 accepted pairs, 2 rejected intervals and 48 trial solves. The raw
pressure force was 3.10575 N, the extrapolated diagnostic was 3.11111 N
and the peak speed component was 0.34371 m/s. The last interval was
shortened to land on the target. Its second half was only 0.01406 ms.
The closeness of the raw load to the 0.125 ms run at this single time
does not establish accuracy throughout the transient. Even the finest
fixed-step pair differs by about 2% in force.

In the 16³ time-refinement test at 36 ms, the wet-volume-weighted sum
of absolute fraction differences against a 1.5 ms reference fell from
9.1095e-4 m³ at 12 ms to 3.8950e-4 m³ at 6 ms. These are numerical
comparisons on fixed grids. Use spatial and temporal convergence and
independent validation for the intended engineering quantity.

## Reproduce the checks

```sh
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12
cargo build --release --locked --features cuda,parallel --example voxel_cut_cell
target/release/examples/voxel_cut_cell cpu-mg 128 1 hydrostatic --local examples/scenes/cut-bracket.obj
target/release/examples/voxel_cut_cell cuda-mg 128 1 hydrostatic --cuda-bulk examples/scenes/cut-bracket.obj
for dt in 2 1 0.5 0.25 0.125
do
    taskset -c 4 target/release/examples/voxel_cut_cell cuda-mg 128 80 collapse --cuda-bulk --until-ms=10 --dt-ms="$dt"
done
cargo test --release --locked --test cut_cell_geometry_contract --test cut_closed_mesh_contract --test voxel_cut_cell_contract --test voxel_local_transport_contract --test voxel_cut_recording_contract --test voxel_temporal_contract
cargo test --release --locked --lib linear_shear_on_oblique
cargo test --release --locked --features cuda,parallel --test voxel_cut_cell_contract --test voxel_local_transport_contract --test voxel_cuda_bulk_contract --test voxel_cut_recording_contract --test voxel_temporal_contract -- --include-ignored
taskset -c 4 target/release/examples/voxel_cut_cell cuda-mg 128 80 collapse --cuda-bulk --adaptive --until-ms=10
```

The [geometry checks](../../tests/cut_cell_geometry_contract.rs) cover
analytic intersections, local closure and first and second moments. The
[solver checks](../../tests/voxel_cut_cell_contract.rs) independently
recompute aperture-weighted flux, compare hydrostatic force and torque,
verify phase exchange and heat transfer, and exercise cancellation,
memory limits and CPU–CUDA agreement on mixed open and periodic faces.
The [local transport checks](../../tests/voxel_local_transport_contract.rs)
cover bounded fractional volumes, per-update Courant numbers, cancellation,
refinement and the multistep hydrostatic case. The combined GPU path matched
the viscosity-only GPU path bit for bit on accepted fields in the 16³
three-step collapse. GPU and CPU strain use different summation orders.
The open-channel test compares velocities, power, energy and wall loads
with a tolerance and checks deterministic device replay.
