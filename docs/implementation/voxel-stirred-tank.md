# Stirred tank

The [example](../../examples/voxel_stirred_tank.rs) turns a paddle with four
flat blades in a closed cube of oil, 10 inches wide, and compares the power
with measurements.

```sh
cargo run --release --features parallel --example voxel_stirred_tank -- 48 A-5 oil 247 2
```

The arguments are voxels across the tank, paddle, fluid, turns per minute and
number of turns. An optional blade thickness in inches and `cuda` can follow.
The solver starts from rest with no-slip tank walls and without gravity or a
turbulence model.

## Reference

T. D. Coughlen and T. Vermeulen measured the force on a lever arm in [Power
requirements for liquid agitation in rectangular
vessels](https://escholarship.org/uc/item/4cj528w3) (Lawrence Radiation
Laboratory, 1968). The power number is P / (ρ N³ D⁵) with the speed N in turns
per second and the tip diameter D.

The horsepower column of the report is too large by a factor of 12. The power
numbers used here agree with the measured force and the arm of 1.74 inches.
The blade thickness and hub are not given as numbers. The example uses blades of 1/8 inch
and a hub read off a drawing.

## Results

Mean over the second turn in oil at 48 voxels, before the
[current wall friction](voxel-pipe.md#friction-at-a-wall):

| Paddle | Turns per minute | Simulated | Measured | Difference |
| --- | ---: | ---: | ---: | ---: |
| A-5 | 155 | 5.88 | 5.973 | -2% |
| A-5 | 247 | 5.84 | 6.180 | -5% |
| A-5 | 396 | 5.86 | 6.016 | -3% |
| A-4 | 247 | 3.67 | 3.336 | +10% |
| A-3 | 247 | 1.70 | 1.754 | -3% |
| A-2 | 396 | 2.54 | 3.018 | -16% |

**These figures are not converged.** For paddle A-5 at 247 turns per minute,
averaged from turn 1 to turn 1.5:

| Voxels across the tank | 32 | 48 | 64 | 96 |
| --- | ---: | ---: | ---: | ---: |
| Voxels per blade thickness | 0.4 | 0.6 | 0.8 | 1.2 |
| Power number, before the fix | 5.69 | 5.91 | 6.61 | 6.75 |
| Power number, after the fix | 5.96 | 6.07 | 6.70 | - |
| Power number, new wall friction | 5.80 | 5.87 | 6.23 | - |
| Power number, current solver | - | 6.02 | 6.31 | - |
| Against the measurement | - | -3% | +2% | - |

The fix lets a blade that covers part of a voxel [keep the momentum of the
flow](voxel-piston.md#momentum-in-partly-covered-voxels). The first table and
the run at 96 voxels predate it. The [new wall
friction](voxel-pipe.md#friction-at-a-wall) lowers the power and its rise from 48
to 64 voxels from 10% to 6%. The current solver also keeps the momentum of water
that a [moving wall stops or releases](voxel-free-body.md#checks), which adds
1 to 3%. The power still grows with the resolution, so the
close match at 64 voxels does not show that the error is 2%. Expect errors of
about 10% in the power of a thin paddle at these resolutions.

The friction part of the power number was 0.07 at 64 voxels with the former
friction and is 0.48 now. Trial steps are rarely rejected any more: twice in 476
steps at 64 voxels, where the former friction needed 467 retries in 481 steps.

- At 48 voxels the power number of A-5 stays between 5.84 and 5.96 per turn
  from the second to the fourth turn. The oil still gains swirl by then, so
  the flow itself is not steady. The runs at 64 and 96 voxels stopped after
  2 and 1.5 turns.
- Before the [rules for slivers](voxel-slivers.md), blades of 1/16, 1/8 and
  3/16 inch gave 6.30, 6.58 and 6.44 at 64 voxels. The unknown thickness is
  not the main source of error.
- Glycerin and water, which reach turbulent flow, were not compared.

## Cost

With 8 CPU threads and the pressure and viscosity on a shared RTX 5090 Laptop,
the run at 96 voxels took 1240 steps and 117 minutes. Trial steps are often
rejected, at 96 voxels about once per accepted step. In a trace at 48 voxels
57% of the rejections came from blade edges that pass through a voxel, and the
rest from the limit on the distance that fluid may travel in a step. Later
[rules for edges](voxel-slivers.md) reduced the rejections there from 54 to 19
over 0.75 turns, and the steps from 184 to 165. The table above predates them.
