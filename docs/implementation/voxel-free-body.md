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

## Method

Each interval moves the mesh at the accepted velocity. At the new pose the
solver applies gravity, external loads and viscous drag. It keeps the
angular momentum while the inertia tensor turns with the body.

Let `S = M + hᵀh` hold the body mass and the momentum of the fluid tied to
the wall. The end pressure `p` changes the body velocity `V` by
`−dt S⁻¹ G̃ᵀ p`. Substituting this in the pressure equation adds the
symmetric term `G̃ S⁻¹ G̃ᵀ`, with at most six rows. The same conjugate
gradient solver therefore applies.

Pressure is stored at cell centres and the wall lies elsewhere in the cell.
An explicit term adds the weight of fluid between the two. In a uniform
fluid this makes buoyancy exact at any position on the grid.

## Checks

The [tests](../../tests/voxel_free_body.rs) compare with exact or bounded
results.

| Case | Result |
| --- | --- |
| Block at the density of water, off the grid planes | Drift below 2e-13 m/s after five steps |
| Sphere released at 1%, 50% and 200% of the water density | Added mass 0.552 for all three, inside the bounds 0.519 to 0.603 for the closed box |
| Block at half the density of water | Rests 0.17 mm from the exact level with 62.5 mm voxels |
| Raft listing by 4° | Righting moment within 0.05% of `m g GM sin θ` and lift within 0.1% of the weight |
| Rising sphere at 1% of the water density | No reversal of acceleration in 0.196 s |

The example raft completed 4 s at 20, 24, 28 and 32 voxels/m. Its end walls
start on grid planes at all four. The sphere completed 3 s at 24.

## Limits

- **Sharp hulls are slow.** A V-shaped hull with a pointed bow completed 24
  of 24 combinations of pose and resolution over 0.5 s, at about 0.02 million
  cells per second with eight runs sharing 24 threads. Runs at 24 and 32
  voxels/m differ by up to 7 mm in position and 6% in roll rate, so 24 is not
  converged.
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
  Prescribed motion with `step_bodies` has no such adjustment.
- The pose is first order in time and drag acts explicitly. Use short steps
  for a very light body in a viscous fluid.
- One body and no contact with walls.
- `CudaMultigrid` moves only the pressure iterations to the GPU. Cutting,
  transport and viscosity still run on the CPU. With 8 CPU threads, whole
  steps of the raft and hull at 64 to 96 voxels/m took about 15 to 25% less
  time on a busy machine. The Jacobi backend `Cuda`
  does not support split voxels.
- On 16 threads of a 24-thread CPU the raft example advances about 0.28
  million cells per second at 64 voxels/m, and the hull about 0.1 million at
  32 voxels/m. These are short runs on a mostly idle machine. The results do
  not depend on the number of threads.
