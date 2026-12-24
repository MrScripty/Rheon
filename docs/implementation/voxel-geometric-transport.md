# Water and air around solid objects

Use `GeometricTank::with_interface_substeps` for fixed geometry or a translating
body frame. For prescribed rigid motion on a fixed grid use
[`MovingCutTank`](#moving-mesh-and-open-flow). In the desktop choose
**Sharp interface · PLIC**. The [Lab adapter](../../tools/lab-overlay/README.md)
creates separate recordings for comparison with the pinned targets. In a
volume-of-fluid calculation a fraction of 0.3 means water occupies 30%
of the **fluid space** inside that voxel. Some partial cells are expected
at an interface. Moving a cell average through each outgoing face can
spread one sharp front over a large part of the domain. The geometric
scheme reconstructs the interface and transports the water in each
swept volume.

## Selecting transport

Construct a fresh `VoxelMaterialSimulation` with the chosen material,
geometry, pressure backend and boundary conditions. Configure any
inlet ramp before wrapping the simulation. The following adapter uses
the same stepping API as the Surrogate Lab interaction recorder.

```rust
use rheon::voxel_material::{GeometricTank, VoxelMaterialSimulation as Simulation};

fn run(sim: Simulation) -> Result<GeometricTank, rheon::voxel_material::VoxelMaterialError> {
    let mut flow = GeometricTank::with_interface_substeps(sim)?;
    let report = flow.step(0.002, |_| false)?;
    let _water_m3 = report.transport.phase_volumes[0];
    let _fractions = flow.state().liquid_fraction();
    Ok(flow)
}
```

For Lab captures wrap the simulation once after selecting the scene.
Use `report.dt` for integrated loads because stability retries can
shorten the accepted interval. Sample `state().time()` to advance to
the next output time. The normal simulation continues to use donor
transport so existing recordings keep their original interpretation.
Pin the new solver and record the phase scheme separately for a new
dataset. Earlier captures and checkpoints describe the older methods.

| Feature | Supported scope |
|---|---|
| Geometry | Empty domain, a floor block, an aligned box, an admitted full-cell mask, or cut cells from an admitted closed triangle mesh or spanning prism. Existing clearance, connectivity and mesh validation apply. |
| Motion | One solid-attached frame with prescribed acceleration or a free body responding to loads. Each translation axis must be periodic. Transverse pressure and velocity openings are allowed. |
| Open faces | Prescribed inlet, pressure outlet and pressure backflow. At least one pressure face in an open domain. For the reversing straight duct use `OscillatingInlet::with_interface_substeps`. |
| Surface tension | Optional constant coefficient on full Cartesian cells, including solid masks. Prescribed static angles apply at outer walls only. Cut meshes require zero surface tension. |
| Forcing | Gravity and configured body motion use `step`. Additional face acceleration uses `step_forced` on fixed or prescribed motion. The caller resamples after a stability rejection. |
| Numerics | Host geometric phase flux with donor momentum. The pressure backend is retained. Face traces reuse velocity scratch space. Wall cells need additional storage. |

Budget `GeometricTank::interface_substeps_payload(sim.state())?` above the
simulation allocation. Each fluid cell touching a closed grid face
needs a cell index and two orientation vectors, 56 bytes on this
64-bit build. Check `flow.allocated_bytes()` for the total after setup.
For the geometric reversing inlet include both this amount and
`VoxelMaterialSimulation::integrated_inlet_payload` above the base
simulation. Ordinary donor runs allocate no wall orientation array.

The translating frame moves with a mask. Add `solid_frame().translation_m`
and `velocity_m_s` for world positions and velocities. Thermal transport,
miscible diffusion, local cut subcycling, refinement interfaces, wall
strips and alternative momentum schemes remain outside this path.
RVM22 records geometric whole-cell runs and RVM23 records fixed cuts.
Older records retain donor transport.

## Moving mesh and open flow

Run this example from the Rheon root with a new destination directory.

```sh
cargo run --release --example voxel_moving_inlet -- --fields bracket-run
```

It translates and rotates a concave bracket through a water front with
a velocity inlet and pressure outlet. The example turns off gravity
and surface tension to isolate transport. Use `--help` for OBJ, glTF
and GLB placement, step count and grid density. The CSV reports accepted
times, inlet and outlet volumes, phase balance and projection residuals.
A completed export contains `manifest.json`. To integrate water from
the native binary64 fields in Python, multiply each fraction by its
available fluid volume. The last coordinate in memory is X.

```python
import json
from pathlib import Path
import numpy as np

path = Path("bracket-run")
m = json.loads((path / "manifest.json").read_text())
shape = (m["sample_count"], *reversed(m["cell_shape_xyz"]))
water = np.memmap(path / "water.f64", mode="r", dtype="<f8", shape=shape)
wet = np.memmap(path / "wet.f64", mode="r", dtype="<f8", shape=shape)
print([np.sum(f * v) for f, v in zip(water, wet)])
```

A voxel can hold separate pure regions with an intermediate display
average. Inspect `fragments.csv`, `apertures.csv` and `connections.csv` for
the individual fluid volumes and paths. Part IDs are local to a pose.
See [the example](../../examples/voxel_moving_inlet.rs) for the Rust API.
For a submerged object start with `MovingCutTank::new_with_fragmented_shell`
or `new_with_fragmented_bodies`. Use `initialize_liquid_half_space` or
`initialize_fragment_fractions` before the first step. Use `step_up_to` or
`step_bodies_up_to` to resample prescribed motion on a shorter interval
if needed. A [free body](voxel-free-body.md) instead follows the fluid
forces. The [live paddle](voxel-live.md#paddle) uses a rigid blade.

This experimental path requires resolved watertight shells with at
least a cell of clearance at exterior boundaries, except at walls that a
solid [may pass through](voxel-wedge-entry.md#solids-that-pass-through-a-wall),
up to four controls
per voxel and up to 16 separated bodies. Use CPU or multigrid pressure.
Periodic axes, surface tension on cuts, deforming objects and collisions
are outside its scope. Unresolved poses can require grid refinement.
Actual flux through open subfaces determines both phase transport and
momentum. The solver keeps inventories separate across walls.

At a flat pipe end the solver can use the wall depth and the phases
visible through each opening to reconstruct a front. The implied
volumes must agree with the stored inventory. When a voxel splits,
each new region receives the phase behind its own openings. The
axial flux correction requires uniform flow moving with the wall.
Aperture clipping tests the original triangles against the face plane
before trimming to a smaller window so a nearly aligned wall cannot
gain a false opening through rounding.

The [pipe regression](../../tests/voxel_moving_cut/pipe_mouth.rs)
checks all 1,000 cells against analytic overlap after each step of a
one-cell translation in both directions. A water slug between pressure
openings takes eight steps. An air slug with a prescribed water inlet
takes sixteen. The sum of absolute volume errors stays below 1e-10
voxel volumes for a slug of 54 voxel volumes. This checks placement
as well as conservation. More general contacts can still lose detail
when several regions rejoin and the solver fits a single plane.

## Initial shape and surface tension

Use [sphere_fractions](../../src/voxel_material/sphere.rs) to integrate
a spherical phase over full Cartesian cells. For a sphere of gas beneath
a water surface, subtract these fractions from one in the submerged
fluid cells. Keep dry solids and the headspace at zero water. The
initializer clips at domain boundaries and does not add periodic images.
It has its own output memory budget. It cannot compute the intersection
of a gas pocket with an embedded cut surface.

The [rising gas study](voxel-rising-gas.md) compares a stepped bubble
with an equal-volume sphere at three resolutions. Repeating a binary
voxel field on a finer grid preserves all its steps. Sampling the same
analytic sphere at each resolution preserves a smooth physical target.
Keep distinct study identifiers for these two initial conditions.

Set `VoxelMaterialPhysics::surface_tension_n_m` explicitly for an
immiscible full-cell run. The default is zero. `MaterialPair::water_air()`
supplies densities and viscosities. Configure any static outer wall
angles before calling `GeometricTank::new`. The existing capillary
force uses the transported fraction and acts before pressure projection.
The angle specifies a curvature boundary condition. It does not fit
the PLIC plane directly or model dynamic contact-line motion.

Ordinary steps respect `tank.capillary_timestep_limit()` automatically.
A forced step beyond that limit returns `VoxelMaterialError::Courant`
before advancing. The capillary wave number is the requested interval
divided by twice the limit, bounded by 0.5. Resample the forcing on
the shorter interval before retrying.

## Numerical method

[Reconstruction](../../src/voxel_material/transport/geometric.rs)
uses neighbors connected by a fluid aperture. It wraps periodic
neighbors and takes one-sided differences near a blocked face. A
zero gradient gives the local mean. Complete, monotone columns of
full fluid cells supply height-function slopes. At incomplete stencils
the connected gradient and cut geometry provide the normal. A single plane partitions each
mixed cell. It fits the minority phase to reduce cancellation.

### Thin layers on solid ledges

A mixed corner cell can have mostly air in every connected neighbor.
The one-sided gradient can then reconstruct the same water wedge
every step, even while the flow stretches it toward a side exit.
[Wall reconstruction](../../src/voxel_material/transport/geometric/wall.rs)
retains the plane orientation when a nonzero gradient component lies
on an axis with a closed face and no connected sample reaches the other
side of 50%. The rule applies equally to an air pocket in water.

For each axis compute `s = dt (q_high − q_low) / V_fluid` with signed
Cartesian volume fluxes. Multiply the corresponding normal component
by `exp(−s)` and rescale the vector for the next step. This is the
inverse transpose of a locally diagonal stretch. It approximates only
the extensional part of the flow. It omits rotation, shear and wetting
physics. Each step fits the plane offset from the conserved fraction.
A pure cell, a resolved interface or loss of the wall gradient clears
the history. A nonpositive dot product with the sampled normal restarts
from the sample. Only accepted steps publish new orientations.

The [analytic test](../../src/voxel_material/transport.rs) stretches
the triangle `x + y ≤ 0.5` under `u = x`, `v = −y`. The area remaining
in the unit corner cell at 1.25 s is `(exp(−1.25) − exp(−2.5)) / 2`,
about 0.102210. Reconstructing from the neighbors alone left 0.125.
The updated method gave 0.101898 in 40 steps and 0.102136 in 160,
including when the two phases exchanged places.

### Face volumes and momentum

In a cut cell the target water volume is the fraction times the wet
volume. [Clipping](../../src/voxel_material/transport/geometric/cut.rs)
integrates signed projections of the original shell triangles in unit
cell coordinates. A spatial tree selects the facets. The offset is
solved against the accessible volume. For each outgoing direction
the solver finds the axial slab whose fluid volume is the corrected
face discharge times the interval, then intersects that slab with the
phase plane. Closed apertures carry no flux. A slab integrates all
wet subregions it intersects. Thin disconnected pockets within one
voxel and curved paths through a corner remain unresolved.

Sweeps in different directions can overlap. A common multiplier
reduces the corrections to the donor mean so the cell exports at most
half of each old phase in one step. The same face trace feeds its two
neighbors and the density-weighted flux for staggered momentum. Each
periodic seam has one trace. Inflow uses the configured reservoir,
including after a pressure reversal. The outlet trace comes from the
interior. A pressure face owns a half-cell of momentum. Its outward
flux counts twice in the stability bound. On entry the solver reserves
the incoming mass contribution to the inner momentum flux. These
weights leave the actual swept volume unchanged. The final phase
bounds, conservation budgets, Courant checks and projection still
apply. No dilute water is removed from the stored fractions.

For [free translation](../../src/voxel_material/solid_motion.rs) the
response to a unit frame-speed change subtracts a projection with the
same open-face data. The momentum balance includes the transported
mass times the original frame speed and the relative momentum carried
through exterior staggered faces. An unsuccessful trial leaves the
accepted pose, fields, time and report unchanged.

## Refinement checks on 22 December 2026

The periodic translation test compares cell averages against the displaced
analytic sphere, using total absolute volume discrepancy divided by the
initial water inventory. At the same travel time, errors on 32³, 64³ and
128³ were 0.148%, 0.057% and 0.021% for axial flow and 0.172%, 0.073% and
0.030% for diagonal flow. Run `cargo test --release --test voxel_geometric_oblique -- --include-ignored --nocapture`.

At 0.24 s the rotating bracket's mixed-cell share fell from 9.77% at
10³ through 8.03% at 12³ and 6.47% at 16³ to 4.13% at 24³. The net
addition of water was 0.060 m³ on each grid. Physical loads and bubble
capture still require separate convergence and experiment checks.

## Matched tests on 21 December 2026

The tables below describe the earlier wall-orientation study.
“Current PLIC” in those tables denotes that study's geometric variant.
The newer interface substeps permit a thin phase to leave in a single
interval and subdivide the staggered momentum update where needed.

The methods ran the same initial lattices in isolated builds of the
Lab drivers. These are local CPU measurements with the multigrid
pressure backend, using binary64 fractions before serialization or
display. A mixed cell has `0.01 < F < 0.99`. Shares exclude solid cells.
Closure measures the absolute change in water volume plus net outward
water transfer. The results quantify numerical spreading. They do not
establish the accuracy of loads, wave speed or gas entrainment.

### Translation and time refinement

A 0.5 m slab in a 2 × 0.5 × 0.5 m channel accelerates at 2 m/s² along
periodic X for one second. The exact front travels 1 m. Both stationary
16-cell/m controls had zero mixed cells. All moving runs conserved
0.125 m³ within 10⁻¹⁴ m³. Shape error is the sum of absolute
fraction differences from the exact final slab divided by its water
volume in cell units. It includes the time integration error.

| Cells/m | Steps | Mixed donor | Mixed geometric | Shape error donor | Shape error geometric | Geometric centroid, m |
|---:|---:|---:|---:|---:|---:|---:|
| 8 | 40 | 100% | 43.75% | 0.909 | 0.277 | 1.47563 |
| 8 | 80 | 100% | 25% | 0.970 | 0.103 | 1.48751 |
| 16 | 80 | 75% | 25% | 0.673 | 0.158 | 1.48750 |
| 16 | 160 | 78.125% | 12.5% | 0.728 | 0.052 | 1.49375 |
| 32 | 160 | 59.375% | 12.5% | 0.481 | 0.087 | 1.49375 |
| 32 | 320 | 64.0625% | 6.25% | 0.523 | 0.026 | 1.49688 |

The exact centroid is 1.5 m. Beginning-of-step transport introduces
a time lag. The half-phase limiter can leave thin tails. Increasing
both spatial and temporal resolution reduced the geometric error in
this test.

### Seven seconds around obstacles

The scenes use the Lab qualification lattices from `ad6a8a081` and
`5203eaafe`. The original pair are also implemented directly in the
[obstacle tests](../../tests/voxel_geometric_obstacles.rs). Each frame
spans 0.1 s. Attempts are capped at 0.02 s and at 0.42 cell widths
divided by the sum of the three peak absolute velocity components.

All three result columns give mixed cell shares. Earlier PLIC used
neighbor samples alone. Current PLIC includes the wall update above.

| Scene | Grid | Donor | Earlier PLIC | Current PLIC |
|---|---|---:|---:|---:|
| Original submerged cup | 18 × 22 × 18 | 82.06% | 6.68% | 7.96% |
| Original cascade | 40 × 18 × 10 | 68.40% | 6.05% | 6.05% |
| Translating blade | 52 × 14 × 12 | 87.93% | 7.54% | 7.75% |
| Stationary blade | 52 × 14 × 12 | 0% | 0% | 0% |
| U-tube | 24 × 20 × 8 | 50.76% | 1.51% | 1.51% |
| Deeper cascade | 36 × 32 × 10 | 62.95% | 2.93% | 3.16% |
| Taller cup | 14 × 34 × 10 | 67.67% | 8.57% | 9.43% |
| Open drain | 22 × 24 × 22 | 0% | 1.29% | 0% |
| Plugged drain | 22 × 24 × 22 | 0% | 0% | 0% |

The original cascade retained 273 water-majority cells with geometric
transport and one with donor transport. In the original cup 68 cells
below layer 16 remained air-majority with geometric transport, compared
with zero using donor transport. The plugged drain kept the initial
40.96 L. The largest geometric water closure error was under
3 × 10⁻¹⁴ m³ and the maximum accepted divergence was below
2.9 × 10⁻⁸ s⁻¹. The wall update increased mixed shares in several
scenes relative to earlier PLIC. Measure phase location and transfer
as well as sharpness.

### Open drain

The 40.96 L stepped bowl has a bottom pressure opening with air
backflow. About 98.6% of the earlier 2.068 L residual sat on solid
ledges. A [5³ shelf test](../../tests/voxel_geometric_obstacles.rs)
reproduced the failure with one 64 mL voxel above a 2 × 1 × 2 pad.
After seven seconds earlier PLIC retained 15.12, 16.72 and 17.78 mL
at full, half and quarter time step caps. Current PLIC retained
0.009, 0.025 and 0.014 mL. No threshold removes residual liquid.

| Stepped bowl at 7 s | Water remaining | Accepted steps |
|---|---:|---:|
| Donor | 0.992 mL | 1,447 |
| Earlier PLIC | 2,067.805 mL | 6,678 |
| Current PLIC | 0.563 mL | 1,860 |
| Current PLIC, both time step caps halved | 0.932 mL | 3,043 |

The final mixed share of zero still admits dilute films. At 0.5 s,
subdividing each voxel into eight changed discharge from 8.865 to
8.512 L at 25 and 50 cells/m respectively. The late residual varies
with step size. This comparison cannot validate a physical film thickness.

A separate cut-mesh control at 25 cells/m used a 24-sided bowl with
the same inner slope and a 16.8 mm lower exterior flare to keep opposing
walls out of one voxel. It began with 39.249 L. At 2 s, current PLIC
retained 0.348 mL there and 313.86 mL on the stepped mask. Earlier
PLIC retained 0.064 mL and 2,195.87 mL respectively. The shapes and
initial volumes differ, so this is a geometry sensitivity check.

### Transfer at matched physical sizes

Subdivide each original mask and initial field exactly into 2 × 2 × 2
children. Repeat with both step caps halved. Measure water downstream
of the first cascade drop and gas inside the cup at 0.5 s. Use all
fractions, including traces smaller than 1%. The first drop is the
plane at X index 12 on the original grid. The cup region occupies
layers 11 through 14 within a radius of five original cells about
the vertical centerline.

| Quantity | Cells/m | Standard caps | Half caps |
|---|---:|---:|---:|
| Water past first drop | 8 | 95.869 L | 96.233 L |
| Water past first drop | 16 | 94.987 L | 95.228 L |
| Gas inside cup | 12 | 30.377 L | 30.398 L |
| Gas inside cup | 24 | 14.643 L | 14.150 L |

The original submerged charge was 131.944 L. Its captured volume
changed by about half on spatial refinement while mixed share fell
from 6.62% to 4.53%. **Keep cup capture out of reference training
data.** Agreement at one instant in the cascade does not qualify
its later transfer, impacts or loads.

### Removing the cup

Replace the side wall, lid or both with water. Keep the original gas
charge and measure gas within the same footprint and height range
at the standard step caps. The volumes are instantaneous inventories.

| Solid present | 0.4 s, 12 cells/m | 0.4 s, 24 cells/m | 0.5 s, 12 cells/m | 0.5 s, 24 cells/m |
|---|---:|---:|---:|---:|
| Whole cup | 24.97 L | 14.64 L | 30.38 L | 14.64 L |
| Side wall only | 55.40 L | 45.69 L | 74.74 L | 59.65 L |
| Lid only | 66.44 L | 55.18 L | 85.57 L | 59.36 L |
| No solid | 74.00 L | 63.92 L | 93.75 L | 69.10 L |

With no solid, the gas centroids below layer 16 at 0.4 s differed
by 1.14 mm vertically. All 131.944 L remained below this plane.
Within the four layers of the cup, gas outside the original footprint
increased from 1.37 to 8.04 L under refinement. A spatial discrepancy
therefore already exists in free rise. At 0.5 s some gas passes layer
16 in the open controls, so that region alone no longer tracks the
whole charge.

With the whole cup at 0.5 s the fine grid placed 10.24 L more gas
below the rim and 5.49 L more outside the footprint at rim height.
These two changes account for the 15.73 L deficit inside. The total
gas inventory below layer 16 agreed to roundoff. This localizes the
difference in space. It does not identify which grid predicts the
physical entrainment correctly. See the [third grid, initial shape
controls and independent benchmarks](voxel-rising-gas.md).

## Reproduction

```sh
cargo test --release --locked --no-default-features \
  --test voxel_geometric_open --test voxel_geometric_motion \
  --test voxel_geometric_obstacles --test voxel_tank_contract -- --include-ignored
cargo test --release --locked --no-default-features --test voxel_cut_span_contract
cargo test --release --locked --no-default-features --lib transport::geometric
cargo test --release --locked --no-default-features --lib straining_flow_stretches
```

[Opening tests](../../tests/voxel_geometric_open.rs) cover all six
directions, pressure reversal, thin films, periodic seams and an
irregular passage. [Motion tests](../../tests/voxel_geometric_motion.rs)
check wet-volume accounting, blocked faces, translating load centers,
cancellation and world momentum with a mask or a cut solid. The two
long qualification tests are ignored in a normal debug run.
