# Findings and follow-up

All measurements and tolerances are documented in the
[validation report](../../implementation/voxel-validation.md).

## E1 · High · Timestep retries · Fixed

The 64³ centered vortex stopped at interval 151 after eight retries, with
a Courant number of 0.503446. Returning the first violating cell hid the
more restrictive cells downstream. The timestep owner now scans regular
grids for a global bound on centered runs. It keeps the previous replay
paths and all independent acceptance limits. A 16-row regression passed
on the first attempt. The full 64³ case subsequently reached t = 10.

## E2 · High · Dissipation in transient vortices · Deferred

The projection stage cost 0.020002 specific energy at 64³ and the peak
loss rate missed the target by 18.48%. The 48³ half-step result passed
only narrowly. The timestep and pressure solver owners should extend the
64³ study to a smaller time cap and test the pressure split before treating
the method as qualified for turbulence. Compare the full decay, peak,
divergence, kinetic energy balance and runtime at matched physical times.
Centered transport remains opt-in. The study establishes a measurable
improvement in peak timing, with no claim of general turbulence accuracy.

## E3 · High · Local corner stress · Deferred

The bracket impulse balance met 1% at 48³ and 64³, but maximum shear
increased by about 48% between those grids. The viscous operator owner
should compare area-averaged stress over a fixed physical region, signed
tractions and a resolved reference on a part with a specified corner
radius before using peak stress as a design quantity. A manufactured
profile verified local convergence on the inside walls. The GUI warns
that peak values can depend on the mesh.

## E4 · Medium · Momentum runtime · Fixed for this study

In the original three-step 128³ run, phase and momentum used 40.57 of
52.05 seconds. This triggered a change to the transport implementation
within the existing CPU worker pool. One and four workers produced
identical fields on an odd periodic grid. The timing comparison in the
[cut-cell notes](../../implementation/voxel-cut-cells.md#centered-transport-at-128³)
uses the same final solver with one and eight workers. The performance
owner should repeat on an isolated host before setting a speed guarantee.

## E5 · Low · Desktop stress during builds · Observed

The existing live emitter lifecycle test hit its 10 s worker deadline
under concurrent builds and simulations, including a filtered retry.
The complete single-threaded desktop suite subsequently passed the test.
The UI test owner should revisit if the deadline fails on an idle machine.
No timeout was relaxed.
