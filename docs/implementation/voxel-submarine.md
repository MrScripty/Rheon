# Drag of a submarine hull

The [example](../../examples/voxel_submarine.rs) holds a hull in a wide turbulent
stream. It needs two features at the same time: [friction from the law of the
wall](voxel-turbulent-walls.md), and [voxels that grow](voxel-stretched-grid.md)
away from the hull.

```sh
cargo run --release --features parallel --example voxel_submarine -- 24 1.2e7 24
```

The arguments are voxels per diameter, the Reynolds number of the length and the
simulated time. A time unit is the time in which the stream moves by one diameter.
Add `plain` to leave out the turbulence model and `cuda` to iterate the pressure on
the GPU.

## Setup

The hull is a body of revolution, eight diameters long. The bow is half of an
ellipsoid, 1.2 diameters long. The stern is a paraboloid of three diameters that
ends in a point. One quarter of the hull lies in the tank, with mirrors at both
planes through its axis. The tank measures 28 by 6 by 6 diameters. The voxels
are equal around the hull and grow by 15% per layer outside, so that 24 voxels per
diameter need 0.54 million voxels instead of 14 million.

## Results

The drag is divided by dynamic pressure and wetted surface. The reference is the
[ITTC friction line of 1957](https://www.scribd.com/document/437630070/Frictional-Resistance)
for a flat plate, 0.075 / (log Re - 2)², times the usual estimate for slender
bodies 1 + 1.5 (D/L)^1.5 + 7 (D/L)³, which is commonly given after Hoerner. That
is 1.08 for this hull. I found no open source for the second formula, so take the
total drag as an estimate.

| Reynolds number | Voxels per diameter | Model | Drag | Friction | Estimated drag | Friction line |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 1e6 | 12 | on | 0.00513 | 0.00440 | 0.00506 | 0.00469 |
| 1.2e7 | 12 | on | 0.00347 | 0.00279 | 0.00314 | 0.00291 |
| 1.2e7 | 24 | on | 0.00315 | 0.00296 | 0.00314 | 0.00291 |
| 1.2e7 | 36 | on | 0.00309 | 0.00296 | 0.00314 | 0.00291 |
| 1e9 | 12 | on | 0.00214 | 0.00150 | 0.00165 | 0.00153 |
| 1.2e7 | 12 | off | 0.00071 | 0.00016 | 0.00314 | 0.00291 |
| 1.2e7 | 24 | off | 0.00029 | 0.00022 | 0.00314 | 0.00291 |

- The friction is within 6% of the line over three decades of the Reynolds number,
  even with 12 voxels per diameter.
- The pressure drag is too high on the coarse grid: 0.00068 instead of about
  0.0002 at 1.2e7. With 24 voxels it is 0.00019
  and with 36 it is 0.00013.
- Without the model the voxels can't resolve the thin layer at the hull. The
  friction is then more than ten times too low, and a finer grid hardly helps.
- The drag of the third and the last quarter of each run agree in all digits shown.

The run with 24 voxels took 1901 steps.

## Limits

- The layer is turbulent from the bow on. A model hull with a laminar bow has less
  friction.
- The stream is parallel to the axis, and the hull has no sail, fins or propeller.
- A hull at an angle to the stream, which sheds vortices along its sides, was not
  checked.
