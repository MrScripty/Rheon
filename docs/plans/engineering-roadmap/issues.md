# Open engineering questions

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

## Outstanding

1. **High priority for wall loads.** For the [open bracket](../../implementation/voxel-bracket-resolution.md)
   the 96³ to 128³ change in mean inner shear drops from +96.32%
   to −7.15% with planar traction. Total impulse changes by +28.46%
   using the new method, while the two methods at 128³ predict
   0.38944 and 0.93119 mN·s. Compare smooth and abrupt startup with
   matched boundary histories per grid. Check shear and pressure
   separately after startup, including dissipation, peak errors
   at sharp edges and the sensitivity of mixed-phase fallback.
   The plate experiments do not resolve unsteady CAD drag or predict
   error on inclined surfaces. Recording support and desktop selection
   are deferred pending an accepted numerical model.
2. **High priority for pressure work.** Test a pressure transfer whose
   divergence and pressure gradient are adjoints across the interface.
   Measure changes in trace work, surface force and fluid reaction.
   Quantify iteration cost on stretched cells and convergence in
   time and spacing. Extend the smooth viscous mode test in time.
   The 120-step bracket checks give numerical comparisons only.
3. **High priority for open flows.** Include pressure and viscous
   traction at physical openings in a complete impulse budget. Test
   the moment constraint with nonuniform pressure openings, flow
   reversal, partial expansions and general orientations. Report
   unobtainable components where the new shell has no admissible
   correction. Check the pressure reaction separately from the free
   residual. These experiments supply no physical acceptance bound
   for CAD loads or a turbulence closure.
