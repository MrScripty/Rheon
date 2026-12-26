# Vortices behind a cylinder

The [example](../../examples/voxel_cylinder.rs) holds a round cylinder in a
stream at a Reynolds number of 100. The flow is laminar and sheds vortices in
turn from both sides. The cylinder passes through two walls of the tank and
turns back and forth once during the first four seconds to start the vortices.

```sh
cargo run --release --features parallel --example voxel_cylinder -- 12 limited 60
```

The arguments are voxels per diameter (6 to 48), the momentum transport (`donor`
or `limited`) and the simulated time. The diameter, speed and density are 1. An
extra `cuda` moves the pressure iterations to the GPU.

A fourth number sets the width of the stream in diameters (12 by default, a
multiple of 6). Its length is a third more. A fifth one lets the voxels
[grow](voxel-stretched-grid.md) by this ratio per layer outside of a core of 8 × 4
diameters:

```sh
cargo run --release --features parallel --example voxel_cylinder -- 12 limited 60 60 1.1
```

## Momentum transport

`MovingCutTank` carries momentum with the speed of the voxel that the fluid
leaves. This donor method is robust but acts like extra friction. It smears
jets, wakes and vortices. `MovingCutTank::set_momentum_transport` offers
`MomentumTransport::LimitedLinear` as an alternative. It adds half of a limited
slope to the speed of the donor, less the part that the step itself uses up.

- Whatever one voxel passes on, its neighbor receives. Momentum is conserved
  as before.
- The slope is zero at a local extreme, so the method adds no new ones along a
  grid line.
- Next to a wall the slope uses the speed of the wall, also in cut voxels.
- The donor method remains in use across the surface between water and air and in
  voxels that lose more than half of their mass in one step.
- The default is still the donor method.

A vortex that fills a frictionless box should keep its energy. On 24 × 24
voxels it keeps 94% during one second with the limited method and 76% with the
donor method.

Water that turns together with a round drum should keep turning, also without
friction. On 24 × 24 voxels the water at the wall loses 1.3% of its speed in 20
short steps (0.017 radians) with the donor method and 0.03% with the limited one.
The limited method used to leave out the voxels next to walls, and lost 1.1%.

## Results

At 12 voxels per diameter, over the whole periods in the last 30 of 60 seconds:

| Quantity | Donor | Limited | Free stream, published |
| --- | ---: | ---: | ---: |
| Drag coefficient | 1.603 | 1.610 | 1.34 to 1.38 |
| Lift coefficient, rms | 0.116 | 0.251 | 0.23 to 0.25 |
| Strouhal number | 0.145 | 0.169 | 0.165 to 0.167 |

The published values come from two papers, [1](https://arxiv.org/pdf/1609.04364)
and [2](https://arxiv.org/pdf/1804.01274).

- The donor method damps the wake. The lift is less than half of the published
  value and the vortices shed 12% too slowly.
- The limited method doubles the lift and brings it and the Strouhal number to
  the upper end of the published range or 1% above it.
- The drag hardly depends on the method. It is 16% to 20% too high in both, mostly
  because this stream is only 12 diameters wide. See below.
- With the friction before the [current wall rule](voxel-pipe.md#friction-at-a-wall)
  the limited method gave a drag of 1.530, a lift of 0.198 and a Strouhal number
  of 0.173.

### Width of the stream

Slip walls close to the cylinder speed up the flow around it. All runs use the
limited method and 60 seconds unless noted:

| Width | Voxels per diameter | Voxels | Drag | Lift, rms | Strouhal number |
| ---: | --- | ---: | ---: | ---: | ---: |
| 12 | 12, all equal | 110,592 | 1.607 | 0.251 | 0.169 |
| 24 | 12, all equal | 442,368 | 1.502 | 0.243 | 0.161 |
| 24 | 12, growing by 1.1 | 60,800 | 1.501 | 0.243 | 0.161 |
| 60 | 12, growing by 1.1 | 84,424 | 1.449 | 0.233 | 0.157 |
| 60 | 24, growing by 1.1, 40 s | 209,024 | 1.401 | 0.265 | 0.162 |
| | Published | | 1.34 to 1.38 | 0.23 to 0.25 | 0.165 to 0.167 |

- Most of the excess drag at a width of 12 comes from the walls. From 12 to 60
  diameters it falls by 0.16.
- With 24 voxels per diameter in the wide stream the drag is 2% above the
  published range. The lift is 6% above it and the Strouhal number 2% below.
- The last run covers 40 seconds and its values are those of the two periods
  after 20 seconds. In the run with 12 voxels the same part has 0.3% more drag
  and 2% more lift than the later periods.
- Growing voxels change the drag and the lift by less than 0.3% at a width of 24.
  Equal voxels would take 2.8 million voxels at a width of 60 with 12 per
  diameter.

## Other cases

The limited method is sharper, not always closer to a reference. These runs
predate the current wall friction:

| Case | Reference | Donor | Limited |
| --- | ---: | ---: | ---: |
| [Piston](voxel-piston.md), 160 voxels/m, open part 0.4 | 8.773 | 8.247 (-6%) | 8.415 (-4%) |
| 0.5 | 4.434 | 4.345 (-2%) | 4.500 (+1%) |
| 0.6 | 2.303 | 2.128 (-8%) | 2.210 (-4%) |
| 0.7 | 1.165 | 1.043 (-10%) | 1.092 (-6%) |
| Piston, 320 voxels/m, open part 0.4 | 8.773 | 8.478 (-3%) | 8.467 (-3%) |
| 0.5 | 4.434 | 4.464 (+1%) | 4.489 (+1%) |
| 0.6 | 2.303 | 2.189 (-5%) | 2.140 (-7%) |
| 0.7 | 1.165 | 1.095 (-6%) | 1.016 (-13%) |
| [Stirred tank](voxel-stirred-tank.md), A-5 at 247 rpm, 32 voxels | 6.18 | 5.96 | 5.80 |
| 48 voxels | 6.18 | 6.07 | 6.04 |
| 64 voxels | 6.18 | 6.70 | 6.94 |

- The piston loses less pressure when the opening is wide. The loss depends
  strongly on how far the jet contracts. A contraction that is 3% too weak
  lowers the force at 0.7 by 13%.
- The loads on the piston and the plate agree within 0.3% with the limited
  method, so it does not lose momentum between them.
- The power of the stirrer still jumps between 48 and 64 voxels. Smeared
  momentum is not the cause.
