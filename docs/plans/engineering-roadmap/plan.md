# Engineering CFD roadmap

Active. The goal is physically credible CAD flow simulation with a usable
native workflow and repeatable validation. The starting point is the
[previous bracket study](../../implementation/voxel-wall-refinement.md).
The integration owner maintains the plan, [issues](issues.md),
[execution record](execution-ledger.md), shared documentation and
acceptance checks from current state. Work in the existing checkout
without staging unrelated changes. Independent contributors own only
the assigned implementation and local tests.

## Sequence and acceptance

1. **Active.** The [interface study](../../implementation/voxel-interface-momentum.md)
   covers paired advection, mean normal pressure correction and pressure
   work on fixed and growing grids. [Shared viscous stress and coupled
   inlet initialization](../../implementation/voxel-interface-viscosity.md)
   are available for numerical comparisons. [Subface pressure and
   viscosity](../../implementation/voxel-subface-pressure.md) and
   [balanced inlet growth](../../implementation/voxel-growth-momentum.md)
   address velocity variation and the full-coverage transfer jump in
   the measured cases. Pressure work and external stress budgets
   remain open. Check convergence against the physical outputs.
2. **Active.** Single-block refinement supports homogeneous open flows.
   Extend this to multiple blocks and levels, including synchronized
   pressure and conservation, heat and multiphase transport.
3. **Active.** Wall distance, dimensionless spacing and a
   [shifted planar study](../../implementation/voxel-wall-alignment.md)
   are available. [Inclined and concave wall tests](../../implementation/voxel-wall-oblique.md)
   quantify force and dissipation error. The [transient plate](../../implementation/voxel-wall-transient.md)
   exposes a large grid alignment error. [Experimental planar traction](../../implementation/voxel-planar-traction.md)
   reduces that error but leaves substantial sensitivity to startup,
   spacing and corners. Check coupled transient drag and pressure
   before adding roughness and wall functions. Keep estimates
   separate from forces applied in the momentum equation.
4. Implement and verify k-omega SST, WALE LES and hybrid methods,
   including inlet data and near-wall consistency.
5. Establish application-specific engineering validation for loads,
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

The integration owner will separate startup error from late-time
pressure and skin friction in the open bracket. Test both wall methods
with a controlled inlet ramp and a matched abrupt start. Compare forces,
pressure loss, integrated impulse and local shear on identical physical
intervals at several grid spacings and timesteps. Keep the existing
0.1 m/s startup reproducible. Close the momentum budget at the openings,
including viscous and pressure traction, and compare against a smooth
channel with known time-dependent flow before using the new operator
as a default. The [open questions](issues.md) track pressure work,
resolution and the remaining interface tests.
