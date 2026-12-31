# Voxels that grow towards the outer walls

A body in a wide stream needs small voxels at its surface and a tank that is
many times larger than the body. With equal voxels nearly all of them end up far
away, where the flow hardly changes. `StretchedGrid` has a core of equal cubes
around the bodies. Outside of the core each layer is wider than the one before
by a constant ratio, along each axis on its own.

```rust
use rheon::voxel_material::StretchedGrid;

// A core of 1/64 m voxels in a stream of 40 m by 40 m.
let grid = StretchedGrid::new(
    1. / 64.,
    [[-0.5, 1.5], [-0.5, 0.5], [0., 1. / 16.]],
    [[-20., 20.], [-20., 20.], [0., 1. / 16.]],
    1.1,
)?;
```

`StretchedGrid::with_spacing` takes a spacing for each axis, up to a ratio of 8. The flow
along a wing or a blade changes slowly, so its voxels can be longer in that direction. A
wing with 24 voxels per chord, at 8° and with voxels four times as long along its span,
needs 169,000 voxels instead of 467,000. After about seven chord lengths of travel, its
lift was 1.0% lower and its drag 0.9% higher than with cubes.

`MovingCutTank::new_stretched` takes this grid instead of a `GridGeometry`.
Everything else works as before, including moving bodies, a free body, water
surfaces, open ends, friction and the pressure iterations on the GPU.

## How it works

The cut geometry, the volume fractions and the plane reconstruction keep a
lattice of equal voxels. It agrees with the world in every bit inside the core.
All wider voxels are free of solids, so their real sizes are plain factors:

- **Pressure.** The solvers keep their equations. They receive the flow through
  the real area of each face and a density scaled by distance over area.
- **Water and air.** Each voxel carries the volume that it exchanges in units of
  its own size. The volumes of both fluids are conserved as before.
- **Momentum.** The mass around each face has its real size.
- **Friction.** Strains use the real distances. A linear shear flow has no net
  friction force anywhere, also where the widths change.

All factors are one in the core. A tank without wider voxels gives the same bits
as before.

## Limits

- Bodies must stay in the core and three voxels away from wider ones. A step
  that breaks this rule fails and leaves the state as it was.
- Along an axis on which a body crosses an outer wall, the core must reach that
  wall.
- The ratio can be at most 1.5. Use about 1.1. Transport between voxels of
  different sizes is less accurate, and wide voxels smear wakes and surfaces.
  Keep what matters inside the core.
- Wide voxels next to a thin core are elongated.
- The [eddy model](voxel-turbulent-walls.md) uses the cube root of the volume of each
  voxel as its filter width. This suits long voxels less well.
- Gas labels and friction on the GPU are not available.
- `MovingCutTank::state` describes the lattice. Take positions and volumes from
  the `StretchedGrid`.
- One core only. The voxels in the core all have the same size, so a thin nose
  on a long wing still needs fine voxels around the whole wing.

## Pressure iterations

Far from the core the voxels are wide but flat. Multigrid used to merge pairs of
layers along every axis at each level. The coarse levels then could not correct
pressures that vary across the flat side. Now a level merges two layers only if
they are still narrow for it, so the cells of coarser levels even out. Equal
voxels merge as before.

Iterations of one step two seconds after the start, for a cylinder with 12
voxels per diameter in a stream 24 diameters wide:

| Voxels | Merged | Backend | Iterations |
| --- | --- | --- | ---: |
| All equal | Every pair | GPU | 21 |
| Growing | Every pair | GPU | 133 |
| Growing | Narrow layers | GPU | 39 |
| Growing | Narrow layers | CPU | 19 |

The GPU uses a simpler smoother and, on grids this small, fewer visits to the
coarse levels.

## Measured

The [cylinder](voxel-cylinder.md#width-of-the-stream) in this stream has the same
drag as with equal voxels within 0.1%, the same lift within 0.2% and the same
frequency, with 60,800 instead of 442,368 voxels. The run took 18 instead of 38
minutes on a busy machine, so take this ratio as a rough guide only. Small grids
gain less than their size suggests, because the work next to the body stays.
