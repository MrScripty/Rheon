# Run Rheon in the 3D web demo

The live playground in the adjacent `rheon-surrogate-lab` checkout can
launch [voxel_live](../../examples/voxel_live.rs) from this checkout.
It runs Rheon's [Water/Air solver](../../src/voxel_material/README.md)
and multigrid pressure projection locally. Each open demo owns a
separate simulation. The browser renders the accepted water fraction.

## Start the demo

From the Rheon root with both updated checkouts alongside each other,
build the native worker and start the lab's local server.

```sh
cargo build --release --locked --example voxel_live
cd ../rheon-surrogate-lab
python3 -B -m surrogate.playground --liquid --port 8095
```

The default build uses CPU pressure. On x86-64 Linux with CUDA, add
`--features cuda` to the build command. For dam grids of at least
62,208 cells the worker then tries CUDA multigrid. If device pressure
is unavailable at setup, it starts with CPU multigrid. **Pressure solve**
reports the selected backend. It stays fixed during a run. The phase
and momentum updates still run on the CPU.

- [Dam break with a block](http://127.0.0.1:8095/dam-break?solver=rheon)
- [Replay the dam release with velocity arrows](http://127.0.0.1:8095/static/dam-release.html)
- [Piston with spill and return](http://127.0.0.1:8095/moving-solids?scene=spill-return&solver=rheon)
- [Rotating paddle](http://127.0.0.1:8095/moving-solids?scene=paddle&solver=rheon)

At **Solver**, choose **Rheon · latest local build**. The links above
preselect it. **Scene** keeps the solver selected. Changing solver
starts a new run. Choose **Surrogate Lab** to access the lab's other
models and pressure methods. They have separate build requirements.
The recorded dam break page plays a fixed history.

**Latest local build** means the release executable on disk at the
start of the run. Rebuild after editing Rust and select **Reset**.
If Cargo uses another output directory, set `RHEON_VOXEL_LIVE` to the
absolute path of the trusted executable before starting the server.
The server reports missing and incompatible workers. It never invokes
Cargo in response to a browser request.

Start with the smallest grid. Reload an older tab to get the new controls
and a fresh worker. The dam, piston and paddle should say **PLIC** in **Diagnostics**.
For the dam, choose **Camera → Top** to see water pass on both sides of
the block. **Water past x** counts the water currently beyond the block.
It can decrease as a reflected wave returns.

The dam starts in **Show → Free surface**. Select **Camera → Front**
to watch the column fall. Neighboring fractions set the position of
shared mesh vertices. Walls constrain the surface at contact. The
view estimates an interface between cells above and below half full.
It also retains films supported by the floor or the block from 0.1%
of a cell and fades thin layers. The reconstructed mesh can miss small
droplets or change their apparent volume. Use the raw water diagnostics
to measure the flow.

The paddle starts in **Show → Partial voxel fill**. This draws a voxel
with 20% water as a slab one fifth of a cell high, with thinner layers
fading out. The slab preserves water volume within an unmasked cell.
Its horizontal top is a drawing convention that can show spurious
shelves on sloping or nearly vertical fronts. **Water fraction** shades
whole voxels from 2.5% water upwards. **Water surface (≥50%)** omits
cells below half full. Changing the view leaves all fields unchanged.
Pause and step to inspect the motion. A frame can take several seconds
on fine grids. Playback speed is a target. One displayed frame may
contain multiple accepted steps, or a single shorter step on large grids.

## What each scene represents

All scenes use the filled, incompressible binary64 material model.
The tank has cubic cells. Boundary pressure, gravity, viscosity and the
phase, mass and momentum updates run in Rust. These demos are separate
from the graded single-phase turbulence research solver. The
moving scenes use prescribed motion. Do not use their results to size
components or infer validated loads.

### Water surface transport in the dam and paddle

[GeometricTank](../../src/voxel_material/step/forced.rs) selects a
[geometric volume-of-fluid update](../../src/voxel_material/transport/geometric.rs).
Piecewise linear interface calculation (PLIC) fits a plane to the
water fraction in each mixed cell. Adjacent fluid cells supply the
initial normal. Blocked neighbors contribute no samples. Where the
neighbors cannot resolve a thin layer at a closed face, the solver
[tracks the plane orientation](voxel-geometric-transport.md#thin-layers-on-solid-ledges)
under local stretching. Where the normal is undefined,
the face takes the cell average. Elsewhere the fraction on each outgoing
face is the water content of the slab swept through it during this step.

Slabs on different axes can overlap. For an outgoing volume Courant sum
`C`, donor water fraction `f` and slab fractions `s_i`, let
`D = Σ c_i (s_i − f)`. The exported liquid and gas volumes in cell units
are `C f + D` and `C (1 − f) − D`. A common factor on all the donor's
trace corrections restricts positive D to `(0.5 − C) f` and negative D
in magnitude to `(0.5 − C) (1 − f)`. Each phase can export at most half
its old volume. Both neighbors consume the same limited face value.
The mixture flux used for momentum includes the same water transfer.
The original volume, mass, divergence and stability checks still apply.
No renormalization, clipping of the accepted fractions or removal of
dilute water enters the update.

The [geometric transport API](voxel-geometric-transport.md) also supports
obstacle masks, cut meshes, periodic pairs, open faces and translation.
Pressure faces require an additional bound for the half-cell momentum
volume. The live demos leave surface tension disabled. The numerical
API supports [surface tension on full cells](voxel-geometric-transport.md#initial-shape-and-surface-tension).
Heat transfer and diffusion remain outside this path.

### Dam break

The default 1.2 × 0.6 × 0.4 m tank contains 36 L of water. The closed
tank accelerates under gravity of 9.81 m/s². The two recipes use the
same initial column. One includes a grid-aligned block attached to
the floor, leaving a passage on each side. The column, block and
transfer plane snap to voxel faces as the tank size changes.

`VoxelMaterialSimulation::new_with_floor_block` accepts half-open
bounds with the lower Y index at zero. It requires fluid on both X
and Z sides and above the block. Its five wet sides participate in
the solver. A pressure offset changes the integrated vertical force
because the base is dry. The existing voxel recording format rejects
this geometry. The demo measures water past the downstream edge,
normal speed on blocked faces and water balance.

### Check the early release

**Back-wall depth** is the equivalent liquid height in the first X
column, averaged across Z. **Past initial front** integrates water
currently on the far side of the original release plane. In the
standard tank that plane is at x = 0.300 m. The two values start
at 300 mm and 0 L. **Centre of mass drop** measures how far the
whole body of water has fallen since release. For uniform liquid
density and equal cell volumes its vertical position is
`sum(alpha * y) / sum(alpha)` using cell centres. Ignore masked
solid cells. This estimates a mixed cell's water position at its
centre. All three readings use the accepted fields before rendering.

Compare at the same **simulated time**. Large grids advance one
accepted step per frame, often less than a millisecond per step.
Starting from rest, phase transport uses zero initial velocity. The
first step applies gravity and pressure correction to the velocity.
At 60 and 120 voxels per metre the 5.56 ms frame therefore shows
velocity with an unchanged water field. By 11.11 ms the 120/m grid
shows 0.15 mm of centre drop. The coarser grids group several steps
into a displayed frame.

| Blocked tank | Simulated time | Centre drop | Forward shift | Back-wall depth | Past initial front |
|---|---:|---:|---:|---:|---:|
| 24 × 12 × 8 | 0.15000 s | 37.3 mm | 35.5 mm | 259.3 mm | 6.73 L |
| 48 × 24 × 16 | 0.15000 s | 38.7 mm | 35.7 mm | 259.7 mm | 6.79 L |
| 72 × 36 × 24 | 0.15014 s | 39.2 mm | 35.9 mm | 259.6 mm | 6.83 L |
| 144 × 72 × 48 | 0.15017 s | 39.6 mm | 36.2 mm | 259.6 mm | 6.85 L |

These are the recorded frames nearest 0.15 s with CPU pressure on the
first two grids and CUDA pressure on the last two. Each retained 36 L.
At step 75 on the largest grid, CPU and CUDA both reached 0.111 s.
Their maximum water fraction difference then was below 2 × 10⁻¹¹.

The [release test](../../tests/voxel_dam_release.rs) checks the initial
interior acceleration independently. At rest the pressure is harmonic
inside the square cross section. For the ideal case of negligible air
inertia, free surfaces at constant pressure and slip walls, reflection
symmetry gives a downward acceleration of g/2 at the centre. The
closed tank has finite-density air. The first accepted velocity
divided by its time step gave 4.889 m/s² down at the centre on the
144-cell grid with and without the block. The ideal value is 4.905.
On empty tanks with 24, 48 and 72 cells along X, RMS vector acceleration
error across seven probes fell from 1.24% of g to 0.46% and 0.32%.
This check covers the instant of release. Later wave timing, impact
pressure and spray need independent physical validation.

### Replay the velocity field

Choose **Rheon velocity replay** from the live page to see the
[recorded release](http://127.0.0.1:8095/static/dam-release.html).
Select 20, 40, 60 or 120 voxels per metre. Switching selects the
nearest saved instant. The outlined square shows the initial column.
The cross marks its original centre, a fixed point in space. The
readout interpolates velocity to that point. At 120 voxels per metre
and 0.15017 s the water there was moving at 0.243 m/s to the right
and 0.411 m/s down. The moving ring traces the centre of mass projected
onto this section. It uses all water in the tank. The ring can cross
the velocity arrows because it tracks an average over the entire body
of liquid. Use **Centre of mass** to hide the trail.

The [recorder](../../examples/voxel_live/section.rs) runs the same
blocked scene and timestep logic as the worker. It saves the first
frame at or after each multiple of 1/180 s through one sixth of a
second, skipping duplicates. The cropped X–Y view averages the middle
two Z layers. Blue shows the water fraction rounded to 0.001. Arrows
use cell-centred velocities rounded to 1 mm/s in cells at least half
full. The full-grid gauges use unrounded values. The recording can
be regenerated from the Rheon root. Allow several minutes.

```sh
cargo build --release --locked --features cuda --example voxel_live
tmp=$(mktemp)
target/release/examples/voxel_live --dam-release > "$tmp" &&
  cp "$tmp" ../rheon-surrogate-lab/surrogate/playground/static/dam-release-data.mjs
```

Omit `--features cuda` for a CPU recording. The replay labels the
pressure backend used to generate each series.

### Piston

An oscillating velocity on the left supplies a fluid buffer behind
the displayed piston. The right end has fixed pressure and admits air
when flow returns. Gravity is off. In metres and seconds the displayed
face travels as `x = 0.10 + L (1 − cos(2πt)) / 2`, with L = 0.56 m
for spill and return or 0.24 m for retained water and air only.
The initial liquid front has a small depth-dependent perturbation.

[OscillatingInlet](../../src/voxel_material/step/ramp.rs) projects
the exact mean prescribed speed for transport, then imposes the
endpoint speed for the accepted velocity. Retries sample the revised
interval. The demo selects `with_geometric_phase`. On either stroke
the incoming face uses the reservoir fraction. The outgoing face uses
the adjacent cell's reconstructed water content in the swept volume.
Momentum uses the same water flux. The older `with_limited_phase`
entry point remains available for comparison.

The piston is a display boundary inside this flow. The chamber
integral uses fractional voxel overlap at its position. Discharge
comes from accepted right-end liquid fluxes. The displayed balance
is the magnitude of the difference between initial water and the
sum of chamber water and discharge. It therefore captures leakage
across the moving display boundary as well as numerical error.

The web demo holds the end of the first full cycle. **Replay** starts
a new run. The 24 × 6 × 8 and 48 × 12 × 16 spill tests each discharged
13.333 L in one cycle with PLIC. Both balance errors were below 10⁻¹² m³.
Mixed water at the end of the cycle fell from 1.944 L to 0.208 L with
refinement. These figures cover one cycle. The displayed piston has
no impermeable moving wall to prevent water crossing into the buffer
over repeated cycles.

### Paddle

A prescribed blade sweeps through a 0.8 × 0.3 × 0.8 m tank with
60.8 L of water. The swing ranges from 30° to 120° and follows
the same one-second cosine motion. At the midpoint of each trial
the [worker](../../examples/voxel_live/flow.rs) identifies covered
MAC faces. It supplies acceleration `(u_blade − u_start) / (dt + τ)`
with τ = 0.25 ms through `GeometricTank::step_forced`. The impulse uses the transported face mass before the
pressure projection. Shorter trials recalculate the face set and force.

The blade region still contains fluid, which counts toward the
reported water volume. Slip and flow through the blade are possible.
The rendered blade masks those cells. There is no rotating cut geometry.

## Worker and verification

The live worker accepts six positional arguments
`SCENARIO NX NY NZ VOXELS_PER_M DEGREES`. The
[scene definitions](../../examples/voxel_live/scene.rs) validate
the six scene IDs and dimensions before allocation. Dam grids have
8–256 cells per axis, at most 497,664 total and 10–240 cells/m.
The two moving-grid sizes have 24 or 48 cells along X.

The first UTF-8 JSON line includes model metadata. Each subsequent
`step` line on stdin requests one more frame. EOF ends the run. The
frame carries time in seconds and X-fast fractions in [0,1], with
−1 marking display geometry. Diagnostics refer to the same clock.
The server checks model identity, dimensions, monotonic time, sample
counts and diagnostics before publishing a frame. The worker exits
with code 2 for invalid arguments, 3 for setup failure, 4 for failed
advancement, 5 for frame output failure and 6 for invalid commands.

```sh
cargo test --locked --lib voxel_material::transport
cargo test --locked --release --example voxel_live --test voxel_tank_contract --test voxel_dam_release
# Optional large-grid and device comparisons on a CUDA system
cargo test --locked --release --features cuda --example voxel_live -- --ignored --nocapture
python3 -BS tools/test_voxel_dam_compare.py
cargo build --locked --release --example voxel_live
export RHEON_VOXEL_LIVE="$PWD/target/release/examples/voxel_live"
cd ../rheon-surrogate-lab
python3 -B -m unittest surrogate.tests.test_rheon_live
node surrogate/tests/browser_playground.cjs --rheon
# Optional longer check through 14 simulated seconds
node surrogate/tests/browser_playground.cjs --rheon --long-paddle
```

The browser check also uses the lab's reference executable. It covers
keyboard selection, the return stroke, replay, scene changes, pause,
single step, reset and switching back to the lab. These checks verify
the demo workflow. Physical validation remains scene-specific.

### Regression measurements

The former donor update transported water into the air until nearly the
whole tank was mixed. A volume check alone missed it. The table integrates
the solver fractions beyond x = 0.75 m for the blocked tank. The last
two columns count only water in cells at least half full. Both builds
kept 36 L in the whole tank.

| Grid | Time | Total past block with PLIC | In half-full or fuller cells before | In half-full or fuller cells with PLIC |
|---|---:|---:|---:|---:|
| 24 × 12 × 8 | 1 s | 11.28 L | 0.45 L | 9.78 L |
| 24 × 12 × 8 | 5 s | 14.10 L | 0.00 L | 12.50 L |
| 48 × 24 × 16 | 1 s | 11.47 L | 0.91 L | 10.60 L |

In the 24 × 9 × 24 paddle at 90°, the water in cells strictly between
1% and 99% full fell from 60.72 L to 12.65 L at 2 s. The initial flat
surface already intersects one layer of mixed cells containing 18.13 L.
The 48 × 18 × 48 paddle had 6.74 L mixed at 1 s. These are tests of
numerical spreading. A reduction in mixed volume alone cannot establish
the physical shape or timing of a wave.

Use [voxel_dam_compare.py](../../tools/voxel_dam_compare.py) with saved
worker histories to check the measurements. Its `--help` includes capture
commands. It checks every frame and aligns the two solvers by time.
Surrogate Lab's geometric solver provides a second numerical result.
At 1 s in the coarser blocked tank it gave 13.15 L downstream compared
with Rheon's 11.28 L. A physical benchmark is still needed.
