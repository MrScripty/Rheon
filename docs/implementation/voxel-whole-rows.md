# Whole rows of voxels

A step of `MovingCutTank` treats every face and voxel with care: any of them
may touch a wall, a water surface or a split voxel. Most do not. Friction,
momentum and phase transport now handle those in rows along X with shared
coefficients.

| Part | Treated in rows |
| --- | --- |
| Friction | Faces whose neighborhood has full voxels, open faces and one liquid fraction |
| Momentum | The same, before and after the step, with explicit neighbors |
| Phases | Voxels full of pure water or pure gas in both poses |

Closed ends across Y and Z can lie within a row. Periodic axes, the ends along
X, developed flow, turbulence models and the GPU keep the general code. So does
any piece of a row in which a number is too small or too large.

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
