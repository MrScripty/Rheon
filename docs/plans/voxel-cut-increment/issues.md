# Engineering findings

## Resolved

- The prior whole-cell pressure force used the Cartesian face area.
  The aperture controls volume flux, while the velocity projection uses
  the pressure difference divided by face density and centre distance.
  Using either raw area on a fractional staggered mass can unbalance
  gravity. Use the endpoint dual mass divided by face density and centre
  distance as the pressure force coefficient. Both coefficients reduce
  to the existing full-cell value away from the solid.
- A 16³ periodic test first failed sealed pressure compatibility at a
  net sum of 3.064 × 10⁻¹⁷ against a 2.916 × 10⁻¹⁷ rounding budget.
  Retry with the six aperture-weighted signed rates and compensated
  summation. Keep the existing compatibility criterion, pressure solver
  and independent divergence check.
- A two-half-step trial read the midpoint for transport but added the
  initial pressure when reconstructing the second result. Use the same
  starting field for prediction and accumulation. Two repeated pairs
  now match direct steps including solid loads and pressure.
- Pressure history on a newly extended nested grid has no established
  exterior gauge or pressure in the added volume. Start that grid with
  one absolute projection, preserving the transferred velocity field.
- At the default desktop panel width the long selected method hid the
  control label. Stacking the labels above the dropdowns made both the
  selected method and the setting name visible.

## Remaining

- Surface traction is a reconstruction. The global pressure and shear
  reaction is checked independently against a control-volume balance.
  It remains distinct from that integral. Both 16³ and 32³ missed the
  1% internal balance criterion. Peak stress still varies with resolution.
- In the adaptive case pressure impulse remained about 3.3% higher than
  on the uniform incremental grid. The nested block still receives
  prescribed normal rates without sending momentum back. Study two-way
  transfer and a common pressure correction at the coarse/fine interface
  before using it to predict the far wake.
- Open pressure increments require a compatible boundary treatment and
  moving solids require impulse accounting in the moving frame. Neither
  is admitted. The new periodic desktop case keeps the original inlet
  example available. There is no new claim of wake or turbulence validity.
