# Filled two-material voxel components

This module owns captured liquid/gas reference density and viscosity, a validated
cell-centered fraction lattice, and the coupled binary64 MAC timestep for
filled, incompressible Water/Air. Gas is occupied fluid with positive mass.
The model uses fixed densities and viscosities and supports constant
liquid–gas surface tension and sensible heat transfer. Compressibility,
phase change, and vacuum require additional models.

See [transient drag, wall stress and Taylor–Green decay](../../docs/implementation/voxel-validation.md)
for analytical checks, the bracket impulse study, the turbulence benchmark
and their limitations.

Start with `MaterialPair::water_air`, `VoxelMaterialState::new` and
`MaterialProjectionWorkspace::new`. The numerical coefficient constructor also
serves bounded independent fixtures. Native authoring captures binary
Water/Air IDs. The numerical constructors also accept mixed initial fractions.

`VoxelMaterialState` starts at rest with no accepted pressure. Its immutable
inspection API cannot install a pressure projection as an accepted timestep.
`MaterialProjectionWorkspace::project` borrows that state and a predictor,
returns a success-only scratch view, and leaves the state unchanged on success,
failure or cancellation. Reusing the workspace invalidates the previous borrow.
The caller must not treat a projected velocity as a coupled material evolution.
`VoxelMaterialSimulation::new` and `step` own complete evolution: matched
phase/mass/dual-momentum transport, variable positive strain stress, gravity and
weighted projection. Accepted state/report/time change together after every
gate and the final cancellation callback; failed attempts preserve them.
The capillary timestep limit applies before a trial begins. Volume/mass
Courant and explicit stress stability can shorten a trial further, with at
most eight attempts from the same accepted state. If the first reduction
still violates a stability limit, each subsequent retry cuts the timestep
by at least one part per million to move it below roundoff at the limit.
In an experimental WALE channel the viscosity depends on the advected
field. After a second stress rejection the solver targets 95% of the
latest limit and checks the revised field again.
Transport uses dense binary64 fields and explicit phase-volume error
budgets. The default implementation runs on the CPU. The
convective momentum update offers donor-cell, limited linear and experimental
centered transport with either absolute or incremental pressure.

The [live 3D tanks](../../docs/implementation/voxel-live.md) opt into
[geometric water–air transport](../../docs/implementation/voxel-geometric-transport.md).
Pass a fresh single-grid simulation with host donor momentum to
[GeometricTank::with_interface_substeps](step/forced.rs). It accepts masks, boxes, cut
meshes, translating solids, periodic pairs and open faces. For a
reversing duct use [OscillatingInlet::with_interface_substeps](step/ramp.rs).
For prescribed motion in a stationary grid with open boundaries use
[MovingCutTank](step/rigid.rs) and the
[rotating bracket example](../../examples/voxel_moving_inlet.rs). It can also
carry [free rigid bodies](../../docs/implementation/voxel-free-body.md).
Its voxels can [grow towards the outer walls](../../docs/implementation/voxel-stretched-grid.md)
for a body in a wide stream.
The [geometric phase update](transport/geometric.rs) estimates a
local interface plane, integrates outgoing slabs and limits their joint export
of each phase. It borrows the candidate velocity buffers for face traces
until momentum overwrites them. The same trace drives fraction transport
and the density-weighted mass flux. `step` supports gravity and timestep
retries. `step_forced` takes accelerations on MAC faces for a specified
interval, so the caller must resample them after a stability rejection.
For a thin layer at a closed face the solver can carry the
[wall plane orientation](transport/geometric/wall.rs) through a local
stretch. The fraction sets the offset on every step. Add
`GeometricTank::interface_substeps_payload(sim.state())?` to the base memory
budget for accepted and trial orientations. A geometric reversing
duct also needs `integrated_inlet_payload`.
Full-cell runs can enable surface tension and static outer wall
angles. Check `capillary_timestep_limit()` before external forcing.
For spherical drops and bubbles [sphere_fractions](sphere.rs) computes
initial cell averages without rounding to a binary mask. See the
[rising gas study](../../docs/implementation/voxel-rising-gas.md). The
[dam break](../../docs/implementation/voxel-dam-break.md) compares a
collapsing column of water with measurements. A
[washing machine](../../docs/implementation/voxel-washer.md) stirs water
with a rotor inside a tub and reports its torque and power. A
[stirred tank](../../docs/implementation/voxel-stirred-tank.md) compares the
power of paddles with measurements. A
[wedge that hits water](../../docs/implementation/voxel-wedge-entry.md) checks
slamming loads. It passes through two walls of the tank, as a shaft or a
piston rod can. A [piston](../../docs/implementation/voxel-piston.md) fills its
duct and pushes water through a slit. A
[cylinder that sheds vortices](../../docs/implementation/voxel-cylinder.md)
compares the donor and limited momentum transport of moving solids. A
[wing section](../../docs/implementation/voxel-wing.md) comes within 1% of the drag
and 4% of the lift of an independent solution. For wings in fast flow use the
[nested boxes](../../docs/implementation/voxel-flow.md) of `voxel_flow`. The
[hull of a submarine](../../docs/implementation/voxel-submarine.md) checks turbulent
friction at high Reynolds numbers. A
[jug](../../docs/implementation/voxel-pour.md) pours water into a cup.
A [centrifugal pump](../../docs/implementation/voxel-pump.md) reports its head and
efficiency. A [pipe that widens](../../docs/implementation/voxel-pipe.md) and a cylinder that
turns in a bore check wall friction against exact solutions.
The walls of fast flow follow a [law for turbulent
layers](../../docs/implementation/voxel-turbulent-walls.md).
Openings can have [still water with a surface](../../docs/implementation/voxel-outside-level.md)
outside, so that a stream carries a [plate that planes](../../docs/implementation/voxel-planing.md)
or flows around a [ship that makes waves](../../docs/implementation/voxel-ship.md).
Water from a lake that flows over a [dam](../../docs/implementation/voxel-spillway.md)
passes at the rate that experiments give.
[Waves and other streams](../../docs/implementation/voxel-stream.md) that change with
time can enter, such as those that push against a pile on the sea floor.
A [hull in head seas](../../docs/implementation/voxel-seakeeping.md) heaves and pitches
much as measured in a towing tank.
[Whole rows](../../docs/implementation/voxel-whole-rows.md) of plain voxels skip the
general treatment next to walls.
[Waves in a tank](../../docs/implementation/voxel-waves.md) check the height,
length and power of the waves that a piston makes against theory.
[A box that floats in waves](../../docs/implementation/voxel-float.md) checks the
motion of a free body in them.
The default simulation and its recordings retain donor phase transport.

`MovingCutTank::wall_loads` returns the forces and moments on the outer sides of a tank. See
[Loads on the walls of a tank](../../docs/implementation/voxel-wall-loads.md).

In an empty tank with two free-slip ends, [exactly repeated planes](span.rs)
with zero normal velocity are invariant in that direction. The geometric
update closes phase volume within each independent plane. If the predictor,
face densities and pressure source also repeat exactly, the projection
can use the plane-averaged pressure after restoring the sealed gauge and
checking the full residual and divergence. A block, asymmetric forcing or
a nonzero normal velocity prevents this shortcut along the affected axis.
The solver retains the full 3D grid.

With the `parallel` feature, large momentum updates divide each output
component into independent X rows on the active Rayon pool. Both halves
join before the periodic seam copy and the next stage. Only maxima are
reduced, and a failure in the earlier row wins regardless of worker
completion order. Phase fluxes, stage inputs and cancellation callbacks
keep their existing order. No extra face arrays are needed.

Projection uses positive half-cell face densities, preconditioned conjugate
gradients, full-domain compatibility and gauge checking, and a separate
direct stored velocity divergence gate. Surface/column f64 operations refuse explicitly.
Typed failures identify shapes, fractions, materials, geometry, numerical
arithmetic, limits, solver failure or cancellation. Scratch can be overwritten
on a failed operation and is not authoritative state.

The state/workspace constructors check aggregate managed-array payload before
allocation and actual Vec capacities afterward, including the existing PCG's
six f64 cell buffers. Multigrid additionally charges all coarse-grid
coefficients, vectors and level descriptors. The cap excludes caller-owned predictor/input bytes,
allocator bookkeeping, renderer/history/recording and process RSS. Those owners
must charge their own memory when composing the complete mode. The coupled
owner includes both state buffers, transport, stress and PCG, with base payload
`8*(14*N+9*sum_face_lengths)` plus optional hierarchy and model storage.
Admission also checks actual vector capacities.
The numerical API and voxel archive reader support 4–1000 cells per axis.
The configured memory budget applies to the complete grid and its enabled
physical models. It limits most cases first. A step holds roughly 300 bytes
per cell on the host, so 200³ needs about 2.4 GB and 1000³ about 300 GB.
CUDA pressure adds about 90 bytes per cell on the device. Large axes suit
long channels, wakes and thin spans. The desktop draft editor supports
4–128 cells per axis.
See [128³ setup and verification](../../docs/implementation/voxel-128.md).

A 1000 × 4 × 4 channel with an immersed box, open X faces and periodic Z
stepped and recorded on CPU and CUDA. Its archive preserved box plane 999.
Whole-step CPU measurements cover motion, hydrostatic layers and rest.
[CPU solve speed](../../docs/implementation/solve-speed.md)

`tests/voxel_material_pressure_contract.rs` contains independent graph and
half-column pressure oracles plus validation/state-preservation cases. Existing
operator/pressure tests exercise the scalar and f32 contracts.
Private kernel fixtures independently construct donor fluxes, exact translated
cell volumes and dense strain matrices. The public step contracts check bounded
Water/Air motion, three-axis hydrostatics and transactional rejection.

## CPU and CUDA multigrid pressure

Choose `PressureBackend::Multigrid` or `PressureBackend::CudaMultigrid` in
`new_with_pressure_backend`, `new_with_solid_mask`, `new_with_cut_cells` or
`MaterialProjectionWorkspace::new_with_backend`.
The existing constructors still use `PressureBackend::Cpu` and Jacobi PCG.
Both wake examples accept `multigrid` and `cuda-mg` in the pressure argument.

The [multigrid cycle](../pressure/multigrid.rs) sums face conductances and
integrated residuals over successively coarser Cartesian aggregates. Sweeps
surround the coarse corrections. On the CPU every level relaxes the cells of a
checkerboard, one color after the other. The CPU cycle works in single precision
and leaves out the extra links at cut voxels. It only proposes directions. The
solve around it keeps the whole operator and double precision. Each coarse level is
visited twice, so the iteration count barely grows with the grid. CUDA uses
damped Jacobi sweeps throughout. It visits the levels of a small grid once, because
there the many short kernels cost more than the iterations they save. Blocked
faces contribute zero, pressure outlets add their half-cell diagonal, and
periodic connections wrap across each level. The hierarchy is rebuilt from the
current prepared operator for each nontrivial solve. The finest operator, full
residual test and corrected face divergence test remain authoritative.

Set the limits of a solve with `PressureSettings::for_flow(speed, spacing)`.
They follow the rate at which the flow crosses a voxel. A fixed limit such as
1e-5 1/s can be far stricter than any flow needs. A `MovingCutTank` whose
bodies are at rest starts the solve at the end of a step from the last
pressure, scaled to fit best. It also keeps the flow of the last step for the
transport as long as that flow meets the divergence limit. Neither changes the
conditions a solution has to meet. Moving bodies start from zero, because the
last pressure saved only a few percent of the iterations in a
[pump](../../docs/implementation/voxel-pump.md). See the
[measurements](../../docs/implementation/voxel-solve-limits.md).

In a sealed Water/Air box, a fixed pressure origin deep in the water can
leave large offsets in air. Rounding then hides small pressure differences
where the correction divides by a low density. Multigrid instead pins
the first minimum-density fluid cell in X-fast order. Its index may change
after transport. Use `simulation.pressure_reference_cell()` or align the
pressure fields to one common fluid sample before comparing across steps or
backends. Open systems use prescribed pressure and have no reference cell.

## Stationary cut cells

Use `CutCellGeometry::from_closed_mesh` and
`VoxelMaterialSimulation::new_with_cut_cells` for a fixed solid.
The builder validates the indexed shell and accepts resolved concavities.
The convex constructor remains available. The solver charges the shared
geometry, source triangles and flux tree once. The thermal model adds three
cell arrays. Add the optional momentum predictor separately to
`minimum_payload_with_cut_cells`. For a translating mesh use
`minimum_payload_with_cut_cells_and_motion` and see
[translating solids](#translating-solids). Surface tension is unsupported
on cut meshes. [Desktop drafts](../bin/desktop/README.md#import-a-fixed-solid-with-cut-cells)
and [RVM17, RVM19 and RVM21 recordings](../../docs/api/recording.md#fixed-cut-cell-solids)
store the placed mesh for independent replay.

For a smooth start from rest, call `simulation.enable_inlet_ramp(seconds)?`
before the first step or wrapping the simulation. This applies the same
cubic fraction to all prescribed inlet speeds. Use `target_open_boundaries()`
for the configured speeds and `state().open_boundaries()` for the current
values. Transport samples the start of the interval and projection imposes
the speed at its end. Alternatively, choose
`simulation.enable_integrated_inlet_ramp(seconds)?` on the fresh simulation.
It uses the interval mean inlet speed for explicit transport on a
provisionally projected field. Allow one extra state per grid, given by
`VoxelMaterialSimulation::integrated_inlet_payload(grid)?` in bytes.
[Time integration checks](../../docs/implementation/voxel-integrated-inlet.md)
cover ramp completion, changing density, heat, retries and grid growth.
The [ramped plate check](../../docs/implementation/voxel-bracket-alignment.md#isolated-wall-layer)
isolates wall shear and dissipation from the 3D pressure response.
The [wall-normal strip tests](../../docs/implementation/voxel-wall-strip.md)
replace selected wall and mixed shear rows on the plate, partition
the original staggered masses and check pressure work and viscous
impulse. The [3D solver](../../docs/implementation/voxel-wall-strip-coupling.md)
extends those tests to both tangents on all six wall orientations.
Call `simulation.enable_wall_strips(32)?` before stepping a stationary
cut mesh with one viscous liquid or gas. This experimental method
requires a single grid without heat or miscible diffusion. It
supports ordinary retries. Adaptive doubling, recording and nested
grids cannot retain its sublayer histories. Check the actual
`CutWallUnits::strip_fraction` for each component. Where coverage is
partial the spacing diagnostic uses the coarsest contributing sample.

To trace a pressure force to the predictor stages on a fixed cut mesh,
call `simulation.enable_cut_pressure_response(axis, select, cancelled)?`
once with a patch selector. The [pressure response guide](../../docs/implementation/voxel-pressure-response.md)
explains the single-phase opening requirements, extra solve and storage,
and how to read `report.pressure_response`. It separates contributions
from direct wall traction, other viscous changes, transport and the
prescribed openings. Use `cut_pressure_impulse_weights(axis)` to test
arbitrary velocity increments against this pressure solve.

For the entire solid, `simulation.enable_applied_pressure_response(axis, cancelled)?`
uses the same probe slot and sets `CutPressureResponse::applied`. Its
target is the pressure reaction inferred from fluid momentum.
`state.cut_pressure_balance_for(p)?` independently compares cell, linear,
quadratic and applied force vectors for a given field on stationary
single-fluid cut geometry. It reports the area with quadratic coverage and
the contributions by wall-strip coverage. See the
[pressure and density study](../../docs/implementation/voxel-pressure-balance.md)
for equations and controls through 256³.
The [inlet and near-wall examples](../../docs/implementation/voxel-inlet-inertia.md)
compare all four pressure estimates with independent force intervals
on the open bracket. They isolate the pressure response to prescribed
accelerations.

For a stationary cut mesh with one fluid, `state.cut_pressure_work_for(p, u)?`
measures the work of the standard pressure update on a test velocity.
It separates constrained volume, pressure work through the ends and
the mismatch between flux and inertia. The
[pressure work comparison](../../docs/implementation/voxel-pressure-work.md)
uses `MaterialProjectionWorkspace::project_cut_mass_adjoint` with
`state.cut_mass_adjoint_work_for(p, u)?` for a second candidate.
The simulation retains its standard projection. For a separate
two-way refinement experiment, `enable_mass_adjoint_subface_pressure()`
selects a fine half-mass update for the three zero-mean modes in
each tile. Both alternatives can disturb hydrostatic equilibrium.
The [gravity study](../../docs/implementation/voxel-hydrostatic-pressure.md)
tests `project_cut_hydrostatic` on a predictor that already includes
gravity. Use `state.cut_hydrostatic_work_for(p, u, gravity_m_s2)?`
on the returned total pressure and velocity. On a two-way grid,
`enable_hydrostatic_subface_pressure()?` subtracts the transverse
head only from the subface variations. The interior projections
remain standard. Body force and potential flux can still differ.

For the [tangential transfer](../../docs/implementation/voxel-pressure-moments.md),
call `enable_moment_subface_pressure()?` after enabling two-way
pressure passes. This experimental mode returns fine flux moments to
exterior coarse faces. Compare the stored velocity work residual in
`RefinedStepReport::pressure_work_residual_j` with
`MomentTransfer::paired_residual_j` in the subface report. The latter
uses a different kinetic energy. The open momentum budget includes
`moment_transfer_ns` once in the pressure discretization term.

For [periodic verification](../../docs/implementation/voxel-viscous-decay.md),
use `initialize_periodic_velocity` on a fresh simulation and
`RefinedCutCells::new_periodic` to seed a fixed fine block.
Supply the normal velocity averaged over each staggered face in m/s.
The closures receive the axis and face centre in metres. The fields
must be solenoidal, and each group of four boundary faces must match
the parent flux. For a single slab with two-way pressure passes,
`enable_zero_mean_subface_pressure()?` removes the tangential impulse
of the returned moments on full periodic rows. Enable shared viscosity
and use `step_with_periodic_energy` for stage momentum and both
kinetic energies. The examples use unforced, constant-density flows
with centered transport, no solids and no free surface.

The [tangential transport comparison](../../docs/implementation/voxel-tangential-transport.md)
uses `step_with_periodic_stages` to inspect the trial velocities after
transport and viscosity. Retain only the last pair on success. Discard
all observations on cancellation or failure. On a periodic slab with
shared transport, `enable_skew_interface_advection()?` adds a
skew-symmetric exchange. The alternative
`enable_affine_interface_advection()?` can amplify disturbances.
After enabling shared viscosity, `enable_cubic_interface_shear()?`
uses four periodic samples at hanging shear edges. Choosing a new
two-way configuration resets these experimental settings.

The [three-cell exchange](../../docs/implementation/voxel-cycle-transport.md)
uses `enable_cycle_interface_advection()?` on a periodic slab. For a
fixed cut mesh use `RefinedCutCells::new_periodic_cut_slab` with the
parent, normal axis, padding and device limit. The two ends must lie
in full fluid. For the bracket comparison, select two-way coupling
with pressure passes, then zero-mean pressure, shared viscosity, cubic
shear and three-cell advection. Advance the forced case with `step`.
The solid-free stage and energy observers exclude this forced case.

For the [full-span pressure study](../../docs/implementation/voxel-pressure-span.md)
select `enable_full_span_subface_pressure()?` in place of zero-mean
pressure after selecting two-way coupling with positive pressure
passes. The option changes the normal variation at the two slab ends.
`RefinedStepReport::normal_pressure` gives the target and applied
impulses on the mean and its residual work. The additional work on
the variation appears in `subface_pressure.coarse_deviation_work_j`.
Reconfiguring coupling clears the option.

The [matched pressure option](../../docs/implementation/voxel-matched-pressure.md)
uses `enable_matched_subface_pressure()?` in place of full span. It
requires centered momentum. Each pressure pass exchanges impulse
between neighbouring exterior faces. Read `RefinedStepReport::matched_pressure`
for the net impulse, work and largest remaining exchange speed. See
the [direct calculation](../../docs/implementation/voxel-pressure-modes.md)
for the coefficient comparison. The separate [cut-wall models](../../docs/implementation/voxel-wet-mass.md)
remain numerical studies outside the time integrator.
For a sealed stationary part, the [weighted projection](../../docs/implementation/voxel-wet-projection.md)
uses `CutPressureWeights::new` and `MaterialProjectionWorkspace::project_cut_weighted`.
Pass physical aperture speeds and use `weights.pressure_force_n` for
the corresponding pressure reaction. The example checks the effect
of acceleration from rest separately from established motion.
The [transient bracket comparison](../../docs/implementation/voxel-cut-stokes.md)
also tests reversing flow and viscous momentum transfer.
`CutStokesSimulation` isolates viscosity and pressure.
`ForcedCutSimulation` accepts an additional acceleration in the
ordinary single-fluid cut integrator. Both take three arrays of
interval-mean face accelerations in m/s² for one exact step.
Both cut cases require a fixed part and a sealed domain.
`ForcedCutSimulation::new_channel` accepts a fresh single-fluid
channel with two periodic axes and two stationary no-slip walls.
The [turbulent channel example](../../docs/implementation/voxel-turbulent-channel.md)
uses `initialize_channel_velocity` to install a solenoidal face field.
Choose `step_channel` with a prescribed acceleration or configure zero
gravity and call `step_channel_at_bulk_speed` with a periodic axis and
target speed. The latter returns the driving impulse and work.
On a fresh channel `enable_channel_modes` replaces CPU pressure with a
direct separable solve. `enable_channel_wale` adds a local eddy viscosity.
Read its accepted-step mean and maximum with `channel_eddy_viscosity`.
For [k–ω SST](../../docs/implementation/voxel-sst-channel.md), start a
fresh channel with positive molecular viscosity and call
`enable_channel_sst(&k, &omega)`. Pass one value per cell in X-fastest
order, with k ≥ 0 in m²/s² and ω > 0 in s⁻¹. Choose either SST or WALE.
Read the accepted fields with `channel_sst()` and the last accepted
scalar budgets with `channel_sst_report()`. SST scalar transport runs
on the CPU even with CUDA multigrid and GPU stress calculations.
These methods apply only to the uncut channel outside the recording and
desktop paths. They leave the ordinary CAD solver settings unchanged.

For a [graded channel profile](../../docs/implementation/voxel-sst-layers.md)
construct `sst_column::SstColumn` with the full set of wall-normal
face positions, layer averages, fluid, production rule and memory
budget. Call `equilibrate` or `advance` with `ChannelForcing`.
Use `OpenSstSimulation::new_with_channel_inlet` to transfer this
profile into a uniform 3D duct. The inlet preserves integrated
volume, k and ω fluxes. Before stepping, `enable_developed_end_shear()`
continues the transverse stresses through both artificial sections
when the flow is developed. Reservoirs have zero applied tangential
traction by default. The periodic 3D channel also accepts either
production rule via `enable_channel_sst_with_production`.

To retain the [graded Y grid throughout a 3D solve](../../docs/implementation/voxel-layered.md)
use `layered::LayeredSstSimulation::new(duct, profile, memory_limit)`.
Pass a full set of Y faces, the inlet velocities, k and ω. Call
`advance(dt, divergence_limit, cancelled)` for each interval. The
experimental CPU path uses a duct with a prescribed
X inlet, pressure outlet, stationary lower wall, upper wall or slip
lid and periodic Z. To let fluid cross the top, use
[`new_with_pressure_top`](../../docs/implementation/voxel-pressure-top.md)
with a `TopOpening` and zero gauge pressure at both pressure openings.
Use `initialize_velocity` before advancing to supply a solenoidal
initial field. See the [channel example](../../examples/voxel_sst_layers/layered.rs),
[developing plate](../../examples/voxel_layered_plate.rs) and
[graded SST comparison](../../docs/implementation/voxel-graded-sst.md).

Use `sst_point([i, j, k])` on a fluid cell to inspect the local
closure inputs. For the [quadratic stress study](../../docs/implementation/voxel-quadratic-stress.md),
call `sst::reynolds_stress` with `ReynoldsLaw::Linear` or
`ReynoldsLaw::Qcr2000`. Call `quadratic_balance(cancelled)` on the
layered solver to check the corresponding forces and power without
advancing the flow. These diagnostic calls leave the stress used in
`advance` unchanged. To [advance with quadratic stress](../../docs/implementation/voxel-coupled-stress.md)
call `enable_quadratic_stress()?` before the first accepted step.
Linear SST remains the default.

To compare [limited momentum transport](../../docs/implementation/voxel-graded-transport.md)
with donor transport, call `enable_limited_momentum()?` before the first
accepted step on the layered solver. It uses two extra component
arrays under the same memory limit. Read `momentum_transport()` to
check the selection. The pressure and turbulence models are unchanged.

Use [`set_scalar_transport(ScalarTransport::LimitedX)`](../../docs/implementation/voxel-graded-scalars.md)
before the first accepted step to limit X transport of k and ω
independently. Read the selection with `scalar_transport()`. The
default uses donor transport on all three axes.

Use [`inlet_flux(reference_speed_m_s)`](../../docs/implementation/voxel-inlet-gaps.md#check-what-the-solver-receives)
on a layered solver to check the wet inlet area, mass and volume rates,
axial momentum, transport of k and ω and the two integral thicknesses.
The calculation uses the prescribed X− traces even after advancing.
The thicknesses include the full wet section and can be signed.

For one step with different incoming transverse velocities, call
[`advance_with_tangents(dt, divergence_limit, InletTangents { v, w }, cancelled)`](../../docs/implementation/voxel-layered.md).
Both stages borrow the same traces for incoming advection. The next
`advance` returns to the original profile. The [shear-layer study](../../docs/implementation/voxel-shear-growth.md)
compares fixed and time-varying crossflow at the same inlet discharge.

Call [`enable_xy_shear`](../../docs/implementation/voxel-graded-shear.md)
before advancing to select interior X faces. `xy_shear([i, j, k])`
then reports applied molecular and turbulent shear and the flux of X
momentum in Y across wet interior panels of the last accepted step.
Use [`enable_x_balance`](../../docs/implementation/voxel-graded-balance.md)
before stepping to select full-span regions above the floor.
`x_balance(region)` then reports the X momentum change, applied
impulses and upward volume for the last accepted interval. For
flow invariant in Z, the graded solver accepts `nz = 1` with `dz`
equal to the full span. It retains all three velocity components.

For a [graded backward-facing step](../../docs/implementation/voxel-layered-step.md)
use `LayeredSstSimulation::new_with_backward_step(duct, profile, ledge, memory_limit)`.
Set `developed = false` and specify `Ledge { lip, height }` in cell indices.
The solid occupies the full span below the upstream floor. Use a closed
upper wall or slip lid. Provide zero inlet velocity on the blocked
section, and initial k and ω at every height for the downstream fluid.
Read `report.step_load` for the two shear forces, the pressure reaction
and the separate extrapolated pressure estimate. Only the reaction
enters the momentum balance.

For [open SST flow](../../docs/implementation/voxel-sst-plate.md)
use `OpenSstSimulation::new(sim, &k, &omega, boundaries, production)`
on a fresh single-fluid grid with a pressure opening and at least
one stationary no-slip wall. Full-cell boxes and masks are supported.
Cut cells, moving geometry and grid interfaces are excluded. Put one `SstInflow` in `SstBoundaries` for
each opening, including pressure faces where backflow is possible.
For [spatially varying turbulence](../../docs/implementation/voxel-sst-developing.md),
call `set_inflow_profile(axis, high, sample)` once per selected plane
before stepping. The callback receives normal face indices and returns
an `SstInflow` for each wet panel. Only incoming advection uses those values.
The interior k and ω fields and velocity data stay independent.

`SstProduction::StrainWork` uses the actual staggered stress rows.
`SstProduction::CellGradient` is a control that can severely overproduce
k near coarse walls. Inspect the accepted `fields()`, `report()` and
`eddy_viscosity()` after stepping. The optional `enable_pressure_modes()`
selects a direct CPU pressure solve for an empty box before the first step.

The [backward-facing step](../../docs/implementation/voxel-backward-step.md)
uses `OpenSstSimulation::new_with_backward_step(grid, config, step, &k, &omega)`.
Define `BackwardStep.lip` and `height` in cells from the low X and Y
planes. The solid fills the periodic Z span. Dry entries in the initial
fields are ignored. Query `wall_distance_m([i, j, k])` at a wet cell.
Use `step_with_wall_loads` for the signed molecular shear, pressure and
scalar fluxes on every wet no-slip panel. Its normal points into the
fluid. The two exposed faces alone form an open surface, so the reported
step load depends on the pressure datum.

For a [developing inlet](../../docs/implementation/voxel-plate-entrance.md),
`initialize_profiled_inlet` replaces one uniform speed and supplies
incoming transverse momentum. It requires a compatible initial velocity
and no inlet ramp. Read `state().profiled_inlet()` to identify the plane.
Use `step_with_open_momentum` on the wrapper to check the discrete
balance with the local SST viscosity, including the constrained
reaction at an inlet touching a wall.

On x86-64 Linux with `cuda`, the experimental
[ResidentChannel](../../docs/implementation/voxel-channel-transport.md)
keeps the full step on device for a uniform grid with periodic X and Z,
stationary no-slip Y walls and one fluid at 1 kg/m³. Pass three
X-fastest arrays of lower face velocities in X, Y, Z order, packed
into a slice of length 3N. Both impermeable walls use the zero at
j = 0. The device limit includes the FFT workspace and excludes the
CUDA context. Choose `ChannelForcing::Acceleration` or
`ChannelForcing::BulkSpeed` in X. Use the returned step duration,
which can be shorter than requested. Read accepted statistics with
`planes()` and download fields explicitly with `read()`. The direct
pressure solve depends on the empty rectangular channel.
The [box filter](../../docs/implementation/voxel-channel-resolution.md)
measures velocity products after averaging over a rectangular group of
cells. The turbulent channel example takes output counts with
`--filter=64x32x36`. The `filtered_moments` API takes cells per box.

When prescribing spatially varying forces, give periodic copies
identical acceleration in the face arrays. The solver applies
their impulse once. For a channel or sealed cut case, call
`enable_quadratic_outer_walls()` before stepping to try the
[two-sample slope](../../docs/implementation/voxel-outer-wall.md).
It requires cubic cells and two full layers at every no-slip outer
wall. It leaves the embedded stress formula unchanged and triples the bound
used for explicit viscosity. The CUDA option accelerates bulk strain.
The host still assembles wall terms and checks the joint work.
For cut geometry, `ForcedCutSimulation::step_with_wall_shear` also
returns the tangential stress on the solid in Pa for every wall
patch, in geometry order. These values enter the viscous update
after transport. Use `cut_wall_units()` on the accepted state for
an endpoint comparison.

The [edge experiment](../../docs/implementation/voxel-wall-regions.md)
uses `simulation.enable_edge_wall_strips(32)?` to relax the extra
lateral margin. With either strip method and pressure response enabled,
call `simulation.enable_wall_strip_audit()?` on an axis-aligned mesh.
After a successful step `simulation.wall_strip_audit()` partitions
the two tangential areas per patch, shear force and direct pressure
response by source-wall normal and reason for exclusion.
At reentrant corners `report.viscosity.constrained_solid_shear_n`
identifies the portion of the solid shear acting on a fixed velocity
sample. The momentum audit includes its signed impulse on the fluid.

For a [gradual transition](../../docs/implementation/voxel-wall-transition.md)
to larger layers, use `enable_tapered_edge_wall_strips_to_depth(split, depth_m)`
on a fresh simulation. The nominal fine spacing and the first sample
match `enable_edge_wall_strips_to_depth` at that depth. Beyond it,
layer widths increase geometrically inside the remaining portions
of the first three parents. This option uses the edge footprint
and excludes selection or grading by footprint. Check
`state.uses_tapered_wall_strips()` and `simulation.wall_strip_profile_scalars()`.

For an [experiment with selected wall columns](../../docs/implementation/voxel-wall-footprint.md),
use `enable_selected_edge_wall_strips_to_depth(split, depth_m, retain)`.
The callback receives a `WallStripFootprint` for each intact column
after overlap rejection. `wall_strip_excluded()` counts deliberate
omissions separately from conflicts. For a pressure response on an
axis-aligned wall mesh, `enable_wall_source_audit()` includes the region
audit and adds `wall_source_audit()` in cut-wall order. Sum
`fallback_n + primary_n + transverse_n` over patches. The direct
`wall_n` term is already in `primary_n`. The independent
`CutPressureResponse::strip_transverse_n` measures the accumulated
normal velocity change grouped by wall normal.

For [two resolutions at a common depth](../../docs/implementation/voxel-graded-wall.md),
call `enable_graded_edge_wall_strips_to_depth(split, reduced, depth_m, refine)`.
A false result from the predicate uses fewer layers and preserves
the whole coupled column. Inspect `wall_strip_reduced_columns()`
and `wall_strip_profile_scalars()` for the reduced count and storage
in one profile. The state reports the configured upper subdivision count.
To vary the [first wet cell](../../docs/implementation/voxel-first-wet.md)
independently, use
`enable_graded_edge_wall_strips_to_depth_with_minimum(split, reduced, depth_m, minimum, refine)`.
Choose `1..=reduced`. The minimum applies to the refined part of a
partially wet first parent in either grade. It leaves full cells,
the physical depth and any unsplit remainder unchanged.
`state().wall_strip_minimum_first_layers()` returns the requested
minimum, one for other strip setups, and `None` with strips disabled.

For [fixed physical depth](../../docs/implementation/voxel-wall-depth.md)
call `simulation.enable_edge_wall_strips_to_depth(32, 0.0078125)?`
or `simulation.enable_wall_strips_to_depth(32, 0.0078125)?` in place of
the corresponding setup call. Depth is in metres. The selected columns
remain the same. Setup rejects a request beyond any column's reach
with `InvalidWallStripDepth { max_m }`. Check the requested value via
`simulation.state().wall_strip_depth_m()`. This returns `None` for the
three-parent rule and when refinement is disabled.

For the [acceleration predictor](../../docs/implementation/voxel-wall-forcing.md)
call `simulation.enable_wall_strip_forcing()?` once after enabling wall
strips and before stepping. Incremental momentum is unsupported. The
predictor uses the last pressure or the integrated inlet ramp. It
retains the viscous impulse and leaves the application of gravity and
pressure to the bulk update. The signed `strip_source_work_j` and
`strip_reset_work_j` in `ViscosityReport` are already included in
`prescribed_work_j`. Both are zero with the predictor disabled.

For a fixed pure fluid on one grid with openings, use
`simulation.step_with_open_momentum(dt, cancelled)?` to obtain the usual
step report and a separate `OpenMomentum` audit. Compare `residual_ns`
using reconstructed loads with `closure_ns` using the applied discrete
operators. To include the pressure and interval shear on each cut wall,
call `simulation.step_with_open_wall_loads(dt, cancelled)?` instead.
The third return value follows geometry order and costs 40 bytes per
patch. The [face study](../../docs/implementation/voxel-bracket-faces.md)
explains how to recover the force.

For an explicit cut wall without implicit wall strips, use
`simulation.step_with_open_wall_work(dt, cancelled)?`. The third
return value, `CutWallWork`, has the same loads and one additional
`shear_dissipation_w` value per patch, for 48 bytes per patch in total.
Multiply each power by the accepted step duration to integrate the
local shear loss in joules. Bulk strains and exterior walls are excluded.
Retries replace the trial samples. Both output vectors count toward
the memory budget during the step.
The [3D bracket comparison](../../docs/implementation/voxel-bracket-fitted.md)
uses `voxel_wall_refinement --patch-work-csv` to measure these losses
and compare force by face and edge with a fitted numerical solution.

For an uncut channel bounded by two
opposing pressure sections,
`enable_developed_pressure_ends()?` models a profile independent of the
axial coordinate. Call it before stepping. The [inlet and channel tests](../../docs/implementation/voxel-inlet-startup.md)
describe applicability and recording limits.

For a pure fluid around a stationary cut mesh, wrap a fresh simulation
with `RefinedCutCells::new(parent, padding, device_limit_bytes)`. Start
from rest or the constructor's projected inlet flow. The
[open bracket](../../docs/implementation/voxel-wall-refinement.md#open-bracket)
uses a velocity inlet and a pressure outlet with matching reservoir
composition. Use `composite_open_exchange` for the physical boundary
volume and convected momentum. It counts each boundary area once.
For an impulse audit, call `refined.step_with_open_momentum(dt, cancelled)?`.
It returns the usual report and a separate `RefinedOpenMomentum`.
Use `balance.residual_ns` to compare reconstructed loads with fluid
momentum and `balance.closure_ns` to check the discrete operators.
Both already account for `transfer_ns` during expansion. The
[composite audit](../../docs/implementation/voxel-composite-momentum.md)
also separates physical endpoints, intergrid fluxes and pressure feedback.
It supports globally stepped open flows on one stationary nested block.
The [near-wall grid](../../docs/implementation/voxel-wall-refinement.md)
can grow when the two velocity fields disagree near its boundary.
Both grids accept the same step. Use the fine report for wall loads.
Call `enable_two_way()` to use fine face rates and previous pressure in
the outer projection. One-way operation remains the default.
On a forced partial block the two-way method makes two provisional
[pressure exchanges](../../docs/implementation/voxel-wall-refinement.md#first-step-pressure-exchange)
before the first accepted step. `enable_two_way_with_startup(passes)`
sets the number of extra projection pairs. Use zero for a lagged
startup. After a step size or block change and after each interval
with inlet acceleration the default also makes two provisional
exchanges. `enable_two_way_with_passes(startup, refresh)`
controls the counts separately. The report records `startup_passes` and
`refresh_passes` for the accepted attempt. Both are zero for one-way
operation and when the child covers the entire domain.
`feedback_max_m_s` measures the largest change in a parent predictor
speed across all passes on the accepted attempt. It is absent for
one-way runs and whole-domain fine solves.
Two-way growth checks individual subfaces as well as mean speed.
It keeps the accepted pressure history in the overlap and extends it
into the new fluid cells. Check `transfer_momentum_change_ns` after
growth. A component can retain an imbalance when both transverse
directions span the domain and the new cells contain no complete
periodic line along that component. The [transfer guide](../../docs/implementation/voxel-wall-refinement.md#force-balance-during-expansion)
explains how to inspect each expansion. The [inlet transfer test](../../docs/implementation/voxel-growth-momentum.md)
measures the contribution from the first moments of boundary fluxes.
The [coupling study](../../docs/implementation/voxel-wall-refinement.md#two-way-bracket-study)
covers the fixed and growing bracket, including a composite momentum
audit. On partial grids two-way transport now uses a common advective
momentum flux at each stage. Viscous stresses use separate grids by
default. See [interface momentum](../../docs/implementation/voxel-interface-momentum.md)
for the common normal mass, tangential transfers and comparison mode.
Use `enable_two_way_with_pressure_passes(startup, refresh, pressure)`
to also iterate the shared normal pressure force. The last count defaults
to zero. Check `pressure_residual_max_m_s`, `pressure_residual_rms_m_s`,
`pressure_impulse_residual_ns` and `pressure_work_residual_j` on each
accepted step. A small mean force residual can coexist with a work error.

For a partial block with shared advection, call `enable_viscous_coupling()`
after setting up two-way feedback to exchange stresses. Inspect
`interface_viscosity` for the composite dissipation, impulse, prescribed
work and kinetic energy balance. Use the fine report for solid loads.
For a velocity inlet, `initialize_coupled_inlet` can also recompute
both initial velocity fields at generation zero. The
[stress and inlet study](../../docs/implementation/voxel-interface-viscosity.md)
shows how these options interact and where accuracy deteriorated.
The [inclined and concave wall checks](../../docs/implementation/voxel-wall-oblique.md)
measure wall force and dissipation in prescribed fields. The
[plate test](../../docs/implementation/voxel-wall-transient.md) also
integrates the shear applied during a viscous transient.

Before the first step on a stationary cut grid you can call
`simulation.enable_planar_wall_traction()?`. This experimental method
uses the same strain for loads, momentum and dissipation. See the
[planar traction measurements](../../docs/implementation/voxel-planar-traction.md)
for the stability cost and unresolved sensitivity of the bracket.
`CutWallUnits::stencil` identifies the local choice outside strips. The array
indices and `sample_distance_m` locate the fully wet anchor, while
`normal_distance_m` gives the effective distance used in y+.

For [wet aperture averages](../../docs/implementation/voxel-averaged-traction.md),
call `simulation.enable_averaged_wall_traction()?` before stepping.
This alternative planar rule changes the applied stress, dissipation,
wall distance used in y+ and explicit stability bound. Check
`state.uses_averaged_wall_traction()` for the selected rule and
`CutWallUnits::stencil` for fallback on each patch. It supports the
same eligible planar patches. It cannot be combined with wall strips
or recorded. Both experimental planar rules remain off by default.

To iterate all four normal speeds, enable shared advection with
positive pressure passes and call `enable_subface_pressure()`. With
shared viscosity, `enable_subface_viscosity()` can also damp their
differences during diffusion. For a velocity inlet with positive
startup passes, `initialize_balanced_inlet` constrains the first
moments from initialization onward. Read `subface_pressure` on a
partial step for the raw RMS and work. With a balanced inlet, compare
`free_rms_m_s` to distinguish constraint reaction from iteration error.
The [subface study](../../docs/implementation/voxel-subface-pressure.md)
gives the call order, timestep implications and matched load histories.

The [cubic shear estimate](../../docs/implementation/voxel-wall-alignment.md)
is available through `state.cut_wall_cubic_estimates()`. It leaves the
applied loads and the wall spacing calculation unchanged.

[Wall spacing and distance](../../docs/implementation/voxel-wall-units.md)
serve two different measurements. Use `VoxelMaterialState::wall_distances`
or `RefinedCutCells::fine_wall_distances` for cell-centre distances to
the nearest no-slip surface. For wall samples use `cut_wall_units()`
on the accepted state, or `cut_wall_shear.y_plus` on a viscous update
for its area-weighted summary. Check defined area when viscosity
vanishes on part of a surface.

For isothermal donor-cell transport without relative diffusion, use
`minimum_payload_with_subcycled_cut_cells` and
`new_with_subcycled_cut_cells` to subdivide only the small-cell updates.
The interval report gives phase and momentum substep counts and the
largest Courant numbers per update. The CUDA build can use
`enable_cuda_viscosity` on either cut-cell constructor or
`enable_cuda_bulk` on subcycled donor or ordinary centered cut cells. Both methods check a combined
device-array limit for pressure and a shared cut-cell workspace. Estimate
this limit using `backend.device_array_bytes(&grid)` plus
`VoxelMaterialSimulation::cuda_viscosity_device_bytes(&grid)`.

Bulk acceleration includes donor phase and mass fluxes, scalar update,
interior momentum and viscous strain. With CUDA multigrid it also assembles
the pressure system and corrects face speeds on the device. Independent
host checks still gate acceptance. Donor transport retains finite binary64
subnormal fractions. The phase error budget accounts for gradual underflow
in the fraction update. Mass and pressure checks retain their own gates.

For isothermal runs, wrap the simulation in `AdaptiveCutCells::new` with
absolute SI `TemporalTolerance` values. Reserve
`AdaptiveCutCells::additional_payload` before construction. Only the two
accepted half steps advance state. An extrapolated load is diagnostic.
This controller is available through the API and example. Desktop runs
use the ordinary one-interval step and recording contract.

The [cut-cell guide](../../docs/implementation/voxel-cut-cells.md) describes
the conservative fluxes, load quadrature, stability and supported inputs.

## Periodic face pairs

`VoxelMaterialSimulation::new_with_periodic_axes` accepts a Boolean for each
of X, Y and Z. A selected axis wraps opposite faces. Unselected axes have
stationary free-slip walls. For example, `[true, false, false]` gives a
recirculating X channel. Gravity along a periodic axis can accelerate the
mean flow. A closed box can instead support a hydrostatic pressure gradient.

Each seam uses one normal velocity and the full dual mass from the two
adjacent half cells. The high-face slot in stored MAC fields copies its low
partner for existing sampling and inspection. Phase transport, dual momentum,
viscous stress and projection all use the same topology. The two phases
retain their volume and mass. In sealed systems Jacobi fixes cell zero.
Multigrid fixes the first fluid cell with the lowest mixture density.
The direct divergence test covers every cell.
[Rheon periodic discretization](../../docs/research-book/chapters/40-fluid-portals-and-open-boundaries.md#406-discrete-mac-pressure-flux-compatibility-and-gauges)

The verification cases compare pressure against a manufactured three-axis
gradient, shear decay against the discrete periodic Laplacian, and advected
Water/Air fractions against the donor update in both directions along each
axis. They exercise mixed boxes and fully periodic projection, check both
phase masses, and check cancellation after the candidate has been computed.
The 5×6×7 mixed-channel test uses 13 intervals of 0.015 s for each axis and
gravity direction. The maximum liquid-fraction error against the discrete
reference was `1.14e-15`, the maximum axial speed error was `1.67e-16 m/s`,
and the maximum relative phase-mass drift was `3.49e-16`. The 4×5×4
manufactured projection test had a maximum pressure error of `1.10e-10 Pa`
and speed error of `1.26e-11 m/s`.

Six alternating release runs against `f68c1327` on one Intel Core Ultra
9 275HX performance core matched sealed-field and diagnostic fingerprints,
accepted time, managed bytes, and solver counts. The median paired step
times were 4% higher for 16³ motion, 2% higher for 16³ hydrostatics,
and 7% higher for 32³ rest.

These measurements apply to the CPU fixtures listed above.

## Surface tension

`VoxelMaterialSimulation::new_with_surface_tension` accepts a constant
coefficient in N/m for the liquid–gas pair. Zero selects evolution without a
capillary force. Positive values add a force on each active face proportional
to the raw fraction difference and local curvature. The projection uses the
same face spacing and density, so constant curvature balances a corresponding
pressure jump. Each periodic seam uses one computed force.
[François et al., balanced-force discretization](https://doi.org/10.1016/j.jcp.2005.08.004)

Curvature uses seven-cell height columns on a 3×3 cross section where the
columns have a single, fully bracketed interface. Elsewhere it uses the
divergence of normals computed from a binomial-filtered fraction field.
The filter serves curvature only. Phase transport and its mass budgets use
the original fractions. The height stencil can wrap at periodic faces.
At walls without a prescribed contact angle the fallback repeats the nearest
cell for a zero-normal fraction gradient.
[Popinet, height functions and capillary stability](https://doi.org/10.1016/j.jcp.2009.04.042)

The explicit capillary step is capped at
`0.5 * sqrt(mean_density * min_spacing^3 / (pi * surface_tension))`, where
`mean_density` is the arithmetic mean of the two reference phase densities.
This is an engineering timestep limit. Enabled curvature work uses five
cell-sized binary64 arrays and one cell-sized optional-curvature array.
`minimum_payload` includes them, and construction checks actual capacities.

Run `cargo test --locked --no-default-features --test voxel_capillarity_contract -- --nocapture`.
The sphere fixture uses radius 0.22 m, Water/Air and `0.072 N/m` in a 1 m
periodic cube. The Young–Laplace pressure jump is `0.654545 Pa`. The table
compares mean liquid-core and exterior-gas pressures after the first
`0.001 s` step. The maximum face speed reports the residual motion of the
nominally stationary drop.

| Cells per axis | Pressure jump (Pa) | Relative error | Max face speed (m/s) |
| ---: | ---: | ---: | ---: |
| 16 | 0.672801 | 2.789% | 2.66e-6 |
| 24 | 0.651715 | 0.432% | 2.18e-6 |
| 32 | 0.654877 | 0.051% | 1.07e-6 |

A capillary wave in two 0.5 m inviscid layers with densities 1.2 and
0.8 kg/m³, a 1 m wavelength, 0.008 m initial amplitude and `1 N/m`
surface tension returned through equilibrium at 0.146890 s on a 24×24×4
grid. The finite-depth linear reference is 0.141311 s, a 3.95% difference.
The tests also check flat-interface rest, the timestep limit, phase-mass
balance after motion begins, and cancellation during curvature estimation.
Long-time droplet accuracy and experimental validation remain pending.
[Finite-depth interfacial wave relation, equation 13](https://arxiv.org/html/2312.13019)

## Wall wetting

`VoxelMaterialSimulation::new_with_wetting` takes `WallContactAngles`, indexed
by `[X/Y/Z][low/high]`. Each value is optional and gives the static angle in
degrees through the liquid for that wall and the configured fluid pair. A
configured angle requires positive interfacial tension and a solid face.
The angle must lie strictly between 0° and 180° and have a finite cotangent.

At a prescribed wall, the curvature stencil builds the height columns along
the dominant direction parallel to the wall. It sets the ghost height by
matching the wall-normal slope to the contact angle and the reconstructed
slope along the wall. Where those columns cannot be bracketed, the filtered
normal divergence uses the prescribed wall-normal component for cells with
a tangential interface gradient. This applies capillary force through the same
face stencil as the bulk curvature. Phase transport uses the real cells and the
wall's zero normal velocity. [Afkhami and Bussmann, contact-angle height functions](https://doi.org/10.1002/fld.1974)

A zero-gravity sessile-drop check uses the same Water/Air properties, radius
and capillary coefficient as the periodic sphere. X and Z wrap, and the lower
Y wall has the matching static angle. Initial fractions come from independent
cut-cell quadrature of the spherical cap. The pressure difference is measured
after the first `0.001 s` step against the spherical-cap Young–Laplace jump of
`0.654545 Pa`.

| Angle | Cells per axis | Pressure jump (Pa) | Relative error | Max face speed (m/s) |
| ---: | ---: | ---: | ---: | ---: |
| 60° | 24 | 0.719462 | 9.918% | 1.91e-5 |
| 60° | 32 | 0.708768 | 8.284% | 2.99e-5 |
| 90° | 24 | 0.651648 | 0.443% | 2.18e-6 |
| 90° | 32 | 0.654863 | 0.048% | 1.07e-6 |
| 120° | 24 | 0.653913 | 0.097% | 6.95e-6 |
| 120° | 32 | 0.653394 | 0.176% | 1.11e-5 |

Separate checks exercise all six wall orientations. An oblique planar height
fixture has zero wall curvature to roundoff at its matching angle. In the
time-dependent check on a 16³ grid, a 90° hemisphere starts spreading at a
prescribed 60° and retracting at 120°, with relative phase-mass drift below
`1e-12` between the first two accepted steps. The first wall layer gains
`3.679e-8 m³` of liquid at 60° and loses `4.496e-8 m³` at 120° by `0.02 s`
with a `0.01 s` step. At 60°, halving the timestep three times yields
successive volume differences of `1.850e-8`, `9.295e-9` and `4.659e-9 m³`.
The ratios of 1.99 and 2.00 agree with first-order time convergence for
that observable on the fixed grid. Long-time equilibration, spatial
convergence of the wetting dynamics, corner contact, moving objects,
contact-angle hysteresis and experimental validation remain open.

## Heat transfer

`VoxelMaterialSimulation::new_with_physics` accepts optional `ThermalInput`
with initial cell temperatures in kelvin, phase-specific heat capacities in
J/(kg·K), thermal conductivities in W/(m·K), and optional fixed temperatures
on solid faces. Unspecified solid faces are insulated. The numerical input
accepts arbitrary cell temperatures, including cells with mixed fractions.
Temperature is shared by the phases within a cell. This model holds density
and viscosity fixed. Thermal expansion, phase change, viscous heating, and
pressure work require additional models.

The thermal update uses the candidate timestep's signed total and liquid volume
rates to move heat capacity with the same donor as phase transport. It transfers
donor sensible energy across each face once, including each periodic seam.
Cell volumetric heat capacity is the fraction-weighted sum of the phase values
`ρ cp`. [Malan et al., consistent VOF thermal advection](https://arxiv.org/abs/2001.03477)

After advection, Fourier conduction uses the harmonic mean of adjacent cells'
conductivities. Each cell's conductivity is the fraction-weighted mean of its
phases. A fixed-temperature wall uses a half-cell distance and charges the
heat to that face. The report gives sensible energy in joules, signed heat
added by each wall that interval, and an energy residual checked against an
arithmetic budget. Candidates can be discarded on cancellation or retry.
[Patankar, composite-slab heat flux and interface conductivities](https://mpm.svf.stuba.sk/~xtunega/PNHTAFF.pdf#page=51)

The explicit conduction limit is `0.95 / (4 * α_max * sum(1/h²))`, where
`α_max` is the larger phase diffusivity `k/(ρ cp)` and `h` is grid spacing per
axis. This bounds the conductance rate since a harmonic face conductivity is
at most twice either neighbor's conductivity. Model storage adds three
cell-sized binary64 arrays, including accepted and candidate temperatures.

Run `cargo test --locked --no-default-features --test voxel_thermal_contract -- --nocapture`.
In a one-metre periodic Fourier mode with an initial amplitude of 20 K and
thermal diffusivity `0.5 m²/s`, the relative amplitude errors at `0.025 s` were
1.558%, 0.257%, and 0.050% at 8, 16, and 32 cells per wavelength, respectively.
The fixture reduces grid spacing and timestep together. At 8 cells per
wavelength, temperature errors of 0.1640, 0.08067, and 0.04001 K across three
timestep sizes agree with first-order convergence to the semidiscrete solution.

The grid-aligned composite slab has a 40 K temperature difference across two
half-metre layers with conductivities of 4 and 1 W/(m·K) and a 1 m² cross
section. The calculated wall rates are +64 W and −64 W to within `1e-10 W`,
with unchanged cell temperatures to within `1e-10 K`. A separate advection
check moves two phases and their heat capacities through a periodic face,
producing `311.578947368421 K` at the receiving cell as predicted by the
donor balance. Curved-interface conductivity, natural convection, and
experimental thermal validation remain open.

## Fixed solid box

Set `VoxelMaterialPhysics::solid_box` to a `SolidBox` to displace both phases
inside one stationary rectangular object. The box is bounded by grid planes
and must leave at least one full fluid cell of clearance to every outer face.
The model admits the existing closed axis-aligned box mesh with eight shared
corners and twelve outward triangles when its face planes align to grid
precision. Its position can also be authored directly as six grid plane indices.
Grid spacing may differ by axis. Free-slip outer walls and matched periodic
pairs may be combined around the object.

Solid cells contribute zero fluid volume. The phase donor and pressure
projection share zero normal velocity on the solid boundary. The flux
correction tree routes around the box, and the pressure solver uses only
fluid connections. Tangential no-slip wall shear uses the adjacent two MAC
samples per panel, each with half the panel area and half a cell distance to
the wall. The tensor strain stencil uses fully fluid edges near the box. Heat
conduction treats the box as insulated. Capillary stencils exclude its dry
cells from interface sampling.

Each accepted interval reports pressure force and viscous shear reaction in
newtons and their torques about the geometric center in newton metres. The
pressure integration uses panel centers with one-sided linear extrapolation
from two fluid pressure points where available and the adjacent pressure when
a closed outer wall leaves only one point. The reported shear uses the same
explicit wall stress applied to the fluid. The wetting controls apply to
domain walls. Contact angles on this immersed solid remain open.

The 8³ stratified hydrostatic fixture predicted a lift of `2.069296875 N`
to within `1e-9 N` of the displaced liquid and gas weight. A linear shear
fixture produced `0.08 N` of tangential load and `0.02 N·m` of torque to
roundoff. For a manufactured bilinear pressure field, the torque error fell
from `6.104e-5 N·m` to `1.526e-5 N·m` when grid spacing halved. [Surface-integral formulation of Archimedes' principle](https://wasd.urz.uni-magdeburg.de/mertens/teaching/seminar/themen/archimedes_surface_integrals.pdf#page=5)

A driven 8³ two-phase case combines heat transfer and surface tension with
periodic X and Z and solid Y boundaries. At `0.2 s` its box carried
`0.21629 N` of pressure drag and `0.05188 N` of viscous drag along X.
The absolute phase-mass drift stayed below `1e-12 kg` and sensible energy
drift below `1e-10 J` in this fixture. This transient verifies model
composition and conservation. Wake and drag accuracy against physical
experiments remain to be established.

## Open faces

`VoxelMaterialPhysics::open_boundaries` configures six independent exterior
faces in `[X/Y/Z][low/high]` order. Each face may prescribe a positive inward
normal speed or a fixed pressure. Open faces may coexist with ordinary solid
walls and matched periodic pairs on other axes. An open domain needs at least
one pressure face. Each open face supplies a liquid fraction and temperature
for material entering the domain. A pressure face can pass flow in either
direction, using that reservoir state on backflow. [Pressure boundary conditions and backflow](https://doc.comsol.com/6.4/doc/com.comsol.help.fce/fce_ug_fluidflow.09.155.html)

The projection uses a half-cell pressure distance and half-cell normal
momentum volume at a prescribed pressure face. A velocity inlet holds its
normal face speed fixed through projection. The constructor projects the
prescribed inlet speeds with homogeneous pressure corrections to establish
a divergence-compatible initial velocity. A scene with pressure faces only
starts at rest. The flow uses one-sided tangential velocity extrapolation at
pressure faces. Incoming tangential donor speeds at velocity inlets
default to zero. The open SST wrapper can prescribe them on one plane.
Open boundaries exchange sensible heat by advection. Outer wall conduction
and contact-angle settings apply to solid faces.

Donor and geometric transport balance each phase's volume against inward and outward
face fluxes. The volume-flux correction includes one pressure face so it can
preserve prescribed inlet speeds while correcting the residual divergence.
The reported transfers use the corrected fluxes. They include both phase
volumes, advective momentum, and sensible energy when enabled. Pressure
traction and viscous work are separate from the advective momentum ledger.

In an 8³ plug-flow case with an inlet speed of `0.25 m/s` and a `7 Pa` pressure
outlet, the maximum errors against an independent donor update over 12 intervals
were `1.08e-12` in liquid fraction and `1.33e-10 K` in temperature across all
axes and both directions. A separate `2 Pa` pressure-difference test checked
the linear pressure field, initial acceleration, and backflow reservoir.
A six-pressure-face case with an immersed box exchanged both phases and kept
the maximum absolute net volume change below `7e-18 m³` per interval over
ten steps. Run `cargo test --locked --no-default-features --test voxel_open_boundary_contract -- --nocapture`.

## No-slip exterior walls and laminar channels

`VoxelMaterialPhysics::no_slip_walls` selects stationary, impermeable,
no-slip faces in X/Y/Z low/high order. Unselected solid faces allow free
tangential slip. Periodic and open faces keep their own velocity conditions.
The no-slip trace acts over the half-cell distance to each tangential
velocity sample, using the adjacent material viscosity. The interval report
includes the tangential force on each exterior wall. For translating
solids, the walls stay fixed in the laboratory and their fluid impulse
enters the combined momentum balance.

A streamwise-periodic planar channel starting from rest uses a 1 m height,
kinematic viscosity of 0.25 m²/s, and streamwise acceleration of 2 m/s².
At 0.16 s, maximum errors against the analytical startup profile were
0.01961, 0.005961, and 0.001614 m/s with 6, 12, and 24 layers and timesteps
of 0.008, 0.002, and 0.0005 s, respectively. The final stress stages gave
wall force errors of 0.07429, 0.01722, and 0.004241 N per wall against the
analytical gradient at the start of each interval. The fixture checks the
balance of wall shear, applied force, and momentum change on every step.
Run `cargo test --locked --no-default-features --test voxel_no_slip_contract -- --nocapture`.

## Translating solids

`VoxelMaterialPhysics::solid_motion` selects a fixed solid, prescribed translation
with constant acceleration, or free translation along selected periodic axes.
Free translation takes a positive mass, initial velocity, and constant applied
force. Gravity acts on both the fluid and the free body. A box, a mask
or a cut mesh can move in a single translating frame. Open faces can be
transverse to the translation. Inlet tangential velocities are relative
to the grid. The frame motion contributes to the world momentum carried by
material entering or leaving. The archived moving-solid format excludes
open boundaries and moving cut meshes. Rotation, deformation and contact
angle dynamics are outside this model.

The numerical grid follows the solid. Fluid has zero relative normal speed at
its faces and the viscosity update enforces tangential no slip. The unchanged
solid footprint still displaces both phases when it crosses the periodic seam.
Add `solid_frame().translation_m` to grid positions and
`solid_frame().velocity_m_s` to face speeds to recover world coordinates and
velocities. Wrap world positions on the periodic axes for display. When a
box starts with nonzero velocity, the constructor projects the uniform
relative flow to make it divergence-free with the solid present. A translating
frame contributes a uniform acceleration opposite the frame acceleration.
[Translational reference-frame equations](https://streamline-numerics-inc-loci-stream.readthedocs-hosted.com/en/stable/theory/appendices/appendix_non_inertial_reference_frame.html)

Free translation uses the pressure-projected response to a unit frame speed
change in each active direction. It solves the small response system so the
combined body and fluid momentum changes by the external impulse over the
interval, including wall reactions and open-face momentum transfer.
With open faces, each response subtracts a reference solve with the same
prescribed boundary data. The projection incorporates the resulting velocity
change and the box displacement uses the mean of the interval's endpoint
velocities. The recorded fluid impulse is the conservative momentum exchange
used by this update. The separate pressure and viscous forces and torques
estimate the load on individual wall panels. In particular, the pressure
load extrapolates cell pressure to the solid surface, whereas the momentum
balance also accounts for the fluid in wall half-cells.

On an 8³ grid with two densities and periodic X and Z, 12 intervals of
`0.01 s` gave prescribed trajectories within `1e-15 m` and velocities within
`1e-15 m/s` of the constant-acceleration solution. The relative fluid
velocities agreed with an independently configured fixed-box run driven by
gravity minus frame acceleration within `1e-10 m/s`. In the same grid with
a `0.18 kg` free box, an applied force of `[0.3, 0, −0.2] N` over ten
`0.01 s` intervals gave a maximum combined momentum error of
`1.63e-16 kg·m/s` on the two translation axes, measured independently using
cell-centered velocities and densities. The first-interval pressure
impulse and wall half-cell calculation agreed within `1e-10 N·s`. These
checks establish the frame transformation and discrete coupling for these
fixtures. Drag, added mass, and wakes still need experimental validation
and grid refinement over a range of physical conditions.
Run `cargo test --locked --no-default-features --test voxel_solid_motion_contract -- --nocapture`.

## Voxelized immersed solids

`SolidMask::from_convex_mesh` samples a validated closed convex mesh at
cell centres. `SolidMask::from_cells` accepts explicit occupied cells,
including concave geometry. `VoxelMaterialSimulation::new_with_solid_mask`
accepts 4–1000 cells per axis, a clear outer cell layer, and one face-connected
fluid domain. Convex rasterization clips each X row to the intersection of
the mesh half-spaces using the same rounded contact tests as point queries.
The work bound is `rows * (nx + triangles) <= 2_000_000_000`, counting only
X rows within one cell of the mesh bounds. Mesh
validation still applies its own triangle and complexity limits. The
numerical surface follows grid faces and displaces whole cell volumes.

Cells in the mask block adjacent normal velocities, and exposed panels
impose tangential viscous traction. Pressure and viscosity report each
force and its moment about the occupied-volume centroid. A flow tree
routes transport corrections through connected fluid cells to preserve
the conservative updates around concavities. Fixed solids work with open,
periodic and solid domain faces. Prescribed and two-way free translation use
the body-attached grid along periodic axes.

A hydrostatic octahedron represented by 32 cells on a 0.125 m grid gave
a buoyancy error of `4.40e-14 N` against the displaced **voxel** volume.
For a second octahedron with radius 0.31 m, the absolute volume errors
against its analytical volume on 16³, 32³, and 64³ grids were
`4.32e-3`, `1.17e-3`, and `2.19e-4 m³`. The mixed-boundary concave
case used 0.125 m cells and ten 0.005 s intervals, with a maximum phase
mass balance error of `2.22e-16 kg` and positive viscous drag. The
free-translation fixture checks the fluid and solid impulse balance.
Run `cargo test --locked --no-default-features --test voxel_solid_mask_contract -- --nocapture`.

## Box spanning a periodic pair

`SolidBox::new_with_periodic_axes` accepts a box spanning the full extent of
one periodic axis. Its grid planes on that axis are zero and the axis cell
count. The two transverse axes keep an outer layer of fluid so flow can pass
around the box. The solid footprint blocks velocity on both copies of the
periodic seam. Pressure and viscous loading use the exposed side panels, and
the box has no end caps at the seam.

The recording tests rotate the span through X, Y, and Z in open channels.
Both pressure backends preserve the occupied seam, phase mass, and positive
streamwise pressure load. The test at 256 span cells also verifies the stored
upper plane.

## Convective momentum transport

`VoxelMaterialPhysics::momentum_transport` selects the reconstruction for
the velocity carried by each staggered mass flux.
Donor cell is the default. The limited scheme uses the monotonized central
slope and two Runge–Kutta stages. Both stages use the same mass flux that
updated the phase fractions.
The second stage averages momenta and divides by the accepted dual mass.
The scheme checks the outgoing mass Courant number against 0.5 in both stages
and uses one additional binary64 array per face orientation.
[Monotonized central limiter](https://amrvac.org/md_doc_2limiter.html)
[Two-stage time integration](https://www.cfm.brown.edu/people/sg/SSP1.pdf)

The limiter uses upstream samples across each periodic seam. Where a solid
or prescribed velocity removes a sample from that stencil, the flux uses
the upwind face value. Exterior reservoir traces are held for the interval.
Phase-fraction advection remains donor-cell. The solver uses the same
momentum transport choice with CPU and CUDA pressure.

### Centered SSPRK3 (experimental)

`MomentumTransport::Centered` uses the arithmetic mean of adjacent active
face speeds at equal dual mass. Each interior transfer has equal and opposite
momentum contributions. At constant density with divergence-free periodic
transport, the midpoint speed turns the product with the speed difference
into a difference of squared speeds divided by two. Thus the spatial
operator cancels in the kinetic energy balance. Finite steps and pressure
projection still change energy.

At a mass jump, take the minimum and maximum of the two neighboring dual
masses at both ends of the interval. Use the same downwind weight
`w = 0.5 min(m) / max(m)` for both sides of a transfer, carrying
`(1 − w) u_up + w u_down`. This bias toward the donor near interfaces and
small cut volumes is a numerical choice. It does not guarantee bounded
velocity. The exterior trace stays fixed and unavailable neighbors use
the donor rule.

Hold the phase and dual mass fluxes fixed. Let `E(P,m)` advance momentum
by one explicit flux update at velocity `P/m`. For endpoint masses `m0, m1`
and `mh = (m0 + m1)/2` the three stages are

1. `P1 = E(P0,m0)`
2. `Ph = 3 P0 / 4 + E(P1,m1) / 4`
3. `Pout = P0 / 3 + 2 E(Ph,mh) / 3`, publishing `Pout / m1`.

This uses the same extra face arrays as limited linear and evaluates
one more stage. The split solver as a whole has no third-order guarantee.
On grids without cut cells, centered runs cap the initial volume Courant
number at 0.475 using the fastest cell. They also use the global maximum
when retrying the projected endpoint. The independent limits on volume
and dual mass Courant numbers remain 0.5. On cut grids the existing
aperture and fluid-volume limit applies. Local substeps require donor
cell. The CUDA bulk path advances all three centered stages on interior
faces with full neighboring volumes. The host covers remaining faces,
including seams, and handles phase diffusion when requested. The same
allocation serves all stages. See [measurements](../../docs/implementation/voxel-cut-cells.md#centered-transport-at-128³).

### Incremental pressure (experimental)

`MomentumTransport::Incremental` is available with all four pressure
backends on closed or periodic grids with fixed solids. It supports a
voxel mask, grid-aligned box or fixed cut mesh. Open boundaries, solid
motion and local transport substeps are excluded. The method shares
the centered workspace size. Earlier frozen methods keep their identities.

The split follows the idea of [incremental pressure correction](https://www.math.purdue.edu/~shen7/ma692b/papers/overview.pdf).
The first interval uses centered transport and a full pressure solve.
On subsequent steps include `−A (p_high − p_low)` in the force in each
of the three stages using the last accepted pressure and face area A
on full cells.
The pressure gradient and transported mass flux stay fixed across stages.
Apply gravity and capillarity before strain when this predictor is active
so a hydrostatic gradient balances gravity before the viscous update.

Project using one pressure increment solve for the new density. Publish
`p_new[i] = delta_p[i] + (p_old[i] − p_old[gauge_new])` in fluid cells,
keeping solid entries zero. This matters when a moving density minimum
changes the multigrid reference. The residual describes the increment.
The archive and solid loads use the accumulated pressure. Cancellation
and rejected attempts retain the previous pressure.

On a cut grid, let `m = (ρL VL + ρR VR)/2` be the transported endpoint
mass of an active staggered face. Let `ρf = (ρL + ρR)/2` at the same
endpoint and let h be the Cartesian centre distance. The impulse
coefficient replacing A in the predictor is `m/(ρf h)`. For two full
cells this is the Cartesian face area. A pressure difference Δp then
contributes `−dt Δp/(ρf h)` to the final velocity, matching the projection
correction on the same mass. The pressure operator still uses the
open area for both flux and conductance. Using open area directly as
the impulse coefficient would spoil the cancellation against gravity
in partially occupied cells. The [bracket study](../../docs/implementation/voxel-validation.md#incremental-pressure-on-the-bracket)
checks surface and volume impulses independently.

A failed closed-domain compatibility check triggers reassembly from six
individually rounded signed face fluxes with compensated summation.
For cut geometry each term uses its actual aperture. The fused CUDA
path can retry host assembly with the same CUDA solver. The original
threshold and actual divergence checks apply. No mean is removed.

A two-half-step temporal estimate starts its second predictor and
accumulation from the same midpoint pressure. One-way block growth
preserves fine velocities and restarts the new grid with a full projection.
Two-way growth extends the accepted pressure into the new region and
reconstructs absolute pressure for each provisional exchange. Neither
splitting nor interpolation establishes a formal time accuracy order.


The [vortex energy study](../../docs/implementation/voxel-validation.md#energy-loss-by-stage)
compares timing and loss rates. Check timestep sensitivity and inspect
sharp changes for oscillations before interpreting forces.

### Translation test

A 1 m periodic translation of a 0.5 m/s sinusoidal transverse velocity
used a 1 m/s convecting velocity and a streamwise Courant number of 0.2.
The table compares RMS velocity errors against the exact translation
after 0.5 s. It measures the transport substep in isolation.

| Streamwise cells | Donor-cell RMS (m/s) | Limited linear RMS (m/s) |
| ---: | ---: | ---: |
| 16 | 0.13807 | 0.02383 |
| 32 | 0.07736 | 0.00728 |
| 64 | 0.04104 | 0.00224 |

The periodic tests check the mass-weighted momentum sum with a 50:1
constituent density ratio, counterdiffusion, and nonuniform velocity.
Run `cargo test --locked --no-default-features --lib voxel_material::transport::tests -- --nocapture`.

## Sphere wake at Reynolds number 100

The `voxel_sphere_wake` example uses a stationary 1 m sphere in a
9D × 4D × 4D box, with 2D of upstream length measured to the sphere centre.
It imposes 1 m/s at the inlet, zero outlet pressure and free slip on the
lateral walls. Density is 1 kg/m³ and dynamic viscosity is 0.01 Pa·s.
Nominal blockage is 4.91%. The published reference wake length is
0.88–0.89 sphere diameters, with 1.0917 as the drag correlation value.
[Taneda's sphere-wake experiment](https://www.jstage.jst.go.jp/article/jpsj1946/11/10/11_10_1104/_article/-char/en)
[NETL benchmark and reference values](https://mfix.netl.doe.gov/doc/mfix-exa/guide/latest/tutorials/fluid/steady-flow-around-sphere.html#grid-convergence)

At 10 s, the two schemes gave the following results at identical
resolutions and maximum timesteps (0.2 s divided by cells per diameter).

| Cells per diameter | Voxel volume (m³) | Donor drag coefficient | Limited linear drag coefficient | Donor recirculation / diameter | Limited linear recirculation / diameter |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 0.500000 | 1.36990 | 1.15308 | No resolved reversal | 0.5601 |
| 6 | 0.629630 | 1.50910 | 1.29236 | 0.6200 | 1.0239 |
| 7 | 0.466472 | 1.27829 | 1.10814 | 0.5184 | 0.8285 |

At seven cells per diameter, limited linear momentum reduced the error
relative to the midpoint of the wake-length reference from about 41% to
6.4%. The drag error fell from 17% to 1.5%. At six cells per diameter the
new result exceeded the upper end of the wake-length reference by 15%.
The true sphere volume is 0.523599 m³ and its voxelized volume varies
nonmonotonically with resolution. Even at seven cells per diameter, the
limited linear wake grew from 0.8150D to 0.8285D between 8 and 10 s.
The results therefore measure sensitivity to numerical diffusion at
these grids and times. Establishing a converged steady wake requires
finer geometry and a longer run.

Additional grids used limited linear momentum and CUDA pressure with the same
9D × 4D × 4D domain and boundary conditions. Wake length is measured from
the nominal sphere rear to the first negative-to-positive centerline
velocity crossing.

| Cells per diameter | Voxel volume (m³) | Drag coefficient at 10 s | Recirculation length at 10 s / diameter |
| ---: | ---: | ---: | ---: |
| 8 | 0.546875 | 1.18454 | 1.0067 |
| 10 | 0.552000 | 1.20289 | 1.0321 |
| 12 | 0.527778 | 1.12898 | 0.9843 |

The twelve-cell result had a 0.80% voxel-volume error and 3.4% drag error.
Its 10 s wake length was 11.2% above the midpoint of the reference range
and was still growing from 0.9598D at 8 s. The wider set of resolutions
therefore leaves steady wake convergence open.

Extending the seven-cell run to 20 s gave a drag coefficient of 1.10646 and
a wake length of 0.8381D. Its wake grew by 0.0096D from 10 to 20 s. At eight
cells the wake reached 1.0187D at 12 s, and at ten cells it reached 1.0447D.
The late change on the seven-cell grid was smaller than the change from
seven to eight cells per diameter.
At six cells per diameter on CPU, halving the timestep from 0.03333 s to
0.01667 s changed the 10 s wake length from 1.02387D to 1.02648D and the
drag coefficient from 1.29236 to 1.28120.

With seven cells per diameter, the RTX 5090 CUDA pressure solve agreed
with the CPU recirculation length within 3 × 10⁻¹³D at each of the five
output times. The drag coefficients agreed to all five decimal places
printed by the benchmark. The phase mass balance residual reported by
the example was zero at this precision on both backends.

```sh
cargo run --locked --release --no-default-features --example voxel_sphere_wake -- 7 donor
cargo run --locked --release --no-default-features --example voxel_sphere_wake -- 7 limited
cargo run --locked --release --no-default-features --features cuda --example voxel_sphere_wake -- 7 limited cuda
cargo run --locked --release --no-default-features --features cuda --example voxel_sphere_wake -- 12 limited cuda
cargo run --locked --release --no-default-features --example voxel_sphere_wake -- 6 limited cpu 10 100 2
```

The fourth argument sets the run duration in whole seconds. The fifth selects
Re=100 or Re=300. The last argument divides the normal timestep by an integer
refinement factor. The example checks that every step accepts the requested
interval so both runs sample the same physical times.

## Unsteady sphere wake benchmark

The Re=300 case uses the same domain, inflow and outlet as the Re=100 case.
Viscosity is 1/300 Pa·s and the fixed sphere is offset by 0.025D along Y
to break lateral symmetry. It measures drag and both transverse force
coefficients. The example samples every 0.2 s during the second half of
the run and reports RMS deviations from the means. It estimates a Strouhal
number from each complete period between upward crossings of the mean in the
transverse component with greater RMS deviation. Repeatable periods and
appreciable amplitudes are needed to identify periodic shedding.
Johnson and Patel reported a numerical Strouhal number of 0.137 and
laboratory measurements of 0.148–0.165 at Re=300.
[Johnson and Patel, §§6.1 and 8](https://doi.org/10.1017/S0022112098003206)

At seven cells per diameter with limited linear momentum and CUDA pressure,
the 48 s run produced zero complete crossing periods in its last 24 s.
Over those 120 samples the mean drag coefficient was 0.76328 and the
transverse Y RMS deviation was 0.000780. The Y force coefficient continued
drifting from −0.02887 at 24 s to −0.03162 at 48 s. The result leaves
vortex shedding unverified at this resolution.

```sh
cargo run --locked --release --no-default-features --features cuda --example voxel_sphere_wake -- 7 limited cuda 48 300
```

## Square-cylinder startup at Reynolds number 6.25

The [startup example](../../examples/voxel_prism_drag.rs) ramps an
inlet from rest, then holds it steady. The
[independent comparison](../../docs/implementation/voxel-prism-drag.md)
separates pressure and viscous forces, surface and momentum estimates,
and spatial and temporal refinement. At 128 voxels/m the centered
scheme's hold drag was 1.58% low. Pressure was 3.49% low and shear
2.14% high. The grid had 256 × 128 × 4 cells.

For a box spanning a periodic axis with a pressure opening, identical
planes and zero span speed allow flux closure per plane. A pressure
average across the span must pass the full residual and divergence
checks. The [eligibility check](span.rs) has no tolerance for
differences between input planes. [Tests](../../tests/voxel_prism_span_contract.rs)
cover asymmetric material, a small velocity pulse and the periodic seam.

The [cut prism example](../../examples/voxel_cut_prism.rs) uses
`CutCellGeometry::from_periodic_prism` with a matching periodic axis
and the same checks on repeated planes. It supports a 45° rotation
and fractional X offsets. The [inclined wall study](../../docs/implementation/voxel-cut-prism.md)
compares local wall stresses, integrated loads and momentum reactions.
The 128/m hold pressure on the inclined wall was 7.74% high while
the pressure force applied through the momentum equations was 0.074%
low. The new geometry is available through the Rust API. Desktop
import and the existing recording formats cannot represent it.

For a periodic prism, call `enable_prism_aperture_traction()` before
the first step to sample transverse shear directly on two partially
open faces in triangular wet sections. In the example use
`voxel_cut_prism --fields means.csv --aperture cpu-mg 32 128 centered diamond`.
The option keeps full-cell sampling along the span. A patch with
`CutWallStencil::PrismAperture` reports its transverse distance.
It cannot be combined with wall strips. The
[pressure and velocity study](../../docs/implementation/voxel-prism-pressure.md)
explains the field comparison using `visit_cut_pressure_for`.
Pressure and shear can still have opposite errors, especially near
corners. Keep the default for general use.

To include wet faces beside a turn in the prism wall, use
`enable_prism_corner_traction()` or `--corner` in the same example.
This selection includes the triangular rule. The last selection before
the first step takes effect. Inspect it with `uses_prism_corner_traction()`.
Patches with two different wall directions in one cell or unequal
aperture distances keep their previous rule. The [corner comparison](../../docs/implementation/voxel-prism-corners.md)
shows the tighter time limit and sensitivity to position.

To test two wall directions meeting in the interior of one cell,
select `enable_prism_wedge_traction()` before stepping, or use
`--wedge` in the same example. It includes the corner and triangle
rules. `uses_prism_wedge_traction()` reports this setting. The new
`CutWallStencil::PrismWedge` case exposes the common transverse offset
and the high-face weights. Include this variant in exhaustive matches.
The [two-wall study](../../docs/implementation/voxel-prism-wedge.md)
compares stage power and pressure on the two fragments. The selection
is experimental and restricted to fixed periodic prisms.

## Square-cylinder shedding at Reynolds number 100

`voxel_square_cylinder_wake` uses a 1 m square cylinder spanning a 1 m Z
period in a 16 m × 20 m channel. The cylinder centre is at X = 4.5 m and
Y = 10.5 m. The 0.5 m transverse offset seeds the lateral instability. An
inlet at 1 m/s, a 0 Pa pressure outlet, and free-slip side walls set the
flow. The single fluid has density 1 kg/m³ and viscosity 0.01 Pa·s.
Limited linear momentum transport is used throughout. The span is
uniform at initialization and sampled by four periodic layers.

The example measures drag and lift on the cylinder and spanwise
vorticity at X = 7 m and Y = 10.5 m. It interpolates accepted values onto
an evenly spaced 0.2 s sample grid, so sample times do not force tiny
integration steps. The last half of the samples gives
the RMS fluctuations and complete upward-crossing periods. The run also
reports its smallest accepted timestep and the maximum phase mass residual
after accounting for inlet and outlet exchange.

Sohankar, Norberg, and Davidson calculated a Strouhal number of 0.146, a
mean drag coefficient of 1.460, and an RMS lift coefficient of 0.139 for a
centred square cylinder at 5% blockage with a convective outlet. Independent
wind-tunnel measurements at Re = 105 gave Strouhal numbers of 0.147 from
schlieren imaging and 0.145 from a hot-wire probe. The frequency comparisons
use similar Reynolds numbers and different flow conditions.
[Sohankar et al., Table III, case 5](https://www.tfd.chalmers.se/~lada/postscript_files/Sohankar_num-fluids.pdf#page=11)
[Singh, Table 4.4](https://archive.nptel.ac.in/content/storage2/courses/112104039/thesis6/sk11.pdf#page=162)

At four cells per cylinder width, both CPU and CUDA pressure runs gave the
following results over the last 60 s of a 120 s run. The CUDA device was an
RTX 5090 Laptop GPU.

| Mean drag coefficient | RMS lift coefficient | RMS wake vorticity (1/s) | Lift Strouhal numbers | Wake Strouhal numbers |
| ---: | ---: | ---: | --- | --- |
| 1.679595 | 0.040277 | 0.211756 | 0.1122–0.1277, six cycles | 0.1126–0.1270, six cycles |

The smallest accepted interval was 0.04732 s and the phase mass residual
after open-face exchange was zero at stored precision on both backends.
All 24 reported force and vorticity samples agreed to five decimal places.
The largest difference between corresponding cycle Strouhal numbers was
`4.53e-12`. Both signals show
periodic shedding with increasing frequency and amplitude. The last lift
cycle was about 13% slower than the numerical reference frequency, and
mean drag was about 15% higher. The current result describes a coarse,
developing laminar wake with a short periodic span. Accuracy after
saturation, spatial convergence and turbulent wake behavior remain unverified.

```sh
cargo run --locked --release --no-default-features --example voxel_square_cylinder_wake -- 4 cpu 120
cargo run --locked --release --no-default-features --features cuda --example voxel_square_cylinder_wake -- 4 cuda 120
cargo run --locked --release --no-default-features --features cuda --example voxel_square_cylinder_wake -- 5 cuda 100
```

## Binary liquid mixtures

`VoxelMaterialPhysics::constituents` selects liquid–gas, two immiscible
liquids, or two miscible liquids. `MaterialPair::new` takes the first and
second constituent's pure reference density and viscosity. The state tracks
volume fractions `F` and `1−F`, and each accepted interval reports both
constituent masses. Immiscible liquids use the existing advected interface
and optional interfacial tension. First-order donor advection broadens moving
interfaces by numerical diffusion.

Miscible liquids use additive volumes and constant pure-component
properties with a constant positive binary volume diffusivity in m²/s. The
bulk velocity is volume averaged. A shared Fickian face flux transfers equal
and opposite volumes of the two constituents. The density difference turns
that exchange into a mass flux, which enters the existing momentum transport
and continuity checks. When solving temperature, each constituent's signed
net face flux carries sensible heat at its donor temperature. The method
imposes zero normal diffusive flux on solids and exterior faces. Open
reservoirs continue to exchange constituents through the advective flux.
Periodic seams use one shared face flux. [NIST finite-volume formulation](https://pages.nist.gov/fipy/en/latest/numerical/discret.html) [Volume-averaged mixture balances](https://garcke.app.uni-regensburg.de/publications/projekt_garcke_gruen.pdf)

Miscible scenes use zero interfacial tension. The explicit diffusive timestep
is bounded by `1 / (8 D Σ_i 1/h_i²)` in addition to the existing advective,
viscous, and thermal limits. The model is for mixtures with negligible
excess volume, heat of mixing, and changes in diffusivity across the
simulated range. Measurements in glycerol–water mixtures at 298.15 K over
0–50% glycerol show concentration-dependent diffusivity, so that full
range requires a composition-dependent model. [Glycerol–water optical diffusion experiment](https://www.mdpi.com/2304-6732/12/9/872)

The periodic analytical benchmark uses `D = 0.03 m²/s`, densities
`2 kg/m³` and `1 kg/m³`, and runs to `0.08 s`. With 8, 16, 32, and 64 cells
along a one-metre periodic axis, and timesteps quartered at each
refinement, maximum fraction errors were `4.52e-4`, `1.18e-4`,
`2.98e-5` and `7.46e-6`. Both masses stayed within `5e-15 kg` of their
initial values. Additional fixtures check temporal refinement at fixed
spacing, energy carried by counterdiffusion at unequal temperatures,
uniform momentum velocity under advection and unequal-density
diffusion, and zero diffusive exchange at an immersed solid and an open
face. Run `cargo test --locked --no-default-features --test voxel_miscible_contract -- --nocapture`.

For the glycerol–water comparison, the solver starts with water next to a
50 wt% glycerol solution and uses the independently measured dilute
diffusivity of `1.025e-9 m²/s`. It uses 1 mm axial spacing and 60 s timesteps.
Against 12 digitized optical measurements at each time, the RMS mass-fraction
errors were 0.02875 at 214 min and 0.02261 at 270 min. Maximum errors were
0.04962 and 0.03345. Profiles were aligned at the 25 wt% level, so these
errors describe profile shape. [Optical concentration profiles, Figure 5](https://www.mdpi.com/2304-6732/12/9/872#fig_body_display_photonics-12-00872-f005) [Independent Taylor-dispersion measurement](https://doi.org/10.1021/je049917u)

## Pressure backends

`VoxelMaterialSimulation::new_with_pressure_backend` accepts the same grid,
materials, initial fractions and physics for all pressure backends. Existing
constructors select CPU. The optional `cuda` Cargo feature enables the
binary64 CUDA Jacobi and multigrid PCG recurrences on x86-64 Linux. It requires `nvcc`,
cuBLAS, cuFFT, the CUDA runtime libraries, and a CUDA device with compute capability
7.5 or later. Rheon uses the first CUDA-visible device. The build supports
`RHEON_NVCC`, `RHEON_CUDA_HOST_CXX`, and `RHEON_CUDA_LIB_DIR` for toolkit
locations or an `nvcc`-compatible host compiler.

All pressure paths derive coefficients from the same face topology and
densities. CUDA applies a packed stencil and uses cuBLAS for reductions.
The host evaluates the full residual, including the gauge row where
applicable, and checks the stored velocity divergence before accepting the
timestep. Thermal evolution, solid forces and motion run on the CPU.
[Cut cells](#stationary-cut-cells) can offload additional work.
Host allocation admission uses `minimum_payload_with_backend`. CUDA owns
80 bytes per fine cell for stencil fields and iteration vectors. Multigrid
adds 64 bytes per coarse cell. `PressureBackend::device_array_bytes` gives
the total excluding CUDA runtime and cuBLAS allocations. It also excludes the
sparse correction for split voxels and free bodies, which grows with their
surface. A CUDA initialization error is returned to the caller.
Each pressure backend reports a stopped projection as
`VoxelMaterialError::Cancelled`. The candidate timestep is discarded, so the
desktop can retain the accepted frames and finalize their archive as cancelled.

The normal test command covers the CPU reference scenes and CUDA selection.
On a CUDA-enabled host, run the device tests and desktop App fixtures with
these commands.

```sh
cargo test --release --locked --no-default-features --features cuda \
  --test voxel_cuda_pressure_contract --test voxel_material_pressure_contract \
  --test voxel_solid_mask_contract --test voxel_capillarity_contract \
  --test voxel_solid_motion_contract -- --ignored --nocapture
cargo test --locked --features desktop,cuda --bin rheon-desktop app_loads_the_periodic_solid_scene_and_records_cuda_pressure -- --ignored --nocapture
cargo test --locked --features desktop,cuda --bin rheon-desktop app_reruns_the_water_air_octahedron_scene_on_cuda -- --ignored --nocapture
```

Measured on Linux x86-64 with a GeForce RTX 5090 Laptop GPU (compute
capability 12.0), NVIDIA driver 595.84, and CUDA toolkit 12.0.

| Case | Result |
| --- | --- |
| 8³ miscible liquids with heat transfer and a fixed box, five steps each for periodic/solid and open/periodic/solid domains | Maximum CPU/CUDA differences of 2.49 × 10⁻¹⁵ m/s, 3.65 × 10⁻¹¹ Pa, 5.12 × 10⁻¹³ K, and 6.66 × 10⁻¹⁵ in liquid volume fraction. Both phase masses matched to reported precision. |
| Manufactured gradient at a 50:1 density ratio, three periodic layouts | Maximum CUDA errors against the prescribed fields of 1.25 × 10⁻¹¹ m/s and 1.09 × 10⁻¹⁰ Pa. |
| Concave solid with open, periodic, and solid faces | Maximum phase mass balance error of 2.22 × 10⁻¹⁶ kg and minimum measured viscous drag of 5.16 × 10⁻³ N. |
| Free and sessile Water/Air droplets, first 1 ms step | CPU and CUDA agreed to the eight decimal places reported for the pressure jump. The free droplet Young–Laplace error fell from 2.79% at 16³ to 0.051% at 32³. At 32³, sessile errors were 8.28%, 0.048%, and 0.176% at 60°, 90°, and 120°. |
| Freely translating box with a force along two periodic axes, ten 10 ms steps | Maximum CUDA error in total body-plus-fluid momentum of 1.73 × 10⁻¹⁶ kg·m/s against the applied impulse. |
| Saved Water/Air octahedron with heat transfer and mixed face conditions, two accepted steps per scheme | Over donor-cell and limited linear runs, maximum CPU/CUDA differences of 4.17 × 10⁻¹⁶ m/s, 1.69 × 10⁻¹³ Pa, 1.14 × 10⁻¹³ K, 1.08 × 10⁻¹⁷ in liquid volume fraction, and 1.89 × 10⁻¹⁵ N in pressure force on the solid. Both schemes accounted for inlet phase volume and recorded outlet discharge and inlet heat. |

The desktop App fixtures exercised draft loading, archived backend switching
in both directions, publication to the preview and numerical inspector, and
the accepted pressure and motion of the periodic Water/Air box. The
octahedron fixture also checked the rendered solid outline and verified that
the inspector exposed the accepted pressure and temperature fields.

A native desktop smoke run used a 1600 × 1100 Xvfb display with Mesa llvmpipe
for window rendering and the RTX 5090 for CUDA pressure. The desktop loaded
the octahedron draft, completed the CPU run, and reran its saved recipe with
CUDA pressure. Both archives contain the initial state and two accepted
steps. In a separate 160-step CUDA run, the desktop paused at step 21 and
displayed the live temperature slice as the run resumed past step 43. The
run finished at step 160 with 161 publications. A separate CUDA run finalized
as cancelled with 26 accepted steps and 27
publications. The closed SQLite archives matched the hashes and outcomes in
their final manifests.
