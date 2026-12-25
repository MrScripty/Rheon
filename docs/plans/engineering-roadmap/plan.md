# Engineering CFD roadmap

Active. The goal is physically credible CAD flow simulation with a usable
native workflow and repeatable validation. The starting point is the
[previous bracket study](../../implementation/voxel-wall-refinement.md).
The integration owner maintains the plan, [issues](issues.md),
[execution record](execution-ledger.md), shared documentation and
acceptance checks from current state. Work in the existing checkout
without staging unrelated changes. Independent contributors own only
the assigned implementation and local tests.

## Current priority — water and air around obstacles

On December 21 the user reported widespread intermediate phase
fractions in Surrogate Lab. Prioritize conservative interface transport
on the production material path. Retain the recorded donor scheme for
replay and make geometric advection available to new runs with masks,
closed meshes, translation and open faces. The existing lab studies
pin a separate solver revision.

The [geometric transport study](../../implementation/voxel-geometric-transport.md)
covers translation and reversal, periodic seams, pressure reversal,
masked and cut geometry, moving-body momentum and nine paired Lab scenes.
With wall orientation tracking the moving blade mixed share fell
from 87.93% with donor transport to 7.75%. The open drain retained
0.56 mL of 40.96 L after 7 s. Spatial refinement changed water past
the first cascade drop by about 1% and gas captured by the submerged
cup by about 52% at 0.5 s. The free-rise control also showed a
spatial discrepancy. The [three-grid study](../../implementation/voxel-rising-gas.md)
found a smaller spread with a volume-matched sphere. The initial
acceleration, reversible advection and coupled rise benchmarks now
have independent checks.

The optional gas label now moves with the gas flux and reports its
inventory and exchange through openings. Initial checks cover reversal,
boundedness, passivity, cancellation and cut geometry. Compare the
complete cup history and rim bypass at matched spatial and temporal
resolution before using a capture volume as a reference target.

The fixed-grid moving mesh path now supports prescribed translation
and rotation of resolved rigid shells with open flow. The
[moving inlet example](../../../examples/voxel_moving_inlet.rs) records
phase volumes, pressure and velocity around a moving bracket. Tests
check both ends of a translating hollow shell against analytic phase
overlap, including reversed flow and exchanged phases. Continue to
evaluate grid dependence in deforming flows separately from these
uniform translation checks. Keep historical forced paddle and
translating-frame recordings distinct from moving mesh results.

## Engineering readiness

**Rheon's strongest use today is controlled incompressible flow around
stationary parts.** It is still in development as a general engineering
solver. Design decisions that depend on a predicted load need evidence
for the specific geometry, flow regime and output.

Use the voxel solver for fixed CAD studies. The [five pressure
experiments](../../../experiments/pressure_128/README.md) compare ways
of solving one stage of an incompressible step. The [particle
preview](../../../README.md#run-the-desktop) is approximate. The
compressible solver advances its own mass, momentum and energy equations.
These paths have different coverage.

### Which results can I use today?

- **For a first comparison of fixed parts**, start with the incompressible
  voxel solver. Check whether the ranking survives changes in cell size,
  grid placement and time step. Use separate pressure and shear histories
  to spot cancellation in the total force.
- **For a quantitative load**, first reproduce a benchmark with similar
  geometry, flow and boundary conditions. On the [bracket](../../implementation/voxel-bracket-fitted.md)
  the default 128³ wall rule underestimated mean drag over the 6 ms hold
  by 56%. With the experimental wall refinement the discrepancy fell to
  7.75% at 128³ and 1.21% at 256³ against a numerical reference.
- **For a turbulent wake**, treat the current models as experimental.
  In the [step comparison](../../implementation/voxel-graded-shear.md)
  doubling the vertical layer count improved pressure and friction in
  all eight matched pairs. The velocity profile six step heights
  downstream became less accurate in every pair. Validate each output
  that matters to the design.
- **For rotating CAD, viscous compressible gas around a part or heat
  exchange coupled to a conducting solid**, the required combinations
  of geometry and physics remain on the [roadmap](#sequence-and-acceptance).

### Benchmark results by capability

| Capability | Evidence and limits |
|---|---|
| Incompressible flow | The [voxel solver](../../../src/voxel_material/README.md) supports CPU and CUDA multigrid, prescribed openings, fixed cut meshes, load reporting and selected Water/Air and thermal cases. Check model compatibility before combining options. The desktop supports 128³. The numerical API accepts up to 1000 cells per axis within the memory budget. |
| Inlet pressure | On the [open bracket](../../implementation/voxel-inlet-inertia.md), the momentum reaction to inlet acceleration was 0.076% to 0.077% high at 128³. All ten grid pairs with matching wall cuts improved. This term vanishes at constant inlet speed. |
| Laminar flow | The [developed channel](../../implementation/voxel-inlet-startup.md#straight-channels) reached 0.86% velocity profile error and −0.70% wall shear error at 16 cells across the gap and 128 steps. These results depend on the chosen end conditions. |
| Developing laminar flow | On the [smooth plate](../../implementation/voxel-plate-entrance.md), prescribing a developing inlet at 0.25 m reduced downstream friction error from 0.795% to 0.118% RMS under joint refinement. With uniform inflow at the leading edge the same error rose from 2.688% to 8.943%. The profile option is available through the open SST API. |
| Transient shear | The [aligned square bar](../../implementation/voxel-validation.md#axial-flow-past-a-square-bar) reached 0.127% drag error and 0.160% shear error on the 4 × 32 × 32 grid. Pressure drag, separation and arbitrary wall orientations require other tests. |
| Coupled laminar drag | On a [square cylinder in crossflow](../../implementation/voxel-prism-drag.md), increasing in-plane density from 16 to 128 voxels/m reduced the centered scheme's mean ramp drag error from 12.83% to 1.05%. At 128/m the hold pressure was 3.49% low and shear 2.14% high. The comparison uses a grid-aligned part, a uniform span and an independent numerical reference. |
| Inclined walls | For a [prism rotated through 45°](../../implementation/voxel-cut-prism.md), doubling density from 64 to 128 voxels/m reduced local viscous RMS error from 16.72% to 4.92% during the hold. Mean surface drag bias rose from +2.16% to +5.08%. Surface pressure was 7.74% high at 128/m. |
| No slip on small openings | The experimental [prism aperture rule](../../implementation/voxel-prism-pressure.md) reduced the 128/m hold error in transverse velocity on partly open faces from 24.49 to 1.82 mm/s RMS. It improved local shear in all 21 paired inclined cases and hold drag in 12. At 128/m the surface pressure was still 5.41% high. |
| Sharp corners | The [corner extension](../../implementation/voxel-prism-corners.md) reduced mean hold drag error at 64/m and 256 steps from 4.11% to 0.28% at the original position. A quarter-cell shift in either direction gave 4.72% and 5.92% errors. The extension remains experimental. |
| Two walls in one cell | The [wedge treatment](../../implementation/voxel-prism-wedge.md) improved ramp drag in all six quarter-cell shifts across 32, 48 and 64/m. Hold drag improved in three. An apparently accurate result at 48/m combined a 3.06% pressure deficit and a 7.08% shear excess. |
| Near-wall resolution | On a [plate with a known transient solution](../../implementation/voxel-wall-transition.md), tapering the spacing outside a short band reduced the RMS applied shear error from 3.69% to 0.78% across 16 settings. The plate isolates viscosity and acceleration. On the open bracket the same experimental method still gave a 7.65% change in mean hold drag from 96³ to 128³. |
| Reversing flow | The [sealed bracket](../../implementation/voxel-cut-stokes.md) at 128³ reached 0.095% RMS velocity error and 8.60% RMS shear error against a prescribed solution. With centered transport, [wet aperture averages](../../implementation/voxel-averaged-traction.md) reduced shear error to 2.42%. Adding the [quadratic box wall](../../implementation/voxel-outer-wall.md) gave 0.049% velocity error. Both options are experimental. |
| Unsteady wakes | The [square cylinder](../../../src/voxel_material/README.md#square-cylinder-shedding-at-reynolds-number-100) shed vortices at Reynolds number 100. At four cells across its width, mean drag was about 15% high and the last measured cycle about 13% slow against the numerical reference. The flow was still developing. |
| CAD loads | On the [open 3D bracket](../../implementation/voxel-bracket-fitted.md), the default rule gave 32.40 mN of mean hold drag at 128³ against a numerical reference of 74.21 mN. Experimental wall strips gave 68.46 mN at 128³ and 73.31 mN at 256³. The sum of absolute differences across 32 wall regions also fell with density. Experimental measurements and other regimes remain open. |
| Resolved turbulence | In the [periodic vortex](../../implementation/voxel-validation.md#incremental-pressure) the peak energy loss rate was 8.1% low at 64³. At a fixed 0.977 ms step, doubling the [WALE channel](../../implementation/voxel-channel-resolution.md) grid from 64 × 32 × 36 to 128 × 64 × 72 reduced streamwise variance error from 51.30% to 22.72% RMS. Mean velocity error stayed under 1% on both grids. |
| Turbulent mean flow | The [k–ω SST solver](../../implementation/voxel-sst-channel.md) preserves plane channel equilibria in 3D. Open SST supports stationary full-cell boxes, masks and an aligned step. On the [smooth plate](../../implementation/voxel-sst-plate.md) with 80 layers, mean velocity differed from DNS by 4.66% RMS and friction by −36.58% at Reθ = 677.452. Both models are experimental. WALE requires an empty periodic channel. Turbulent CAD loads remain unvalidated. |
| Turbulent inlet | In an [open rectangular box](../../implementation/voxel-sst-developing.md), k and ω can vary over each opening. With 64 layers, downstream mean speed differed by 2.93% RMS while wall friction was 24.73% low at the first estimated station. The inlet variance and length scale matter for separated flow. |
| Wall-normal refinement | The [graded SST column](../../implementation/voxel-sst-layers.md) provides a conservative inlet for a 3D duct. At 32 layers per half-gap the U error against finer SST fell from 1.16% to 0.31%. The finest profile still differs from DNS by 32.2% in k. A separate [graded 3D CPU solver](../../implementation/voxel-layered.md) retains the channel equilibrium. Developing laminar friction error fell from 5.88% to 2.44% at a fixed lid height of 0.671 m. This path accepts straight ducts and an aligned step. |
| Upper pressure opening | On a [laminar plate](../../implementation/voxel-pressure-top.md), replacing a slip lid with a pressure opening reduced friction discrepancy from 26.06% to 2.82% RMS at 36 × 48 × 4. The result remains sensitive to height and transport. |
| Graded turbulent plate | With the same 16 × 128 × 4 cells, [grading](../../implementation/voxel-graded-sst.md) lowered first-station friction bias magnitude from 17.28% to 4.80%. Turbulent kinetic energy differed by 30.78% RMS. Both results use a prescribed turbulent inlet and estimated downstream positions. |
| Separated flow | The [backward-facing step](../../implementation/voxel-backward-step.md) now runs in Rheon. Over seconds 21–30, increasing the grid from 2 to 8 cells per step height reduced lower-wall pressure RMS error from 0.1408 to 0.0412. The friction error fell only 10%. The reattachment location depends on the sampling interval and the inlet. |
| Graded separated flow | In the [graded step study](../../implementation/voxel-layered-step.md) the return to forward flow changed from 3.75 H to 5.75 H over seconds 71–80 as Y layers increased from 36 to 108. The experiment gives 6.26 ± 0.10 H. Pressure and friction improved but the U profile at 6 H worsened. A separate 128³ laminar control used 1.24 GiB on CPU. |
| Limited transport | The [paired step and plate tests](../../implementation/voxel-graded-transport.md) show better step pressure recovery with limited momentum transport. At 72 layers and g = 5 it predicts the return at 6.388 H. Streamwise velocity error increases on both the step and the plate. This option is experimental on the graded CPU path. |
| Unmeasured inlet velocities | In the [120 s inlet study](../../implementation/voxel-inlet-gaps.md), moving 0.023 m³/s from the roof gap toward the ledge at fixed total flow lowered pooled U error by 15.82% with limited transport. At 6 H the U error rose under Y refinement for every tested inlet with both methods. |
| Momentum in the wake | In the [graded shear study](../../implementation/voxel-graded-shear.md), refining the lower wake from 8 to 20 layers reduced covariance RMS error at 6 H by about 31% with limited momentum. At half the step height, downward advective and turbulent transport together reached 16.60 mPa against 44.03 mPa inferred from the experiment. The [streamwise k and ω option](../../implementation/voxel-graded-scalars.md) improved the isolated translation test. The simulated wake still has a large velocity deficit. |
| Lower wake | Across 29 [graded step runs](../../implementation/voxel-graded-balance.md), every regional X momentum balance closed within 3.42 × 10⁻¹⁶ N s. Near reattachment, measured mean velocities imply more transfer toward the floor than Rheon predicts. Estimates of vertical speed from the measured U profiles also differ from the V measurements. A single periodic plane can accelerate spanwise invariant controls. |
| Heat and motion | [Heat transfer](../../../src/voxel_material/README.md#heat-transfer) uses fixed density and viscosity. [Translating solids](../../../src/voxel_material/README.md#translating-solids) can be boxes, masks or cut meshes. The translating frame requires periodic motion axes. [MovingCutTank](../../implementation/voxel-geometric-transport.md#moving-mesh-and-open-flow) supports prescribed translation and rotation on a fixed grid with open faces. One [free rigid body](../../implementation/voxel-free-body.md) can float or sink. Sharp tilted hulls run slowly. Solids can move inside one another, as in a [washing machine](../../implementation/voxel-washer.md), and every body reports its force, torque and power. The power of [paddles in a stirred tank](../../implementation/voxel-stirred-tank.md) is within 16% of measurements but not converged with resolution. Solids can pass through chosen tank walls. The load on a [wedge that hits water](../../implementation/voxel-wedge-entry.md) follows the similarity solution within 0.4% on average at 15° to 30° deadrise and 3% at 40°. They can also divide the fluid into regions that each have an opening, as a [piston in a duct](../../implementation/voxel-piston.md) does. An optional second-order momentum transport keeps [vortices behind a cylinder](../../implementation/voxel-cylinder.md) alive on 12 voxels per diameter. Friction on moving bodies is exact for a linear profile at any wall angle. In a [pipe](../../implementation/voxel-pipe.md) the pressure loss is within 2% at 8 voxels per diameter. The torque on a cylinder that turns in a bore is 2% too high at 16 voxels across the gap. On a [wing section](../../implementation/voxel-wing.md) at 8° the drag is 5% to 8% too high and the lift about 10% too low with 64 voxels per chord. Better loads need local refinement around cut bodies. A [centrifugal pump](../../implementation/voxel-pump.md) runs without a measurement to compare with. A tipping jug [pours water into a cup](../../implementation/voxel-pour.md) without losing any volume, but without surface tension. |
| Compressible gas | The [CPU Euler solver](../../api/compressible.md) supports inviscid ideal gas and species in rectangular domains. Viscous compressible flow around CAD parts remains open. |

Higher voxel density generally helps when the same wall features are
resolved. In the [sealed bracket pressure test](../../implementation/voxel-wet-projection.md)
all 64 moving comparisons with matched wall cuts improved peak and
RMS velocity errors. At 100 voxels/m this part aligns with cell planes,
and at 128 it cuts through them. Comparing those two grids alone mixes
resolution with alignment. This check covers a single pressure step.

For a new part, define the output and acceptable error first. Check it
on a sequence of uniform grids and separately reduce the time step.
Track load histories and local peaks as well as averages. Compare
against measurements or an independent reference for that flow before
using a result to size a component.

## Sequence and acceptance

1. **Active.** The [interface study](../../implementation/voxel-interface-momentum.md)
   covers paired advection, mean normal pressure correction and pressure
   work on fixed and growing grids. [Shared viscous stress and coupled
   inlet initialization](../../implementation/voxel-interface-viscosity.md)
   are available for numerical comparisons. [Subface pressure and
   viscosity](../../implementation/voxel-subface-pressure.md) and
   [balanced inlet growth](../../implementation/voxel-growth-momentum.md)
   address velocity variation and the full-coverage transfer jump in
   the measured cases. The [opening audit](../../implementation/voxel-inlet-startup.md)
   separates surface loads from the applied momentum balance on a
   single grid. The [nested audit](../../implementation/voxel-composite-momentum.md)
   includes partial openings, intergrid impulses and transfer during
   expansion. Pressure work, subcycling and changing density remain open.
2. **Active.** Single-block refinement supports homogeneous open flows.
   Extend this to multiple blocks and levels, including synchronized
   pressure and conservation, heat and multiphase transport.
3. **Active.** Wall distance, dimensionless spacing and a
   [shifted planar study](../../implementation/voxel-wall-alignment.md)
   are available. [Inclined and concave wall tests](../../implementation/voxel-wall-oblique.md)
   quantify force and dissipation error. The [transient plate](../../implementation/voxel-wall-transient.md)
   exposes a large grid alignment error. [Experimental planar traction](../../implementation/voxel-planar-traction.md)
   reduces that error but leaves substantial sensitivity to startup,
   spacing and corners. [Ramped and projected startup](../../implementation/voxel-inlet-startup.md)
   show different grid sensitivities for hold drag and local shear.
   [Loads by face](../../implementation/voxel-bracket-faces.md) locate
   most of the planar drag change on the upstream face, underside
   and caps. The [alignment and layer study](../../implementation/voxel-bracket-alignment.md)
   separates placement sensitivity from the isolated wall response.
   [Local wall-normal resolution](../../implementation/voxel-wall-strip.md)
   improves transient shear on the isolated plate. The experimental
   [3D wall solver](../../implementation/voxel-wall-strip-coupling.md)
   reduces the bracket hold drag change from 27.42% to 10.22% between
   96³ and 128³. [Extending refinement to intact edge pairs](../../implementation/voxel-wall-regions.md)
   brings that change to 7.28%. At [matched wall depth](../../implementation/voxel-wall-depth.md)
   it is 7.33% for a 15.625 mm refined region.
   [Predicting wall acceleration](../../implementation/voxel-wall-forcing.md)
   reduces the 128³ hold drag difference between time steps by 75%
   in the RMS comparison. With 7.8125 mm refinement, mean hold drag
   still changes by 7.36% from 96³ to 128³. The
   [whole-object pressure study](../../implementation/voxel-pressure-balance.md)
   checks the pressure reaction against momentum and quantifies the
   sensitivity of the applied gradient to blocked face area through 256³.
   The [wall footprint experiment](../../implementation/voxel-wall-footprint.md)
   measures how trimming the refined region on each face changes loads
   across the part. [Graded wall columns](../../implementation/voxel-graded-wall.md)
   keep the coupled equations at two resolutions and reduce plate shear
   error compared with an ordinary band. The [first wet volume study](../../implementation/voxel-first-wet.md)
   verifies the response to changing voxel density at eight matched
   placements and separates it from extra layers in the first volume.
   Retain unrestricted edge pairs.
   Resolve the spatial sensitivity of pressure and shear before adding
   roughness and wall functions.
   Keep estimates separate from forces applied in the momentum equation.
4. **Active.** The [turbulent channel](../../implementation/voxel-turbulent-channel.md)
   tests wall stress and resolved fluctuations with and without WALE.
   The [GPU study](../../implementation/voxel-channel-transport.md)
   measures molecular, modeled and advective stress at each height.
   The [resolution tests](../../implementation/voxel-channel-resolution.md)
   compare fluctuations over the same physical volumes. [SST transport](../../implementation/voxel-sst-channel.md)
   covers a smooth periodic channel. The [open calculation](../../implementation/voxel-sst-plate.md)
   adds inlet and backflow data, wall distance and a discrete work
   comparison. The [profiled inlet](../../implementation/voxel-sst-developing.md)
   establishes downstream friction and growth errors. Verify embedded
   wall treatment and separated flow before using a closure for CAD
   or evaluating hybrid methods.
5. **Active.** The [transient channel checks](../../implementation/voxel-inlet-startup.md#straight-channels)
   verify pressure, velocity, integrated wall impulse and transient
   shear against a laminar solution. Establish application-specific
   engineering validation for loads,
   pressure loss, heat transfer, turbulent wakes, separation and
   reattachment. Verify convergence and quantify uncertainty throughout.
6. Extend CAD to assemblies, named patches, internal volumes, geometry
   preparation, engineering controls and per-part reports.
7. Add temperature-dependent properties, thermal expansion, buoyancy
   and conjugate heat transfer with solid energy balance.
8. Add rotating frames, moving geometry and six-degree-of-freedom
   motion with conservative work and momentum exchange.
9. Extend viscous compressible flow to CAD with energy, species and
   boundary verification.
10. Cover phase change, cavitation, porous and non-Newtonian media,
    fluid-structure coupling, reacting flows and radiation with
    dedicated benchmarks.

Integrate validated capabilities into the desktop, replay and user
documentation as their contracts stabilize. Preserve existing models
and identify numerical comparisons separately from physical validation.
Each milestone needs tests of its physical outputs, limits, compatibility,
and failure behavior before acceptance.

## Next implementation

[Interval-mean transport](../../implementation/voxel-integrated-inlet.md)
removes the prescribed-volume deficit and reduces the timestep
sensitivity of viscous impulse. The startup surface discrepancy
increased slightly even as the hold discrepancy fell. Retain all three
startup controls.

The [placement study](../../implementation/voxel-bracket-alignment.md)
leaves a 6.41–6.75 mN change in upstream pressure force between 96³
and 128³ after matching its position within a cell. In the flat-wall
control the absolute hold shear error initially grows as spacing falls.

The [plate study](../../implementation/voxel-wall-strip.md) checks
conservative local refinement with imposed pressure forcing. At 128
normal intervals per metre the largest ramp and hold shear errors
fell below 0.5% with 32 subdivisions. Impulsive flow also required
testing the distance to the coarse grid and resolving the first step.

The [coupled model](../../implementation/voxel-wall-strip-coupling.md)
now runs both tangents on all six wall orientations. It retains
profiles through accepted steps, supports retries, accounts for
overlap and fallback and uses an independently checked bound for
shared transverse velocities. Radau IIA corrected a wrong-sign
thin-cut endpoint from the first midpoint implementation. The finite
plate retains spatial error as its outer transition approaches the wall.

The 96³ to 128³ total hold drag difference with strips is 6.526 mN
at 1 ms and 6.441 mN at 0.5 ms.
[Matching the upstream fraction](../../implementation/voxel-wall-strip-coupling.md#matching-the-upstream-face-within-a-cell)
leaves 3.079–3.249 mN of change in the adjacent cells alone.
The [pressure response](../../implementation/voxel-pressure-response.md)
locates +3.563 mN of the +3.786 mN upstream pressure change in the
direct response to wall traction. Of that, +1.271 mN comes from the
unrefined share even though this share shrinks on the finer grid.

The [wall region study](../../implementation/voxel-wall-regions.md)
attributes +1.118 mN of the original upstream pressure change to
the extra clearance rule. Extending refinement to intact edge pairs
reduces the total drag change to 4.677 mN. The refined columns
account for +2.248 mN of the +2.326 mN direct pressure change in
this comparison. Overlapping columns account for −0.018 mN.

The [fixed-depth tests](../../implementation/voxel-wall-depth.md)
separate the transition to coarse spacing from column eligibility.
Doubling the depth from 7.8125 mm to 15.625 mm changes the bracket
hold drag difference by 0.03 percentage points. At a fixed time step
the compact plate's applied impulse and velocity errors decrease on
five cubic grids. The final shear estimate is sensitive to the last
acceleration increment. Averaging the initial velocity over wet volumes
does not remove the increment.

[Applying acceleration in the two stages](../../implementation/voxel-wall-depth.md#isolating-the-timing-of-acceleration)
reduced the endpoint error from +73.18% to −0.39% in a separate
one-dimensional column at 128 cells/m and 96 steps.

The [three-dimensional acceleration tests](../../implementation/voxel-wall-forcing.md)
now cover forcing in both Radau stages, the earlier split update and the
interaction with transport and projection. At 128³ on the compact plate
the endpoint force error fell from +26.18% to −1.39%. The integrated
impulse error increased slightly. Keep the staged update experimental.

The [pressure comparison](../../implementation/voxel-pressure-balance.md)
recovers quadratic surface loads to roundoff for smooth manufactured
pressure on the bracket. The pressure reaction inferred from momentum
has a different geometric error. It decreases on every pair with matched
wall positions in the prescribed-field scan. During the transient hold,
2.614 mN of the 3.458 mN applied pressure increase from 96³ to 128³
comes from the wall links and fallback traction.

In the [footprint comparison](../../implementation/voxel-wall-footprint.md),
limiting extra resolution to complete tiles increased the drag change
from 128³ to 192³ from 4.07% to 5.70% at 0.5 ms. On the 128³ grid,
trimming just the two caps moved the upstream pressure load more than
trimming just the upstream face. The direct response from refined wall
links and the explicit fallback changed in opposite directions.

The [graded transition study](../../implementation/voxel-graded-wall.md)
checks shear, impulse, lateral flow, energy and momentum on a finite
plate. With eight subdivisions in a 125 mm band the impulse error
decreased in all 32 comparisons against ordinary cut-wall traction.
The change in 192³ bracket drag from full refinement fell from
+2.280 to +0.337 mN. Full refinement remains the control.

The [first wet cell study](../../implementation/voxel-first-wet.md)
measured lower velocity, shear and impulse errors for all 96 matched
increases of normal voxel density, from 64 through 256/m. Extra layers
in the first wet cell reduced mean errors but sometimes made a thin
cell's velocity worse. Keep the minimum opt-in. On the 192³ bracket
the change from full refinement drops from +0.337 to +0.032 mN with
a minimum of four. The bulk grid still has much more influence.

The [pressure work comparison](../../implementation/voxel-pressure-work.md)
measured a smaller reaction error and absolute power mismatch for
all 24 matched increases in voxel density. The alternative gradient
cancels the power mismatch but disturbs hydrostatic rest at cut
walls and at a 2∶1 boundary. On the 128³ inlet run, the reconstructed
interface gave closer drag agreement despite a higher work residual.
Keep both alternatives experimental and preserve the existing defaults.

The [gravity study](../../implementation/voxel-hydrostatic-pressure.md)
separates a known pressure head and recovers total pressure for loads.
RMS velocity and both force errors fell in all 24 matched density
increases. Peak velocity error changed by less than 0.4%. On the
nested inlet the split restores the expected load shift. The work
of gravity can still differ from the flux of potential. Keep the two
experimental modes separate and the standard projection unchanged.

The [tangential transfer](../../implementation/voxel-pressure-moments.md)
pairs transverse pressure reconstruction with fine flux moments. On
the bracket its interior and boundary velocity differences fell at
each of six density increases. At 128³ it gave a smaller velocity
difference and a larger drag difference than the slope control.
The work pairing uses a different velocity definition from transport
and viscous stress. Keep the new option experimental.

The [viscous decay study](../../implementation/voxel-viscous-decay.md)
tracks both kinetic energies through the full step. Increasing voxel
density reduced velocity error on the translating vortex and the
three-dimensional wave. Removing the mean transfer on periodic rows
eliminates the tangential impulse there. Even the 64³ uniform wave
control gave a smaller velocity error than the 128/m slab. On the
vortex, 99.9% of the first-step squared error at 128/m was within two
fine spacings of the transitions. The Y component dominated.

The [stage comparison](../../implementation/voxel-tangential-transport.md)
locates most of the initial Y error in advective transfer. Direct
interpolation reduces that error but can amplify shear disturbances.
The skew-symmetric correction gives smaller improvements and avoids
growth in the reduced shear test.

The [three-cell comparison](../../implementation/voxel-cycle-transport.md)
extends tangential transport to signed fluxes, transverse variation
and a fixed periodic cut mesh. Both smooth tests improved. On the
bracket, one pressure pass gave closer velocities and two gave closer
drag at both 32 and 64/m. Keep the pass count adjustable.

The [full-span comparison](../../implementation/voxel-pressure-span.md)
separates the remaining pressure iteration error from spatial effects.
On the periodic bracket, a smaller residual can increase the drag
difference. At 128/m the full distance between pressure samples cut
the interface velocity difference by 90% but increased the peak drag
difference from 2.43 to 5.29 µN with two passes. Keep the defaults.

The [matched pressure option](../../implementation/voxel-matched-pressure.md)
reproduced the direct 3D pressure calculation, including the adverse
short waves. At 128/m it brought the peak drag difference down to
1.56 µN on the periodic bracket. The vortex RMS error increased and
the large slab still cost more than a uniform grid. Keep it opt-in.

The [wet mass rules](../../implementation/voxel-wet-mass.md) now have
a [3D pressure comparison](../../implementation/voxel-wet-projection.md).
All 64 matched moving comparisons reduced velocity and load errors
with finer voxels. The six-link diagonal method improved the momentum
reaction in one solve but increased startup RMS speed error. A coupled
method recovered accuracy at 128/m at the cost of 16 pressure solves.
Keep both experimental.

The [transient comparison](../../implementation/voxel-cut-stokes.md)
now checks repeated acceleration, viscous transfer, pressure work
and reaction against the same prescribed motion with and without
advection. In 12 matched pairs, refinement reduced RMS velocity,
pressure and shear errors in every pair. Peak velocity error fell in
only two. The weighted pressure experiment improved the momentum
reaction but raised RMS pressure error at 128³. Keep the defaults.

An [isolated reversing profile](../../implementation/voxel-cut-stokes.md#isolating-the-outer-wall)
reduced peak velocity error from 40.86 to 13.97 µm/s at 128 slabs
with a quadratic slope based on two averages. The wall shear error
increased when the time step was reduced at this density.

The [3D wall study](../../implementation/voxel-outer-wall.md)
checks the coupled energy bound and two channels with and without
a pressure gradient. The new exterior rule improved peak velocity
and RMS pressure in all 60 bracket comparisons. Peak shear on the
part rose slightly in all 60. Keep the rule experimental.

With [exact velocities](../../implementation/voxel-outer-wall.md#embedded-shear-on-the-exact-velocity-field)
the ordinary embedded stress calculation still had 8.44% RMS error at
128³, close to the full run's 8.60%. The planar option improved this
quantity at only one of 14 placements and densities.

The [signed face comparison](../../implementation/voxel-averaged-traction.md)
now measures endpoint and applied stresses separately. Wet aperture
averages improved local RMS shear error in all 21 sealed comparisons.
They increased applied force error in five and increased the velocity
contribution to the local error in all 21. Keep the defaults.

The [three-layer plate study](../../implementation/voxel-wall-transition.md)
now tracks velocity and signed impulse through each interface. The
short tapered band improved first-layer velocity and shear in all 16
plate comparisons against a short uniform band. On the 128³ bracket
it used 21.4% fewer profile values than a uniform band twice as deep.
Pressure accounted for about four-fifths of the drag change on two
grid pairs with matched cuts. Retain both controls and keep the new
choice experimental.

The inlet dominates the first step of the 96³ to 128³ pressure change.
Wall terms on the X-normal and Z-normal faces already differ on that
step and account for most of the change during the hold.

### Inlet pressure reference on the open bracket

**Verified for controlled accelerations.** The [independent pressure
calculation](../../implementation/voxel-inlet-inertia.md) bounds the
inlet reaction and six tangential inputs on the unshifted 1 m bracket.
At fixed wall cuts the applied inlet force improved in 10 of 10 pairs.
For near-wall forcing, 42 of 60 pairs improved and 18 remain unresolved.
The direct inlet component agreed with the unit response in 944
intervals and vanished during the hold. The [ledger](execution-ledger.md)
records verification of the duct, the open bracket and both force
measurements. Production models and desktop settings remain unchanged.

### Coupled unsteady drag and wall shear

#### Open square cylinder

**Verified for an aligned, uniform span.** The [independent calculation](../../implementation/voxel-prism-drag.md)
checks pressure, shear and total drag separately during acceleration
and the following hold. The 33 production runs and 19 reference runs
include changes in grid density, time step, transport method and axial
position. The [ledger](execution-ledger.md) records the CPU and CUDA
comparison and the corrections for exactly repeated planes.

Centering at 128/m gives a surface hold drag bias of −1.58% and
a momentum bias of +0.34%. The applied pressure and viscous biases
have opposite signs and both exceed 6% in magnitude. Retain the
existing model choices and report both estimates.

#### Inclined walls and partially open faces

The [periodic cut prism study](../../implementation/voxel-cut-prism.md)
compares the same square section at 0° and 45°. It includes 37 solver
histories and 23 fitted reference histories with independent variation
of time step, grid density and wall position. At 45° the centered
mean ramp drag bias improves from −15.09% to −1.24% from 16 to 128/m.
The local viscous error decreases across those grids. Mean hold drag
error increases on the last two doublings. Report pressure, viscous
force and momentum reaction separately.

#### Pressure and no slip near oblique corners

The [pressure comparison](../../implementation/voxel-prism-pressure.md)
separates quadrature, reconstruction and field errors. For the inclined
part at 128/m, the original linear rule applied to fitted samples
underestimates the hold pressure force by 5.16 mN. With Rheon's
pressure field it overestimates this force by 8.66 mN. The near
agreement of the applied momentum reaction hides cancellation.

An opt-in rule uses the first moments of the two wet legs of a
triangular section for transverse shear. Its transpose participates
in the force, dissipation and explicit time bound. Local shear and
ramp drag improved in all 21 distinct paired inclined cases. Mean
hold drag improved in 12. Keep the full-cell rule as the control
and default.

#### Pressure and velocity around vertices

The [corner study](../../implementation/voxel-prism-corners.md)
compares pressure, gradients, face flux and viscous terms at two
physical scales. Sampling partial faces beside a turn corrects a
large streamwise velocity error. Cross-stream errors can increase.
At 64/m and 256 steps, the shifted cells containing both slopes
still contribute more than 9 mN of pressure deficit. On the original
grid, the two slopes meet at a face. The smaller total error there
depends on compensation between different parts of the wall.

#### Two wall directions in the same cell

The [wedge study](../../implementation/voxel-prism-wedge.md) couples
the transverse samples for two incident normals and records actual
shear work. The results are sensitive to placement and acceleration.
The pressure fit is an offline diagnostic. Keep both prism extensions
experimental.

#### Three-dimensional load validation

The [open bracket benchmark](../../implementation/voxel-bracket-fitted.md)
compares a separate fitted 3D calculation with the voxel results by
face, edge and corner. Matching wall placement and reducing the time
step separately confirm large spatial errors in the short hold. At
128³ the default wall treatment misses 28.11 mN on the face interiors.
At 256³ the experimental wall strips give mean drag within 1.22% of
the fitted momentum reaction. Check pressure, shear and local peaks
on more placements, durations and physical regimes. Keep the current
defaults while the evidence covers only a short laminar transient.

#### Wall-bounded turbulence

The [channel study](../../implementation/voxel-turbulent-channel.md)
now checks pressure forcing, bulk speed, laminar equilibrium, momentum,
energy and wall turbulence against the Lee and Moser profiles. At the
same cell counts, switching to the larger reference domain exposes
substantial under-resolution along the walls.

The [GPU runs](../../implementation/voxel-channel-transport.md)
separate the effects of refining along and across the wall. They
compare matched wavelengths, independent starts and disjoint windows.
At 64 × 32 × 36 friction was within 0.52% while the variance profile
differed by 46.89% RMS. WALE improved the finer rectangular cases
but increased friction error on the coarser grids.

The [longer WALE study](../../implementation/voxel-channel-resolution.md)
found that changing the time step moved the fine-grid friction bias
by 2.50 percentage points. Two independent starts at the original step
limit differed by only 0.003 points over 24–88 s. About three quarters
of the squared streamwise variance error came from the four layers
beside each wall. A third step size and targeted wall refinement remain
useful checks. The [SST experiments](../../implementation/voxel-sst-channel.md)
verify scalar transport and preservation of fully developed flow.

The [open plate study](../../implementation/voxel-sst-plate.md)
advances k and ω with the corrected volume flux and uses the actual
staggered strains for production. It also quantifies the effect of
sampling the DNS velocity on the same grid. At 80 layers a 36.58%
friction deficit includes 15.60 points from sampling alone. Shorter
steps barely changed the result. At 160 layers the deficit is 22.49%,
with only 3.74 points explained by sampling. The remaining error in
the first layer dominates this comparison.

The [laminar entrance comparison](../../implementation/voxel-plate-entrance.md)
found a growing pressure excess and downstream velocity overshoot with
a uniform inlet at the leading edge. The developing inlet gives a
decreasing friction error when both axes refine. The remaining
difference between reported loads and the fluid momentum reaction
is 2.81% of wall impulse on the finest developing grid. The constrained
inlet half-cell and staggered advection explain the difference.

The [developing turbulence comparison](../../implementation/voxel-sst-developing.md)
prescribes velocity, k and ω at entry and checks both scalar fluxes,
local friction and growth at two downstream stations. At 64 layers
a limited linear momentum update greatly reduces an alternating
transverse velocity near the pressure outlet. The first friction
deficit remains about 25% with either scheme. With centered transport
and 16 X cells, the deficit falls to 16.72% at 96 layers and stays at
16.79% at 128. Check joint refinement before assigning the remaining
error to the turbulence model. The
[backward-facing step reference](../../implementation/voxel-backstep-reference.md)
checks the comparison method against physical measurements using
published CFL3D results.

The [aligned step](../../implementation/voxel-backward-step.md)
checks pressure, momentum, k and ω on wet faces. Its initial laminar
shear error halves on each grid doubling. Turbulent flow with a measured
inlet and assumed turbulence length exhibits substantial time dependence.
The four-cell mean reattachment shifts by 0.72 H between two sample
windows. Changing only the inlet length scale also moves it by more
than half a step height. Measuring friction helps reveal false matches.

The [graded channel](../../implementation/voxel-sst-layers.md)
verifies nonuniform wall-normal diffusion of momentum, k and ω
and the strain work on each shared face. The conservative 3D inlet
retains the two scalar rates. Continuing shear through artificial
sections preserves developed flow on matching grids. A finer inlet
cannot remove the receiving grid's wall error.

The [graded 3D duct](../../implementation/voxel-layered.md) now
keeps thin layers active during velocity, pressure, k and ω updates
on straight walls. It preserves developed channel shear within
1.63 × 10⁻¹⁰ Pa in the measured runs. Raising the slip lid from
0.08 m to 0.671 m while keeping the original layers near the plate
changed the developing laminar friction error from 26.06% to 3.37%.
The near-wall pressure gradient changes sign at larger heights.

The [open upper pressure boundary](../../implementation/voxel-pressure-top.md)
reduces the 80 mm laminar plate discrepancy to 2.82%. Under
time-step refinement the two implementations approach one another.
With a [profiled turbulent inlet](../../implementation/voxel-graded-sst.md),
strong grading helps wall friction but leaves substantial errors
in k and growth. Refining X improves the first friction comparison
while slightly worsening the second.

The [graded step](../../implementation/voxel-layered-step.md)
now resolves both wall heights through pressure, stress, SST and
transport. Laminar controls include matched time steps, an independent
discrete solution and a 128³ capacity run. With 31.25 ms intervals
and g = 3, doubling X and Y reduced the late mean floor pressure RMS
error from 0.05788 to 0.03575, but increased the streamwise velocity
error at 6 H from 0.05821 to 0.06468.

[Limited momentum transport](../../implementation/voxel-graded-transport.md)
reduces numerical damping. It improves late pressure recovery and
reattachment distance but increases the streamwise velocity error at
6 H. A startup disturbance alone decays on the tested spans.

The [inlet study](../../implementation/voxel-inlet-gaps.md) isolates
wall profile, mass flux and time-step effects. Replaying the same
intervals leaves the main differences intact. With limited transport
and both inlet walls modified, the 72-layer result returns to forward
flow at 6.249 H. At 6 H and y/H = 0.3 it gives U/Uref = 0.120 compared
with 0.248 measured.

[Direct stress measurements in the solver](../../implementation/voxel-graded-shear.md)
separate turbulent shear from transport by the mean flow. With the
same inlet and near-wall spacing, dividing wide layers in the wake
improves shear while moving reattachment downstream of the measured
interval. The predicted transfer of momentum toward the floor remains
too small. [Limited streamwise scalar transport](../../implementation/voxel-graded-scalars.md)
changes the velocity errors only slightly.

The [unsteady momentum balance](../../implementation/voxel-graded-balance.md)
shows that pressure rise removes most of the X momentum lost between
4 and 6 H below half height. Downstream of 6 H the unequal advective
fluxes at the two ends dominate. Changing the outlet distance or
halving every time step leaves a large deficit in downward transfer.

The [intermediate sections](../../implementation/voxel-wake-sections.md)
show a downward transport deficit by 4–5 H above the unmeasured
floor gap across all 16 matched runs. Redistributing inlet flow at
fixed discharge changes the result by under 2 mm/s. The sign of
the predicted shear change is wrong at 5.5–6 H at two heights.
The measured U and V profiles disagree substantially above 0.5 H.

The [shear-layer comparison](../../implementation/voxel-shear-growth.md)
finds a deficit in width by 1 H. A traveling inlet disturbance changes
the temporal shear too little to recover the missing peak. A positive
scalar eddy viscosity gives the wrong normal stress sign at 42 of 119
measured locations across the tested gradient stencils.

The [quadratic stress study](../../implementation/voxel-quadratic-stress.md)
reduced joint stress error from 64.7% to 37.3% on the same baseline
flow. Both component errors improved at seven stations on eight runs.
Instantaneous forces balance including the wall and inlet reactions.
The shear at the measured peak remains 43% low.

The [coupled comparison](../../implementation/voxel-coupled-stress.md)
improved reattachment and worsened U RMS error across ten pairs.
Keep linear SST as the default. Investigate why the weak curl of the
modeled shear differs in sign from the measured field above the wake.
Keep turbulent cut-wall loads outside the validated scope.
See the [open questions](issues.md).
