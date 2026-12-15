# Where upstream pressure comes from

The [open bracket](voxel-wall-strip-coupling.md#run-the-bracket) has a
3.786 mN increase in mean upstream pressure force between 96³ and 128³
during the 6 ms hold. The direct response to wall traction contributes
+3.563 mN. Other viscous terms contribute +0.437 mN and advective
transport contributes −0.213 mN. Halving the timestep leaves the same
pattern. All values refer to one pressure force in the flow direction
on the negative X face. They exclude shear from the reported load.

This decomposition measures the contributions to each accepted pressure
solve, with the actual velocity history and coefficients of that run.
Changing the wall law would also change subsequent velocities. The
numbers cannot predict that experiment or give a physical error bound.
The 6 ms hold is transient. The model fluid has density 1 kg/m³ and
dynamic viscosity 0.001 Pa·s. The inlet reaches 0.1 m/s at 6 ms.

The [whole-object pressure probe](voxel-pressure-balance.md) uses the
same response decomposition for the pressure reaction inferred from
the momentum balance. It has a different adjoint and output schema.
Use one target per run.

## Reproduce a run

Run at the repository root with a fresh directory. The checker needs
the supplied bracket, a uniform grid, an interval-mean inlet ramp from
rest and a step boundary at the end of the ramp.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
out=$(mktemp -d)
target/release/examples/voxel_wall_refinement cpu-mg 32 uniform \
    --inlet=.1 --ramp-s=.006 --integrated-inlet --wall-strips=32 \
    --steps=12 --end-time=.012 --pressure-response-csv="$out/response.csv" \
    --history-csv="$out/history.csv" --budget-csv="$out/budget.csv" \
    --patch-loads-csv="$out/patches.csv" --wall-units-csv="$out/units.csv" \
    > "$out/solver.log"
python3 -B tools/bracket_response.py "$out" > "$out/summary.json"
```

For CUDA use `--features cuda,parallel` and `cuda-mg`. Repeat at 32, 64,
96 and 128 cells per axis and replace `--wall-strips=32` with
`--planar-traction` for the control. On the two finest strip grids also
use `--steps=24`. The four placement runs use 12 steps and
`--translate-cells=X,0,0` with the shifts below.

The [checker](../../tools/bracket_response.py) reads four files. It
compares clocks, opening data and momentum balances, checks the geometry
and pressure integrals against the patch export and recomputes the signed
residual. It reports means weighted by each accepted timestep. Only
the solver has the intermediate velocity fields. The checker cannot
independently recover each stage from final pressures. The optional
`units.csv` supplies the area fractions used below.

## One solve at setup

For a stationary cut mesh with one pure liquid or gas, select one force
component and a fixed group of patches. For example, the bracket uses

```rust
simulation.enable_cut_pressure_response(
    Axis::X,
    |wall| wall.area_vector_m2[0] < 0.,
    || false,
)?;
```

A matching pressure opening anchors the pressure. All incoming reservoirs
must have the same phase as the fluid. Select patches with a nonzero
combined pressure functional. This diagnostic supports a single grid,
ordinary retries and fixed geometry. It excludes surface tension, local
transport subcycling, miscible diffusion, adaptive step doubling and
nested grids. The optional response appears in the accepted
`VoxelMaterialStepReport` only. Recordings do not store it.

Write the integrated projection as `L p = B u* / dt + b`. For a face
pointing from cell i to j, B puts −A in row i and +A in row j. A is the
open area. L couples those cells with conductance `A / (ρ h)`. Open
pressure planes use distance h/2 and contribute the prescribed pressure
times the conductance to b. Using integrated rows preserves symmetry,
including in cut cells.

The [pressure reconstruction](../../src/voxel_material/solid_load.rs)
uses Cartesian cell samples with centred or one-sided slopes across
open faces. Transposing this same operation with patch weights equal
to minus the selected area-vector component gives a cell vector c.
The force on the solid is `cᵀ p`. Solve `L λ = c` with the configured
[pressure backend](../../src/voxel_material/pressure/adjoint.rs) once.
The face weights are `W = Bᵀ λ`, or `A (λⱼ − λᵢ)`, taking an absent
cell's value as zero. High periodic copies have zero weight. For a
velocity increment, `Wᵀ Δu` gives the pressure impulse in N·s. Retrieve
each component in MAC order with `cut_pressure_impulse_weights(axis)`.

This reuses the pressure workspace and stores a host face field plus
patch indices. In the centred 128³ strip run the reported host payload
rose from 990,412,184 to 1,041,342,600 bytes. Device payload stayed at
407,147,008 bytes. Each enabled step makes extra host reductions and
visits the cut traction rows. The default does not allocate these
weights or perform the auxiliary solve.

## Read the response

The [report](../../src/voxel_material/step/response.rs) uses N. The
[CSV](../../examples/support/bracket_response.rs) expands each array
into X, Y and Z columns. Sum all three entries of each stage before
interpreting the scalar force. In particular, large opposing terms in
the old divergence can nearly cancel.

| Field | Contribution to the selected pressure force |
|---|---|
| `prescribed_n` | `λᵀ b` from pressure openings |
| `prior_n` | `Wᵀ u / dt` from the last accepted velocity |
| `transport_n` | Advected velocity minus the actual transport input, including any interval-mean sample, weighted by `W / dt` |
| `viscosity_n` | All velocity changes during viscosity weighted by `W / dt` |
| `forcing_n` | Gravity on active faces weighted by W |
| `inlet_n` | Change of prescribed normal speed between endpoints weighted by `W / dt` |
| `residual_n` | `force_n` minus all six terms above, including both solve errors |

A second view splits `viscosity_n` by the normal of the **source wall**.
The pressure force still acts on the originally selected patches.

- `strip_wall_n` is the direct impulse at the first layer of each
  refined column. A tangential impulse J per unit area on the solid gives
  `−J A W₁ / (m₁ dt)` with column footprint A and first parent mass m₁.
- `fallback_n` uses the direct traction on axis-aligned portions outside
  the strips, including partially covered faces. Each explicit strain
  row c of stiffness k contributes `−k (c u) (c M⁻¹ W)` using the actual
  free face masses M. `oblique_n` groups the remaining orientations.
- Sum these three direct terms for the wall contribution. Subtract it
  from the viscous total for all other viscous effects. This includes
  internal transfers and can also include outer boundary terms. The
  bracket uses free-slip transverse boundaries.
- `strip_n` measures the entire implicit update including transverse
  changes, counted once even on shared velocities. Subtract
  `strip_wall_n` to isolate the internal part of that update.

These are overlapping views. Never add the strip or wall subtotals to
the stage sum. Likewise, `force_n − cell_force_n` measures the change
from extrapolation to the wall. It is already in the selected force.

## Measured bracket response

All entries are mean forces in mN. The hold starts at 6 ms and ends
at 12 ms. During this interval the inlet speed is fixed, gravity and
outlet gauge pressure are zero and the prior divergence contribution
is negligible at this precision.

| Grid and wall method | Transport | Direct wall | Other viscosity | Upstream pressure |
|---|---:|---:|---:|---:|
| 32³ strips | 1.225 | 11.541 | 2.451 | 15.217 |
| 64³ strips | 0.934 | 17.392 | 3.779 | 22.105 |
| 96³ strips | 0.866 | 20.400 | 4.554 | 25.820 |
| 128³ strips | 0.653 | 23.963 | 4.990 | 29.606 |
| 96³ planar | 0.906 | 18.906 | 4.659 | 24.471 |
| 128³ planar | 0.662 | 26.369 | 5.047 | 32.078 |

For comparison, during the **ramp**, upstream pressure averages
4,660.956 and 4,671.628 mN on the two finest strip grids. Changing
the inlet speed contributes 4,636.999 and 4,643.202 mN respectively.
This large pressure response on one face need not survive cancellation
when integrating over the complete solid.

The next table gives 128³ minus 96³ during hold. For the last two rows,
[match the upstream wet fraction](voxel-wall-strip-coupling.md#matching-the-upstream-face-within-a-cell)
at zero mean shift. Use 28% of X = −0.72 and 72% of X = +0.28 at 128³
for f = 0.16. Use 72% of X = −0.28 and 28% of X = +0.72 at 96³ for
f = 0.88. Leave the opposite grid centred.

| Comparison | Transport | Direct wall | Other viscosity | Upstream pressure |
|---|---:|---:|---:|---:|
| Planar, 1 ms | −0.244 | +7.463 | +0.388 | +7.608 |
| Strips, 1 ms | −0.213 | +3.563 | +0.437 | +3.786 |
| Strips, 0.5 ms | −0.218 | +3.534 | +0.427 | +3.743 |
| Strips, f = 0.16 | +0.125 | +2.418 | +0.560 | +3.103 |
| Strips, f = 0.88 | +0.058 | +2.703 | +0.428 | +3.189 |

On the centred grids the adjacent cell contribution changes by
+3.071 mN and wall reconstruction by +0.714 mN. With the fractional
controls, reconstruction changes by −0.146 and +0.110 mN. The direct
wall response remains the largest contribution in both controls.

### Which walls matter

The direct wall change at 1 ms separates by source orientation.
Both signs count. Shear along the X-facing walls can affect pressure
through transverse motion even though that shear has no X component.

| Wall normals | Refined wall links | Unrefined traction | Direct total |
|---|---:|---:|---:|
| X | +0.779 | +0.771 | +1.550 |
| Y | +0.550 | +0.093 | +0.643 |
| Z caps | +0.963 | +0.407 | +1.370 |
| All | +2.292 | +1.271 | +3.563 |

The internal part of the strip update changes by only +0.028 mN. This
does not bound the effect of varying strip depth on later wall stress.

Count both tangential components of every patch and weight its area
by each `strip_fraction`. The unrefined share decreases from 19.32%
to 12.61% but its direct contribution rises from 6.192 to 7.462 mN,
or 31.14% of the 128³ direct wall term. On the X-facing walls alone,
12.04% of tangential area supplies 44.90% of that group's response at
128³. The ratio combines the shear, its scatter to the staggered grid
and the pressure weights. It cannot locate the error at a particular
edge. The [wall region study](voxel-wall-regions.md) separates edge
footprints from the extra margin, overlapping columns and other
exclusions. It also tests changing the margin in the solver.

### Cross-checks

The 15 runs comprised 204 accepted intervals and 3,137,976 patch rows.
Every history, budget and patch file matched the corresponding earlier
run without the diagnostic byte for byte. The largest absolute force
residual was 1.72 × 10⁻¹¹ N or less. The largest 32³ CPU versus CUDA
difference in accepted upstream force was below 4.16 × 10⁻¹² N.
These checks establish internal consistency for this case.

For a separate sloped-wall control, omit `--wall-strips=32` and append
`examples/scenes/cut-octahedron.obj` to the solver command. The
bracket-specific checker does not accept this geometry. At 32³ the
436 negative X patches per step have projected area 0.1568 m².
Their integrated pressure force agreed between CPU and CUDA to within
8 × 10⁻¹⁴ N. All direct wall terms went into `oblique_n`. The
[traction tests](../../tests/voxel_wall_strip_contract/response/traction.rs)
independently scatter exported patch stresses back to the staggered
faces and apply their pressure impulse weights. They also recover
the refined column reactions from paired strip and planar runs with
equal incoming velocities.

## Prescribed velocity control

The [independent projection test](../../tests/voxel_cut_projection_contract.rs)
holds the predictor arrays fixed as a cuboid of width five cells moves
along each axis. The 12³ mesh has spacings (1/16, 1/8, 3/32) m. Both
pressure planes match a linear pressure with gradient g of +2, −2 or
+2 Pa/m for the respective axis. Each predictor contains its gradient
impulse, a bypass stream and divergence-free circulation in the two
cut layers. The test uses offsets 1/4096, 1/4, 3/4 and 4095/4096.

For each fluid cell the test reassembles the integrated pressure row
from analytical apertures and checks the corrected velocity and
divergence. Reconstructing pressure to the opposing walls gives the
exact net load per area `−5 g h`. A separate check sums the changes
in staggered normal momentum along a central fluid column. With
outward wall sign s and local wet fraction f, the pressure sample
differs from the wall value by `s g h (f − 1/2)`. The pressure inferred
from column momentum differs by `s g h f / 2` because the blocked face
carries no velocity change for its half of the mass. For X the two
columns give −0.6875 Pa while the reconstructed pressure gives −0.625 Pa.
An accurate linear solve can therefore coexist with a difference between
the two load definitions.

Across 12 CPU and 12 CUDA multigrid projections, maximum pressure error
was below 1.4 × 10⁻¹² Pa, velocity error below 1.2 × 10⁻¹³ m/s and
divergence below 3.3 × 10⁻⁹ s⁻¹. This test uses host assembly through
`MaterialProjectionWorkspace::project`. It isolates the linear operator.
The full bracket runs additionally exercise transport and viscosity.

```bash
cargo test --locked --release --features cuda,parallel \
    --test voxel_cut_projection_contract --test voxel_wall_strip_contract \
    -- --include-ignored --nocapture
python3 -B -m unittest discover -s tools -p 'test_bracket_response.py'
```
