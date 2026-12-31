# Layers of voxels with different widths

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

`StretchedGrid::from_planes` takes the planes between the layers of each axis. Layers can then
be narrow at several places, such as the nose and the tail of a wing or the crest of a dam.

`MovingCutTank::new_stretched` takes this grid instead of a `GridGeometry`.
Everything else works as before, including moving bodies, a free body, water
surfaces, open ends, friction and the pressure iterations on the GPU.

## How it works

The cut geometry, the volume fractions and the plane reconstruction keep a
lattice of equal voxels. It agrees with the world in every bit inside the core,
which has the narrowest layers. Every other voxel is a box that the lattice shows with
other widths. The surface of a body at rest is mapped to the lattice in the same way,
with its triangles divided where the width changes. Such a map keeps all shares of
volumes and areas, so the real sizes are plain factors:

- **Pressure.** The solvers keep their equations. They receive the flow through
  the real area of each face and a density scaled by distance over area.
- **Water and air.** Each voxel carries the volume that it exchanges in units of
  its own size. The volumes of both fluids are conserved as before.
- **Momentum.** The mass around each face has its real size.
- **Bodies.** The patches of a wall get their real place, area and direction before
  they carry pressure or friction.
- **Friction.** Strains use the real distances. A linear shear flow has no net
  friction force anywhere, also where the widths change.

All factors are one in the core. A tank without wider voxels gives the same bits
as before.

## Limits

- Bodies at rest may lie anywhere. Moving and free bodies must stay in the core and
  three voxels away from wider ones. A step that breaks this rule fails and leaves
  the state as it was.
- Along an axis on which a moving body crosses an outer wall, the core must reach
  that wall.
- The ratio can be at most 1.5. Use about 1.1. Transport between voxels of
  different sizes is less accurate, and wide voxels smear wakes and surfaces.
  Keep what matters inside the core.
- Wide voxels next to a thin core are elongated.
- The [eddy model](voxel-turbulent-walls.md) uses the cube root of the volume of each
  voxel as its filter width. This suits long voxels less well.
- Gas labels and friction on the GPU are not available.
- `MovingCutTank::state` describes the lattice. Take positions and volumes from
  the `StretchedGrid`. This also holds for the volume and surface of bodies that reach
  out of the core.
- A layer runs through the whole tank. Narrow layers at a nose also cross the wake and
  the stream above it.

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

## Narrow layers at the nose and tail of a wing

The table shows a slice of a wing with the section NACA 0015 after one chord length of travel.
There is no turbulence model. Voxels measure 1/32 of the chord, and layers near the nose and the
tail are narrower by the given ratio. Widths change by 10% of the distance from there. In such a
flow the wing at 0° should have almost no drag, so nearly all of it is an error.

| Angle | Ratio | Voxels | Drag |
| ---: | ---: | ---: | ---: |
| 0° | 1 | 44,044 | 0.023 |
| 0° | 2 | 55,896 | 0.009 |
| 8° | 1 | 44,044 | 0.064 |
| 8° | 2 | 55,896 | 0.043 |

**A ratio of 4 is worse at 8°.** Half a chord length after the start the drag was 0.070, and 0.066
with equal voxels. Between the nose and the tail the voxels are then long and flat, and
the slanted surface crosses one layer after another. Keep voxels beside slanted walls close
to cubes. Widths that change more slowly also help. With 16 voxels per chord and a ratio
of 4 at 8°, a change by 5% instead of 10% lowered the drag from 0.071 to 0.043 after 0.75 chord
lengths.

## Measured

The [cylinder](voxel-cylinder.md#width-of-the-stream) in this stream has the same
drag as with equal voxels within 0.1%, the same lift within 0.2% and the same
frequency, with 60,800 instead of 442,368 voxels. The run took 18 instead of 38
minutes on a busy machine, so take this ratio as a rough guide only. Small grids
gain less than their size suggests, because the work next to the body stays.
