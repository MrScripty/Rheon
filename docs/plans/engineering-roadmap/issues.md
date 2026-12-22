# Open engineering questions

## Why does the submerged cup capture less gas on a finer grid?

The [water and air study](../../implementation/voxel-geometric-transport.md)
found 30.38 L inside the cup at 12 cells/m and 14.64 L at 24 cells/m
at 0.5 s. Halving the time step caps preserved the discrepancy.
The fine grid placed 10.24 L more below the rim and 5.49 L more
outside. Removing the cup still left a 10.08 L difference in the
same region at 0.4 s despite similar centroid heights.

At 36 cells/m the original cup inventory returned to 21.02 L. The
[sphere controls](../../implementation/voxel-rising-gas.md) reduced
the range across all grids from 15.73 to 5.03 L. Surface tension had
a much smaller effect. The gas above the initial surface and the
submerged charge share one fraction field, so simple totals by
height lose the identity of the charge as it rises. Separate a timing
shift from a change in final captured gas using a conserved tag.
Gas compression and contact angles on immersed solids remain open.

## How sensitive is drainage to the wall shape?

Carrying the orientation of a stretched wall layer fixed a trapped
corner wedge in the analytic test and removed most of the 2.068 L
residual in the stepped bowl. The late film still varies with time
step size. The polygonal control has a thicker exterior flare and a
different initial volume. Match geometry and resolve small apertures
before using it to assess spatial accuracy or discharge timing.

## What the first comparisons established

- The [matched clock study](../../implementation/voxel-wall-refinement.md#matched-timestep-study)
  reproduced the −1.018 mN short-step discrepancy on a fixed block.
  The uniform grid gave −0.224 mN. Refreshing pressure reduced the fixed
  discrepancy to −0.193 mN. The remaining difference includes uniform
  discretization error. The sign and size of improvements vary by step.
- The [open-flow tests](../../../tests/voxel_open_refinement_contract.rs)
  cover prescribed speeds, pressure references, phase compatibility,
  backflow, composite budgets, local subcycling and growth.
- The [wall diagnostics](../../implementation/voxel-wall-units.md)
  distinguish cell-centre distance from the normal spacing at the
  actual shear sample.
- The [advection checks](../../implementation/voxel-interface-momentum.md#how-the-momentum-transfer-works)
  now cover incoming and outgoing impulses, counterflow, constant traces
  and a three-component edge and corner case. Hydrostatic tests caught
  a missing gravity term in the fine velocity used for strain. The
  corrected operator passed after balancing that term.
- The [pressure audit](../../implementation/voxel-interface-momentum.md#pressure-force-and-work)
  measures the impulse of the adjacent half volumes and the work
  associated with actual subface velocities. Optional iterations reduce
  the mean residual in the measured flows. They leave a work contribution
  from pressure and velocity variation within each tile.
- [Shifted planar walls](../../implementation/voxel-wall-alignment.md)
  distinguish derivative reconstruction error on prescribed smooth flow
  from the large changes observed on the simulated bracket.
- [Shared stress](../../implementation/voxel-interface-viscosity.md)
  checks impulse, dissipation, prescribed work, explicit stability,
  hydrostatics and the finite velocity update. A separate generation-zero
  inlet exchange reduces the initial velocity mismatch in the bracket
  comparisons. Either change in isolation can worsen the force history.
- [Inclined and concave wall checks](../../implementation/voxel-wall-oblique.md)
  quantify a remaining bias in applied traction even when both the
  discrete work and reaction checks pass.
- The [subface comparison](../../implementation/voxel-subface-pressure.md)
  measured pressure and viscous work together. Free viscous offsets
  removed nearly all signed normal constraint work on the tested
  cases. The pressure trace still carries work after the impulse
  residuals converge. Matching a uniform load can improve even while
  the peak discrepancy against the fluid reaction increases.
- [Opening transfer](../../implementation/voxel-growth-momentum.md)
  ties the streamwise jump to the first moments of the old rates.
  Constraining those moments from initialization and pairing newly
  refined outlet fluxes reduced all components below 10⁻¹⁴ N·s in
  the three bracket fixtures. Force agreement was slightly worse in
  the small expanding case. The unconstrained method remains available.
- [Evolved plate flow](../../implementation/voxel-wall-transient.md)
  underpredicts shear impulse by up to 38.69% even at N = 64. The
  momentum integral closes despite this error. [Planar traction](../../implementation/voxel-planar-traction.md)
  reduces the worst error to 5.99% at N = 64. The three growing grids
  differ by less than 0.05% in X force history from matching 128³ runs.
- The [startup and opening audit](../../implementation/voxel-inlet-startup.md)
  compares abrupt and ramped histories on four grids and two timesteps.
  At 128³ with a 1 ms step, the reported full-cell impulse during
  the ramped hold differs from the fluid reaction by 3.772 µN·s.
  Accounting for staggered pressure, viscous reactions and advective
  transfers explains the difference. The reported surface load still
  requires a spatial convergence study.
- The [developed pressure ends](../../implementation/voxel-inlet-startup.md#straight-channels)
  match the periodic laminar control in straight channels. Reservoir
  ends remain the default. Neither test establishes the right end
  condition for a duct with flow separation near its openings.
- [Interval-mean transport](../../implementation/voxel-integrated-inlet.md)
  delivered 0.900 L at both timesteps. At 128³ the absolute change in
  startup viscous impulse under step halving fell from 9.55% to 0.28%
  for full cells and from 8.30% to 1.04% for planar traction. The
  [face comparison](../../implementation/voxel-bracket-faces.md)
  separates the cell pressure, linear reconstruction and explicit shear.
- The [nested budget](../../implementation/voxel-composite-momentum.md)
  accounts for partial openings, growth and interface forces in 31
  matched runs. The largest unexplained X impulse was below 2 × 10⁻¹⁶ N·s.
  The capped 64³ parent held the peak hold drag gap below 0.020 mN
  against uniform 128³. Mean surface drag and inferred reaction on
  that reference still differed by 0.214 mN.
- The [alignment study](../../implementation/voxel-bracket-alignment.md)
  measured all three translation axes at matched accepted times. At
  128³, half-cell Y and Z shifts changed planar hold drag by +0.025
  and −3.053 mN against the whole-cell controls. The first figure
  includes cancellation between pressure and shear.
- [Local wall refinement](../../implementation/voxel-wall-strip.md)
  reduces the worst 128-interval ramp and hold shear errors to 0.489%
  and 0.497% on the isolated plate. For impulsive flow both the depth
  of the strip and the initial timestep affect final stress. Pressure
  work and loss balance in the steady profile.
- The [coupled wall operator](../../implementation/voxel-wall-strip-coupling.md)
  passes independent impulse and work checks with both tangents on
  every signed axis. Finite-plate errors still reach 2.97% in the
  final ramp-and-hold shear and 5.97% in impulsive endpoint shear
  at N = 128. On a separate compact field, the 128-interval wall
  impulse differs by up to 3.36%.
- The [prescribed projection checks](../../implementation/voxel-pressure-response.md#prescribed-velocity-control)
  recover affine pressure at extreme cut fractions on both backends.
  A blocked endpoint leaves half the local cell mass without a normal
  velocity update. The resulting momentum estimate differs predictably
  from pressure at the wall even for the affine solution.

## Outstanding

1. **High priority for wall loads.** For the [open bracket](../../implementation/voxel-bracket-resolution.md)
   the 96³ to 128³ change in mean inner shear drops from +96.32%
   to −7.15% with planar traction. Total impulse changes by +28.46%
   using the new method, while the two methods at 128³ predict
   0.38944 and 0.93119 mN·s. With a 6 ms ramp at 1 ms steps, planar
   hold drag changes by +28.73% from 96³ to 128³ despite a −4.28%
   change in endpoint inner shear. With interval means, hold drag
   still changes by +27.42%. Upstream pressure contributes +7.61 mN
   and cap shear +3.93 mN of the +16.51 mN change. Matching the upstream
   wall fraction still leaves +6.41 to +6.75 mN of pressure force change
   on that face. At 128³, six refined layers in each direction would
   overlap on 530 Z-velocity columns. Excluding both sides of each
   conflict leaves transverse coupling and partial fallback. With
   three refined parents, 40,658 columns cover 87.39% of the
   two tangential areas. Hold drag changes by 10.22% between 96³
   and 128³, or 10.14% at half the step. The upstream face accounts
   for 3.786 mN of the 6.526 mN difference at 1 ms. Matching that
   face within the cell leaves 3.103–3.189 mN. The [pressure study](../../implementation/voxel-pressure-response.md)
   traces +1.550 mN to traction on the X-facing walls and +1.370 mN
   to cap traction on the centred grids. At 128³, the unrefined
   portions of X-facing walls cover 12.04% of their tangential area
   and contribute 44.90% of that group's direct pressure response.
   The [edge study](../../implementation/voxel-wall-regions.md) raises
   coverage to 94.63% at 128³. The hold drag change falls to 7.28%
   and remains 7.25% when halving the time step. With matched upstream
   placement, the pressure change on that face is 2.264–2.306 mN.
   The direct contribution from conflicting columns is small in this
   geometry. With [fixed physical depth](../../implementation/voxel-wall-depth.md)
   of 7.8125 mm and matched nominal layer spacing, the hold drag
   change is 7.36%. The compact plate shows that a final acceleration
   increment can increase endpoint stress error even as the applied
   impulse converges. [Including acceleration in both wall stages](../../implementation/voxel-wall-forcing.md)
   changes the final force error from +26.18% to −1.39% on the
   128³ compact plate while impulse error rises from +1.95% to
   +2.13%. On the bracket it reduces time-step sensitivity, leaving
   a 3.50 mN pressure contribution to a 4.705 mN change in hold drag
   from 96³ to 128³. Inferring pressure force from the actual
   momentum update leaves a 3.46 mN increase. The
   [whole-object response](../../implementation/voxel-pressure-balance.md)
   attributes 2.614 mN of the change to direct wall terms, 0.319 mN
   to internal strip transfer, 0.690 mN to other viscous terms and
   −0.165 mN to transport. For a known linear pressure, the difference
   between the applied and exact reactions is accounted for by wet
   half volumes at blocked faces. Test a velocity mass and flux treatment
   that preserves hydrostatics, uniform acceleration, viscous work and
   momentum. A scalar multiplier on the gradient alone would change
   those balances.
   The [wall footprint study](../../implementation/voxel-wall-footprint.md)
   found that the refined and fallback wall terms change by several
   mN in opposite directions at 128³. The
   [graded wall test](../../implementation/voxel-graded-wall.md)
   reduces the impulse error on the plate. The
   [first wet cell study](../../implementation/voxel-first-wet.md)
   confirms decreasing RMS speed and shear errors for all matched
   increases of wall-normal voxel density. Raising the layer minimum
   alone sometimes increases normal velocity or first-cell speed error.
   The [pressure work test](../../implementation/voxel-pressure-work.md)
   accounts for the blocked halves in the reaction and finds that
   the aperture force alone leaves near-wall currents at rest.
   The [gravity study](../../implementation/voxel-hydrostatic-pressure.md)
   preserves the known pressure head but exposes the discrepancy
   between gravity acting on velocity masses and potential carried by
   fluxes. The [wet mass tests](../../implementation/voxel-wet-mass.md)
   rule out moving blocked halves to the opposite face with fixed
   apertures and transpose forces. A six-link flux correction restores
   quadratic reaction in the column test but biases local acceleration
   by up to one third. The [3D projection test](../../implementation/voxel-wet-projection.md)
   confirms that a smaller local acceleration bias can coincide with
   a larger projected velocity error. The coupled balanced rule costs
   16 solves at 128³ and increases startup RMS error at 32³.
   In the [reversing bracket test](../../implementation/voxel-cut-stokes.md)
   the six-link model closed the pressure work balance but raised
   RMS pressure error from 24.41 to 34.49 µPa at 128³. Supplying a
   known divergence-free drive separately nearly removed that penalty.
   A general flow does not provide that decomposition. Keep weighted
   advection open. At 32, 64 and 128/m the ordinary integrator's peak
   velocity error occurred at the outer no-slip wall. The
   [slab control](../../implementation/voxel-cut-stokes.md#isolating-the-outer-wall)
   reduced it with a two-sample wall slope in one dimension.
   The [3D extension](../../implementation/voxel-outer-wall.md)
   checks mixed strain, pressure, transverse gradients and impulse.
   On the unshifted 128³ bracket the velocity peak moved near the
   part. The exterior change left RMS shear error near 8.6%.
   With exact aperture velocities, RMS shear error on that grid was
   8.44% and the 295 nN error in the integrated force far exceeded
   the 0.010 nN error from sampling the exact stress at patch centres.
   The [signed face study](../../implementation/voxel-averaged-traction.md)
   reduced the error from exact inputs to 0.649% at 128³. The
   computed velocity contribution rose to 2.344%. The force error
   grew at 32³ because contributions on opposing faces cancelled
   less. At 128/m, the new plate rule still underestimated mean
   startup shear by 50.32% at 1 ms per step. The
   [three-layer comparison](../../implementation/voxel-wall-transition.md)
   shows large opposing errors in the two impulses controlling the
   first wet mean. Tapering improved that mean in all 16 short-band
   comparisons. The second and third means each regressed in two.
   From 96³ to 128³, the applied pressure response to wall traction
   rose by 2.679 mN for the short tapered band.
   The [independent pressure test](../../implementation/voxel-inlet-inertia.md)
   places five of six prescribed near-wall reactions inside their
   reference intervals at 128³. The deeper Y band is 0.069% to 0.297%
   low. Direct inlet acceleration vanishes in the hold. Which part of
   the remaining grid sensitivity comes from how wall traction evolves
   and which part comes from the pressure response to that traction?
   The [aligned square cylinder](../../implementation/voxel-prism-drag.md)
   now has an independent solution. At 128/m the centered hold
   momentum reaction was 0.34% high with pressure 6.46% low and
   viscous force 13.25% high.
   On the [inclined cut prism](../../implementation/voxel-cut-prism.md)
   at 128/m the surface pressure was 7.74% high. The applied pressure
   was 0.074% low. Two sections next to the outer corners contributed
   4.55 mN of the 8.66 mN surface excess. The
   [fitted field comparison](../../implementation/voxel-prism-pressure.md)
   gives a sampling and quadrature deficit of 5.16 mN. Differences in
   the solved field increase the estimate by 13.82 mN. The experimental
   aperture rule reduces the net error to 6.05 mN but leaves 5.54 mN
   concentrated in these sections. The [corner comparison](../../implementation/voxel-prism-corners.md)
   identifies two shared faces with large velocity errors. Moving
   the part off those faces gives a substantial deficit in cells
   containing two slopes. The [coupled treatment](../../implementation/voxel-prism-wedge.md)
   reduces the hold pressure deficit in the mixed cells at 64/m
   and +¼ cell but increases the deficit within two widths of each
   tip. Actual shear power there in the mixed cells is 1.718 mW,
   compared with 1.688 mW from the mean velocity and 0.662 mW from
   independent mean samples. The [open bracket audit](../../implementation/voxel-bracket-fitted.md)
   now identifies a large face-interior deficit at 128³. With 256³
   and implicit wall strips, the upstream pressure remains 0.824 mN
   low while the summed shear is 0.426 mN high. Test shifted placements,
   longer histories and local pressure and shear peaks. Separate the
   fitted grid's inlet acceleration bias from viscous response.
   Resolve the pressure breakdown on an extreme translated sliver
   separately from the wall reconstruction. Keep the
   normal constraint and blocked transport separate from shear.
   Retain the full-resolution wall control.
   Keep spatial and time refinement independent. Measure bracket
   accuracy separately against a physical reference when available.
   Keep mixed phases unsupported until their mass budgets are verified.
   The plate experiments do not resolve unsteady CAD drag or predict
   general error on inclined surfaces. Recording support and desktop selection
   are deferred pending an accepted numerical model.
2. **High priority for pressure work.** The
   [fine half-mass comparison](../../implementation/voxel-pressure-work.md#pressure-work-at-a-refinement-boundary)
   removes trace work but increases the iteration cost on stretched
   cells and disturbs hydrostatic balance. Matching a uniform reference
   at 32³ did not predict the ranking at 64³ or 128³. Removing the
   transverse gravity head restores rest in the test cases. The
   [tangential transfer](../../implementation/voxel-pressure-moments.md)
   accounts for dynamic pressure variation in a transformed velocity
   description. It leaves work on the stored velocities and can
   impart a net impulse. The [periodic verification](../../implementation/voxel-viscous-decay.md)
   measures both energies and cancels the tangential impulse on a
   single periodic slab. The correction depends on equal masses and
   closed rows. Open ends, interrupted rows and partial wet masses
   still require a conservative construction. Damping fine normal
   velocity deviations improves the local normal error but leaves
   a large transverse error. The [stage comparison](../../implementation/voxel-tangential-transport.md)
   traces this to advection. Affine interpolation can inject energy.
   The skew-symmetric exchange spreads the error farther from the
   interface. The [three-cell exchange](../../implementation/voxel-cycle-transport.md)
   improves the smooth 3D tests and preserves instantaneous power in
   signed counterflow. The normal transport and pressure errors still
   largely cancel. The [pressure study](../../implementation/voxel-pressure-span.md)
   shows how incomplete pressure iteration can offset spatial drag
   error. Full span reduced the velocity difference on the periodic
   bracket but increased the peak drag difference with two passes.
   The [3D pressure study](../../implementation/voxel-matched-pressure.md)
   confirms the short-wave regression on (3,3,3) at 16, 24 and
   32/m. The new mass is positive and its exchanges conserve impulse.
   More passes reduce paired work but leave a vortex error and can
   increase the drag difference. Investigate the stored energy and
   transverse velocity errors before extending this method to open
   boundaries or changing the default.
   The 120-step bracket checks give numerical comparisons only.
3. **High priority for open flows.** Extend the nested impulse audit
   to transport subcycling and multiple blocks. The mean
   speed gives the correct volume but uses a single velocity sample for
   nonlinear transport. Quantify the remaining momentum and energy
   errors for nonuniform inlet histories and changing density. Test
   the moment constraint with nonuniform pressure openings, flow
   reversal, partial expansions and general orientations. Report
   unobtainable components where the new shell has no admissible
   correction. Check the pressure reaction separately from the free
   residual. These experiments supply no physical acceptance bound
   for CAD loads or a turbulence closure.
4. **High priority for turbulence.** In the [channel study](../../implementation/voxel-turbulent-channel.md)
   at fixed bulk speed on 24 × 24 × 16, enlarging the periodic domain
   from 4π × 2 × 2π to 8π × 2 × 3π changed friction bias from −8.23%
   to −40.40% over 8–16 s. Cell widths and perturbation wavelengths
   changed too. In the [matched comparison](../../implementation/voxel-channel-transport.md)
   using 32 × 32 × 24 and 64 × 32 × 36 with equal voxel widths and
   matched waves the difference was 0.54 percentage points over 24–56 s.
   Repeated initial data limit what this says about domain size.
   The [follow-up](../../implementation/voxel-channel-resolution.md)
   includes a second start, two step limits and a common physical filter.
   At 0.977 ms step size the coarse variance averaged over the channel
   was twice the value measured after filtering the fine solution.
   One-point DNS data alone cannot predict the filtered variance. Check
   a third time step and near-wall refinement before attributing the
   remaining difference to WALE. For [SST](../../implementation/voxel-sst-channel.md),
   a small equation residual can coexist with a large kinetic energy
   error. The [plate study](../../implementation/voxel-sst-plate.md)
   checks prescribed turbulence, backflow and the work of the staggered
   stresses. At 160 layers the friction deficit is 22.49%. Only 3.74
   points are explained by applying the wall formula to the sampled
   DNS profile. A zero-k control also shows increasing friction error
   from 24 to 72 layers. The [downstream inlet](../../implementation/voxel-plate-entrance.md)
   recovers decreasing error under joint refinement in that control.
   On the 36 × 48 grid, omitting incoming transverse momentum raises
   friction error from 0.304% to 3.492% RMS. The
   [developing turbulent case](../../implementation/voxel-sst-developing.md)
   now admits k and ω profiles at each opening. Changing only k at
   entry from half to double its nominal value shifts the first
   friction deficit from 29.69% to 20.20%. In centered runs a strong
   alternating V appears even at small divergence. Distinguish
   resolution, pressure opening and transport effects. Compare
   against the limited linear option before relying on interpolated
   velocities. The [step reference](../../implementation/voxel-backstep-reference.md)
   supplies measured shear and pressure and a separate code comparison.
   The [aligned step](../../implementation/voxel-backward-step.md)
   now checks distance, scalar diffusion, production and reactions
   on full-cell walls. At four cells per step height the mean return
   to forward flow moves from 5.96 H to 5.23 H between seconds 21–30
   and 71–80. A smaller assumed turbulence length produces a plausible
   early location with severely underestimated shear. Check the incoming
   near-wall layer, spacing, span and statistical stability independently.
   Turbulence transport across grid interfaces and cut CAD wall stresses
   remain open.

5. **Retain near-wall resolution in 3D.** The [graded channel](../../implementation/voxel-sst-layers.md)
   separates discretization error from differences with DNS.
   Transferring a resolved profile into a uniform duct preserves
   the scalar rates but loses the variance of the streamwise
   velocity inside a coarse panel. Equal face counts and continued
   end shear retain the discrete channel equilibrium. Coarsening
   changes the gradient at the wall. The [layered 3D solver](../../implementation/voxel-layered.md)
   retains the actual Y widths, separates the work of the end
   traction from dissipation and verifies momentum on all axes.
   At fixed first layers the slip lid still changes the developing
   plate pressure and friction. The [pressure opening](../../implementation/voxel-pressure-top.md)
   handles simultaneous inflow and outflow. The new [turbulent
   plate](../../implementation/voxel-graded-sst.md) reaches 3.90% and
   3.24% friction deficits at 128 × 128 × 4, with a 28.06% error in
   k at the first station. Check the sensitivity to inlet ω and
   turbulent transport. The [graded step](../../implementation/voxel-layered-step.md)
   now solves pressure on the wet cross-section. Over seconds 71–80,
   the 72 × 108 × 4 donor result at g = 3 returns to forward flow
   0.506 H early. Its velocity error at 6 H exceeds that on the
   coarser grids. Changing the prescribed inlet length scale also
   moves reattachment. [Limited momentum transport](../../implementation/voxel-graded-transport.md)
   improves pressure but leaves a larger streamwise velocity error.
   In the [inlet comparison](../../implementation/voxel-inlet-gaps.md)
   all 16 Y refinements improved reattachment and pressure, yet all
   worsened U at 6 H. The [matching layer comparisons](../../implementation/voxel-graded-shear.md)
   show a remaining deficit across whole layers. At 4 H the strongest
   modeled covariance in the 20/64 limited momentum case occurs 0.3 H
   above the measured peak. At 6 H the peaks align but the downward
   transport of momentum by the mean flow is too small. The
   [regional balances](../../implementation/voxel-graded-balance.md)
   now close at every step. At half height from 4 to 6 H the solver
   gives a downward speed of 37.8 mm/s. Measured V gives 97.0 mm/s,
   while continuity applied to the measured U profiles gives 65.0 or
   73.0 mm/s depending on the assumed gap profile. Above that gap,
   [intermediate profiles](../../implementation/voxel-wake-sections.md)
   place a large discrepancy in downward transport at 4–5 H. From
   5.5 to 6 H all 16 cases predict a decrease in shear at half height
   and at the lip level, while the measurements show an increase.
   The [upstream comparison](../../implementation/voxel-shear-growth.md)
   places the width deficit by 1 H. A persistent traveling vortex
   hardly changes the mismatch between measured normal and shear
   stresses and the best local scalar viscosity fit. The
   [quadratic law](../../implementation/voxel-quadratic-stress.md)
   corrects the sign of the normal difference near the measured
   peak but predicts only 6.87 mPa of 12.02 mPa shear there. It has
   passed a spatial work check on fixed fields. The
   [coupled study](../../implementation/voxel-coupled-stress.md)
   closes the kinetic budget in all ten pairs but increases U RMS
   error in every final window. The stress gradient mismatch remains.
   Broadband inlet fluctuations, span and sampling convergence,
   layers ending inside the fluid and coupling to cut walls remain open.
