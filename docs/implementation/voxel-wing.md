# Lift and drag of a wing section

The [example](../../examples/voxel_wing.rs) holds a NACA 0012 wing section in a
stream at a Reynolds number of 500 based on its chord. The flow is laminar and
becomes steady. The wing passes through both side walls, so the flow is two
dimensional.

```sh
cargo run --release --features parallel --example voxel_wing -- 32 8 12
```

The arguments are voxels per chord (16 to 256, even), the angle of attack in degrees
and the simulated time. Chord, speed and density are 1. The stream is 7 chords
long and 6 chords wide, with slip walls. The wing is 2.5 chords from the inlet.
An extra `cuda` moves the pressure iterations to the GPU. A fourth number sets the
width and length of the stream in chords, with the wing in its middle. The voxels
then [grow](voxel-stretched-grid.md) by 1.1 per layer outside of a core of 2 × 1
chords. The example uses
[limited momentum transport](voxel-cylinder.md#momentum-transport).

## Results

| Angle | Voxels per chord | Drag | Friction part | Lift |
| ---: | ---: | ---: | ---: | ---: |
| 0° | 16 | 0.225 | 0.174 | 0 |
| 0° | 24 | 0.209 | 0.152 | 0 |
| 0° | 32 | 0.198 | 0.145 | 0 |
| 0° | 48 | 0.187 | 0.139 | 0 |
| 0° | Published | 0.168 to 0.176 | | 0 |
| 8° | 24 | 0.236 | 0.140 | 0.389 |
| 8° | 32 | 0.226 | 0.137 | 0.345 |
| 8° | 48 | 0.217 | 0.129 | 0.343 |
| 8° | 64 | 0.210 | 0.123 | 0.349 |
| 8° | Published | 0.195 to 0.199 | | 0.381 to 0.396 |

The published values are those of three solvers for 0° and two for 8° in
[this paper](https://arxiv.org/pdf/2007.07347), Tables III and IV. The runs took
12 seconds up to 32 voxels, 9 at 48 and 8 at 64. At 64 voxels the lift was still
falling. The rows with other than 32 voxels predate the use of the [same mass in
friction and transport](voxel-pipe.md#friction-at-a-wall). It lowered the drag at
32 voxels by 0.005 and raised the lift by 0.005.

- The drag falls towards the published range on finer grids. It is 5% or more
  too high at 0° and 48 voxels, and at 8° and 64 voxels.
- The lift at 8° is 8% to 13% too low from 48 voxels. It does not approach the
  published range on these grids. The cause is not known.
- The former [wall friction](voxel-pipe.md#friction-at-a-wall) gave a drag of
  0.203 at 0° and 0.219 at 8° with 32 voxels, and a lift of 0.391. This lift
  matched because the fluid slipped along the wall, not because the flow was
  right. The drag at 0° then rose from 16 to 32 voxels.

Do not use the lift or drag of a thin wing on such grids for design.

## Where the extra drag comes from

These runs predate the current wall friction. They use a smaller stream of 5 × 4 chords, 4 seconds and 0°. Compared with
the runs above this adds 2% to the drag at 16 voxels and 4% at 32. They come
from a modified copy of the example.

| Change | Voxels per chord | Drag |
| --- | ---: | ---: |
| None | 16 | 0.188 |
| None | 32 | 0.211 |
| None | 48 | 0.207 |
| None | 64 | 0.201 |
| Steps a quarter as long | 32 | 0.211 |
| Wing moved by half a voxel across, or both ways | 32 | 0.210, 0.201 |
| Donor momentum transport | 32 | 0.224 |
| No viscosity | 16 | 0.028 |
| No viscosity | 32 | 0.026 |

Without viscosity the wing should have almost no drag. The rest of 0.026 at 32
voxels is about as large as the error with viscosity. A map of the total
pressure shows where it arises. Ahead of the wing nothing is lost. In the first
three voxels of the nose the flow next to the wall loses up to 0.4 of the
dynamic pressure. Behind them this layer drifts along the wing and into the wake
with little further loss.

The nose has a radius of 1.6% of the chord, which is half a voxel at 32 voxels
per chord. The grid cannot resolve the flow around it. From 32 to 64 voxels the
drag falls slowly. It also changes by 5% when the wing moves by half a voxel
relative to the grid. A usable drag needs smaller voxels at the nose, which calls
for local refinement around moving and cut bodies. [Growing
voxels](voxel-stretched-grid.md) make a finer core affordable, but the core itself
has a single voxel size.

Two changes to the transport next to the wall changed the drag by 0.1% or less,
so they are not part of the solver. One applied the limited method in more voxels.
The other let the fluid at blocked faces slide along the wall.

## Known imbalance

At 16 voxels per chord the steady load on the wing is 0.187, but the stream
loses a momentum of only 0.179. The load is 5% larger. The probable cause is
that the pressure accelerates the fluid in a cut voxel by its mean volume, while
the load uses the open areas. This is not confirmed. Friction in partly covered
voxels also lost momentum until it used the [same mass as
transport](voxel-pipe.md#friction-at-a-wall). The imbalance was not measured
again since.
