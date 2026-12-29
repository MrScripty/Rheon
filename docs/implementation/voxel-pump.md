# Centrifugal pump

The [example](../../examples/voxel_pump.rs) turns a wheel with six straight
blades in a casing. Water enters through a slot, rises through an eye into the
wheel and leaves through a spiral. The example reports the head, the torque on
the wheel and the efficiency.

```sh
cargo run --release --features parallel --example voxel_pump -- 48 2 5
```

The arguments are voxels across the wheel (a multiple of 8 from 48 to 160), the
flow in litres per second and the number of turns. An extra `cuda` moves the
pressure iterations to the GPU. The wheel is 0.1 m wide and turns 1500 times per
minute. It uses [limited momentum transport](voxel-cylinder.md#momentum-transport).

![Speed of the water in two sections through the pump](voxel-pump.png)

The upper section lies halfway up the blades and the lower one contains the axis
of the wheel, both after 4.8 turns.

## Results

48 voxels across the wheel, 2 l/s, mean over the fifth turn:

| Quantity | Value |
| --- | ---: |
| Head | 1.6 m, uncertain by about 0.3 m |
| Torque on the wheel | 0.82 N m |
| Shaft power | 129 W |
| Efficiency | about 25% |

**This is a demonstration. No measurement of such a pump was available.**

- The flow is not steady. The mean head of a turn was 0.6 m in the first turn,
  1.5 m in the fourth and 1.6 m in the fifth. It depends strongly on small
  changes to the solver. In the fifth turn, two earlier versions gave 1.93 m and
  1.32 m. Five turns are too few for a reliable head.
- The shaft power is steadier. It fell by about 5% in every turn when the solver
  began to keep the [momentum of water that a moving wall stops or
  releases](voxel-free-body.md#checks).
- Only one flow and one grid were run. The blades are 1.9 voxels thick and the
  gap at the tongue is 3.6 voxels wide. The dependence on the grid is not known.
- There is no turbulence model. The Reynolds number, based on the speed and
  radius of the blade tips, is about 400,000, so the grid resolves neither the
  turbulence nor the boundary layers.
- As a rough check, Wiesner's estimate of the slip of six radial blades gives an
  ideal head of 4.5 m and a torque of 0.56 N m. A real head lies below the ideal
  one. The torque lies above it, probably because water also circulates past the
  open lower edges of the blades and rubs on the disc.
- The head includes the loss of the outlet jet in the open water behind the
  casing. A pump with a pipe at the outlet would recover part of it.
- The [current wall friction](voxel-pipe.md#friction-at-a-wall) hardly matters
  here. With the former one the head was 1.91 m instead of 1.93 m and the shaft
  power the same.

## Cost

The five turns once took 3032 steps and 97 minutes with four CPU threads and the
pressure on an RTX 5090 Laptop. This is 0.11 million voxels per second. Each
pressure solve needed about 53 iterations. With
[looser limits](voxel-solve-limits.md) and faster code they took 3027 steps and
59 minutes on four CPU threads alone. The GPU saves little here, because the
pressure solve is only a small part of the work.

The casing never moves, but every step used to trace what its walls sweep past
and to find the voxels it touches again. A body at rest among moving ones now
keeps both its openings and its voxels. A start of 0.015 turns took 25.1 instead
of 28.3 s of processor time on one CPU thread (median of four runs) and printed
the same results. With four threads and the GPU the difference was smaller than
the scatter from other programs on the machine.

Much of a step used to run on a single thread. Cutting the solids into the grid,
checking the voxels that the blades cross, adding up the friction near walls and
assembling both poses of the divided voxels now use all of them. The results keep
every bit. On a busy machine the share of a start of 0.06 turns that one thread
spent alone fell from 41% to 31%. The first 39 steps took 20.9 instead of 23.5 s
(fastest of eight runs each, median 28.8 instead of 33.4 s), measured before the
last of these four changes.
