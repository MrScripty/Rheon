# Free rigid bodies in water and air

`MovingCutTank::step_free_body_up_to` moves one rigid body with the forces
of the surrounding fluid. The velocity and end pressure are solved
together, so a body much lighter than the water it displaces stays stable.

```rust
let mut body = FreeBody::uniform(&mesh, 600.)?; // kg/m³
let step = tank.step_free_body_up_to(0.005, &mut body, |_, _| ForceTorque::default(), |_| false)?;
println!("{:?} {:?}", body.center_m, step.pressure.force_n);
```

Use the `Cpu`, `Multigrid` or `CudaMultigrid` pressure backend and a tank from
`new_with_fragmented_shell`. `FreeBody` accepts any positive mass,
symmetric inertia tensor and centre of mass, for example for a ballasted
hull. Set `free_translation` and `free_rotation` to guide the motion
along world axes. The closure supplies external loads such as a tow line
or thrust. It receives the accepted body and may run again on a retry.

Run the example with a dropped sphere, a loaded raft or a boat hull.

```sh
cargo run --release --features parallel --example voxel_free_body -- ball 32 2
cargo run --release --features parallel --example voxel_free_body -- raft 32 2
cargo run --release --features parallel --example voxel_free_body -- hull 32 0.5
```

### Several bodies

`step_free_bodies_up_to` moves any number of free bodies together with driven ones,
such as two boats beside a wavemaker. It takes one entry per body in the order of
the constructor. `None` stands for a body on a prescribed path.

```rust
let mut bodies = [None, Some(FreeBody::uniform(&hull, 600.)?)];
let step = tank.step_free_bodies_up_to(
    0.005,
    &mut bodies,
    |_, dt| paddle(dt),                      // velocity of a driven body
    |_, _, _| ForceTorque::default(),        // load on a free body
    |_| false,
)?;
let load = tank.body_loads()[1].total();
```

## Method

Each interval moves the mesh at the accepted velocity. A first pressure
solve makes room for the body on the way to its new pose. At that pose the
solver applies gravity, external loads, viscous drag and the load of the
first pressure. It keeps the angular momentum while the inertia tensor turns
with the body.

Let `S = M + hᵀh` hold the body mass and the momentum of the fluid tied to
the wall. The end pressure `p` changes the body velocity `V` by
`−dt S⁻¹ G̃ᵀ p`. Substituting this in the pressure equation adds the
symmetric term `G̃ S⁻¹ G̃ᵀ`, with at most six rows. The same conjugate
gradient solver therefore applies. Each further free body adds a term of its own,
so the bodies also feel each other through the fluid within the step.

Pressure is stored at cell centres and the wall lies elsewhere in the cell.
An explicit term adds the weight of fluid between the two. In a uniform
fluid this makes buoyancy exact at any position on the grid.

## Loads

After each accepted step `MovingCutTank::body_loads` returns one `BodyLoad`
per body, also for prescribed motion.

```rust
tank.step_bodies_up_to(0.005, |_, _| rotor, |_| false)?;
let load = tank.body_loads()[0];
println!("{:?} N m, {} W", load.total().torque_n_m, -load.power_w());
```

| Field | Load on the body, with moments about `motion.pivot_m` |
| --- | --- |
| `transport_pressure` | First pressure solve, averaged over both poses. Holds most of the added mass of a driven body |
| `pressure` | Second pressure solve, at the end pose |
| `hydrostatic` | Weight of fluid between the cell centres and the surface |
| `viscosity` | Friction and viscous normal stress |

`FreeBodyStep` reports the same four loads. Single steps are noisy because
faces of the grid open and close as a wall passes. Average over several
steps before comparing with a measurement.

## Checks

The tests for [one](../../tests/voxel_free_body.rs) and
[several](../../tests/voxel_free_bodies.rs) bodies compare with exact or bounded
results.

| Case | Result |
| --- | --- |
| Block at the density of water, off the grid planes | Drift below 2e-13 m/s after five steps |
| Sphere released at 1%, 50% and 200% of the water density | Added mass 0.552 for all three, inside the bounds 0.519 to 0.603 for the closed box |
| Block at half the density of water | Rests 0.17 mm from the exact level with 62.5 mm voxels |
| Raft listing by 4° | Righting moment within 0.05% of `m g GM sin θ` and lift within 0.1% of the weight |
| Rising sphere at 1% of the water density | No reversal of acceleration in 0.196 s |
| Block and plate, one of them pushed | The first moves by the push on the second as the second by the push on the first, within 1e-8 of their own motion |
| Two blocks at their draft beside a post | Speed below 2e-15 m/s after ten steps |
| Two fixed blocks in one tank | Each block reports its own buoyancy within 1e-6 |
| Tilted octahedron coasting in a periodic tank, no gravity | See below |

The last case tests Newton's third law. The octahedron has the density of
water, starts at 1 m/s and coasts for 0.2 s. The table lists the change in the
total momentum of body and water, in percent of the 13.8 kg m/s that the body
had at the start.

| Voxels per axis | 16 | 24 | 32 | 48 | 64 |
| --- | --- | --- | --- | --- | --- |
| Current solver | 4.2% | 2.2% | 2.3% | 1.5% | 1.5% |
| Without the momentum at partly covered faces | 6.7% | 1.4% | 2.7% | 1.8% | - |
| Without the momentum of blocked faces | 4.8% | 5.2% | 4.6% | 5.9% | - |
| Second pressure only | 16.6% | 19.6% | 20.9% | 22.1% | - |

A wall sets the speed on the grid faces that it blocks. The water there had
brought its own momentum. The current solver passes the difference to the open
faces around the blocked one. Before, it was lost, up to commit 713b889d. At
16 voxels that loss partly cancelled another error.

At a partly covered face some of the water moves and the rest stands still at the
wall. As the wall moves, water changes from one to the other. Its momentum now
passes to the open faces nearby as well, or slows the flow that it joins. The body
receives what these faces cannot take. Before, it was lost or came from nowhere, up
to commit 42249777. This showed most for a body that keeps its speed. The table
gives the difference between the reported impulse and the momentum that the water
gains:

| Voxels per axis | 16 | 24 | 32 | 48 | 64 |
| --- | --- | --- | --- | --- | --- |
| Current solver | 4.6% | 2.2% | 4.5% | 2.7% | 2.3% |
| Without the momentum at partly covered faces | 9.8% | 4.7% | 5.0% | 4.5% | 6.5% |

The two sides of a wall stay apart in this exchange, even at a wall less than two
voxels thick. A [test](../../tests/voxel_moving_cut/through.rs) moves a plate
of 1.1 to 2.4 voxels between circling water and water at rest. Up to commit 42249777
the plate could pass on momentum.

The former error grew on fine grids and reached 8.6% at 96 voxels. Transport alone
now keeps the momentum of body and water to within rounding on all of these grids.
The rest comes from the pressure. Its force on the body uses the open area of a
face, but it accelerates the volume beside it. That error shrinks on finer grids.

The solver used the last row of the first table up to commit 81120d94. An asymmetric body
then turned too slowly once under way, by about half in this case. The
[unit tests](../../src/voxel_material/step/rigid/load/tests.rs) cover 16 voxels.

The example raft completed 4 s at 20, 24, 28 and 32 voxels/m. Its end walls
start on grid planes at all four. The sphere completed 3 s at 24.

## Resolution of a hull

The example hull is 0.1 m high and floats about 0.04 m deep. Its off-centre
load capsizes it. The table gives the angle it has turned.

| Voxels/m | 24 | 32 | 48 |
| --- | --- | --- | --- |
| Voxels of draft | 1.0 | 1.3 | 1.9 |
| After 0.1 s | 0.29 rad | 0.28 rad | 0.26 rad |
| After 0.25 s | 0.91 rad | 0.82 rad | 0.75 rad |
| After 0.5 s | 2.29 rad | 1.83 rad | 1.48 rad |

None of the three is converged. Half the time step changes the angle after
0.3 s by less than 1%, so the voxel size causes the difference. One short
step from rest shows a part of it. The impulse of the water gives the added
mass of the hull at 0.5 m water depth, without gravity.

| Voxels/m | 24 | 32 | 48 | 64 | 96 | 128 |
| --- | --- | --- | --- | --- | --- | --- |
| Heave, kg | 2.16 | 2.06 | 2.02 | 2.05 | 2.01 | 2.02 |
| Sway, kg | 0.25 | 0.46 | 0.37 | 0.36 | 0.36 | 0.37 |
| Roll, 1e-4 kg m² | 2.37 | 2.24 | 2.59 | 2.88 | 2.79 | 3.06 |

Heave is within 7% on all grids. Sway needs 48 voxels/m. Roll is 15 to 27%
too low up to 48 compared with 128 voxels/m, where it still changes.

## Limits

- **Sharp hulls are slow.** A V-shaped hull with a pointed bow completed 24
  of 24 combinations of pose and resolution over 0.5 s, at about 0.02 million
  cells per second with eight runs sharing 24 threads.
- **Small hulls roll too fast.** See [below](#resolution-of-a-hull). Compare
  at least two grids. The roll inertia still changes at five voxels of draft.
- Next to an edge that a wall sweeps past, up to 1/256 of a voxel of water or
  air per step may be assigned to the wrong side. Larger crossings, such as a
  plate moving by more than its thickness, take a shorter step.
- A face that barely leaves a grid plane can create slivers below rounding.
  The step then moves the body by up to 0.001 voxel widths and reports the
  shift in `adjustment_m`. The fluid makes room for the shift, but neither
  the fluid nor the body gains momentum from it. A shifted step needs one
  more pressure solve. In a survey of 128 small motions of a raft with
  walls on grid planes, 92 failed without the shift and none with it. Guided
  axes never shift, so a fully guided body can still fail there.
  Prescribed motion with `step_bodies` has no such adjustment. This survey
  predates the [rules for slivers](voxel-slivers.md), which resolve most of
  these poses for both kinds of motion.
- The pose is first order in time and drag acts explicitly. Use short steps
  for a very light body in a viscous fluid.
- Body and water together do not keep their momentum exactly, as the tables
  above show. The error shrinks on finer grids, but slowly and not at every
  refinement. It comes from both pressure solves, not from transport.
- No contact. Bodies keep at least one full voxel between them and to the walls.
  A step that would bring them closer fails.
- With several bodies in the tank, no body shifts away from a grid plane. Such a
  step is tried again with other durations.
- `CudaMultigrid` moves the pressure iterations to the GPU, and
  `MovingCutTank::enable_cuda_viscosity` the viscosity between free faces.
  Cutting, transport and wall friction still run on the CPU. With 8 CPU threads, whole
  steps of the raft and hull at 64 to 96 voxels/m took about 15 to 25% less
  time on a busy machine. The Jacobi backend `Cuda`
  does not support split voxels.
- On 16 threads of a 24-thread CPU the raft example advances about 0.28
  million cells per second at 64 voxels/m, and the hull about 0.1 million at
  32 voxels/m. These are short runs on a mostly idle machine. The results do
  not depend on the number of threads.
