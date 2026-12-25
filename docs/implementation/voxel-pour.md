# Pouring water into a cup

The [example](../../examples/voxel_pour.rs) tips a round jug by 80° about its rim
in 1.5 seconds. The water runs over the rim, falls 12 cm and lands in a cup.

```sh
cargo run --release --features parallel --example voxel_pour -- 4 2 80
```

The arguments are the voxel size in mm (4, 3, 2.5 or 2), the simulated time and
the final tilt in degrees. An extra `cuda` moves the pressure iterations and the
friction to the GPU. The jug and cup have walls of 8 mm. The room is 24 × 36 ×
12 cm and closed. Water and air have their real densities. There is no surface
tension, because it does not work together with cut cells yet.

## Result

With voxels of 4 mm and 249.4 ml of water in the jug:

| Time in s | Tilt | Jug in ml | Cup in ml | Falling in ml | Missed the cup in ml |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0.75 | 40° | 249.4 | 0 | 0 | 0 |
| 1.00 | 59° | 244.0 | 0 | 5.4 | 0 |
| 1.25 | 74° | 198.2 | 15.7 | 35.5 | 0.0 |
| 1.50 | 80° | 128.4 | 69.8 | 49.1 | 2.2 |
| 1.75 | 80° | 88.8 | 125.3 | 19.6 | 15.6 |
| 2.00 | 80° | 70.9 | 153.9 | 8.9 | 15.7 |

- The volume of water stays constant to rounding, although the jug moves through
  the grid and the water splits into a sheet and drops.
- The water that misses the cup lands while the flow is strongest.
- The water of a slowly tipped jug reaches the rim at exactly 45°, because it
  stands as far below the rim as the jug is wide from its axis to its wall. In
  the run the first 0.01 ml leave the jug at 45.1° and 0.1 ml at 48.2°.
- At 80° a jug at rest holds 31.2 ml. The run ends with 70.9 ml in the jug and
  the flow still running, so it does not test this value.

## Limits

- This is a demonstration. No measurement of this jug is available, and only one
  grid was run to the end.
- The sheet at the rim is one to three voxels thick. How far it carries and how
  much misses the cup probably depends on the voxel size.
- Without surface tension water does not cling to the rim, and drops do not hold
  together.
- The run took 2395 steps and 88 minutes on four busy cores. Air that the water
  pushes out of the cup limits the step to about 0.5 ms.

## Films thinner than the smallest number

The first runs stopped when a film of water in a voxel cut by the jug became so
thin that its volume could not be represented. The solver treated this as a loss
of precision. Such a film now counts as dry, like one of exactly zero volume.
