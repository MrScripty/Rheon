# Water over a dam

The [example](../../examples/voxel_spillway.rs) lets a lake flow over a dam with a
standard ogee crest and measures how much passes:

```sh
cargo run --release --features parallel --example voxel_spillway -- 16 1 40
```

The arguments are voxels per design head, the level of the lake above the crest in design
heads and the duration in units of √(design head / gravity). Add `cuda` to iterate the
pressure on the GPU.

## Setup

- The crest is made for a head of 0.3 m, and the dam is 0.45 m high. An ellipse leads
  up to the highest point. Behind it, the surface follows the path of a free jet,
  z = −x^1.85 / 2 in design heads.
- The tank holds a slice of the dam, four voxels wide. The dam passes through both sides
  and the floor.
- [A lake](voxel-outside-level.md) lies before the dam. Behind it, water leaves into
  air.
- The flow gets averaged over the second half of the run.

## Results

The coefficient is the flow per width over √(2 g H³), where H is the level of the lake above
the crest. The theory is that of F. Stilmant and others ("[Flow at an Ogee Crest Axis for a
Wide Range of Head Ratios](https://doi.org/10.3390/w14152337)", 2022). Its mean difference
from five sets of measurements is 1% or less. At the design head, they quote a measured
value of 0.502 from the US Army Corps of Engineers for this shape:

| Voxels per design head | Level / design head | Coefficient | Theory | Ratio |
| ---: | ---: | ---: | ---: | ---: |
| 16 | 0.5 | 0.454 | 0.461 | 0.985 |
| 32 | 0.5 | 0.452 | 0.461 | 0.982 |
| 16 | 1 | 0.497 | 0.500 | 0.995 |
| 32 | 1 | 0.498 | 0.500 | 0.996 |
| 16 | 1.33 | 0.523 | 0.518 | 1.009 |
| 32 | 1.33 | 0.523 | 0.518 | 1.008 |

Finer voxels change the flow by 0.4% or less. In and out agree to 0.4%.

The shape of the crest also has the aim that water at the design head flows along it
without pushing or pulling. Over the first quarter of a design head behind the highest point, the
pressure with 32 voxels is within 0.015 design heads of the air. At half the head, the
water presses on the crest with up to 0.20 design heads. At a level of 1.33, it pulls with
up to 0.35 there. Further down, single voxels scatter by about 0.1.

A run with 16 voxels per design head has 14,000 to 18,000 voxels. It takes about 4,000 steps
and two minutes on four CPU cores. With 32 voxels, it takes about 7,600 steps and seven to
ten minutes.

`body_loads` gives the force on the dam and [`wall_loads`](voxel-wall-loads.md) the one on
the floor. At the design head, the flow pushes the dam along the stream with 66% of the
force of still water up to the crest.

## Limits

- The flow is a slice between smooth sides. Piers, gates and the ends of a dam need a wider
  tank.
- Air that a real spillway draws into the jet is not modelled below the size of a voxel.
- The water leaves through an opening right behind the dam. A hydraulic jump in a
  stilling basin has not been checked.
