# Waves and streams that enter a tank

Waves from the open sea, a river with a surface or a boundary layer change with time
or height. A plain velocity inlet has one speed and one liquid fraction.
`MovingCutTank::set_stream` lets any flow enter that implements
[`Stream`](../../src/voxel_material/stream.rs), which gives the velocity and the
position of the surface at a time and a place:

```rust
let wave = RegularWave::new(WaveSettings {
    height_m: 0.047,
    period_s: 1.02,
    depth_m: 0.5,
    level_m: 0.,
    gravity_m_s2: [0., 0., -9.81],
    direction: (Axis::X, true),
    current_m_s: 0.,
})?;
tank.set_stream(Axis::X, false, Arc::new(wave.clone()))?;
tank.initialize_velocity(wall, |axis, face| /* the wave at time zero */)?;
```

- Fluid can leave through the inlet as well, as it does below the trough of a wave.
- The other end is usually a pressure opening with [still water
  outside](voxel-outside-level.md). Voxels that [grow](voxel-stretched-grid.md)
  towards it dampen the waves.
- The solution can also fill the tank at the start. That saves the time in which the
  waves would have to arrive.

## Regular waves

`RegularWave` holds for all heights below breaking, for any depth and with a current.
It is not a series in the height. An observer who moves with the waves sees a steady
flow. [Newton's method](../../src/voxel_material/stream/wave.rs) finds the 16 terms of
its stream function for which the surface is a streamline of constant pressure, as
described by [Rienecker and Fenton](https://doi.org/10.1017/S0022112081002851). Waves
that are too high or that the current stops give an error.

Its tests check the result where the method did not enforce it. Between the points of
the method the surface moves with the water and keeps its pressure within 0.01% of the
square of the wave speed. Low waves agree with linear theory.

## How it works

**A face takes the speed of its wet part.** The solver knows one speed for each face
between voxels. Where the surface crosses a face of the inlet, that is the speed of
the water in the middle of the wet part. The right volume of water then enters. In a
test with a speed that changes with the height it is exact to rounding.

**The speeds belong to the middle of the next step.** The speeds at the end of one step
carry the fluid through the next one. With the values from the end of the step the
waves arrived half a step late.

## A pile in waves

The [example](../../examples/voxel_pile.rs) sends waves past a round pile on the sea
floor, such as the foundation of a wind turbine:

```sh
cargo run --release --features parallel --example voxel_pile -- 16 0.5 0.03
```

The arguments are voxels per diameter, the radius times the wave number of the waves,
and their height over their length. Add `cuda` to iterate the pressure on the GPU. The
pile has a diameter of 0.25 m in 0.5 m of water. Half of it lies in the tank, with a
mirror along its middle.

The pile is wide enough to scatter the waves. MacCamy and Fuchs solved this case
exactly for low waves ("Wave forces on piles: a diffraction theory", 1954). The table
compares the part of the force and
of the moment about the floor that swings with the period of the waves:

| Voxels per diameter | Radius × wave number | Height / length | Force (N) | Theory | Moment (N m) | Theory |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 | 0.5 | 0.03 | 20.81 | 21.90 | 6.44 | 6.78 |
| 16 | 0.5 | 0.03 | 20.54 | 21.90 | 6.32 | 6.78 |
| 8 | 1 | 0.03 | 7.35 | 7.76 | 2.77 | 2.95 |

All of them are 5 to 7% below the theory. Finer voxels do not reduce that, so the voxels
are not the cause. It may be the sides and the outlet of the tank, which the theory does
not have. This is not settled yet.

The waves are 47 mm high in the first case, which is 1.5 voxels. The run with 153,680
voxels took 1601 steps and 7 minutes on four busy CPU cores. The one with 685,560 voxels
took 14 minutes with the pressure on the GPU.

## Limits

- Waves that the body sends back are reflected at the inlet.
- Only one inlet can have a stream, and gravity must follow another axis.
- `RegularWave` runs along an axis of the tank.
- The voxels dampen low waves on their way. In the
  [test](../../tests/voxel_stream.rs) waves that are two voxels high lose 4% of their
  height in 0.6 m, or 0.6 of their length.
- The GPU transport of cut cells does not support streams and returns an error.
