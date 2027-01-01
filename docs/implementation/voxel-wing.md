# Lift and drag of a wing section

The [example](../../examples/voxel_wing.rs) holds a NACA 0012 wing section in a
stream at a Reynolds number of 500 based on its chord. The flow is laminar and
becomes steady. The wing passes through both side walls, so the flow is two
dimensional.

```sh
cargo run --release --features parallel --example voxel_wing -- 32 8 12 30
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

All runs use the wide stream, 30 chords wide and long, for 12 seconds. The values
are means over the last 2.4 seconds:

| Angle | Voxels per chord | Drag | Friction part | Lift |
| ---: | ---: | ---: | ---: | ---: |
| 0° | 32 | 0.176 | 0.129 | 0 |
| 0° | Direct solution | 0.172 | 0.130 | 0 |
| 0° | Published | 0.168 to 0.176 | | 0 |
| 8° | 32 | 0.201 | 0.116 | 0.364 |
| 8° | 64 | 0.194 | 0.113 | 0.367 |
| 8° | Direct solution | 0.193 | 0.115 | 0.380 |
| 8° | Published | 0.195 to 0.199 | | 0.381 to 0.396 |

The published values are those of three solvers for 0° and two for 8° in
[this paper](https://arxiv.org/pdf/2007.07347), Tables III and IV. The direct
solution comes from a [separate program](../../tools/steady_wing.py), see below.

- At 64 voxels per chord the drag at 8° is within 1% of the direct solution and the
  friction 2% below it. The lift is 3% too low.
- At 32 voxels the drag is 3% to 4% too high and the lift 4% too low.
- The lift still fell by 1% from the window before the last.

Do not use the lift of a thin wing on such grids for design without a correction.
The [nested boxes](voxel-flow.md) of `voxel_flow` come closer to the lift of the same wing.

## Direct solution

`tools/steady_wing.py` solves the steady flow around the same section without any
code from Rheon. Its grid fits the wing exactly, through a conformal map. It
solves for the stream function and the vorticity by Newton's method, and the
pressure must return to its value after a turn around the wing.

```sh
python3 -B tools/steady_wing.py --degrees 8 --grids 160x100 320x200 480x300
```

| Angle | Grid | Drag | Friction part | Lift |
| ---: | --- | ---: | ---: | ---: |
| 8° | 160 × 100 | 0.1932 | 0.1218 | 0.4389 |
| 8° | 320 × 200 | 0.1891 | 0.1152 | 0.3991 |
| 8° | 480 × 300 | 0.1912 | 0.1151 | 0.3882 |
| 8° | Extrapolated | 0.1929 | 0.1150 | 0.3795 |
| 0° | 480 × 300 | 0.1708 | 0.1315 | 0 |
| 0° | Extrapolated | 0.1716 | 0.1304 | 0 |

The last line of each angle assumes errors that fall with the square of the spacing.
A run at 8° on 640 × 400 nodes gave a drag of 0.1922 and a lift of 0.3841. The outer
edge is almost a circle with a radius of 41 chords. Moving it to 15 or 111 chords
changes the lift by less than 0.7%.

## Where the errors come from

The difference between both solutions sits on the upper side of the nose. The nose
has a radius of 1.6% of the chord, which is half a voxel at 32 voxels per chord and
one voxel at 64. Next to the wall the flow lost too much momentum there. The slow
layer then covered the whole upper side, and the suction near the nose was too weak.

Momentum transport next to walls was the main cause. It used the first-order donor
speed there, because the masses of neighboring voxels differ. The
[limited method](voxel-cylinder.md#momentum-transport) now also works beside walls
and uses the speed of the wall. In the same stream this changed the values as below.
Both columns still used the [former rule for the middle of the
step](voxel-cylinder.md#momentum-transport), which cost another 2% of the drag and the
lift:

| Angle | Voxels per chord | Drag before | after | Lift before | after |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0° | 32 | 0.192 | 0.179 | 0 | 0 |
| 8° | 32 | 0.218 | 0.205 | 0.330 | 0.356 |
| 8° | 64 | 0.202 | 0.197 | 0.342 | 0.360 |

- The remaining error of the lift falls slowly from 32 to 64 voxels. Its cause is
  not known. [Narrow layers at the nose and the
  tail](voxel-stretched-grid.md#narrow-layers-at-the-nose-and-tail-of-a-wing) were not
  tried here yet.
- The first stream of this example was only 6 chords wide. That raised the drag at 8°
  by about 4% and the lift by 2% to 5%.
- Earlier trials at 0° found no gain from the limited method in more voxels. They used
  a former [wall friction](voxel-pipe.md#friction-at-a-wall), a small stream and 0°,
  where the flow around the nose is weaker.

## Known imbalance

At 16 voxels per chord the steady load on the wing is 0.187, but the stream
loses a momentum of only 0.179. The load is 5% larger. The cause is not
known. Transport moves the fluid in a cut voxel by its mean volume where that is
smaller than the open area times the voxel width, while the load uses the open
areas. Using the open areas in both did not help. At 32 voxels and 8° the drag then
rose from 0.205 to 0.208, away from the direct solution. Friction in partly covered
voxels also lost momentum until it used the [same mass as
transport](voxel-pipe.md#friction-at-a-wall). The imbalance was not measured
again since.
