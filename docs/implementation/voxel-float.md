# A box that floats in waves

The [example](../../examples/voxel_float.rs) lets a box float freely in the
[waves of a piston](voxel-waves.md). It measures how far the box swings along the
tank (surge), up and down (heave) and about its axis (pitch), and how fast it drifts.

```sh
cargo run --release --features parallel --example voxel_float -- 100 0.04 11.4
```

The arguments are voxels per metre (60 to 300 in steps of 20), the height of the
waves in metres (0.005 to 0.1) and the time in seconds (up to 14). An extra `cuda`
moves the pressure iterations to the GPU. Each line of output holds the position and
the pitch of the box after one step.

## Setup

The dimensions are those of an [experiment by Ren and others, as described in section
5.4 of this paper](https://arxiv.org/pdf/2310.01199).

- The box is 0.3 m long and 0.2 m high with half the density of water. Its moment of
  inertia is 0.3775 kg m² per metre of width. It starts at rest, 2 m from the piston.
- The water is 0.4 m deep and the waves have a period of 1.2 s.
- The tank is 4 voxels wide and the box passes through both side walls, so the flow is
  two-dimensional.
- Piston and box move in [the same step](voxel-free-body.md#several-bodies).

## Results

[`tools/floating_box.py`](../../tools/floating_box.py) solves the same case for small
waves without friction. It is independent of the solver and needs `numpy`.

```sh
python3 -B tools/floating_box.py --height 0.04 --piston 2.05
```

The box returns 14% of the height of the waves. They run back to the piston, which
sends them out again. This weakens the waves at the box from about 6 s on. The option
`--piston` includes it. The strength depends on the distance, so theory uses the mean
position of the box in each interval.

Waves of 40 mm, swing from peak to peak:

| Time | | Surge | Heave | Pitch |
| --- | --- | ---: | ---: | ---: |
| 3.6 to 6 s, before the waves return | Theory | 36.7 mm | 49.7 mm | 3.30° |
| | 60 voxels/m | 38.1 mm | 49.6 mm | 4.45° |
| | 100 voxels/m | 38.7 mm | 49.3 mm | 3.27° |
| 6 to 8.4 s | Theory | 33.3 mm | 45.1 mm | 3.00° |
| | 60 voxels/m | 33.1 mm | 42.8 mm | 3.41° |
| | 100 voxels/m | 33.1 mm | 42.3 mm | 2.98° |
| 8.4 to 10.8 s | Theory | 32.9 mm | 44.5 mm | 2.97° |
| | 60 voxels/m | 34.3 mm | 43.8 mm | 3.24° |
| | 100 voxels/m | 33.8 mm | 43.7 mm | 3.32° |

- At 100 voxels per metre surge is within 6%, heave within 7% and pitch within 12% of
  theory. Pitch at 60 is up to 35% too large.
- The motion still settles in the first interval. Theory describes waves that have
  always been there.

Waves of 100 mm, 100 voxels per metre, with the box sliding away from the piston. Small-wave
theory does not hold here. The measured values were read off figure 8 of the paper and
are rough. They cover 6 s that cannot be matched to the times of these runs exactly.

| | Measured | 4.8 to 6 s | 7.2 to 8.4 s |
| --- | ---: | ---: | ---: |
| Heave, lowest to highest | about 95 mm | 98 mm | 96 mm |
| Pitch, lowest to highest | about 22° | 16.4° | 11.4° |
| Drift | about 105 mm/s | 87 mm/s | 87 mm/s |

The drift is the mean from one crest of the heave to the next, from 5.3 to 7.8 s. The
box moves with the waves and meets them every 1.27 s.

- The heave agrees. The box drifts about 20% too slowly.
- The pitch is too small and keeps falling. The simulations of the paper have the same
  problem to a smaller degree.
- From 4.8 to 6 s the pitch is 21.2° at 60, 16.4° at 100 and 16.8° at 140 voxels per
  metre. The match at 60 comes from the coarse grid. Finer grids do not close the gap.
  The runs at 60 and 140 predate the change that keeps the two sides of a thin wall
  apart, which moved the pitch at 100 by 0.1°.
- Before the solver kept the [momentum of water that a moving wall stops or
  releases](voxel-free-body.md#checks), the pitch was 20.8°, 18.8° and 17.3°. It was
  closer to the measurement at 100, but still fell on the finer grid.
- In waves of 40 mm the box drifts at 8 to 13 mm/s. The measurements show about 24.

At 100 voxels per metre the tank has 183,540 voxels. A run of 11.4 s with the low waves
took 2459 steps and 12 minutes. One of 8.4 s with the high waves took 3877 steps and 23
minutes. Both used 4 cores and the GPU on a mostly idle machine.

## Limits

- The drift is too slow in low and high waves. The cause is not known. The experiment has
  gaps between the box and the side walls, and its tank absorbs the returned waves.
- Only the high waves were tried on a finer grid than 100 voxels per metre, up to 6 s.
- Waves do not break over the box, and it does not touch a wall or another body.
