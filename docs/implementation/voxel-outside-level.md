# Water with a surface outside of the tank

A hull in a stream, a dock beside the sea or a pipe that ends in a lake all have
openings with water in the lower part and air above it. An `OpenFace` has one
liquid fraction and one pressure for its whole side of the tank.
`MovingCutTank::set_outside_level` replaces them with still water outside:

```rust
// The surface of the sea is at a height of 1.2 m.
tank.set_outside_level(Some(1.2))?;
```

- Fluid that enters below the level is water. Above it is air. The voxel that
  contains the level receives a part of each.
- A pressure opening adds the weight of the fluid above each voxel. Its own
  pressure then holds at the level.
- A velocity inlet keeps its speed for both fluids. Together with a pressure
  opening at the other end this gives a stream with a free surface.
- The level can change between steps, as with a tide or in a lock.

Gravity must point along one of the three axes, in either direction. The level is a
position along that axis. It also works with [voxels that grow towards the
walls](voxel-stretched-grid.md).

## How it works

**The pressure solver does not change.** It knows one pressure for each opening. The
rest of the pressure outside is known before the solve, and it changes the speed in
the opening by the same amount whether it acts inside of the solve or before it. So
[it acts right after gravity](../../src/voxel_material/outside.rs).

**The weight is summed as the faces between the voxels feel it.** The head of each
layer comes from the densities of the layers outside, not from the exact depth. A
tank at the same level as the water outside therefore stays at rest to rounding,
also if the level lies inside of a voxel.

**The fluid outside has inertia.** The pressure belongs to a point half a voxel beyond
the opening, and the fluid on that way moves along. Without this, water outside
that meets the air in a wave trough would accelerate the air alone, which is 800
times lighter. In a first version a level 0.2 m higher blew the air away at 11 m/s
in the first step.

## Checks

The [tests](../../tests/voxel_outside_level.rs) use a tank with growing voxels:

- Water as high as the level stays at rest, with speeds below 1e-9 m/s after four
  steps. They cover five levels and gravity along x, y and z in both directions.
- A stream with a surface carries the right volume within 0.1% while a body drifts
  through its surface.
- A tank with a lower level fills and swings about the level outside. The mean over
  one period of the longest wave is within 0.03 m of a rise of 0.2 m.

## Limits

- The water outside is at rest or moves with the speed of the inlet. Incoming waves
  need a [stream](voxel-stream.md). Waves that reach an opening are partly reflected.
- A pressure opening lets water in without the loss at an entrance.
- The GPU transport of cut cells does not support it and returns an error. The
  [pressure iterations](solve-speed.md) can still run on the GPU.
