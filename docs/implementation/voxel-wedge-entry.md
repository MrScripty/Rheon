# Wedge that hits water

The [example](../../examples/voxel_wedge_entry.rs) pushes a wedge into still
water at a constant speed of 4 m/s, as a test of slamming loads on a hull.
Without gravity the flow keeps its shape while it grows, so the force rises
linearly in time and has a known value.

```sh
cargo run --release --features parallel --example voxel_wedge_entry -- 128 30
```

The arguments are voxels per metre (a multiple of 32 from 64 to 640) and the
deadrise, the angle between the wedge and the water, in degrees. An extra
`cuda` moves the pressure iterations to the GPU. Each line of output holds the
force at one step. The summary at the end compares averages with the
reference.

The tank is a slice of 4 voxels. The wedge passes through both of its end
walls, so the flow is two-dimensional. It also passes through the wall at the
low end of x. That wall has no friction and acts as a plane of symmetry, so
only half of the wedge is computed.

## Solids that pass through a wall

A solid in `MovingCutTank` normally keeps one clear voxel to every outer wall.
`MovingCutTank::new_with_crossing_bodies` takes a list of walls that the
solids may pass through:

```rust
let bodies = CrossingBodies {
    meshes: &[&wedge],
    // [low, high] for x, y and z.
    crossed: [[true, false], [false; 2], [true; 2]],
};
```

This suits a section of a hull or wing between two end walls, the shaft of a
mixer, a piston rod or a gate. The rules are:

- Only the part inside the tank touches the fluid. The solid volume and
  centroid of the geometry still describe the whole mesh.
- A solid can reach up to 1024 voxels beyond a wall. Walls that are not in the
  list keep their clear voxel.
- A crossed wall must be closed. It cannot be an opening.
- Fluid is incompressible. A rod that moves further into the tank needs an
  opening somewhere else, or the step fails.
- The fluid must stay in one connected region. A piston that seals a cylinder
  splits it in two and is refused.
- In one row of voxels, only one solid can cut through the low wall partway
  across a voxel.

The [tests](../../tests/voxel_moving_cut/through.rs) check the exact overlap of
a box in three walls, the outflow caused by a rod in the lid and two shafts in
different walls. A turning wedge between two end walls moves all layers of
voxels alike to within 0.0004 m/s at a speed of 0.4 m/s. The remainder comes
from the fit of the water surface and the samples of the wall friction next to
the end walls, which have fewer neighbours.

## Results

The reference is the similarity solution of Zhao and Faltinsen (1993, *Journal
of Fluid Mechanics* 246), as listed in Table 1 of [de Divitiis and de Socio
(2002)](https://arxiv.org/pdf/0901.3444). Forces are for the whole wedge
over ρV³t per metre. The water is 1 m deep and reaches 1 m to the side. Each
row is the average over an eighth of the run. The wetted half-width is π/2
times the half-width of the wedge at the level of still water.

| Wetted voxels | 40° | 30° | 20° | 15° |
| ---: | ---: | ---: | ---: | ---: |
| 0 to 3 | 10.04 | 25.65 | 81.9 | 182.5 |
| 3 to 6 | 6.06 | 15.01 | 40.8 | 88.9 |
| 6 to 10 | 5.63 | 14.71 | 45.8 | 79.8 |
| 10 to 13 | 5.63 | 14.06 | 43.6 | 96.1 |
| 13 to 16 | 5.59 | 14.44 | 41.9 | 86.2 |
| 16 to 19 | 5.62 | 14.44 | 42.6 | 83.8 |
| 19 to 22 | 5.65 | 14.37 | 45.2 | 85.4 |
| 22 to 26 | 5.76 | 14.84 | 44.1 | 92.0 |
| Reference | 5.477 | 14.139 | 42.485 | 85.522 |

These runs use 128 voxels per metre. Averaged over the second half, the forces
are 3.2%, 2.5%, 2.5% and 1.9% too high. The finite tank adds to the force as
the wetted part grows, and the air above the water is part of the simulation.
Their shares were not measured. At 30° and 64 voxels per metre the second half
is 3.3% too high.

- Until the wetted part spans about 5 voxels the force is up to twice too
  high.
- The force of a single step scatters. In the second half its standard
  deviation is 18% of the reference at 40° and 10% at 15°. Average over
  several steps, or use the impulse. A single peak is not a design load.
- The error of the water volume stayed below 1e-17 m³.
- Gravity, spray, trapped air, a flexible hull and three-dimensional flow are
  not tested here.

With 8 CPU threads on a busy machine the runs with 98,000 voxels took 160 to
640 seconds.
