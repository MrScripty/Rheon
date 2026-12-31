# Turbulent flow around moving bodies

`MovingCutTank::enable_large_eddies` models turbulence in two parts. Without it
the friction of fast flow depends on the size of the voxels.

- **In open flow** the voxels resolve the large eddies. The [wall-adapting local
  viscosity](voxel-wale-law.md) stands for the smaller ones. Its argument is the
  coefficient, usually 0.5.
- **At walls** most of the change in speed takes place in a sheet much thinner
  than a voxel. The friction follows from the law of the wall instead of the slope
  between voxels.

Use it with the [limited transport](voxel-cylinder.md#momentum-transport). The
default donor method smears the large eddies.

## Friction at the wall

The [law](../../src/voxel_material/viscosity/wall_law.rs) is Reichardt's profile for
smooth walls. It joins the linear profile at the wall to the logarithmic one
further out. For [every piece of
wall](../../src/voxel_material/viscosity/cut/rigid/near/layer.rs) the solver:

1. Takes the mean speed of the faces around a point one voxel away from the wall,
   weighted by the mass that they carry.
2. Removes the part across the wall and finds the friction for the rest.
3. Applies this force to the same faces with the same weights, and the opposite
   one to the body.

The force opposes the mean speed relative to the wall, so a wall at rest can only
take energy out of the flow. Momentum is conserved between the fluid and the body.

Slow flow keeps the [linear rule](voxel-pipe.md#friction-at-a-wall). Both rules mix
until the law gives 1.25 times the linear friction.

Two simpler ways are avoided:

- **The speed in the voxel at the wall.** A sliver of fluid is refilled by the flow
  across it, and its short distance raises the friction several times.
- **Modeled eddies in the layer at the wall.** The law already contains their
  friction, so they would count twice.

## A cylinder turning in a bore

The [example](../../examples/voxel_couette.rs) turns a cylinder inside a bore of
twice its radius, with a height of two gaps:

```sh
cargo run --release --features parallel --example voxel_couette -- 16 8000 limited 40 2 eddies
```

The arguments are voxels across the gap, the Reynolds number based on the gap,
the transport, the simulated time, the height in gaps and the model (`eddies` or
`plain`). The table shows the torque divided by that of laminar flow, from time 10
to 40. A time unit is the time in which the surface moves by one diameter.

| Reynolds number | Voxels | Model | Cylinder | Bore |
| ---: | ---: | --- | ---: | ---: |
| 8,000 | 8 | on | 8.3 | 6.7 |
| 8,000 | 16 | on | 8.7 | 10.0 |
| 8,000 | 8 | off | 9.9 | 10.0 |
| 8,000 | 16 | off | 14.0 | 15.8 |
| 8,000 | | Reference | 9.2 to 9.6 | 9.2 to 9.6 |
| 50,000 | 8 | on | 29.9 | 18.5 |
| 50,000 | 16 | on | 25.6 | 23.6 |
| 50,000 | 8 | off | 14.2 | 12.8 |
| 50,000 | 16 | off | 32.1 | 27.0 |
| 50,000 | | Reference | 31.8 | 31.8 |

The references are the [fit of Wendt's measurements and a resolved
simulation](https://www.math.purdue.edu/~sdong/PDF/TaylorCouette_JFM07.pdf) at 8,000,
and the fit alone at 50,000.
Values are means from 10 to 40 seconds. The row for 50,000 with 8 voxels and no model was
measured before the transport was [centered in time](voxel-cylinder.md#momentum-transport).
That changed the other torques by 6% at most.

- Without the model the torque at 8,000 is close on the coarse grid only by
  chance. It moves away from the reference on the finer one.
- With the model the mean of both torques at 8,000 is inside the reference range at
  16 voxels, and 19% below it at 8. The cylinder is 6% below the range and the bore
  5% above it at 16.
- At 50,000 the cylinder is 20% and the bore 26% too low at 16 voxels. Without the
  model they are 55% and 60% too low at 8 voxels, and 1% too high and 15% too low at 16.
  At 8,000 the torque without the model goes on to rise past the reference, so
  the close value here says little.
- **Both torques should be equal in steady flow and are not.** The transport of
  momentum loses angular momentum on coarse grids. A budget at 8 voxels found
  that it destroys more than half of what the cylinder supplies.

## Checks

The [tests](../../tests/voxel_moving_cut/turbulent.rs) cover a slab that slides along
its own surface:

- The friction follows the law within 0.2% for Reynolds numbers from 1e4 to 1e6.
- A slow slab keeps the linear friction.
- A plate that is tilted against the grid has the same friction within 8%.
- Walls of the tank without slip follow the same law within 2%.

## Limits

- The law holds for smooth walls with an attached turbulent layer. It does not
  predict where a layer turns turbulent, and it is less certain where the flow
  separates.
- The point one voxel away should lie within the lowest fifth of the boundary
  layer. A layer thinner than about five voxels is not resolved well.
- The friction in the bulk runs on the CPU, also with a GPU.
- On a [stretched grid](voxel-stretched-grid.md) the wider voxels resolve fewer
  eddies, and the model stands for more of them. Bodies stay among the equal voxels.
- [Fixed solids](voxel-cut-cells.md) outside of `MovingCutTank` do not use it.
