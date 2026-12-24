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
- Solids can divide the fluid into separate regions, as a
  [piston in a duct](voxel-piston.md) does. Each region needs a pressure
  opening of its own.
- In one row of voxels, only one solid can cut through the low wall partway
  across a voxel.

The [tests](../../tests/voxel_moving_cut/through.rs) check the exact overlap of
a box in three walls, the outflow caused by a rod in the lid and two shafts in
different walls. A turning wedge between two end walls moves all layers of
voxels alike to within 0.0004 m/s at a speed of 0.3 m/s. The remainder comes
from the fit of the water surface and the samples of the wall friction next to
the end walls, which have fewer neighbours. At some speeds the fitted surface
in the voxel at the tip switches between two orientations in one layer before
the others. The water in that voxel then differs by about 10% between layers.

## Results

The reference is the similarity solution of Zhao and Faltinsen (1993, *Journal
of Fluid Mechanics* 246), as listed in Table 1 of [de Divitiis and de Socio
(2002)](https://arxiv.org/pdf/0901.3444). Forces are for the whole wedge
over ρV³t per metre. The water is 1 m deep and reaches 1 m to the side. Each
row is the average over an eighth of the run. The wetted half-width is π/2
times the half-width of the wedge at the level of still water.

| Wetted voxels | 40° | 30° | 20° | 15° |
| ---: | ---: | ---: | ---: | ---: |
| 0 to 3 | 10.15 | 25.55 | 81.7 | 181.9 |
| 3 to 6 | 5.83 | 13.77 | 39.1 | 84.8 |
| 6 to 10 | 5.64 | 14.31 | 41.5 | 79.9 |
| 10 to 13 | 5.60 | 13.99 | 43.0 | 89.9 |
| 13 to 16 | 5.57 | 14.24 | 41.0 | 85.1 |
| 16 to 19 | 5.69 | 14.09 | 42.6 | 82.7 |
| 19 to 22 | 5.71 | 14.13 | 44.2 | 84.8 |
| 22 to 26 | 5.76 | 14.46 | 43.3 | 90.7 |
| Reference | 5.477 | 14.139 | 42.485 | 85.522 |

These runs use 128 voxels per metre. Averaged over the second half, the forces
are 3% too high at 40° and within 0.4% at the other angles. Before the solver
[kept the momentum in partly covered voxels](voxel-piston.md#momentum-in-partly-covered-voxels)
they were 1 to 3% too high. At 30° and 64 voxels per metre the
second half is 3% too high. The finite tank adds to the force as the wetted
part grows, and the air above the water is part of the simulation. Their
shares were not measured.

- Until the wetted part spans about 5 voxels the force is up to twice too
  high.
- The force of a single step scatters. In the second half its standard
  deviation is 4 to 6% of the reference.
  Average over several steps, or use the impulse. A single peak is not a
  design load.
- The error of the water volume stayed below 1e-17 m³.
- Gravity, spray, trapped air, a flexible hull and three-dimensional flow are
  not tested here.

With 8 CPU threads on a busy machine the runs with 98,000 voxels took 60 to
290 seconds.

## Finer grid and edges on grid planes

These runs predate the change to partly covered voxels.

With 256 voxels per metre at 30° the force is within 2% of the reference while
the wetted part spans 7 to 30 voxels, and 5% too high at the end. At 128 it is
also 5% too high at the end, so that part does not come from the grid. The
finite tank is the likely cause.

This run places the upper corner of the wedge exactly on a grid plane. The
fluid above and below such an edge meets only in the next voxel. The solver
used to reject most steps there, 383 trials at 64 voxels per metre, and the run
at 256 stopped with an error. The [rules for edges](voxel-slivers.md) resolve
this case. The example still keeps the corner off the grid planes, which gives
forces within 1% of these.
