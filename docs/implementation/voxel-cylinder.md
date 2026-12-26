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
| Drag coefficient | 1.603 | 1.547 | 1.34 to 1.38 |
| Lift coefficient, rms | 0.116 | 0.261 | 0.23 to 0.25 |
| Strouhal number | 0.145 | 0.171 | 0.165 to 0.167 |

The published values come from two papers, [1](https://arxiv.org/pdf/1609.04364)
and [2](https://arxiv.org/pdf/1804.01274).

- The donor method damps the wake. The lift is less than half of the published
  value and the vortices shed 12% too slowly.
- The limited method more than doubles the lift. Lift and Strouhal number are 4%
  and 3% above the published range.
- The drag is 12% too high with the limited method and 16% with the donor method,
  mostly because this stream is only 12 diameters wide. See below.
- Without slopes next to walls the limited method gave a drag of 1.610, a lift of
  0.251 and a Strouhal number of 0.169.

### Width of the stream

Slip walls close to the cylinder speed up the flow around it. All runs use the
limited method and 60 seconds unless noted:

| Width | Voxels per diameter | Voxels | Drag | Lift, rms | Strouhal number |
| ---: | --- | ---: | ---: | ---: | ---: |
| 12 | 12, all equal | 110,592 | 1.547 | 0.261 | 0.171 |
| 24 | 12, growing by 1.1 | 60,800 | 1.447 | 0.250 | 0.163 |
| 60 | 12, growing by 1.1 | 84,424 | 1.399 | 0.239 | 0.160 |
| 60 | 24, growing by 1.1, 40 s | 209,024 | 1.367 | 0.253 | 0.164 |
| | Published | | 1.34 to 1.38 | 0.23 to 0.25 | 0.165 to 0.167 |

These runs used no slopes next to walls:

| Width | Voxels per diameter | Voxels | Drag | Lift, rms | Strouhal number |
| ---: | --- | ---: | ---: | ---: | ---: |
| 24 | 12, all equal | 442,368 | 1.502 | 0.243 | 0.161 |
| 24 | 12, growing by 1.1 | 60,800 | 1.501 | 0.243 | 0.161 |
| 60 | 12, growing by 1.1 | 84,424 | 1.449 | 0.233 | 0.157 |
| 60 | 24, growing by 1.1, 40 s | 209,024 | 1.401 | 0.265 | 0.162 |

- Most of the excess drag at a width of 12 comes from the walls. From 12 to 60
  diameters it falls by 0.15.
- In the wide stream with 24 voxels per diameter the drag lies inside the published
  range. The lift is 1% above it and the Strouhal number 1% below.
- With 12 voxels the drag is 1% above the range, the lift inside it and the Strouhal
  number 3% below.
- The runs with 24 voxels cover 40 seconds and their values are those of the two
  periods after 20 seconds.
- Growing voxels change the drag and the lift by less than 0.3% at a width of 24.
  Equal voxels would take 2.8 million voxels at a width of 60 with 12 per
  diameter.

## Other cases

The limited method is sharper, not always closer to a reference. For the piston see
[its own page](voxel-piston.md#results). The runs of the stirred tank predate the
current wall friction and the slopes next to walls:

| Case | Reference | Donor | Limited |
| --- | ---: | ---: | ---: |
| [Stirred tank](voxel-stirred-tank.md), A-5 at 247 rpm, 32 voxels | 6.18 | 5.96 | 5.80 |
| 48 voxels | 6.18 | 6.07 | 6.04 |
| 64 voxels | 6.18 | 6.70 | 6.94 |

- The power of the stirrer still jumps between 48 and 64 voxels. Smeared
  momentum is not the cause.
