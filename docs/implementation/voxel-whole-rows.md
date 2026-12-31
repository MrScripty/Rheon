# Whole rows of voxels

A step of `MovingCutTank` treats every face and voxel with care: any of them
may touch a wall, a water surface or a split voxel. Most do not. Friction,
momentum, phase transport and the setup of the pressure solve now handle those in
rows along X.

| Part | Treated in rows |
| --- | --- |
| Friction forces | Faces whose neighborhood has full voxels, open faces and one liquid fraction, also where the layers [grow](voxel-stretched-grid.md) |
| Speeds after friction | Open faces between full voxels of one liquid fraction |
| Momentum | The same, before and after the step, with explicit neighbors |
| Phases | Voxels full of pure water or pure gas in both poses |
| Flow into the pressure solve | Faces that are fully open in both poses, with fluid on both sides |
| Cut geometry | Voxels that no wall enters, behind three open faces |
| Unresolved eddies around bodies | All voxels but those at rest, 64 at a time |

Closed ends across Y and Z can lie within a row. Periodic axes, the ends along
X, developed flow, the other turbulence models and friction on the GPU keep the
general code. So does any piece of a row in which a number is too small or too large.

## Results stay the same

Speeds, pressures and fractions agree with the general code to rounding. The
phases and the flow into the pressure solve still agree in every bit, and so do the
friction forces between equal layers without eddies. Momentum uses a simpler form:

- Each link between two faces gets one mass and one speed. The upper and the lower
  face use the same two numbers, so no momentum gets lost between them.
- Along X each link is computed once for both of its faces. Across Y and Z each
  face computes its own copy.
- The general code instead sums the gains of each face over its inflows and
  outflows, with a separate rule for each.

Tests compare whole runs below a water surface, in a channel and on growing
layers. After four steps the speeds differed by less than 5e-15 m/s and the
pressures by less than 2e-15 of the largest one. Sums of energy and work use a
different order as well, so the last digits of these reports can change. No result
depends on the number of threads.

Two fluids are no obstacle. A row only has to hold one of them, and pieces that
reach the surface between both go through the general code.

## Cost

Four CPU threads on a busy laptop, two runs each before and after. The printed
results were identical.

| Scene | Before (s) | After (s) |
| --- | --- | --- |
| [Wing](voxel-wing.md), 32 voxels per chord, 90 steps | 48, 55 | 23, 26 |
| [Stirred tank](voxel-stirred-tank.md), 64 voxels, 31 steps | 58, 67 | 38, 51 |
| [Raft](voxel-free-body.md), 64 voxels, 53 steps | 69, 75 | 51, 52 |
| [Pouring](voxel-pour.md), 4 mm, start only | 24, 30 | 19, 19 |
| [Washer](voxel-washer.md), 64 voxels/m, 39 steps | 19, 15 | 15, 14 |

The washer gains little because its tub and agitator touch most rows. On the
wing the pressure solves now take more than half of a step.

### Setup of the pressure solve and geometry

Later the setup of the pressure solve, the cut geometry and friction on growing
layers followed. The checks for connected fluid now read one byte per voxel instead
of its faces and volumes. Long sums run on all threads, in blocks of fixed size, so
the result does not depend on the number of threads.

Three runs each on four CPU threads, with the pressure solved on the GPU. The
printed results were identical.

| Scene | Before (s) | After (s) |
| --- | --- | --- |
| Wing, 32 voxels per chord, 1 s | 16.4, 17.8, 17.9 | 11.4, 11.5, 13.1 |
| [Floating box](voxel-float.md), 60 voxels/m, first 60 lines | 10.7, 10.9, 13.5 | 8.7, 8.7, 9.0 |
| [Waves](voxel-waves.md), 100 voxels/m, first 60 lines | 25.3, 29.0, 45.4 | 14.0, 18.8, 108.4 |

Another program used the same GPU, which explains the wide range of the waves.
In that tank the main thread now spends 24% of the time on the solves on the GPU,
mostly waiting, and 2% on the geometry.

### Fewer and simpler passes

Counting every pass over the grid showed where a step still wasted time. On the wing
with 48 voxels per chord it made 324 of them. These changes followed:

- Momentum and the speeds after friction use the simpler forms above.
- The sizes of growing layers are taken for a whole row at once.
- Loops that only the main thread ran now use all threads. Two copies of the same
  solid no longer get compared voxel by voxel.

Least of three runs each on four CPU threads, in turns, on a busy laptop:

| Scene | CPU time before (s) | CPU time after (s) | Clock before (s) | Clock after (s) |
| --- | ---: | ---: | ---: | ---: |
| Wing, 48 voxels per chord, 1 s | 134 | 104 | 46.9 | 34.9 |
| The same with the GPU | 103 | 85 | 41.4 | 36.3 |
| Floating box, 100 voxels/m, 0.4 s | 62.6 | 54.6 | 24.7 | 21.7 |
| Pump, 48 voxels, 0.1 turns | 107 | 107 | 42.9 | 42.5 |
| Stirred tank, 32 voxels, 0.15 turns | 19.3 | 19.0 | 7.2 | 7.0 |
| Washer, 64 voxels/m, 0.15 s | 19.0 | 18.8 | 8.8 | 8.4 |

Scenes gain where most of the grid holds a single fluid away from walls. In the pump
and the washer nearly every row meets a wall, and the difference is noise.

### Eddies and the water surface

On the [ship](voxel-ship.md) with 60 voxels per length two passes stood out. Both
times are for one step with 168,000 voxels on four CPU threads.

| Pass | Before (ms) | After (ms) |
| --- | ---: | ---: |
| Viscosity of unresolved eddies | 15.5 | 1.7 |
| Fluid that leaves each voxel | 47 to 61 | 6 |

The slopes of the speeds and the eddies now come from loops over a row without
branches. The other pass ran almost on one thread, because the voxels that hold
both a wall and the surface took turns. It also fitted a surface to traces of
water that only rounding had left in the air. Such remainders are now removed. A
mixture that is the same everywhere keeps even the smallest trace.

### Friction with eddies or growing layers

Here every face used to work out the volumes, areas and stability limits of its six
strains again. All of these are products of sizes along single axes. They now come
from tables with one value per layer, made once per step, and only the viscosity
differs from voxel to voxel. The forces agree with the general code within 1e-13 of
the largest one.

The hull in waves with 100 voxels per length has 581,000 voxels. One pair of
profiled runs on four CPU threads, with the pressure on the GPU, gave these times:

| Pass | CPU time per step before (ms) | After (ms) |
| --- | ---: | ---: |
| Friction in whole rows | 448 | 221 |
| Friction next to walls and the surface, unchanged | 236 | 211 |

The second row shows the noise between the runs. In a shorter comparison with 60
voxels per length all printed digits were the same over 65 steps.

## Momentum on the GPU

With `PressureBackend::CudaMultigrid` the GPU also moves the momentum of the whole
rows, on uniform and on growing layers. The host marks these faces and treats the
rest. The GPU hands back any face next to one that it cannot decide, or whose
numbers are too small or too large.

Speeds, pressures and fractions agree with the host to rounding. A test
compares four steps in a channel and below a water surface, with both transport
methods. The GPU took 52% to 78% of all faces there.

The arrays need about 64 bytes per voxel on the GPU, on top of the pressure solve.
Without room for them the host moves all of the momentum.

Three runs each on four CPU threads, in turns with the version before. The
printed results were identical. Other programs kept the laptop busy, so the CPU
time says more than the time on the clock.

| Scene | CPU time before (s) | CPU time after (s) | Clock before (s) | Clock after (s) |
| --- | --- | --- | --- | --- |
| Floating box, 200 voxels/m, 631,000 voxels, first 60 lines | 66, 69, 80 | 53, 56, 58 | 36, 37, 44 | 26, 36, 38 |
| Wing, 32 voxels per chord, 1 s | 11.8, 11.9, 13.6 | 11.0, 11.8, 12.0 | 5.1, 5.2, 5.9 | 5.1, 5.4, 5.4 |
| [Pump](voxel-pump.md), 48 voxels, 0.01 s | 12.9, 13.9, 20.5 | 12.9, 15.3, 15.7 | 5.9, 6.3, 9.2 | 6.1, 7.1, 7.5 |

Only the largest scene gains. In the small ones the difference is within the
noise. Every step still copies all arrays to the GPU and back.
