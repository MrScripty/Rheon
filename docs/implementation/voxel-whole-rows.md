# Whole rows of voxels

A step of `MovingCutTank` treats every face and voxel with care: any of them
may touch a wall, a water surface or a split voxel. Most do not. Friction,
momentum, phase transport and the setup of the pressure solve now handle those in
rows along X.

| Part | Treated in rows |
| --- | --- |
| Friction | Faces whose neighborhood has full voxels, open faces and one liquid fraction, also where the layers [grow](voxel-stretched-grid.md) |
| Momentum | The same, before and after the step, with explicit neighbors |
| Phases | Voxels full of pure water or pure gas in both poses |
| Flow into the pressure solve | Faces that are fully open in both poses, with fluid on both sides |
| Cut geometry | Voxels that no wall enters, behind three open faces |

Closed ends across Y and Z can lie within a row. Periodic axes, the ends along
X, developed flow, turbulence models and friction on the GPU keep the general
code. So does any piece of a row in which a number is too small or too large.

## Results stay the same

Speeds, pressures and fractions agree with the general code in every bit. Tests
compare whole runs below a water surface and in a channel, and the friction
forces on their own. Sums of energy and work use a different order, so the last
digits of these reports can change.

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

## Momentum on the GPU

With `PressureBackend::CudaMultigrid` the GPU also moves the momentum of the whole
rows, on uniform and on growing layers. The host marks these faces and treats the
rest. The GPU hands back any face next to one that it cannot decide, or whose
numbers are too small or too large.

Speeds, pressures, fractions and reports agree with the host in every bit. A test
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
