# Wall distance and dimensionless spacing in a cut-cell flow

Use the wall export to check where the velocity stencil samples the fluid
and how far that point is from the surface in viscous units. The optional
cell field serves a different purpose. It locates the closest physical
no-slip surface to each wet Cartesian cell centre.

## Find the peak in the desktop

1. Select **Open bracket**, then **Simulate contents**. The short
   Water/Air example completes two intervals.
2. In **Results**, read **Wall spacing · y+**. It shows an area-weighted
   mean, the largest y+ and, for a positive peak, its position, normal
   spacing and friction velocity. The position is the wall patch centroid.
3. Select **Peak y+** in **Load history**. Click a segment to inspect its
   step or use the timeline. Select **Mark peak y+** above the 3D view.
   Select it again to clear the marker. **Mark peak shear** switches to
   the largest tangential stress, which can occur on a different patch.

![Step two of the 8³ bracket run with a peak y+ of 37.2498 marked on the solid and the y+ history selected in Results](../native-app-review/bracket/wall-spacing.png)

The desktop samples each accepted step during the viscous update,
before the final pressure projection. The CSV below uses the endpoint.
In a run starting from rest, the first viscous update can see zero
shear even when the endpoint already has flow. Zero and unavailable
peaks have no marker. The history plot requires a defined peak for
every interval. Rerun a saved setup to see this diagnostic in playback.
The archive retains integrated loads.

## Inspect a bracket run

From the repository root, run the following commands in one shell.

```bash
mkdir -p .generated
out=$(mktemp -d .generated/wall-units.XXXXXXXX)
cargo run --locked --release --no-default-features --example voxel_wall_refinement -- \
    cpu-mg 16 2 --two-way --momentum=incremental --steps=6 \
    --wall-units-csv="$out/samples.csv"
echo "$out/samples.csv"
```

The [refinement example](../../examples/voxel_wall_refinement.rs) exports
the fine grid in a nested run and the uniform grid otherwise. The
[single-grid example](../../examples/voxel_cut_cell.rs) also accepts
`--wall-units-csv=FILE`. Choose one wall output and a fresh path. Check
that the command succeeds and reports the completed row count.

Each row describes one wall patch at the accepted endpoint. Alongside the
geometry and operator traction, the file gives the zero-based sample
indices `sample_i`, `sample_j`, `sample_k`, the perpendicular distance in
metres, friction velocity in m/s and dimensionless `y_plus`. The printed
mean weights each defined value by its patch area. Use `defined_area_m2`
to check coverage. A blank `y_plus` denotes zero dynamic viscosity.

In a CPU run of the command above, all 2,090 patches had defined y+
at 0.0625 s. They covered 1.4198 m². The area-weighted mean was
1.37462 and the peak was 1.97330. These values describe the endpoint
of this short run. They provide a check on the export and its units.

## How to interpret the sample

For the default [viscous operator](../../src/voxel_material/viscosity/cut.rs),
the velocity at a fully wet cell centre comes from averaging the two
staggered faces for each component. The outward unit normal is **n**,
the patch centroid is **c**, and the sample centre is **x**. The spacing
is `y = n · (x − c)`. The nearest point on the entire mesh can belong to
another face, particularly near edges and corners. Always use the
reported spacing for this patch.

With [planar traction](voxel-planar-traction.md) enabled, a blend uses
the weighted distance to the cut and full cell centres. The cut
distance is bounded below by zero. The CSV and Rust field
`normal_distance_m` give the resulting distance used for y+.
`sample_distance_m` still locates the first fully wet sample.
The area summaries use the same effective spacing as the individual
patches at the corresponding stage.

For [wall strips](voxel-wall-strip-coupling.md), check the refinement
fractions in `strip_fraction_x`, `strip_fraction_y` and
`strip_fraction_z` in the units CSV. Two refined tangents give
`wall_stencil=strip`. With any partial coverage the label is
`strip-partial`. Each contributing refined column uses half the first
sublayer thickness. The reported spacing is the greatest contributing
distance, including the fallback when it supplies part of the force.
The fully wet anchor can be much farther from the wall.

Following the [flat plate wall-unit definitions](https://tmbwg.github.io/turbmodels/flatplate_val.html),
compute friction velocity `uτ = sqrt(|τ| / ρ)`, kinematic viscosity
`ν = μ / ρ` and `y+ = y uτ / ν`. Here **τ** is the instantaneous
tangential traction evaluated with the same operator used by the
momentum update. Pressure is excluded. Interval loads combine the explicit
viscous sample and any integrated wall-strip reactions. The optional quadratic shear fit is a separate
reconstruction.

Density and dynamic viscosity use the same volume-fraction weighting
as the solver in the patch's adjoining wet cell. In a mixed cell the
result describes effective properties. It cannot distinguish the two
individual fluid boundary layers. With positive viscosity and zero
traction, both friction velocity and y+ vanish. At zero viscosity the
diagnostic still seeks the geometric sample and reports zero traction
with undefined y+. If no full visible cell is available, the sample
returns `UnresolvedWallSample`.

A small y+ at rest or near a stagnation point says little about grid
adequacy. Check the developing flow, gradients, loads and sensitivity
to mesh refinement. These diagnostics do not activate a turbulence
closure, wall function or surface roughness correction. The
[bracket stress study](voxel-validation.md#endpoint-stress-on-the-simulated-bracket)
shows how surface stresses can vary with grid spacing. See the
[open bracket grid and timestep checks](voxel-bracket-resolution.md)
for a case with mean y+ below one and unresolved shear.

## Rust API

- `report.viscosity.cut_wall_shear.and_then(|s| s.y_plus)` gives the
  interval's `CutWallYPlus` summary used by the desktop. The existing
  shear pass accumulates it without a second sample search or patch
  allocation. `defined_area_m2` excludes inviscid patches. Compare this
  with `total_area_m2` before interpreting the mean. If no patches have
  positive viscosity or the summary exceeds the numerical range, the
  spacing is unavailable.
- `state.cut_wall_units()` streams `Result<CutWallUnits, VoxelMaterialError>`
  in geometry order without a patch array. Grids without a cut surface
  return an empty iterator.
- `state.cut_wall_cubic_estimates()` reports the matched endpoint shear
  alongside an optional [cubic estimate](voxel-wall-alignment.md) for
  smooth axis-aligned walls. The cubic estimate does not enter y+.
- `state.wall_distances(limit_bytes, cancelled)` returns an owned
  `WallDistances` for a physical cut grid. Use `flow.fine_wall_distances`
  for a partially refined grid so the calculation has access to the
  parent domain. A direct partial-child request returns
  `UnsupportedWallRefinement`. A grid without a cut mesh returns
  `IncompatibleSolidGeometry`.
- `field.distance_m([i,j,k])` returns the unsigned distance in metres
  or `None` for a dry cell or out-of-grid coordinate. A partially wet
  cell can have its centre on the surface or inside the solid. The
  sample position is the geometric grid centre even in those cells.
  Use `field.geometry()` to identify the sampling grid. Recompute after
  growth, remeshing or boundary changes.

The [field calculation](../../src/voxel_material/wall_units.rs) queries
the [source triangle hierarchy](../../src/mesh_collision/distance.rs)
and the no-slip exterior planes. It tests finite faces, edges and
vertices. Tree nodes farther than the current minimum can be skipped.
Periodic axes include copies of the mesh one period away. The whole
mesh lies inside the box, so each query needs only its original point
and the translation toward the opposite side along each periodic axis.
Open faces, slip walls and artificial refinement planes contribute no
wall. The fine-grid method uses the parent's full periods and no-slip
planes even when the block stops short of those planes.

The limit covers the new field's managed array, including reserved
capacity. One binary64 element per Cartesian cell takes 16 MiB on a
128³ grid. The input mesh and its hierarchy already belong to the
simulation. Traversal uses bounded stack space. A failed budget check
or cancellation returns an error without publishing a partial field
or modifying the flow. The field and patch diagnostics run on the host.

## Reproduce the checks

```bash
cargo test --locked --no-default-features --test voxel_wall_units_contract
cargo test --locked --no-default-features --lib voxel_material::viscosity::cut:: -- --include-ignored
cargo test --locked --features desktop --bin rheon-desktop bracket_wall_spacing_follows
```

The [integration tests](../../tests/voxel_wall_units_contract.rs)
compare centres against analytic rectangular, oblique and reentrant
surfaces. They include periodic images, a shifted anisotropic grid,
opposite windings, physical walls outside a nested block and rejected
queries. A separate check reconstructs tangential velocity directly
from MAC faces and tests the resulting shear and wall units for two
pure fluids, a mixture and zero viscosity.
