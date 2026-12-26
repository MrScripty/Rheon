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
| | 60 voxels/m | 37.8 mm | 49.8 mm | 4.51° |
| | 100 voxels/m | 38.5 mm | 49.5 mm | 3.62° |
| 6 to 8.4 s | Theory | 33.3 mm | 45.1 mm | 3.00° |
| | 60 voxels/m | 33.3 mm | 42.7 mm | 3.33° |
| | 100 voxels/m | 33.2 mm | 42.0 mm | 2.89° |
| 8.4 to 10.8 s | Theory | 32.9 mm | 44.5 mm | 2.97° |
| | 60 voxels/m | 34.6 mm | 43.8 mm | 3.83° |
| | 100 voxels/m | 34.1 mm | 43.2 mm | 3.17° |

- At 100 voxels per metre surge is within 5%, heave within 7% and pitch within 10% of
  theory. Pitch at 60 is up to 37% too large.
- The motion still settles in the first interval. Theory describes waves that have
  always been there.

Waves of 100 mm, 100 voxels per metre, with the box sliding away from the piston. Small-wave
theory does not hold here. The measured values were read off figure 8 of the paper and
are rough. They cover 6 s that cannot be matched to the times of these runs exactly.

| | Measured | 4.8 to 6 s | 7.2 to 8.4 s |
| --- | ---: | ---: | ---: |
| Heave, lowest to highest | about 95 mm | 98 mm | 95 mm |
| Pitch, lowest to highest | about 22° | 18.8° | 13.5° |
| Drift | about 105 mm/s | 84 mm/s | 86 mm/s |

- The heave agrees. The box drifts about 20% too slowly.
- The pitch is too small and keeps falling. The simulations of the paper have the same
  problem to a smaller degree.
- In waves of 40 mm the box drifts at 11 to 13 mm/s. The measurements show about 24.

At 100 voxels per metre the tank has 183,540 voxels. A run of 11.4 s took 2470 steps and
24 minutes for the low waves, and 5430 steps and 61 minutes for the high ones. Both used 4
cores and the GPU on a busy machine.

## Limits

- The drift is too slow in low and high waves. The cause is not known. The experiment has
  gaps between the box and the side walls, and its tank absorbs the returned waves.
- Finer grids than 100 voxels per metre were not tried.
- Waves do not break over the box, and it does not touch a wall or another body.
